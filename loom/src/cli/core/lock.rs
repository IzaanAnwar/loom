use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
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
        /// Give up waiting after this long (exit 3); default waits forever for the lease, and for a heavy run that
        /// waits, `[guard] wait` for the machine and the queue together (then exit 6). A heavy run that goes to CI
        /// never waits, so it ignores this.
        #[arg(long)]
        wait: Option<String>,
        /// The heavy run must be local (CI can't run it): it waits for the machine and the queue. Without it, in a
        /// repo with CI, a heavy run that can't start now exits 6 within 30 s, so you push and let CI test it.
        #[arg(long)]
        local: bool,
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
        LockCmd::Run { domain, ttl, wait, release, fresh, no_docker_check, local, command } => {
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
            let here = std::env::current_dir().unwrap_or_default();
            let top = git(&["rev-parse", "--show-toplevel"], None);
            // A given folder is handed on as the absolute path loom measures and takes turns in, whatever folder the
            // command later changes to.
            let given = std::env::var_os("CARGO_TARGET_DIR").filter(|v| !v.is_empty()).map(|v| {
                let path = std::path::PathBuf::from(v);
                std::path::absolute(&path).unwrap_or(path)
            });
            let (mut target, mut shared) = (given.clone(), false);
            if domain == HEAVY
                && let Some(top) = &top
            {
                match &given {
                    Some(g) => {
                        cmd.env("CARGO_TARGET_DIR", g);
                        shared = super::shared_target::given_is_shared(g, Path::new(top));
                    }
                    None => {
                        let kinds = super::heavy::kinds(&command);
                        if let Some(dir) = app.read(|r, ctx| shared_dir(r, ctx, &here, &kinds))? {
                            if cfg!(unix) {
                                if let Err(e) = super::shared_target::create(&dir) {
                                    crate::errln!(
                                        "loom: could not make the shared Cargo folder {}: {e}",
                                        dir.display()
                                    );
                                }
                                crate::errln!("loom: this repo's worktrees share the Cargo folder {}", dir.display());
                                cmd.env("CARGO_TARGET_DIR", &dir);
                                (target, shared) = (Some(dir), true);
                            } else {
                                // Only Unix hands the folder's lock to the command, so a killed loom or a nested run
                                // can't share a folder safely here.
                                crate::errln!(
                                    "loom: scheduler.target_root is set, but shared Cargo folders need Unix: this \
                                     run builds in the worktree's own folder"
                                );
                            }
                        }
                    }
                }
                if let Some(t) = &target
                    && let Err(e) = super::clean::note_builder(t, top)
                {
                    crate::errln!("loom: could not note this worktree in {}: {e}", t.display());
                }
            }
            // A compiler cache per worktree and configuration only piles up in a shared folder (3.8 GB in an hour).
            if shared {
                cmd.env("CARGO_INCREMENTAL", "0");
            }
            let build = (domain == HEAVY).then(|| {
                let mut b = super::heavy::Build::new(command.clone(), here, top, target, None);
                b.shared = shared;
                b
            });
            let how = Hold { ttl, wait, release, local };
            let code = match hold(app, &domain, how, &command.join(" "), cmd, build) {
                Err(e) if stopped_by(&e).is_some() => {
                    crate::errln!("loom: {}", e.message);
                    128 + stopped_by(&e).unwrap_or_default()
                }
                other => other?,
            };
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

/// How a run holds its lease: how long the lease lasts, how long it may wait, whether it is release-blocking, and
/// whether a heavy run must be local (it waits for the machine instead of going to CI).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Hold {
    pub ttl: Duration,
    pub wait: Option<Duration>,
    pub release: bool,
    pub local: bool,
}

/// The answer to a heavy run that can't start now and needn't be local: exit 6 at once, so its tests go to CI.
fn use_ci(why: &str, details: serde_json::Value) -> Error {
    Error::new(
        ErrorCode::UseCi,
        format!(
            "this heavy run did not start: {why}. Push and let CI test it, and run only quick targeted checks here. If \
             this repo's CI doesn't run these tests, add --local: a run CI can't do waits its turn with `loom lock run \
             heavy --local`"
        ),
    )
    .with_details(details)
}

/// How long a heavy run that goes to CI may take to be admitted or answered, database retries included; it frees
/// nothing.
const ATTEMPT: Duration = Duration::from_secs(30);

/// `ATTEMPT`, or a test's `LOOM_FAULT_ATTEMPT_MS`.
fn attempt() -> Duration {
    #[cfg(feature = "test-fault")]
    if let Some(ms) = std::env::var("LOOM_FAULT_ATTEMPT_MS").ok().and_then(|v| v.parse().ok()) {
        return Duration::from_millis(ms);
    }
    ATTEMPT
}

/// A heavy run whose whole wait ran out at `[guard] wait` (`bound`, no `--wait` given): exit 6, saying how long it
/// waited and for what.
fn waited_out(waited_for: &str, waited: Duration, bound: Duration, ci: bool, details: serde_json::Value) -> Error {
    let next = if ci { "Push and let CI test it, or run it again later" } else { "Run it again later" };
    Error::new(
        ErrorCode::UseCi,
        format!(
            "this heavy run did not start: it waited {}s for {waited_for}, until `[guard] wait` ({}s) ran out. {next}",
            waited.as_secs(),
            bound.as_secs()
        ),
    )
    .with_details(details)
}

/// A heavy run that never started because loom's database stayed busy until `until` (what bounded it) ran out: exit
/// 75, to retry.
fn busy_out(waited: Duration, until: &str) -> Error {
    Error::new(
        ErrorCode::Busy,
        format!(
            "this heavy run did not start: loom's database stayed busy for the {}s it waited, until {until} ran out; \
             retry",
            waited.as_secs()
        ),
    )
}

/// Whether the repo at `here` has CI to test a pushed branch: a GitHub workflow run on push or pull request
/// (`runs_for_branches`), or another CI service's file at the checkout's root. Without one a heavy run has nowhere
/// else to go, so it waits.
fn repo_has_ci(here: &Path) -> bool {
    let Some(root) = here.ancestors().find(|d| d.join(".git").exists()) else { return false };
    let workflows = std::fs::read_dir(root.join(".github/workflows")).into_iter().flatten().flatten();
    let yaml = |p: &Path| p.extension().is_some_and(|x| x == "yml" || x == "yaml");
    let for_branches = |p: &Path| yaml(p) && std::fs::read_to_string(p).is_ok_and(|t| runs_for_branches(&t));
    let others = [".gitlab-ci.yml", ".circleci", "azure-pipelines.yml", "bitbucket-pipelines.yml", ".buildkite"];
    workflows.into_iter().any(|e| for_branches(&e.path())) || others.iter().any(|f| root.join(f).exists())
}

/// Whether a GitHub workflow surely runs for a pushed branch: its `on` names `pull_request` or `pull_request_target`,
/// or `push` with no filter at all. Anything else (a filtered push, review events, tags, releases, schedules) is taken
/// for no CI, which only makes a run wait. Read line by line, enough for the usual forms: `on: push`,
/// `on: [push, pull_request]`, a list, and the block form with each event's filters below it.
fn runs_for_branches(yaml: &str) -> bool {
    let lines: Vec<&str> = yaml.lines().filter(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#')).collect();
    let indent = |l: &str| l.len() - l.trim_start().len();
    let unquote = |s: &str| s.trim().trim_matches(|c| c == '"' || c == '\'').to_string();
    let key = |l: &str| unquote(l.trim().trim_start_matches("- ").split(':').next().unwrap_or_default());
    let value = |l: &str| l.split_once(':').map_or(String::new(), |(_, v)| v.trim().to_string());
    let opens_prs = |event: &str| event == "pull_request" || event == "pull_request_target";
    let Some(at) = lines.iter().position(|l| indent(l) == 0 && matches!(key(l).as_str(), "on" | "true")) else {
        return false;
    };
    let inline = value(lines[at]);
    if !inline.is_empty() {
        let events = inline.trim_matches(|c| c == '[' || c == ']').split(',').map(unquote).collect::<Vec<_>>();
        return events.iter().any(|e| e == "push" || opens_prs(e));
    }
    let block: Vec<&str> = lines[at + 1..].iter().take_while(|l| indent(l) > 0).copied().collect();
    let Some(level) = block.first().map(|l| indent(l)) else { return false };
    block.iter().enumerate().filter(|(_, l)| indent(l) == level).any(|(i, l)| {
        let event = key(l);
        let filtered = !value(l).is_empty() || block.get(i + 1).is_some_and(|next| indent(next) > level);
        opens_prs(&event) || (event == "push" && !filtered)
    })
}

/// The signal that asked loom to stop while a run waits (after `forward_signals`), else None. Left pending, so a
/// command already started still gets it.
fn stop_asked() -> Option<i32> {
    Some(PENDING_SIGNAL.load(Ordering::SeqCst)).filter(|s| *s != 0)
}

/// Sleeps `d`, waking early when loom is asked to stop.
fn nap(d: Duration) {
    let end = Instant::now() + d;
    while stop_asked().is_none() {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return;
        }
        std::thread::sleep(left.min(Duration::from_millis(50)));
    }
}

/// A wait ended by a signal: the run never started.
fn stopped(sig: i32) -> Error {
    Error::new(ErrorCode::Refused, format!("stopped by signal {sig} while waiting; the command did not run"))
        .with_details(serde_json::json!({"signal": sig}))
}

/// The signal that ended a wait, when `hold` says so; `lock run` exits 128 plus it.
pub(crate) fn stopped_by(e: &Error) -> Option<i32> {
    e.details["signal"].as_i64().map(|s| s as i32)
}

/// Whether loom got SIGHUP, SIGINT or SIGTERM at any time (after `forward_signals`): a check stopped while it ran is no
/// verdict on the commit.
pub(crate) fn was_stopped() -> bool {
    STOP_SEEN.load(Ordering::SeqCst)
}

/// Runs `cmd` (shown as `text`) once `domain` admits it, holding the lease while it runs; its exit code. A heavy run
/// says where it builds (`build`), so the machine admits it by its kind's measured cost. In a repo with CI, a heavy
/// run that isn't `local` never waits: when it can't start within `ATTEMPT` it gets `use_ci`. A run waiting for a slot
/// holds no other lock. The time it was held back is recorded (`blocked`), whatever the outcome, a run turned away or
/// stopped by a signal while it waits included.
pub(crate) fn hold(
    app: &mut App,
    domain: &str,
    how: Hold,
    text: &str,
    cmd: Command,
    build: Option<super::heavy::Build>,
) -> Result<i32> {
    let mut blocked = super::blocked::Blocked::default();
    let code = hold_held_back(app, domain, how, text, cmd, build, &mut blocked);
    let turned_away = code.as_ref().is_err_and(|e| matches!(e.code, ErrorCode::UseCi | ErrorCode::Timeout));
    blocked.record(app, text, turned_away);
    code
}

fn hold_held_back(
    app: &mut App,
    domain: &str,
    how: Hold,
    text: &str,
    mut cmd: Command,
    build: Option<super::heavy::Build>,
    blocked: &mut super::blocked::Blocked,
) -> Result<i32> {
    let Hold { ttl, wait, release, local } = how;
    let pid = std::process::id() as i64;
    let host = hostname();
    let claim = Claim { domain, ttl, pid, host: &host, command: text };
    let started = Instant::now();
    let deadline = started + attempt();
    let priority = i64::from(release || app.read(|r, ctx| release_blocking(r, ctx))?);
    let build = if domain == HEAVY { build } else { None };
    if let Some(b) = build.as_ref().filter(|b| b.nested()) {
        crate::errln!(
            "loom: {text} runs inside the heavy run that holds {}, in its slot",
            b.turn_folder().unwrap_or_default().display()
        );
        return Ok(match cmd.status() {
            Ok(s) => exit_code(s),
            Err(e) => {
                crate::errln!("loom: cannot run {text}: {e}");
                127
            }
        });
    }
    // Caught from here (a nested run above dies with its holder), so a waiter that is stopped records its wait and
    // leaves its queues.
    forward_signals();
    if let Some(note) = build.as_ref().and_then(|b| b.folder_note()) {
        crate::errln!("{note}");
    }
    let repo = build.as_ref().map(super::heavy::repo_of).unwrap_or_default();
    // Read before the run: a shared folder with no build of this kind yet makes this a fresh build, priced and
    // recorded as one.
    let shared = build.as_ref().and_then(|b| b.shared_key());
    let price = super::heavy::Price { repo: repo.clone(), shared: shared.clone() };
    let mut said = None;
    let mut target_hold;
    // Only a heavy run in a repo with CI goes there; a lease of any other domain waits as asked.
    let ci = build.is_some() && std::env::current_dir().is_ok_and(|d| repo_has_ci(&d));
    let to_ci = ci && !local;
    // One bound on the whole wait, the machine and the slot queue together, never restarted when a slot goes back:
    // `--wait`, else `[guard] wait` for a heavy run; a lease of any other domain waits for `--wait` or for ever.
    let bound = wait.or_else(|| build.is_some().then(|| crate::server::machine::guard_wait(&app.cfg.guard)));
    let end = bound.map(|b| started + b);
    let out_of_time = || end.is_some_and(|e| Instant::now() >= e);
    // A heavy run that ends without starting names the bound that ended it and the time it really waited: a busy
    // database, exit 75; the guard's bound (no `--wait`), exit 6 with what it waited for; `--wait`, exit 3 as it was.
    let gave_up = |e: Error| {
        if build.is_none() {
            return e;
        }
        let until = match (to_ci, bound) {
            (true, _) => format!("the {}s a run that goes to CI is answered in", attempt().as_secs()),
            (false, Some(b)) if wait.is_none() => format!("`[guard] wait` ({}s)", b.as_secs()),
            (false, _) => "`--wait`".to_string(),
        };
        match bound {
            _ if crate::store::stayed_busy(&e) => busy_out(started.elapsed(), &until),
            Some(b) if !to_ci && wait.is_none() && e.code == ErrorCode::Timeout => {
                let why = e.details["verdict"]["why"].as_str().unwrap_or(&e.message).to_string();
                waited_out(&why, started.elapsed(), b, ci, e.details)
            }
            _ => e,
        }
    };
    if to_ci {
        if wait.is_some() {
            crate::errln!("loom: --wait applies to a run that waits (`--local`); this one is answered within 30 s");
        }
        // No write of the attempt, busy retries included, goes past it.
        app.db.set_deadline(deadline)?;
    }
    'admitted: loop {
        target_hold = None;
        if let Some(b) = &build {
            let left =
                if to_ci { Some(Duration::ZERO) } else { end.map(|e| e.saturating_duration_since(Instant::now())) };
            let gate = blocked.start();
            let by = to_ci.then_some(deadline);
            let waited = wait_for_machine(app, left, by, pid, &host, &price, text, b, priority);
            blocked.gate_since(gate);
            let _ = app.write(Source::Cli, |tx, _| crate::domain::ops::heavy::stop_waiting(tx, pid, &host));
            target_hold = match waited {
                // Only the machine or the folder holding it back sends it to CI, never a busy database.
                Err(e) if to_ci && e.code == ErrorCode::Timeout && !e.details.is_null() => {
                    let why = e.details["verdict"]["why"].as_str().unwrap_or(&e.message).to_string();
                    return Err(use_ci(&why, e.details));
                }
                Err(e) => return Err(gave_up(e)),
                Ok(hold) => hold,
            };
        }
        let mut said_cleanup = false;
        let mut said_busy = false;
        // A run that waits for a slot holds no target folder meanwhile; it takes the folder again once the slot is its.
        let mut gave_back_target = false;
        let queue = blocked.start();
        loop {
            if let Some(sig) = stop_asked() {
                let _ = app.write(Source::Cli, |tx, _| lock::leave_queue(tx, domain, pid, &host));
                blocked.queue_since(queue);
                return Err(stopped(sig));
            }
            let polled = app.write(Source::Cli, |tx, ctx| take_turn(tx, ctx, &claim, priority));
            let Some(turn) = busy_poll(polled, &mut said_busy).map_err(gave_up)? else {
                if to_ci && Instant::now() >= deadline {
                    let _ = app.write(Source::Cli, |tx, _| lock::leave_queue(tx, domain, pid, &host));
                    return Err(gave_up(crate::store::busy::statement_busy()));
                }
                if out_of_time() {
                    let _ = app.write(Source::Cli, |tx, _| lock::leave_queue(tx, domain, pid, &host));
                    // A heavy run says the database held it; another lease keeps its old answer.
                    let busy = if build.is_some() {
                        crate::store::busy::statement_busy()
                    } else {
                        Error::new(ErrorCode::Timeout, format!("{domain}'s queue stayed busy"))
                    };
                    return Err(gave_up(busy));
                }
                nap(POLL);
                continue;
            };
            let turn = match turn {
                Turn::Cleanup(pruner) if to_ci => {
                    let _ = app.write(Source::Cli, |tx, _| lock::leave_queue(tx, domain, pid, &host));
                    let why = format!("pid {pruner} is pruning stale Cargo artifacts");
                    return Err(use_ci(&why, serde_json::json!({"limit": "cleanup"})));
                }
                Turn::Cleanup(pruner) => {
                    gave_back_target |= target_hold.take().is_some();
                    if !said_cleanup {
                        crate::errln!("loom: waiting for pid {pruner} to finish pruning stale Cargo artifacts");
                        said_cleanup = true;
                    }
                    if out_of_time() {
                        return Err(gave_up(give_up_on_cleanup(app, domain, pid, &host, pruner)));
                    }
                    nap(POLL);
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
                Err((l, _)) if to_ci => {
                    let _ = app.write(Source::Cli, |tx, _| lock::leave_queue(tx, domain, pid, &host));
                    let why = format!("every {domain} slot is taken, pid {} holds one", l.pid);
                    note_held(app, domain, &format!("to CI: {why}"), text);
                    return Err(use_ci(&why, serde_json::json!({"limit": "slots"})));
                }
                Err((l, place)) => {
                    gave_back_target |= target_hold.take().is_some();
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
                    if out_of_time() {
                        let _ = app.write(Source::Cli, |tx, _| lock::leave_queue(tx, domain, pid, &host));
                        let why = format!("{domain} is still held by pid {}", l.pid);
                        note_held(app, domain, &format!("refused: {why}"), text);
                        return Err(gave_up(Error::new(ErrorCode::Timeout, why)));
                    }
                    nap(POLL);
                }
            }
        }
        blocked.queue_since(queue);
        // The folder it gave back while queued: taken again now, or, while another run holds it, the slot goes back and
        // the run waits for the folder holding nothing.
        if gave_back_target && let Some(b) = &build {
            match b.take_target() {
                Ok(hold) => target_hold = hold,
                Err(no) => {
                    app.write(Source::Cli, |tx, ctx| lock::release(tx, ctx, domain, pid, &host, None, None))?;
                    if let super::heavy::NoHold::Cannot(why) = &no {
                        return Err(Error::refused(format!("{why}; the command did not run")));
                    }
                    crate::errln!("loom: {}; the slot goes back until the folder is free", no.why());
                    continue 'admitted;
                }
            }
        }
        // The machine can fill up again while a run waits in the queue: a slot is only kept when it can start now. The
        // last check and the reservation of the run's cost are one transaction, so two waiters that both see room can't
        // both take it.
        if build.is_none() {
            break 'admitted;
        }
        // A busy database leaves the machine as it was measured before the queue.
        let Some(v) =
            busy_poll(super::heavy::admit_and_reserve(app, &price, pid, &host), &mut false).map_err(gave_up)?
        else {
            break 'admitted;
        };
        if v.ok {
            break 'admitted;
        }
        if to_ci {
            app.write(Source::Cli, |tx, ctx| lock::release(tx, ctx, domain, pid, &host, None, None))?;
            return Err(use_ci(&v.why, serde_json::json!({"limit": "machine", "verdict": v})));
        }
        crate::errln!(
            "loom: the machine filled up while this run waited for a slot ({}); the slot goes back until it has room",
            v.why
        );
        app.write(Source::Cli, |tx, ctx| lock::release(tx, ctx, domain, pid, &host, None, None))?;
    }
    // Admitted: the run's own writes (its lease, its record) wait for the database as any command's do.
    if to_ci {
        app.db.clear_deadline()?;
    }
    let mut shim = None;
    if let (Some(hold), Some(b)) = (target_hold.as_ref().filter(|h| h.owned()), build.as_ref()) {
        // In a shared folder each Cargo call is handed the folder as it starts (`cargo_shim`), or, with no shim
        // (Windows), the run once before its command; a run that can't be must not run, since it could report another
        // worktree's results.
        let handed = if b.shared && !cfg!(unix) {
            b.hand_over(hold.folder())
        } else if b.shared {
            super::cargo_shim::Shim::install()
                .map(|s| {
                    cmd.env("PATH", s.path());
                    shim = Some(s);
                })
                .map_err(|e| format!("loom can't put its Cargo shim on the command's PATH: {e}"))
        } else {
            super::clean::units::forget_sources(hold.folder())
                .map_err(|e| format!("loom can't note {}: {e}", hold.folder().display()))
        };
        if let Err(why) = handed {
            app.write(Source::Cli, |tx, ctx| {
                crate::domain::ops::heavy::stop_running(tx, pid, &host)?;
                lock::release(tx, ctx, domain, pid, &host, None, None)
            })?;
            return Err(Error::refused(format!("{why}; the command did not run")));
        }
    }
    // The command inherits the folder's lock, so the next run waits for the command's processes, not only for loom.
    if let Some((marker, fd)) = target_hold.as_ref().and_then(|h| h.inherit()) {
        cmd.env(super::heavy::HELD_ENV, marker);
        if let Some(fd) = fd {
            crate::sys::inherit_fd(&mut cmd, fd);
        }
    }
    crate::sys::own_group(&mut cmd);
    let since = crate::clock::file_now();
    let child = cmd.spawn();
    let mut measured = None;
    if let Ok(c) = &child {
        let child_pid = c.id() as i64;
        // Without the child pid a kill -9 of loom frees the lease early; the command still runs and releases.
        if let Err(e) = app.write(Source::Cli, |tx, _| lock::set_child(tx, domain, pid, &host, child_pid)) {
            crate::errln!("loom: could not record the {domain} command's pid: {e}");
        }
        if let Some(b) = &build {
            measured = start_measuring(app, pid, &host, child_pid, b);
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
    let usage = measured.and_then(|m| finish_measuring(app, m, &repo, shared, pid, &host));
    // Only a run that held its target folder notes units there as its own: a run that took no turns may have overlapped
    // another worktree's build.
    if let Some(b) = build.as_ref() {
        let held = target_hold.as_ref().and(b.turn_folder());
        let built = b.note_units(since, held.as_deref());
        // Cargo reached past the shim (a full path, a PATH of the command's own) built from sources loom can't name.
        if let (Some(s), Some(h)) = (&shim, &held)
            && built > 0
            && !s.called()
            && let Err(e) = super::clean::units::forget_sources(h)
        {
            crate::errln!("loom: could not note {}: {e}", h.display());
        }
    }
    drop(shim);
    // The command's exit code is the result; the lease frees itself once this process is gone (`holder_alive`).
    let released = app.write(Source::Cli, |tx, ctx| {
        crate::domain::ops::heavy::stop_running(tx, pid, &host)?;
        lock::release(tx, ctx, domain, pid, &host, Some(code), usage.clone())
    });
    if let Err(e) = released {
        crate::errln!("loom: could not release the {domain} lease ({}); it frees once this process exits", e.message);
    }
    drop(target_hold);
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

/// A heavy command being measured: its sampler, whether another heavy command was going when it started, and when it
/// started.
struct Measuring {
    sampler: crate::host::usage::Sampler,
    overlapped: bool,
    started: crate::clock::Ts,
}

/// Notes the run's command as started (its reservation was written when it was admitted) and starts sampling free
/// disk and its process tree.
fn start_measuring(
    app: &mut App,
    pid: i64,
    host: &str,
    child_pid: i64,
    build: &super::heavy::Build,
) -> Option<Measuring> {
    let sampler = crate::host::usage::Sampler::start(super::heavy::disk(app), child_pid as u32)?;
    let target = build.turn_folder().map(|t| t.display().to_string());
    let noted = app.write(Source::Cli, |tx, ctx| {
        crate::domain::ops::heavy::started(tx, pid, host, child_pid)?;
        if let Some(t) = &target {
            crate::domain::ops::heavy::note_target(tx, t)?;
        }
        Ok((others_running(&*tx, ctx.now, pid, host)?, ctx.now))
    });
    match noted {
        Ok((overlapped, started)) => Some(Measuring { sampler, overlapped, started }),
        Err(e) => {
            crate::errln!("loom: this heavy run is not measured: {e}");
            None
        }
    }
}

/// Whether another heavy run's command is going now.
fn others_running(r: &dyn crate::store::Reader, now: crate::clock::Ts, pid: i64, host: &str) -> Result<bool> {
    let running = |l: &crate::domain::model::Lock| l.host == host && command_alive(l);
    Ok(lock::held_live(r, HEAVY, now, &running)?
        .iter()
        .any(|l| !(l.pid == pid && l.host == host) && l.child_pid.is_some()))
}

/// What the run cost, for `lock.released`: its repo, the warm shared folder it built into, its peaks and growth, and
/// whether another heavy command went meanwhile (its bytes are then in this run's numbers).
fn finish_measuring(
    app: &mut App,
    m: Measuring,
    repo: &str,
    shared: Option<String>,
    pid: i64,
    host: &str,
) -> Option<serde_json::Value> {
    let usage = m.sampler.stop()?;
    let overlapped = m.overlapped
        || app
            .read(|r, ctx| {
                let q = crate::store::EventQuery {
                    kinds: vec![crate::domain::event::ty::LOCK_ACQUIRED.into()],
                    subject: Some(HEAVY.into()),
                    since: Some(m.started),
                    ..Default::default()
                };
                let started_meanwhile =
                    r.events(&q)?.iter().any(|e| e.data.get("pid").and_then(|p| p.as_i64()) != Some(pid));
                Ok(others_running(r, ctx.now, pid, host)? || started_meanwhile)
            })
            .unwrap_or(true);
    let sample = crate::domain::build_cost::Sample {
        repo: repo.to_string(),
        disk_peak: usage.disk_peak,
        disk_growth: usage.disk_growth,
        memory_peak: usage.memory_peak,
        overlapped,
        shared,
        ..Default::default()
    };
    let mut v = serde_json::to_value(&sample).ok()?;
    v["disk_free_start"] = usage.disk_free_start.into();
    v["disk_free_min"] = usage.disk_free_min.into();
    v["disk_free_end"] = usage.disk_free_end.into();
    v["swap_grew"] = usage.swap_grew.into();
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
/// left some, and a scan lists every open file on the machine and walks every target folder.
const RECLAIM_EVERY: Duration = Duration::from_secs(300);
/// Whether a run waiting for disk asks for unused builds again: never asked yet, or `RECLAIM_EVERY` since it last did.
fn reclaim_due(last: Option<Instant>, now: Instant) -> bool {
    last.is_none_or(|at| now.duration_since(at) >= RECLAIM_EVERY)
}

/// How often a waiter refreshes its record, so `loom coord` shows it while it waits.
const WAITING_EVERY: Duration = Duration::from_secs(20);

/// Waits, before taking a heavy slot, until the machine has room for this run's measured cost on top of what the
/// running ones keep reserved, inside the owner's memory, swap, disk and load limits (`domain::admission`), and, for a
/// Cargo command, until no other worktree's run uses its target folder. When the disk is what holds it and no heavy
/// run goes, loom frees the builds it can prove unused and trims shared folders, as much as the run needs, and
/// measures again. A run waiting here holds no slot and no target, so it never jams the queue for runs that could
/// start (the target is tried, never waited on, only once the machine has room), and it is recorded with what holds
/// it, a busy target included, for `loom coord` and `loom capacity`. Exit 3 once `wait` (default `[guard] wait`) runs
/// out; a run that may not wait (`wait` zero) frees nothing and is answered at once, its database retries over by
/// `by`. Returns the run's share of its target folder.
#[allow(clippy::too_many_arguments)]
fn wait_for_machine(
    app: &mut App,
    wait: Option<Duration>,
    by: Option<Instant>,
    pid: i64,
    host: &str,
    price: &super::heavy::Price,
    command: &str,
    build: &super::heavy::Build,
    priority: i64,
) -> Result<Option<super::heavy::TargetHold>> {
    let limit = wait.unwrap_or_else(|| crate::server::machine::guard_wait(&app.cfg.guard));
    let started = Instant::now();
    let since = app.clock.now();
    let mut said = String::new();
    let mut reclaimed: Option<Instant> = None;
    let mut recorded: Option<Instant> = None;
    // Runs wait for a target folder in turn, so whichever polls first can't win it again and again.
    let queue =
        build.turn_folder().map(|t| lock::target_queue(&std::fs::canonicalize(&t).unwrap_or(t).display().to_string()));
    let claim = Claim { domain: queue.as_deref().unwrap_or_default(), ttl: Duration::ZERO, pid, host, command };
    let mut queued = false;
    let leave = |app: &mut App| {
        if let Some(q) = &queue {
            let _ = app.write(Source::Cli, |tx, _| lock::leave_queue(tx, q, pid, host));
        }
    };
    let mut said_busy = false;
    let mut noted = false;
    let end = by.unwrap_or_else(|| started + limit);
    loop {
        if let Some(sig) = stop_asked() {
            leave(app);
            return Err(stopped(sig));
        }
        let measured = app
            .read(|r, ctx| price.cost(r, ctx.now))
            .and_then(|c| super::heavy::verdict(app, &c, pid).map(|(_, v)| (v, c)));
        let Some((mut v, cost)) = busy_poll(measured, &mut said_busy)? else {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                leave(app);
                return Err(crate::store::busy::statement_busy());
            }
            nap(GUARD_POLL.min(left));
            continue;
        };
        let cost = &cost;
        // A run that may not wait frees nothing: it checks, answers and exits.
        if let Some(enough) = disk_short_by(&v).filter(|_| !limit.is_zero() && reclaim_due(reclaimed, Instant::now())) {
            // Only a walk that ran waits its turn again; beside a heavy run nothing is scanned, so it asks again soon.
            if let Some(freed) = super::clean::before_heavy(app, enough.max(1)) {
                reclaimed = Some(Instant::now());
                if freed > 0 {
                    v = super::heavy::verdict(app, cost, pid)?.1;
                }
            }
        }
        queued |= v.ok && queue.is_some();
        // A busy database keeps the run's place unknown: it waits as if a run were ahead.
        let ahead = if queued {
            let place =
                app.write(Source::Cli, |tx, ctx| lock::ahead_in_queue(tx, ctx, &claim, priority, &holder_alive));
            busy_poll(place, &mut said_busy)?.unwrap_or(1)
        } else {
            0
        };
        #[cfg(feature = "test-fault")]
        if queued {
            pause_while_queued();
        }
        if v.ok && ahead > 0 {
            let folder = build.turn_folder().unwrap_or_default();
            v = super::heavy::target_busy(format!(
                "{ahead} earlier run(s) wait for the Cargo target {} first; runs in one target folder take turns in \
                 order",
                folder.display()
            ));
        } else if v.ok {
            match build.take_target() {
                Ok(hold) => {
                    leave(app);
                    if !said.is_empty() {
                        crate::errln!("loom: the machine has room again; starting");
                    }
                    return Ok(hold);
                }
                Err(super::heavy::NoHold::Busy(why)) => v = super::heavy::target_busy(why),
                Err(super::heavy::NoHold::Cannot(why)) => {
                    leave(app);
                    return Err(Error::refused(format!("{why}; the command did not run")));
                }
            }
        }
        let target_busy = v.checks.iter().any(|c| c.name == "target");
        let disk_short = v.checks.iter().any(|c| c.name == "disk" && !c.ok);
        // A run that may not wait is answered at once, without a waiting line or record.
        if limit.is_zero() {
            leave(app);
            return Err(cannot_start(app, &v, target_busy, disk_short, pid, command));
        }
        if said != v.why {
            crate::errln!("{}", machine_wait_message(&v, limit));
            // What holds the disk and what can be freed: a run the disk holds back never starts below the owner's
            // floor, alone or not, so it says what would let it in.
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
        if !noted {
            noted = true;
            let guard = if target_busy { "target" } else { "machine" };
            note_held(app, guard, &format!("waiting: {}", v.why), command);
        }
        let left = limit.saturating_sub(started.elapsed());
        if left.is_zero() {
            leave(app);
            return Err(cannot_start(app, &v, target_busy, disk_short, pid, command));
        }
        nap(GUARD_POLL.min(left));
    }
}

/// The bytes to free so that every failing disk check passes, if one fails: the most any of them lacks.
fn disk_short_by(v: &crate::domain::health::Verdict) -> Option<u64> {
    let gb = (1u64 << 30) as f64;
    let lacks = v.checks.iter().filter(|c| c.name == "disk" && !c.ok).map(|c| (c.limit - c.value.unwrap_or(0.0)) * gb);
    lacks.fold(None, |most: Option<f64>, l| Some(most.map_or(l, |m| m.max(l)))).map(|b| b.max(0.0) as u64)
}

/// The refusal of a heavy run the machine or its target folder still holds back (exit 3), with what would let it in.
fn cannot_start(
    app: &mut App,
    v: &crate::domain::health::Verdict,
    target_busy: bool,
    disk_short: bool,
    pid: i64,
    command: &str,
) -> Error {
    let what = if target_busy { "target" } else { "machine" };
    let advice = match (target_busy, disk_short) {
        (true, _) => "Wait for that run: worktrees sharing a Cargo folder take turns. A worktree that must not wait \
                      gets a folder of its own: `CARGO_TARGET_DIR=<folder> loom lock run heavy -- …`"
            .to_string(),
        (false, true) => match super::heavy::disk_context(app, pid) {
            Ok(context) => format!("Free disk first ({context}), or wait"),
            Err(_) => "Free disk first, or wait".to_string(),
        },
        (false, false) => "Free memory first, or wait".to_string(),
    };
    note_held(app, what, &format!("refused: {}", v.why), command);
    Error::new(ErrorCode::Timeout, format!("the {what} is still not free for this run: {}. {advice}", v.why))
        .with_details(serde_json::json!({"limit": what, "verdict": v}))
}

/// A test's hold on a queued waiter: while the file `LOOM_FAULT_PAUSE_QUEUED` names is missing, the waiter stays
/// after its place in the queue is written, outside any transaction, and says so in `<file>.waiting`.
#[cfg(feature = "test-fault")]
fn pause_while_queued() {
    let Some(file) = std::env::var_os("LOOM_FAULT_PAUSE_QUEUED").filter(|f| !f.is_empty()) else { return };
    let file = std::path::PathBuf::from(file);
    if !file.exists() {
        let _ = std::fs::write(file.with_extension("waiting"), "");
    }
    // A minute at most, so a test that fails before it releases the pause leaves nothing running.
    let started = Instant::now();
    while !file.exists() && started.elapsed() < Duration::from_secs(60) {
        std::thread::sleep(Duration::from_millis(50));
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

    /// A run waiting for disk walks the folders once, then again only every `RECLAIM_EVERY`: a scan lists every open
    /// file on the machine and walks every target folder.
    #[test]
    fn a_waiter_scans_for_unused_builds_at_most_every_five_minutes() {
        let start = Instant::now();
        assert!(reclaim_due(None, start), "never asked yet");
        assert!(!reclaim_due(Some(start), start + GUARD_POLL), "not at the next look");
        assert!(!reclaim_due(Some(start), start + Duration::from_secs(299)));
        assert!(reclaim_due(Some(start), start + RECLAIM_EVERY));
        assert_eq!(RECLAIM_EVERY, Duration::from_secs(300));
    }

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
/// Set by any signal `forward_signals` catches, and never cleared.
static STOP_SEEN: AtomicBool = AtomicBool::new(false);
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
    STOP_SEEN.store(true, Ordering::SeqCst);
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

/// Whether a lease's holder is alive: its command's process group once it started (the lease outlives a killed
/// `loom`), else its loom. A loom pid reused by another process never keeps a lease whose command is gone.
pub(crate) fn holder_alive(l: &crate::domain::model::Lock) -> bool {
    match l.child_pid {
        Some(child) => group_alive(child),
        None => pid_alive(l.pid),
    }
}

/// Whether a lease's command is still running: its process group is alive.
pub(crate) fn command_alive(l: &crate::domain::model::Lock) -> bool {
    l.child_pid.is_some_and(group_alive)
}

/// Whether process `pid` on this host is alive.
pub(crate) fn pid_alive(pid: i64) -> bool {
    pid > 0 && signal_zero(pid)
}

/// Whether any process of group `pgid` on this host is alive.
pub(crate) fn group_alive(pgid: i64) -> bool {
    pgid > 0 && signal_zero(-pgid)
}

/// `kill(target, 0)`: only "no such process" (ESRCH) is gone. A process loom may not signal (EPERM, one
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

/// The repo's shared Cargo folder under `scheduler.target_root` for a run in `dir`; None when the setting is empty or
/// `dir` is in no git repo.
fn shared_dir(
    r: &dyn crate::store::Reader,
    ctx: &crate::domain::ops::Ctx,
    dir: &Path,
    kinds: &super::heavy::Kinds,
) -> Result<Option<std::path::PathBuf>> {
    let root = crate::domain::ops::settings::get(r, ctx.cfg, "scheduler.target_root")?;
    let root = super::shared_target::root(&root).map_err(Error::usage)?;
    Ok(root.and_then(|root| super::shared_target::folder(&root, dir, kinds)))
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

#[cfg(test)]
mod liveness_tests {
    use super::{group_alive, pid_alive};

    /// A process loom may not signal is alive (EPERM), and only "no such process" is gone. `kill -0`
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

    /// Once its command started, a lease lives by the command's process group, not its loom's pid: a reused or
    /// lingering loom pid keeps nothing.
    #[cfg(unix)]
    #[test]
    fn a_started_lease_lives_by_its_commands_group() {
        let me = std::process::id() as i64;
        let mut l = crate::domain::model::Lock {
            domain: "heavy".into(),
            run_id: None,
            pid: me,
            child_pid: None,
            host: "h".into(),
            command: None,
            acquired_at: "2026-12-24T00:00:00Z".parse().unwrap(),
            lease_until: "2026-12-24T00:00:00Z".parse().unwrap(),
            pr: None,
        };
        assert!(super::holder_alive(&l), "not started: its loom");
        let mut child = std::process::Command::new("true").spawn().unwrap();
        l.child_pid = Some(child.id() as i64);
        child.wait().unwrap();
        assert!(
            !super::holder_alive(&l) && !super::command_alive(&l),
            "its command is gone, though a process has its pid"
        );
        // SAFETY: getpgrp only reads this process's group id.
        l.child_pid = Some(i64::from(unsafe { libc::getpgrp() }));
        assert!(super::holder_alive(&l) && super::command_alive(&l));
    }
}

#[cfg(test)]
mod disk_tests {
    use crate::domain::health::{Check, Verdict};

    fn disk(value: f64, limit: f64) -> Check {
        Check { name: "disk".into(), value: Some(value), limit, ok: value >= limit, text: String::new() }
    }

    /// A run short on two disk checks asks to free what passes both, not only the first: 1 GB short of the floor after
    /// builds and 7 GB short of the owner's floor is 7 GB.
    #[test]
    fn a_refusal_frees_enough_for_every_disk_check() {
        let gb = 1u64 << 30;
        let checks = vec![disk(1.0, 2.0), disk(3.0, 10.0), disk(50.0, 4.0)];
        let v = Verdict { ok: false, checks, why: String::new() };
        assert_eq!(super::disk_short_by(&v), Some(7 * gb));
        let fine = Verdict { ok: true, checks: vec![disk(50.0, 4.0)], why: String::new() };
        assert_eq!(super::disk_short_by(&fine), None);
    }
}

#[cfg(test)]
mod ci_tests {
    use super::{repo_has_ci, runs_for_branches};

    /// Only a pull request workflow or an unfiltered push is CI; a filtered push, review events, tags, releases and
    /// schedules are not, so a deploy on releases and tags is no CI.
    #[test]
    fn only_a_workflow_run_for_branches_is_ci() {
        let branch = [
            "on: push\n",
            "on: [push, pull_request]\n",
            "\"on\": [pull_request]\n",
            "on:\n  pull_request:\n    branches: [main]\n",
            "on:\n  pull_request_target:\n  workflow_dispatch:\n",
            "on:\n  push:\n  release:\n",
            "on:\n  - push\n",
        ];
        for w in branch {
            assert!(runs_for_branches(&format!("name: ci\n{w}jobs:\n  a:\n    runs-on: x\n")), "{w}");
        }
        let not = [
            "on:\n  push:\n    tags: ['v*']\n",
            "on:\n  push:\n    tags-ignore: ['x']\n",
            "on:\n  push:\n    branches: [main]\n",
            "on:\n  push:\n    branches: [main]\n    tags: ['v*']\n",
            "on:\n  push:\n    paths: ['src/**']\n  workflow_dispatch:\n",
            "on:\n  pull_request_review:\n  pull_request_review_comment:\n",
            "on: [pull_request_review]\n",
            "on:\n  release:\n    types: [published]\n  push:\n    tags: ['v*']\n",
            "on: [release, workflow_dispatch]\n",
            "on:\n  schedule:\n    - cron: '0 0 * * *'\n",
            "jobs:\n  a:\n    runs-on: x\n",
        ];
        for w in not {
            assert!(!runs_for_branches(&format!("name: release\n{w}jobs:\n  a:\n    runs-on: x\n")), "{w}");
        }
    }

    /// A checkout whose only workflow runs on tags has no CI for a pushed branch; add one run on push and it has.
    #[test]
    fn a_tag_only_workflow_is_not_ci() {
        let root = std::env::temp_dir().join(format!("loom-ci-tags-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::create_dir_all(root.join(".github/workflows")).unwrap();
        std::fs::create_dir_all(root.join("app")).unwrap();
        let release = "on:\n  push:\n    tags: ['v*']\njobs:\n  a:\n    runs-on: x\n";
        std::fs::write(root.join(".github/workflows/release.yml"), release).unwrap();
        assert!(!repo_has_ci(&root.join("app")), "a tag-only workflow");
        std::fs::write(root.join(".github/workflows/ci.yml"), "on: [pull_request]\njobs: {}\n").unwrap();
        assert!(repo_has_ci(&root.join("app")), "a pull request workflow");
        let _ = std::fs::remove_dir_all(&root);
    }
}
