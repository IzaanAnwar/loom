use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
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
            if domain.starts_with(lock::RELEASE) {
                yard_release(&domain)?;
            }
            if domain == HEAVY && yard_branch().is_some() {
                app.read(|r, ctx| crate::domain::ops::yard::within_budget(r, ctx.now))?;
            }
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
            if domain == HEAVY
                && std::env::var_os("CARGO_TARGET_DIR").is_none()
                && let Some((dir, top)) = app.read(|r, ctx| build_dir(r, ctx))?
            {
                crate::errln!("loom: this worktree builds into {}", dir.display());
                if let Err(e) = super::clean::note_builder(&dir, &top) {
                    crate::errln!("loom: could not note this worktree in {}: {e}", dir.display());
                }
                cmd.env("CARGO_TARGET_DIR", dir);
            }
            let code = hold(app, &domain, ttl, wait, release, &command.join(" "), cmd)?;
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

/// Runs `cmd` (shown as `text`) once `domain` admits it, holding the lease while it runs; its exit code.
pub(crate) fn hold(
    app: &mut App,
    domain: &str,
    ttl: Duration,
    wait: Option<Duration>,
    release: bool,
    text: &str,
    mut cmd: Command,
) -> Result<i32> {
    let pid = std::process::id() as i64;
    let host = hostname();
    let claim = Claim { domain, ttl, pid, host: &host, command: text };
    let started = Instant::now();
    let priority = i64::from(release || app.read(|r, ctx| release_blocking(r, ctx))?);
    let mut said = None;
    'admitted: loop {
        if domain == HEAVY {
            wait_for_machine(app, wait.map(|w| w.saturating_sub(started.elapsed())), pid, &host, text)?;
        }
        let mut said_cleanup = false;
        let mut said_busy = false;
        loop {
            let polled = app.write(Source::Cli, |tx, ctx| take_turn(tx, ctx, &claim, priority));
            let Some(turn) = busy_poll(polled, &mut said_busy)? else {
                if wait.is_some_and(|w| started.elapsed() >= w) {
                    let _ = app.write(Source::Cli, |tx, _| lock::leave_queue(tx, domain, pid, &host));
                    return Err(Error::new(ErrorCode::Timeout, format!("{domain}'s queue stayed busy")));
                }
                std::thread::sleep(POLL);
                continue;
            };
            let turn = match turn {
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
                        .read(|r, ctx| lock::held(r, domain, ctx.now))
                        .unwrap_or_default()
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
                    if !others.is_empty()
                        && let Ok(n) = app.read(|r, ctx| lock::holders(r, ctx.cfg, domain))
                    {
                        crate::errln!(
                            "loom: {domain} runs {n} at once (the owner's `loom capacity set {domain} N`); also running: {}",
                            others.join(", ")
                        );
                    }
                    break;
                }
                Err((l, place)) => {
                    let line = (place.position, place.of);
                    if said.is_none() {
                        note_held(app, domain, &format!("waiting for {domain}: pid {} holds a slot", l.pid), text);
                    }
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
                        let why = format!("{domain} is still held by pid {}", l.pid);
                        note_held(app, domain, &format!("refused: {why}"), text);
                        return Err(Error::new(ErrorCode::Timeout, why));
                    }
                    std::thread::sleep(POLL);
                }
            }
        }
        // The machine can fill up again while a run waits in the queue: a slot is only kept when it can start now.
        // A busy database leaves the machine as it was measured before the queue.
        if domain != HEAVY || busy_poll(machine_has_room(app, pid, &host), &mut false)?.unwrap_or(true) {
            break 'admitted;
        }
        crate::errln!(
            "loom: the machine filled up while this run waited for a slot; the slot goes back until it has room"
        );
        app.write(Source::Cli, |tx, ctx| lock::release(tx, ctx, domain, pid, &host, None))?;
    }
    forward_signals();
    crate::sys::own_group(&mut cmd);
    let child = cmd.spawn();
    if let Ok(c) = &child {
        let child_pid = c.id() as i64;
        // Without the child pid a kill -9 of loom frees the lease early; the command still runs and releases.
        if let Err(e) = app.write(Source::Cli, |tx, _| lock::set_child(tx, domain, pid, &host, child_pid)) {
            crate::errln!("loom: could not record the {domain} command's pid: {e}");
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
    // The command's exit code is the result; the lease frees itself once this process is gone (`holder_alive`).
    if let Err(e) = app.write(Source::Cli, |tx, ctx| lock::release(tx, ctx, domain, pid, &host, Some(code))) {
        crate::errln!("loom: could not release the {domain} lease ({}); it frees once this process exits", e.message);
    }
    Ok(code)
}

/// A poll of the queue that found the database busy: None, and the waiter polls again. Its place stays: a queue row
/// lasts two minutes past its last poll (`ops::lock`). The first such poll says so, once.
fn busy_poll<T>(polled: Result<T>, said: &mut bool) -> Result<Option<T>> {
    match polled {
        Err(e) if e.code == ErrorCode::Busy => {
            if !*said {
                crate::errln!("loom: {}; this run keeps its place in the queue", e.message);
                *said = true;
            }
            Ok(None)
        }
        other => other.map(Some),
    }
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

fn machine_has_room(app: &mut App, pid: i64, host: &str) -> Result<bool> {
    let others = app
        .read(|r, ctx| lock::held(r, HEAVY, ctx.now))?
        .iter()
        .filter(|l| !(l.pid == pid && l.host == host) && l.child_pid.is_some())
        .count() as u32;
    Ok(crate::server::machine::admit(&app.cfg, others).1.ok)
}

/// Waits, before taking a heavy slot, while free memory, swap, disk or load is past `[guard]` (stricter while another
/// heavy run's command is going, `health::admit`); low disk is cleaned first and measured again. A run waiting on the
/// machine holds no slot, so it never jams the queue for runs that could start. Exit 3 once `wait` (default
/// `[guard] wait`) runs out.
fn wait_for_machine(app: &mut App, wait: Option<Duration>, pid: i64, host: &str, text: &str) -> Result<()> {
    let limit = wait.unwrap_or_else(|| crate::server::machine::guard_wait(&app.cfg.guard));
    let started = Instant::now();
    let mut said = String::new();
    let mut cleaned = false;
    let mut noted = false;
    loop {
        let Some(held) = busy_poll(app.read(|r, ctx| lock::held(r, HEAVY, ctx.now)), &mut false)? else {
            let left = limit.saturating_sub(started.elapsed());
            if left.is_zero() {
                return Err(Error::new(ErrorCode::Timeout, "loom's database stayed busy while this run waited"));
            }
            std::thread::sleep(GUARD_POLL.min(left));
            continue;
        };
        let others = held.iter().filter(|l| !(l.pid == pid && l.host == host) && l.child_pid.is_some()).count() as u32;
        let (facts, mut v) = crate::server::machine::admit(&app.cfg, others);
        if !v.ok && said != v.why {
            crate::errln!("{}", machine_wait_message(&v, limit));
            said = v.why.clone();
        }
        if !cleaned {
            cleaned = true;
            super::clean::cargo::before_heavy(app);
            let (cleaned_facts, _) = crate::server::machine::admit(&app.cfg, others);
            super::clean::auto(app, cleaned_facts.disk_free_bytes.or(facts.disk_free_bytes));
            v = crate::server::machine::admit(&app.cfg, others).1;
        }
        if v.ok {
            if !said.is_empty() {
                crate::errln!("loom: the machine has room again; starting");
            }
            return Ok(());
        }
        if !noted {
            noted = true;
            note_held(app, "machine", &format!("waiting: {}", v.why), text);
        }
        let left = limit.saturating_sub(started.elapsed());
        if left.is_zero() {
            note_held(app, "machine", &format!("refused: {}", v.why), text);
            return Err(Error::new(
                ErrorCode::Timeout,
                format!("the machine is still past its limits: {}. Free memory or disk first, or wait", v.why),
            )
            .with_details(serde_json::json!({"limit": "machine", "verdict": v})));
        }
        std::thread::sleep(GUARD_POLL.min(left));
    }
}

/// Records that a guard held back `command` (`guard.held`), so a limit the agent then claims has loom's record
/// behind it. Only while `principles.no_self_limits` is on for this folder's repo, the one reader of the record;
/// off, the switch is read and nothing is written. Best effort: a run is never stopped for it.
fn note_held(app: &mut App, guard: &str, why: &str, command: &str) {
    use crate::domain::ops::principles as p;
    let cwd = std::env::current_dir().ok().map(|d| d.display().to_string());
    let on = app.read(|r, ctx| {
        let repo = cwd.as_deref().and_then(|c| ctx.cfg.gh.repo_for_path(c));
        p::on(r, ctx.cfg, p::NO_SELF_LIMITS, repo.as_deref())
    });
    match on {
        Ok(true) => {}
        Ok(false) => return,
        Err(e) => {
            crate::errln!("loom: could not read the no-self-limits switch: {}", e.message);
            return;
        }
    }
    let command = crate::domain::mask::mask_command(command);
    let done = app.write(Source::Cli, |tx, ctx| {
        let data = serde_json::json!({"why": why, "command": command});
        let ev = ctx.event(crate::domain::event::ty::GUARD_HELD).subject(guard).data(data);
        crate::domain::ops::emit(tx, ctx, ev).map(|_| ())
    });
    if let Err(e) = done {
        crate::errln!("loom: could not record the guard: {}", e.message);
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
    signal_zero(&l.pid.to_string()) || l.child_pid.is_some_and(|c| signal_zero(&format!("-{c}")))
}

/// Whether process `pid` on this host is alive.
pub(crate) fn pid_alive(pid: i64) -> bool {
    signal_zero(&pid.to_string())
}

fn signal_zero(target: &str) -> bool {
    Command::new("kill")
        .args(["-0", "--", target])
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

/// The yard branch this command runs on, if it runs on one.
fn yard_branch() -> Option<String> {
    let here = std::env::current_dir().ok()?;
    let branch = crate::domain::ops::file_claim::reflog::Files::of(&here)?.head().branch;
    branch.filter(|b| crate::domain::ops::yard::is_yard(b))
}

/// A release is never cut from a yard branch: yard work stays on this machine.
fn yard_release(domain: &str) -> Result<()> {
    match yard_branch() {
        Some(b) => Err(Error::refused(crate::domain::ops::yard::local_only(&b, &format!("be released ({domain})")))),
        None => Ok(()),
    }
}
