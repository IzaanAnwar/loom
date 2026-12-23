use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::path::Path;
use std::time::{Duration, Instant};

use clap::Subcommand;

use crate::cli::app::{App, Caller, Out};
use crate::clock::{self, parse_duration};
use crate::config::Config;
use crate::domain::model::Source;
use crate::domain::ops::lock::{self, Claim};
use crate::domain::ops::run;
use crate::error::{Error, ErrorCode, Result};
use crate::store::{Db, Store};

const POLL: Duration = Duration::from_millis(250);
const GUARD_POLL: Duration = Duration::from_secs(2);
const DOCKER_DEADLINE: Duration = Duration::from_secs(15);
/// The domain whose runs wait for the machine (`[guard]`).
pub(crate) const HEAVY: &str = "heavy";

#[derive(Debug, Subcommand)]
pub enum LockCmd {
    /// Hold the domain's lease while the command runs; exits with the command's code. `release:<service>` is the
    /// lease a prod tag for that service is cut under.
    #[command(after_help = "Examples:
  loom lock run heavy -- cargo test --locked
  loom lock run heavy --fresh -- sh -c 'cd loom && FOO=1 cargo test 2>&1 | tail -20'
  loom lock run devserver --ttl 2h -- pnpm dev
  loom lock run release:app -- git push origin rel-v1.2.3")]
    Run {
        /// The domain to hold: heavy, qa, devserver, release:<service> (`loom lock list` shows the held ones).
        domain: String,
        /// How long the lease lasts unless renewed; it renews while the command runs.
        #[arg(long, default_value = "30m")]
        ttl: String,
        /// Give up waiting after this long (exit 3); default waits forever for the lease, and `[guard] wait` for
        /// the machine before a heavy run.
        #[arg(long)]
        wait: Option<String>,
        /// Release-blocking work: goes ahead of the queue (also when this session holds a release lease or its item
        /// is urgent).
        #[arg(long)]
        release: bool,
        /// Run even when this exact tree already passed this command (the result cache).
        #[arg(long)]
        fresh: bool,
        /// Skip the Docker check `[guard] docker_commands` puts before a Testcontainers run.
        #[arg(long)]
        no_docker_check: bool,
        /// The command after `--`, run as given (no shell: wrap a line with pipes, redirections or `VAR=x` words in
        /// `sh -c '...'`).
        #[arg(last = true, required = true)]
        command: Vec<String>,
    },
    /// The leases held now: domain, pid, host, since, until and command.
    #[command(aliases = ["status", "show"])]
    List,
}

pub fn run(app: &mut App, cmd: LockCmd) -> Result<Out> {
    match cmd {
        LockCmd::List => {
            let locks = app.read(|r, _| lock::list(r))?;
            let text: Vec<String> = locks
                .iter()
                .map(|l| {
                    let cmd = l.command.as_deref().unwrap_or("");
                    format!(
                        "{:<8} pid {} on {} since {} until {}: {cmd}",
                        l.domain, l.pid, l.host, l.acquired_at, l.lease_until
                    )
                })
                .collect();
            Out::new(&locks, if text.is_empty() { "No locks held.".to_string() } else { text.join("\n") })
        }
        LockCmd::Run { domain, ttl, wait, release, fresh, no_docker_check, command } => {
            let domain = lock::canonical(&app.cfg, &domain)?;
            let docker = domain == HEAVY && !no_docker_check && needs_docker(&app.cfg.guard.docker_commands, &command);
            if let Some(why) = docker.then(docker_down).flatten() {
                return Err(Error::refused(format!(
                    "Docker isn't running ({why}), and `{}` needs it for Testcontainers: its tests would fail as if \
                     broken. Start Docker (and set DOCKER_HOST if it isn't the default socket), then run again; \
                     `--no-docker-check` skips this",
                    command.join(" ")
                ))
                .with_details(serde_json::json!({"limit": "docker"})));
            }
            let ttl = parse_duration(&ttl)?;
            let wait = wait.as_deref().map(parse_duration).transpose()?;
            // Only test runs the domain names (`cargo test`, `go test`, …) are cached: a script may change things.
            let is_test = app
                .cfg
                .domain
                .get(HEAVY)
                .is_some_and(|d| d.commands.iter().any(|p| crate::cli::hook::shell_matches(&command, p)));
            let key = if domain == HEAVY && !fresh && is_test { tree_key(&command) } else { None };
            if let Some(k) = &key
                && let Some(hit) = app.read(|r, ctx| lock::cached(r, ctx, &k.key))?
            {
                crate::errln!(
                    "loom: passed on this exact tree ({}) at {} in {}s; not run again (`--fresh` runs it)",
                    &hit.tree[..hit.tree.len().min(10)],
                    hit.at,
                    hit.ms / 1000
                );
                return Ok(Out {
                    json: serde_json::Value::Null,
                    text: String::new(),
                    exit: 0,
                    raw: false,
                    as_written: false,
                });
            }
            let started = Instant::now();
            let mut cmd = Command::new(&command[0]);
            cmd.args(&command[1..]);
            let given = std::env::var_os("CARGO_TARGET_DIR").filter(|v| !v.is_empty()).map(std::path::PathBuf::from);
            let mut loom_target = None;
            if domain == HEAVY
                && given.is_none()
                && let Some((dir, top)) = app.read(|r, ctx| build_dir(r, ctx))?
            {
                crate::errln!("loom: this worktree builds into {}", dir.display());
                if let Err(e) = super::clean::note_builder(&dir, &top) {
                    crate::errln!("loom: could not note this worktree in {}: {e}", dir.display());
                }
                cmd.env("CARGO_TARGET_DIR", &dir);
                loom_target = Some(dir);
            }
            let build = (domain == HEAVY).then(|| {
                let here = std::env::current_dir().unwrap_or_default();
                let top = git(&["rev-parse", "--show-toplevel"], None);
                super::heavy::Build::new(command.clone(), here, top, given.or(loom_target), None)
            });
            let code = hold(app, &domain, ttl, wait, release, &command.join(" "), cmd, build)?;
            if code == 0
                && let Some(k) = key
            {
                let c = crate::domain::model::CachedRun {
                    key: k.key,
                    tree: k.tree,
                    command: crate::domain::mask::mask_command(&command.join(" ")),
                    dir: k.dir,
                    ms: started.elapsed().as_millis() as i64,
                    at: app.clock.now(),
                };
                if let Err(e) = app.write(Source::Cli, |tx, _| lock::remember_pass(tx, &c)) {
                    crate::errln!("loom: could not remember the pass: {e}");
                }
            }
            Ok(Out { json: serde_json::Value::Null, text: String::new(), exit: code, raw: false, as_written: false })
        }
    }
}

/// The command matches `[guard] docker_commands` and runs its tests, or a `sh -c` script it runs (the shape the
/// heavy-run refusal suggests) holds one that does. A script that names any `DOCKER_` variable may point its tests at
/// another daemon than the one the check probes, so it gets no check.
fn needs_docker(patterns: &[String], command: &[String]) -> bool {
    let scripted = crate::cli::hook::shell_simples(command);
    let names_docker = scripted.iter().flatten().any(|w| w.contains("DOCKER_"));
    runs_docker_tests(patterns, command) || (!names_docker && scripted.iter().any(|c| runs_docker_tests(patterns, c)))
}

/// The command matches `[guard] docker_commands` and runs its tests (Gradle's `-x test`, `-xtest` and
/// `--exclude-task[=] test` skip them; Maven's skip flags are in the patterns).
fn runs_docker_tests(patterns: &[String], command: &[String]) -> bool {
    fn excluded<'a>(command: &'a [String], i: usize, a: &'a str) -> Option<&'a str> {
        match a {
            "-x" | "--exclude-task" => command.get(i + 1).map(String::as_str),
            _ => a.strip_prefix("--exclude-task=").or_else(|| a.strip_prefix("-x")),
        }
    }
    let skips_tests = command.iter().enumerate().any(|(i, a)| excluded(command, i, a) == Some("test"));
    !skips_tests && patterns.iter().any(|p| crate::cli::hook::shell_matches(command, p))
}

/// Why Docker can't serve a Testcontainers run (`docker info` fails or hangs), or None when it answers.
fn docker_down() -> Option<String> {
    let mut child = match Command::new("docker")
        .args(["info", "--format", "{{.ServerVersion}}"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => return Some(format!("cannot run docker: {e}")),
    };
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return None,
            Ok(Some(_)) => {
                let mut err = String::new();
                if let Some(mut e) = child.stderr.take() {
                    let _ = std::io::Read::read_to_string(&mut e, &mut err);
                }
                let first = err.lines().find(|l| !l.trim().is_empty()).unwrap_or("docker info failed").trim();
                return Some(first.chars().take(200).collect());
            }
            Ok(None) if started.elapsed() < DOCKER_DEADLINE => std::thread::sleep(POLL),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Some(format!("docker info gave no answer within {}s", DOCKER_DEADLINE.as_secs()));
            }
        }
    }
}

/// Runs `cmd` (shown as `text`) once `domain` admits it, holding the lease while it runs; its exit code. A heavy run
/// says where it builds (`build`), so the machine admits it by its kind's measured cost.
#[allow(clippy::too_many_arguments)]
pub(crate) fn hold(
    app: &mut App,
    domain: &str,
    ttl: Duration,
    wait: Option<Duration>,
    release: bool,
    text: &str,
    mut cmd: Command,
    build: Option<super::heavy::Build>,
) -> Result<i32> {
    let pid = std::process::id() as i64;
    let host = hostname();
    let claim = Claim { domain, ttl, pid, host: &host, command: text };
    let started = Instant::now();
    let priority = i64::from(release || app.read(|r, ctx| release_blocking(r, ctx))?);
    let build = if domain == HEAVY { build } else { None };
    if let Some(note) = build.as_ref().and_then(|b| b.folder_note()) {
        crate::errln!("{note}");
    }
    let cost = match &build {
        Some(b) => {
            let kind = super::heavy::kind_of(&app.cfg, b);
            app.read(|r, ctx| crate::domain::ops::heavy::cost(r, &kind, ctx.now))?
        }
        None => crate::domain::build_cost::BuildCost::unknown(""),
    };
    let mut said = None;
    let mut target_hold;
    'admitted: loop {
        target_hold = None;
        if let Some(b) = &build {
            let left = wait.map(|w| w.saturating_sub(started.elapsed()));
            let waited = wait_for_machine(app, left, pid, &host, &cost, text, b);
            let _ = app.write(Source::Cli, |tx, _| crate::domain::ops::heavy::stop_waiting(tx, pid, &host));
            target_hold = waited?;
        }
        let mut said_cleanup = false;
        loop {
            let turn = match app.write(Source::Cli, |tx, ctx| take_turn(tx, ctx, &claim, priority))? {
                Turn::Cleanup(pruner) => {
                    if !said_cleanup {
                        crate::errln!("loom: waiting for pid {pruner} to finish pruning stale Cargo artifacts");
                        said_cleanup = true;
                    }
                    if wait.is_some_and(|w| started.elapsed() >= w) {
                        return Err(give_up_on_cleanup(app, domain, pid, &host, pruner));
                    }
                    std::thread::sleep(POLL);
                    continue;
                }
                Turn::Lock(turn) => turn,
            };
            match turn {
                Ok(_) => {
                    let others: Vec<String> = app
                        .read(|r, ctx| lock::held(r, domain, ctx.now))?
                        .into_iter()
                        .filter(|l| !(l.pid == pid && l.host == host))
                        .map(|l| {
                            format!(
                                "pid {} ({})",
                                l.pid,
                                l.command.unwrap_or_default().chars().take(60).collect::<String>()
                            )
                        })
                        .collect();
                    if !others.is_empty() {
                        let n = app.read(|r, ctx| lock::holders(r, ctx.cfg, domain))?;
                        crate::errln!(
                            "loom: {domain} runs {n} at once (the owner's `loom capacity set {domain} N`); also running: {}",
                            others.join(", ")
                        );
                    }
                    break;
                }
                Err((l, place)) => {
                    let line = (place.position, place.of);
                    if said != Some(line) {
                        let eta = place.eta_secs.map(|s| format!(", about {} min", s.div_ceil(60))).unwrap_or_default();
                        let first = if place.priority > 0 { " (release-blocking: ahead of the rest)" } else { "" };
                        crate::errln!(
                            "loom: waiting for {domain}: {} of {} in the queue{eta}{first}; pid {} holds a slot since {} (`loom coord` shows the queue)",
                            place.position,
                            place.of,
                            l.pid,
                            l.acquired_at
                        );
                        said = Some(line);
                    }
                    if wait.is_some_and(|w| started.elapsed() >= w) {
                        let _ = app.write(Source::Cli, |tx, _| lock::leave_queue(tx, domain, pid, &host));
                        return Err(Error::new(ErrorCode::Timeout, format!("{domain} is still held by pid {}", l.pid)));
                    }
                    std::thread::sleep(POLL);
                }
            }
        }
        // The machine can fill up again while a run waits in the queue: a slot is only kept when it can start now. The
        // last check and the reservation of the run's cost are one transaction, so two waiters that both see room can't
        // both take it (C2 of review r1).
        if build.is_none() {
            break 'admitted;
        }
        // Charged by its folder's growth only when the folder is certainly the run's and it holds it (review r3, D1).
        let exact = target_hold.as_ref().and(build.as_ref()).and_then(|b| b.exact_folder());
        let v = super::heavy::admit_and_reserve(app, &cost, pid, &host, exact)?;
        if v.ok {
            break 'admitted;
        }
        crate::errln!("loom: the machine filled up while this run waited for a slot ({}); the slot goes back until it has room", v.why);
        app.write(Source::Cli, |tx, ctx| lock::release(tx, ctx, domain, pid, &host, None, None))?;
    }
    forward_signals();
    crate::sys::own_group(&mut cmd);
    let since = std::time::SystemTime::now();
    let child = cmd.spawn();
    let mut measured = None;
    if let Ok(c) = &child {
        let child_pid = c.id() as i64;
        // Without the child pid a kill -9 of loom frees the lease early; the command still runs and releases.
        if let Err(e) = app.write(Source::Cli, |tx, _| lock::set_child(tx, domain, pid, &host, child_pid)) {
            crate::errln!("loom: could not record the {domain} command's pid: {e}");
        }
        if let Some(b) = &build {
            let exact = target_hold.as_ref().and(b.exact_folder()).map(Path::to_path_buf);
            measured = start_measuring(app, pid, &host, child_pid, b, exact);
        }
    }
    let (stop, stopped) = mpsc::channel::<()>();
    let renewer = {
        let (domain, host, path) = (domain.to_string(), host.clone(), app.db.path().to_path_buf());
        let (cfg, caller) = (app.cfg.clone(), app.caller.clone());
        std::thread::spawn(move || renew_until_stopped(&path, &cfg, &caller, &domain, ttl, pid, &host, stopped))
    };
    let code = match child {
        Ok(mut c) => exit_code(wait_forwarding(&mut c)?),
        Err(e) => {
            crate::errln!("loom: cannot run {text}: {e}");
            127
        }
    };
    drop(stop);
    let _ = renewer.join();
    let (usage, final_size) = match measured.map(|m| finish_measuring(app, m, &cost, pid, &host)) {
        Some((usage, size)) => (usage, size),
        None => (None, None),
    };
    // Only a run that held its target folder notes units there as its own: a run that took no turns may have overlapped
    // another worktree's build (C18 of review r2).
    if let Some(b) = build.as_ref() {
        let held = target_hold.as_ref().and(b.turn_folder());
        b.note_units(since, held.as_deref());
    }
    app.write(Source::Cli, |tx, ctx| {
        crate::domain::ops::heavy::stop_running(tx, pid, &host, final_size)?;
        lock::release(tx, ctx, domain, pid, &host, Some(code), usage.clone())
    })?;
    drop(target_hold);
    Ok(code)
}

/// A heavy command being measured: its sampler, whether another heavy command was going when it started, when it
/// started, and the folder it is measured by, if any.
struct Measuring {
    sampler: crate::host::usage::Sampler,
    overlapped: bool,
    started: crate::clock::Ts,
    folder: Option<String>,
}

/// Notes the run's command as started (its reservation was written when it was admitted) and starts sampling it. A run
/// charged by its folder (`exact`: loom handed it the folder, it holds it, and runs only Cargo) measures the folder and
/// publishes its size for other runs' admission; any other is measured by free disk.
fn start_measuring(
    app: &mut App,
    pid: i64,
    host: &str,
    child_pid: i64,
    build: &super::heavy::Build,
    exact: Option<std::path::PathBuf>,
) -> Option<Measuring> {
    let folder = exact.as_ref().map(|t| t.display().to_string());
    let target = exact;
    let publish: Box<dyn FnMut(u64) + Send> = {
        let (path, host) = (app.db.path().to_path_buf(), host.to_string());
        let mut db: Option<Db> = None;
        Box::new(move |size| {
            if db.is_none() {
                db = Db::open(&path).ok();
            }
            if let Some(db) = db.as_mut() {
                let _ = crate::store::Store::write(db, |tx| crate::domain::ops::heavy::note_size(tx, pid, &host, size));
            }
        })
    };
    let sampler = crate::host::usage::Sampler::start(super::heavy::disk(app), child_pid as u32, target, publish)?;
    let target = build.turn_folder().map(|t| t.display().to_string());
    let noted = app.write(Source::Cli, |tx, ctx| {
        crate::domain::ops::heavy::started(tx, pid, host, child_pid)?;
        if let Some(t) = &target {
            crate::domain::ops::heavy::note_target(tx, t)?;
        }
        let others = lock::held(&*tx, HEAVY, ctx.now)?.iter().any(|l| !(l.pid == pid && l.host == host) && l.child_pid.is_some());
        Ok((others, ctx.now))
    });
    match noted {
        Ok((overlapped, started)) => Some(Measuring { sampler, overlapped, started, folder }),
        Err(e) => {
            crate::errln!("loom: this heavy run is not measured: {e}");
            None
        }
    }
}

/// What the run cost, for `lock.released` (its kind, peaks and growth, and whether another run's bytes may be in its
/// numbers), and its target folder's size at the end. A run measured by its target folder overlapped only when another
/// run of the same folder went meanwhile; one measured by free disk, when any other heavy command did.
fn finish_measuring(
    app: &mut App,
    m: Measuring,
    cost: &crate::domain::build_cost::BuildCost,
    pid: i64,
    host: &str,
) -> (Option<serde_json::Value>, Option<u64>) {
    let Some(usage) = m.sampler.stop() else { return (None, None) };
    // loom freeing space during the run lowers what it measured (review r3, D6): in its folder for a run measured by
    // the folder, anywhere for one measured by free disk.
    let reclaimed = app
        .read(|r, _| crate::domain::ops::heavy::reclaimed_since(r, m.folder.as_deref(), m.started))
        .unwrap_or(true);
    let overlapped = reclaimed || if !usage.volume() {
        app.read(|r, _| crate::domain::ops::heavy::get(r, pid, host)).ok().flatten().is_none_or(|run| run.shared)
    } else {
        m.overlapped
            || app
                .read(|r, ctx| {
                    let others_now = lock::held(r, HEAVY, ctx.now)?.iter().any(|l| !(l.pid == pid && l.host == host) && l.child_pid.is_some());
                    let q = crate::store::EventQuery {
                        kinds: vec![crate::domain::event::ty::LOCK_ACQUIRED.into()],
                        subject: Some(HEAVY.into()),
                        since: Some(m.started),
                        ..Default::default()
                    };
                    let started_meanwhile = r.events(&q)?.iter().any(|e| e.data.get("pid").and_then(|p| p.as_i64()) != Some(pid));
                    Ok(others_now || started_meanwhile)
                })
                .unwrap_or(true)
    };
    let sample = crate::domain::build_cost::Sample {
        kind: cost.kind.clone(),
        disk_peak: usage.disk_peak(),
        disk_growth: usage.disk_growth(),
        memory_peak: usage.memory_peak,
        overlapped,
        at: None,
        volume: usage.volume(),
    };
    (sample_json(&sample, &usage), usage.target_end)
}

fn sample_json(sample: &crate::domain::build_cost::Sample, usage: &crate::host::usage::Usage) -> Option<serde_json::Value> {
    let mut v = serde_json::to_value(sample).ok()?;
    v["disk_free_start"] = usage.disk_free_start.into();
    v["disk_free_min"] = usage.disk_free_min.into();
    v["disk_free_end"] = usage.disk_free_end.into();
    v["swap_grew"] = usage.swap_grew.into();
    if let (Some(start), Some(end)) = (usage.target_start, usage.target_end) {
        v["target_start"] = start.into();
        v["target_end"] = end.into();
    }
    Some(v)
}

/// A heavy slot's turn: none while another process prunes the shared Cargo targets (its cleanup lease), else the
/// queue's answer.
pub(in crate::cli::core) enum Turn {
    Cleanup(i64),
    Lock(std::result::Result<crate::domain::model::Lock, (crate::domain::model::Lock, lock::Place)>),
}

pub(in crate::cli::core) fn take_turn(
    tx: &mut dyn crate::store::Tx,
    ctx: &crate::domain::ops::Ctx,
    claim: &Claim,
    priority: i64,
) -> Result<Turn> {
    if claim.domain == HEAVY
        && let Some(pruner) = super::clean::cargo::cleaning(&*tx, ctx.now, claim.pid, claim.host)?
    {
        // The run keeps its place in the queue while it waits for the cleanup.
        lock::stay_queued(tx, ctx, claim, priority)?;
        return Ok(Turn::Cleanup(pruner));
    }
    lock::acquire_in_turn(tx, ctx, claim, priority, &holder_alive).map(Turn::Lock)
}

/// A run held back by another process's Cargo cleanup whose wait ran out leaves the queue and times out.
pub(in crate::cli::core) fn give_up_on_cleanup(
    app: &mut App,
    domain: &str,
    pid: i64,
    host: &str,
    pruner: i64,
) -> Error {
    let _ = app.write(Source::Cli, |tx, _| lock::leave_queue(tx, domain, pid, host));
    Error::new(ErrorCode::Timeout, format!("{domain} waits for pid {pruner}'s Cargo cleanup"))
}

/// How often a run that waits for disk asks for provably unused builds again: one finishing elsewhere may have
/// left some, and a scan lists every open file on the machine.
const RECLAIM_EVERY: Duration = Duration::from_secs(60);
/// How often a waiter refreshes its record, so `loom coord` shows it while it waits.
const WAITING_EVERY: Duration = Duration::from_secs(20);

/// Waits, before taking a heavy slot, until the machine has room for this run's measured cost on top of what the
/// running ones still need, inside the owner's memory, swap, disk and load limits (`domain::admission`), and, for a
/// Cargo command, until no other worktree's run uses its target folder. When the disk is what holds it, loom frees the
/// builds it can prove unused, as much as the run needs, and measures again. A run waiting here holds no slot and no
/// target, so it never jams the queue for runs that could start (C4 of review r1: the target is tried, never waited
/// on, only once the machine has room), and it is recorded with what holds it, a busy target included, for `loom
/// coord` and `loom capacity`. Exit 3 once `wait` (default `[guard] wait`) runs out. Returns the run's share of its
/// target folder.
fn wait_for_machine(
    app: &mut App,
    wait: Option<Duration>,
    pid: i64,
    host: &str,
    cost: &crate::domain::build_cost::BuildCost,
    command: &str,
    build: &super::heavy::Build,
) -> Result<Option<super::heavy::TargetHold>> {
    let limit = wait.unwrap_or_else(|| crate::server::machine::guard_wait(&app.cfg.guard));
    let started = Instant::now();
    let since = app.clock.now();
    let mut said = String::new();
    let mut reclaimed: Option<Instant> = None;
    let mut recorded: Option<Instant> = None;
    loop {
        let (_, mut v) = super::heavy::verdict(app, cost, pid)?;
        let short = |v: &crate::domain::health::Verdict| v.checks.iter().find(|c| c.name == "disk" && !c.ok).cloned();
        if let Some(disk) = short(&v).filter(|_| reclaimed.is_none_or(|at| at.elapsed() >= RECLAIM_EVERY)) {
            reclaimed = Some(Instant::now());
            let floor = disk.limit * (1u64 << 30) as f64;
            let left = disk.value.unwrap_or(0.0) * (1u64 << 30) as f64;
            let enough = (floor - left).max(0.0) as u64;
            if super::clean::before_heavy(app, enough.max(1)) > 0 {
                v = super::heavy::verdict(app, cost, pid)?.1;
            }
        }
        if v.ok {
            match build.take_target() {
                Ok(hold) => {
                    if !said.is_empty() {
                        crate::errln!("loom: the machine has room again; starting");
                    }
                    return Ok(hold);
                }
                Err(why) => v = super::heavy::target_busy(why),
            }
        }
        let target_busy = v.checks.iter().any(|c| c.name == "target");
        let disk_short = v.checks.iter().any(|c| c.name == "disk" && !c.ok);
        if said != v.why {
            crate::errln!("{}", machine_wait_message(&v, limit));
            // What holds the disk and what can be freed: a run the disk holds back never starts below the owner's
            // floor, alone or not (C16 of review r2), so it says what would let it in.
            if disk_short && let Ok(context) = super::heavy::disk_context(app, pid) {
                crate::errln!("loom: the disk: {context}");
            }
            said = v.why.clone();
            recorded = None;
        }
        if recorded.is_none_or(|at| at.elapsed() >= WAITING_EVERY) {
            recorded = Some(Instant::now());
            let w = crate::domain::ops::heavy::MachineWait {
                pid,
                host: host.to_string(),
                command: crate::domain::mask::mask_command(command),
                cost: cost.clone(),
                why: v.why.clone(),
                since,
                seen_at: app.clock.now(),
                target_busy,
            };
            if let Err(e) = app.write(Source::Cli, |tx, _| crate::domain::ops::heavy::wait_on_machine(tx, &w)) {
                crate::errln!("loom: could not record this run as waiting for the machine: {e}");
            }
        }
        let left = limit.saturating_sub(started.elapsed());
        if left.is_zero() {
            let what = if target_busy { "target" } else { "machine" };
            let advice = match (target_busy, disk_short) {
                (true, _) => "Wait for that run, or give this worktree a folder of its own: `CARGO_TARGET_DIR=<folder> loom lock run \
                              heavy -- …`, never set inside the command"
                    .to_string(),
                (false, true) => match super::heavy::disk_context(app, pid) {
                    Ok(context) => format!("Free disk first ({context}), or wait"),
                    Err(_) => "Free disk first, or wait".to_string(),
                },
                (false, false) => "Free memory first, or wait".to_string(),
            };
            return Err(Error::new(ErrorCode::Timeout, format!("the {what} is still not free for this run: {}. {advice}", v.why))
                .with_details(serde_json::json!({"limit": what, "verdict": v})));
        }
        std::thread::sleep(GUARD_POLL.min(left));
    }
}

fn machine_wait_message(verdict: &crate::domain::health::Verdict, limit: Duration) -> String {
    let cleanup = if verdict.checks.iter().any(|check| check.name == "disk" && !check.ok) {
        "; preview reclaimable space with `loom clean`, then run `loom clean --apply`"
    } else {
        ""
    };
    format!(
        "loom: waiting for the machine before this heavy run: {} (`loom health` shows it; up to {}s{cleanup})",
        verdict.why,
        limit.as_secs()
    )
}

#[cfg(test)]
mod wait_tests {
    use super::*;

    #[test]
    fn the_first_low_disk_message_has_the_reason_and_cleanup_commands() {
        let facts = crate::domain::health::Facts {
            disk_free_bytes: Some(8 * (1 << 30) + 300 * (1 << 20)),
            ..Default::default()
        };
        let mut guard = crate::domain::health::GuardConfig::default();
        guard.min_disk_gb = 10.0;
        let verdict = crate::domain::health::verdict(&facts, &guard);
        let message = machine_wait_message(&verdict, Duration::from_secs(60));
        assert!(message.contains("free disk 8.3 GB (needs 10 GB)"), "{message}");
        assert!(message.contains("`loom clean`") && message.contains("`loom clean --apply`"));
    }
}

/// Renews every third of the lease from its own connection, so a long command keeps it, and heartbeats
/// the caller's run: hooks see no tool call while the command runs.
#[allow(clippy::too_many_arguments)]
fn renew_until_stopped(
    path: &std::path::Path,
    cfg: &Config,
    caller: &Caller,
    domain: &str,
    ttl: Duration,
    pid: i64,
    host: &str,
    stopped: mpsc::Receiver<()>,
) {
    let lost_after = cfg.lost_after().unwrap_or(ttl);
    let every = (ttl / 3).min(lost_after / 3).max(Duration::from_secs(1));
    let (mut db, clock) = match (Db::open(path), clock::from_env()) {
        (Ok(db), Ok(clock)) => (db, clock),
        (Err(e), _) | (_, Err(e)) => {
            crate::errln!("loom: the {domain} lease will not be renewed: {e}");
            return;
        }
    };
    while let Err(RecvTimeoutError::Timeout) = stopped.recv_timeout(every) {
        let renewed = db.write(|tx| {
            let ctx = caller.resolve(&*tx, cfg, clock.now(), Source::Cli)?;
            if let Some(run_id) = ctx.run_id.clone() {
                run::heartbeat(tx, &ctx, &run_id)?;
            }
            lock::renew(tx, &ctx, domain, ttl, pid, host)
        });
        match renewed {
            Ok(true) => {}
            Ok(false) => crate::errln!("loom: the {domain} lease is no longer ours; another holder may start"),
            Err(e) => crate::errln!("loom: could not renew the {domain} lease: {e}"),
        }
    }
}

static PENDING_SIGNAL: AtomicI32 = AtomicI32::new(0);
const SIGHUP: i32 = 1;
const SIGINT: i32 = 2;
const SIGTERM: i32 = 15;

unsafe extern "C" {
    /// The C library's `signal` (on Windows the C runtime's, which knows SIGINT and SIGTERM).
    fn signal(sig: i32, handler: extern "C" fn(i32)) -> usize;
}

/// Only records the signal: anything more is not async-signal-safe.
extern "C" fn remember_signal(sig: i32) {
    PENDING_SIGNAL.store(sig, Ordering::SeqCst);
}

/// The command has its own process group, so Ctrl-C, TaskStop and a closed terminal reach only loom;
/// loom passes them on.
/// Installed before the spawn: exec resets the handlers in the child.
pub(crate) fn forward_signals() {
    // SAFETY: `remember_signal` only stores to an atomic, which is async-signal-safe.
    unsafe {
        signal(SIGHUP, remember_signal);
        signal(SIGINT, remember_signal);
        signal(SIGTERM, remember_signal);
    }
}

/// A SIGHUP, SIGINT or SIGTERM loom got since the last call (after `forward_signals`), else 0.
pub(crate) fn pending_signal() -> i32 {
    PENDING_SIGNAL.swap(0, Ordering::SeqCst)
}

fn wait_forwarding(child: &mut std::process::Child) -> std::io::Result<std::process::ExitStatus> {
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        let sig = PENDING_SIGNAL.swap(0, Ordering::SeqCst);
        if sig != 0 {
            crate::sys::stop_group(child.id(), sig);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(unix)]
fn exit_code(s: std::process::ExitStatus) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    s.code().unwrap_or_else(|| 128 + s.signal().unwrap_or(0))
}

#[cfg(not(unix))]
fn exit_code(s: std::process::ExitStatus) -> i32 {
    s.code().unwrap_or(1)
}

/// The lease outlives a killed `loom`: its command runs in its own process group.
pub(crate) fn holder_alive(l: &crate::domain::model::Lock) -> bool {
    pid_alive(l.pid) || l.child_pid.is_some_and(group_alive)
}

/// Whether process `pid` on this host is alive.
pub(crate) fn pid_alive(pid: i64) -> bool {
    pid > 0 && signal_zero(pid)
}

/// Whether any process of group `pgid` on this host is alive.
pub(crate) fn group_alive(pgid: i64) -> bool {
    pgid > 0 && signal_zero(-pgid)
}

/// `kill(target, 0)`: only "no such process" (ESRCH) is gone (review r3, D7). A process loom may not signal (EPERM, one
/// of another user) is alive, and nothing here can fail by spawning: a failed `kill` once read as dead and swept a
/// live run's reservation.
#[cfg(unix)]
fn signal_zero(target: i64) -> bool {
    let Ok(target) = libc::pid_t::try_from(target) else { return true };
    // SAFETY: signal 0 delivers nothing; kill only checks that the process or group exists and may be signalled.
    if unsafe { libc::kill(target, 0) } == 0 {
        return true;
    }
    std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
}

#[cfg(not(unix))]
fn signal_zero(target: i64) -> bool {
    let target = target.to_string();
    Command::new("kill")
        .args(["-0", "--", target.as_str()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

pub(crate) fn hostname() -> String {
    Command::new("hostname")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "localhost".to_string())
}

/// Release-blocking work goes first: this session holds a release lease, or its run's item is urgent.
fn release_blocking(r: &dyn crate::store::Reader, ctx: &crate::domain::ops::Ctx) -> Result<bool> {
    if let Some(sid) = &ctx.session_id {
        for l in lock::release_leases(r, ctx.now)? {
            if l.session_id.as_deref() == Some(sid.as_str()) {
                return Ok(true);
            }
        }
    }
    let item = ctx.run_id.as_deref().map(|id| r.run(id)).transpose()?.flatten().and_then(|run| run.work_id);
    Ok(item
        .map(|w| r.work(&w))
        .transpose()?
        .flatten()
        .is_some_and(|w| w.priority == crate::domain::model::Priority::Urgent))
}

/// `<scheduler.target_root>/<worktree>`, so worktrees never share (and relink) one build folder, and the worktree's
/// path.
fn build_dir(
    r: &dyn crate::store::Reader,
    ctx: &crate::domain::ops::Ctx,
) -> Result<Option<(std::path::PathBuf, String)>> {
    let root = crate::domain::ops::settings::get(r, ctx.cfg, "scheduler.target_root")?;
    if root.trim().is_empty() {
        return Ok(None);
    }
    let Some(top) = git(&["rev-parse", "--show-toplevel"], None) else { return Ok(None) };
    let name = std::path::Path::new(&top).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let root = match root.strip_prefix("~/") {
        Some(rest) => std::path::PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(rest),
        None => std::path::PathBuf::from(root),
    };
    Ok((!name.is_empty()).then(|| (root.join(name), top)))
}

fn git(args: &[&str], index: Option<&std::path::Path>) -> Option<String> {
    let mut c = Command::new("git");
    c.args(args).stderr(Stdio::null());
    if let Some(i) = index {
        c.env("GIT_INDEX_FILE", i);
    }
    let out = c.output().ok().filter(|o| o.status.success())?;
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Environment that changes what a test run does, so it is part of the cache key.
const KEYED_ENV: &[&str] =
    &["DOCKER_HOST", "RUSTFLAGS", "GOFLAGS", "NODE_OPTIONS", "CI", "TESTCONTAINERS_RYUK_DISABLED"];

pub struct TreeKey {
    pub key: String,
    pub tree: String,
    pub dir: String,
}

/// The exact tree a command would run on: tracked and untracked (not ignored) files as they are now, hashed by
/// git from a copy of the index (unchanged files aren't read again), plus the directory, command and test env.
pub fn tree_key(command: &[String]) -> Option<TreeKey> {
    use sha2::{Digest, Sha256};
    let top = git(&["rev-parse", "--show-toplevel"], None)?;
    let prefix = git(&["rev-parse", "--show-prefix"], None).unwrap_or_default();
    let index = git(&["rev-parse", "--path-format=absolute", "--git-path", "index"], None)?;
    let tmp = std::env::temp_dir().join(format!("loom-index-{}", std::process::id()));
    std::fs::copy(&index, &tmp).ok()?;
    let tree = git(&["-C", &top, "add", "-A", "--", "."], Some(&tmp))
        .and_then(|_| git(&["-C", &top, "write-tree"], Some(&tmp)));
    let _ = std::fs::remove_file(&tmp);
    let tree = tree?;
    let env: Vec<String> = KEYED_ENV.iter().map(|k| format!("{k}={}", std::env::var(k).unwrap_or_default())).collect();
    let mut h = Sha256::new();
    for part in [top.as_str(), prefix.as_str(), tree.as_str(), &command.join("\u{1f}"), &env.join("\n")] {
        h.update(part.as_bytes());
        h.update([0]);
    }
    let key = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
    Some(TreeKey { key, tree, dir: format!("{top}/{prefix}") })
}

#[cfg(test)]
mod docker_tests {
    use super::needs_docker;

    fn cmd(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    /// `./mvnw` and `./gradlew` patterns match those wrappers.
    #[test]
    fn wrapper_patterns_match() {
        let patterns = crate::domain::health::GuardConfig::default().docker_commands;
        assert!(needs_docker(&patterns, &cmd("mvn -B -ntp clean test")));
        assert!(needs_docker(&patterns, &cmd("./mvnw verify")));
        assert!(needs_docker(&patterns, &cmd("./gradlew test")));
        assert!(!needs_docker(&patterns, &cmd("cargo test")));
    }

    /// The heavy-run refusal suggests `sh -c '<line>'`: the Maven or Gradle run inside it still gets the check.
    #[test]
    fn a_wrapped_test_run_needs_docker() {
        let patterns = crate::domain::health::GuardConfig::default().docker_commands;
        let wrapped = |script: &str| vec!["sh".to_string(), "-c".to_string(), script.to_string()];
        assert!(needs_docker(&patterns, &wrapped("cd app && mvn -B -ntp test")));
        assert!(needs_docker(&patterns, &wrapped("./gradlew test 2>&1 | tail -40")));
        assert!(!needs_docker(&patterns, &wrapped("mvn -DskipTests install")));
        assert!(!needs_docker(&patterns, &wrapped("cargo test")));
    }

    /// A script that names a `DOCKER_` variable may use another daemon than the one the check would probe, so it gets
    /// no check rather than a refusal on a guess; a run given as a command of its own is always checked.
    #[test]
    fn a_script_that_names_a_docker_variable_gets_no_check() {
        let patterns = crate::domain::health::GuardConfig::default().docker_commands;
        let wrapped = |script: &str| vec!["sh".to_string(), "-c".to_string(), script.to_string()];
        for script in [
            "DOCKER_HOST=tcp://127.0.0.1:2375 mvn test",
            "DOCKER_HOST=\"$DOCKER_HOST\" mvn test",
            "export DOCKER_HOST=unix:///tmp/d.sock; cd app && mvn test",
            "env -u DOCKER_HOST ./gradlew test",
            "DOCKER_CONTEXT=colima ./gradlew test",
        ] {
            assert!(!needs_docker(&patterns, &wrapped(script)), "{script}");
        }
        assert!(needs_docker(&patterns, &cmd("env DOCKER_HOST=tcp://h:2375 mvn test")));
        assert!(needs_docker(&patterns, &wrapped("cd app && mvn test")));
    }

    /// A Maven or Gradle run that skips its tests needs no Docker.
    #[test]
    fn a_run_that_skips_tests_needs_no_docker() {
        let patterns = crate::domain::health::GuardConfig::default().docker_commands;
        assert!(!needs_docker(&patterns, &cmd("mvn -DskipTests install")));
        assert!(!needs_docker(&patterns, &cmd("./mvnw -Dmaven.test.skip=true verify")));
        assert!(needs_docker(&patterns, &cmd("mvn -DskipTests=false install")));
        assert!(!needs_docker(&patterns, &cmd("./gradlew test -x test")));
        assert!(!needs_docker(&patterns, &cmd("gradle test --exclude-task test")));
        assert!(needs_docker(&patterns, &cmd("./gradlew test -x lint")));
        // The attached forms.
        assert!(!needs_docker(&patterns, &cmd("./gradlew test --exclude-task=test")));
        assert!(!needs_docker(&patterns, &cmd("./gradlew test -xtest")));
        assert!(needs_docker(&patterns, &cmd("./gradlew test -xlint")));
    }
}

#[cfg(test)]
mod liveness_tests {
    use super::{group_alive, pid_alive};

    /// Review r3 (D7): a process loom may not signal is alive (EPERM), and only "no such process" is gone. `kill -0`
    /// as a child process said launchd (pid 1, root's) was dead, and a run of another user would have been swept.
    #[cfg(unix)]
    #[test]
    fn only_no_such_process_reads_as_gone() {
        assert!(pid_alive(std::process::id() as i64), "this process");
        if unsafe { libc::geteuid() } != 0 {
            assert!(pid_alive(1), "pid 1 belongs to root: not ours to signal, still alive");
        }
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let pid = child.id() as i64;
        child.wait().unwrap();
        assert!(!pid_alive(pid), "a reaped child is gone");
        assert!(!group_alive(pid), "and so is its group");
        assert!(!pid_alive(0) && !pid_alive(-1), "never the caller's group or every process");
    }
}
