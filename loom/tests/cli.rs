//! Proofs through the real binary and real processes. Time comes from LOOM_NOW, never the wall clock;
//! waits are bounded polls.

mod common;

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

#[cfg(unix)] // only Unix-only tests start a loom in the background
use common::started::Start;
use common::{T0, stand_in, temp_dir};
use loom::clock::Ts;
use loom::config::Config;
/// Every value set, for a made-up company (the built-in defaults are neutral).
const TEST_CONFIG: &str = include_str!("../fixtures/test-loom.toml");

use loom::domain::event::{NewEvent, ty};
use loom::domain::model::{Actor, ActorKind, Source};
use loom::domain::ops::{self, Ctx};
use loom::store::{Db, EventQuery, Store};

struct Cli {
    dir: PathBuf,
}

impl Drop for Cli {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Cli {
    /// The tests run under a real Claude Code; their config names a fake agent process instead.
    fn new(name: &str) -> Cli {
        let cli = Cli { dir: temp_dir(name) };
        std::fs::write(cli.config(), test_config()).unwrap();
        let roomy = json!({"free_memory_pct": 60.0, "swap_used_bytes": 0, "disk_free_bytes": 100u64 << 30, "load_1m": 1.0});
        std::fs::write(cli.facts(), roomy.to_string()).unwrap();
        cli
    }

    /// The heavy lock admits by the machine's state; the tests pin a roomy one so a full laptop disk can't stall them.
    fn facts(&self) -> PathBuf {
        self.dir.join("host-facts.json")
    }

    fn config(&self) -> PathBuf {
        self.dir.join("loom.toml")
    }

    fn db(&self) -> PathBuf {
        self.dir.join("loom.db")
    }

    fn cmd(&self, now: &str, args: &[&str]) -> Command {
        self.cmd_with(Path::new(env!("CARGO_BIN_EXE_loom")), now, args)
    }

    fn cmd_with(&self, program: &Path, now: &str, args: &[&str]) -> Command {
        let mut c = Command::new(program);
        c.args(args)
            .env("LOOM_DB", self.db())
            .env("LOOM_NOW", now)
            .env("LOOM_CONFIG", self.config())
            .env("LOOM_HOST_FACTS", self.facts())
            .env_remove("LOOM_SESSION")
            .env_remove("LOOM_AGENT")
            .env_remove("LOOM_RUN")
            .env_remove("LOOM_ACTOR")
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env_remove("CLAUDECODE")
            .env_remove("CODEX_THREAD_ID")
            .env_remove("CARGO_TARGET_DIR")
            .env_remove("CARGO_INCREMENTAL")
            .env_remove("LOOM_TARGET_HELD");
        stand_in::apply(&mut c, &self.dir);
        c
    }

    fn run(&self, now: &str, args: &[&str]) -> Output {
        self.cmd(now, args).output().unwrap()
    }

    fn json(&self, now: &str, args: &[&str]) -> (i32, Value) {
        let mut all = vec!["--json"];
        all.extend_from_slice(args);
        let out = self.run(now, &all);
        let v = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
            panic!("{args:?}: {e}: {}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
        });
        (out.status.code().unwrap(), v)
    }

    fn ok(&self, now: &str, args: &[&str]) -> Value {
        let (code, v) = self.json(now, args);
        assert_eq!(code, 0, "{args:?}: {v}");
        v
    }

    fn work(&self, title: &str, priority: &str) -> String {
        let v = self.ok(
            T0,
            &[
                "work",
                "new",
                title,
                "--repo",
                "acme-app",
                "--type",
                "feature",
                "--priority",
                priority,
                "--horizon",
                "now",
            ],
        );
        v["work"]["id"].as_str().unwrap().to_string()
    }
}

const FAKE_AGENT: &str = "loom-test-claude";

/// One heavy holder: these tests cover waiting and reclaiming a single lease (tests/coord.rs covers two).
fn test_config() -> String {
    TEST_CONFIG
        .replace("ancestors = [\"claude\"]", &format!("ancestors = [\"{FAKE_AGENT}\"]"))
        .replace("holders = 2", "holders = 1")
        .replace("\"~/Work/acme/.worktrees/.loom-target\"", "\"\"")
        .replace("\"~/Work/acme/.worktrees\"", "\"\"")
}

fn wait_until(what: &str, limit: Duration, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < limit, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn exited(child: &mut Child, limit: Duration) -> i32 {
    let mut code = None;
    wait_until("the process to exit", limit, || {
        code = child.try_wait().unwrap().map(|s| s.code().unwrap_or(-1));
        code.is_some()
    });
    code.unwrap()
}

#[test]
fn a_run_with_no_end_is_lost_after_sixteen_minutes() {
    let cli = Cli::new("cli-lost");
    let w = cli.work("Lost through the CLI", "medium");
    let run = cli.ok(T0, &["run", "start", "--work", &w]);
    let id = run["id"].as_str().unwrap();
    let at14 = cli.ok("2026-11-03T10:14:00Z", &["run", "list", "--lost"]);
    assert_eq!(at14.as_array().unwrap().len(), 0);
    let at16 = cli.ok("2026-11-03T10:16:00Z", &["run", "list", "--lost"]);
    assert_eq!(at16[0]["id"], id);
    assert_eq!(at16[0]["exec_state"], "lost");
    let status = cli.run("2026-11-03T10:16:00Z", &["status", "--line"]);
    assert_eq!(String::from_utf8_lossy(&status.stdout).trim(), "builders 0/4 · lost 1");
}

#[test]
fn a_builder_over_the_limit_exits_4_and_queues_in_order() {
    let cli = Cli::new("cli-capacity");
    for i in 0..4 {
        let w = cli.work(&format!("Busy {i}"), "medium");
        cli.ok(T0, &["run", "start", "--work", &w]);
    }
    let low = cli.work("Low", "low");
    let high = cli.work("High", "high");
    let (code, err) = cli.json(T0, &["run", "start", "--work", &low]);
    assert_eq!(code, 4);
    assert_eq!(err["error"]["code"], "capacity");
    assert_eq!(err["error"]["details"]["limit"], "builders");
    let queued = cli.ok(T0, &["run", "start", "--work", &low, "--queue"]);
    assert_eq!(queued["exec_state"], "queued");
    let next = cli.ok(T0, &["next", "--n", "3"]);
    let order: Vec<&str> = next["items"].as_array().unwrap().iter().map(|i| i["work_id"].as_str().unwrap()).collect();
    assert_eq!(order, [low.as_str(), high.as_str()]);
    assert_eq!(next["items"][0]["reason"], "queued");
    assert_eq!(next["free_slots"], 0);
    let cap = cli.ok(T0, &["capacity"]);
    assert_eq!(cap["limits"][0]["status"], "full");
    assert_eq!(cap["queued"][0]["work_id"], low.as_str());
}

#[test]
fn decide_wait_returns_on_the_answer_and_inbox_lists_it_once() {
    let cli = Cli::new("cli-decide");
    let d = {
        let mut c = cli
            .cmd(T0, &["--json", "decide", "ask", "Ship it? (ITEM-1)", "Yes or no", "the release", "--option", "Yes"]);
        c.args(["--situation", "the release is green", "--does", "ships the release now"]);
        let out = c.env("LOOM_SESSION", "s1").output().unwrap();
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        v["id"].as_str().unwrap().to_string()
    };
    let mut waiter =
        cli.cmd(T0, &["--json", "decide", "wait", &d, "--timeout", "30s"]).stdout(Stdio::piped()).spawn().unwrap();
    std::thread::sleep(Duration::from_millis(500));
    assert!(waiter.try_wait().unwrap().is_none(), "wait returned before the answer");
    cli.ok(T0, &["decide", "answer", &d, "Yes"]);
    assert_eq!(exited(&mut waiter, Duration::from_secs(10)), 0);
    let mut out = String::new();
    std::io::Read::read_to_string(waiter.stdout.as_mut().unwrap(), &mut out).unwrap();
    assert_eq!(serde_json::from_str::<Value>(&out).unwrap()["state"], "answered");

    let inbox = cli.ok(T0, &["inbox", "--session", "s1"]);
    assert_eq!(inbox.as_array().unwrap().len(), 1);
    assert_eq!(cli.ok(T0, &["inbox", "--session", "s1"]), inbox, "listed until acked");
    let seq = inbox[0]["seq"].to_string();
    cli.ok(T0, &["inbox", "ack", &seq, "--session", "s1"]);
    assert_eq!(cli.ok(T0, &["inbox", "--session", "s1"]).as_array().unwrap().len(), 0);

    let open = cli.ok(T0, &["decide", "ask", "Later?", "Yes or no", "nothing"]);
    let (code, err) = cli.json(T0, &["decide", "wait", open["id"].as_str().unwrap(), "--timeout", "1s"]);
    assert_eq!((code, err["error"]["code"].as_str()), (3, Some("timeout")));
}

#[test]
fn a_task_carries_its_body_and_attachments_and_takes_sent_done_or_not_now() {
    let cli = Cli::new("cli-task");
    let w = cli.work("OpenProvider questions", "high");
    let body = cli.dir.join("questions.md");
    std::fs::write(&body, "Hello,\n\n1. **Which value?**\n2. Is KYC needed?\n").unwrap();
    let runbook = cli.dir.join("runbook.md");
    std::fs::write(&runbook, "## Steps\n\n- run `loom health`\n").unwrap();
    let (b, r) = (body.to_str().unwrap(), runbook.to_str().unwrap());
    let d = cli.ok(
        T0,
        &[
            "decide",
            "ask",
            "Send these to support",
            "ITEM-1 build",
            "--kind",
            "task",
            "--body-file",
            b,
            "--attach",
            r,
            "--work",
            &w,
        ],
    );
    assert_eq!(d["kind"], "task");
    assert_eq!(d["ask"], "Hello,\n\n1. **Which value?**\n2. Is KYC needed?");
    assert_eq!(d["unblocks"], "ITEM-1 build");
    assert_eq!(d["options"], serde_json::json!(["Sent", "Done", "Not now"]));
    let id = d["id"].as_str().unwrap();
    let files = cli.ok(T0, &["room", "artefacts", "--work", &w]);
    assert_eq!(files[0]["name"], "runbook.md");
    assert_eq!(files[0]["decision"], id);
    let shown = String::from_utf8(cli.run(T0, &["decide", "show", id]).stdout).unwrap();
    assert!(shown.contains("2. Is KYC needed?") && shown.contains("attached A-"), "{shown}");

    let named = cli
        .ok(T0, &["decide", "ask", "Read the runbook", "Steps below", "ITEM-1", "--kind", "task", "--option", "Read"]);
    assert_eq!(named["options"], serde_json::json!(["Read"]));
    // --body-file works for any kind, with the same three positionals or two.
    let not_task = cli.ok(T0, &["decide", "ask", "Approve", "ITEM-1", "--body-file", b, "--kind", "approval"]);
    assert_eq!((not_task["kind"].as_str(), not_task["ask"].as_str()), (Some("approval"), d["ask"].as_str()));
    let both = cli.ok(T0, &["decide", "ask", "Send", "the ask", "ITEM-1", "--kind", "task", "--body-file", b]);
    assert_eq!(both["ask"], "the ask\n\nHello,\n\n1. **Which value?**\n2. Is KYC needed?");
    assert_eq!(both["unblocks"], "ITEM-1");
    let attach = cli.json(T0, &["decide", "ask", "Approve", "the ask", "ITEM-1", "--attach", r]);
    assert_eq!((attach.0, attach.1["error"]["code"].as_str()), (2, Some("usage")));
    assert_eq!(cli.json(T0, &["decide", "ask", "Send", "ITEM-1", "--kind", "task"]).0, 2);
    let secret = cli.json(
        T0,
        &["decide", "ask", "Log in", "The key:\n-----BEGIN RSA PRIVATE KEY-----\nabc", "ITEM-1", "--kind", "task"],
    );
    assert_eq!(secret.0, 3, "{}", secret.1);
    cli.ok(T0, &["decide", "answer", id, "Sent — via the web form"]);
}

#[test]
fn gate_check_exits_5_while_open() {
    let cli = Cli::new("cli-gate");
    let w = cli.work("Billing change", "high");
    let d = cli.ok(T0, &["decide", "ask", "Approve billing", "Approve", "release", "--gate", "release", "--work", &w]);
    let (code, g) = cli.json(T0, &["gate", "check", "--work", &w, "--before", "release"]);
    assert_eq!((code, g["ok"].as_bool()), (5, Some(false)));
    assert_eq!(cli.json(T0, &["gate", "check", "--work", &w, "--before", "prod"]).0, 0);
    cli.ok(T0, &["decide", "answer", d["id"].as_str().unwrap(), "Approve"]);
    assert_eq!(cli.json(T0, &["gate", "check", "--work", &w, "--before", "release"]).0, 0);
    let (code, _) = cli.json(T0, &["decide", "ask", "Approve merge", "Approve", "merge", "--gate", "merge", "--work", &w]);
    assert_eq!(code, 3, "merges ask nobody");
}

#[cfg(unix)] // only Unix-only tests use it
fn heavy_held(cli: &Cli) -> Option<i64> {
    let v = cli.ok(T0, &["lock", "list"]);
    v.as_array().unwrap().iter().find(|l| l["domain"] == "heavy").map(|l| l["pid"].as_i64().unwrap())
}

#[cfg(unix)] // Unix signals and kill -9
#[test]
fn a_second_heavy_run_waits_and_reclaims_after_kill_9() {
    let cli = Cli::new("cli-lock");
    let pidfile = cli.dir.join("child.pid");
    let marker = cli.dir.join("second.ran");
    let script = format!("echo $$ > {}; exec sleep 60", pidfile.display());
    let mut holder = cli.cmd(T0, &["lock", "run", "heavy", "--", "sh", "-c", &script]).start();
    wait_until("the first lock", Duration::from_secs(10), || heavy_held(&cli) == Some(holder.id() as i64));

    let second = format!("touch {}", marker.display());
    let mut waiter = cli.cmd(T0, &["lock", "run", "heavy", "--", "sh", "-c", &second]).stderr(Stdio::null()).start();
    std::thread::sleep(Duration::from_millis(1000));
    assert!(waiter.try_wait().unwrap().is_none(), "the second run did not wait");
    assert!(!marker.exists());

    holder.kill().unwrap();
    holder.wait().unwrap();
    std::thread::sleep(Duration::from_millis(1000));
    assert!(waiter.try_wait().unwrap().is_none(), "the orphaned command still holds the lease");
    assert!(!marker.exists());
    kill_orphan(&pidfile);
    assert_eq!(exited(&mut waiter, Duration::from_secs(10)), 0);
    assert!(marker.exists(), "the second command ran after the reclaim");
    assert_eq!(heavy_held(&cli), None, "released on exit");

    let mut db = Db::open(&cli.db()).unwrap();
    let reclaimed =
        db.read(|r| r.events(&EventQuery { kinds: vec![ty::LOCK_RECLAIMED.into()], ..Default::default() })).unwrap();
    assert_eq!(reclaimed.len(), 1);
    assert_eq!(reclaimed[0].data["reason"], "holder and its command are gone");

    let code = cli.run(T0, &["lock", "run", "heavy", "--", "sh", "-c", "exit 7"]).status.code();
    assert_eq!(code, Some(7), "the command's exit code passes through");
    assert_eq!(heavy_held(&cli), None);
}

/// LOOM-918: `loom pr prove` runs the PR's confirmed checks in a fresh read-only export of exactly its head commit,
/// never the working checkout, with only the environment each check names, and records each run with its program's
/// file and digest. A run that changed a file of the commit proves nothing. The export is a git checkout of its own
/// (git works there and `HEAD` is the head) that borrows the source repo's objects, writes nothing to its `.git`, and
/// runs no hook of the source repo or of the user's global git config.
#[cfg(unix)] // sh scripts
#[test]
fn pr_prove_runs_the_checks_on_exactly_the_head_commit() {
    let p = Proving::new("cli-local-proof");
    let source_git = snapshot(&p.repo.join(".git"));
    // git works in the export: HEAD is the head, the commit's files are tracked, refreshing the export's own index
    // changes nothing of the commit.
    let exact = format!(
        "test \"$(cat main.rs)\" = 'fn main() {{}}' && test ! -e extra.txt && test -z \"$LEAK\" \
         && test \"$KEEP\" = yes && test \"$PROVE_TOKEN\" = t && ! (echo x >> main.rs) 2>/dev/null \
         && test \"$(git rev-parse HEAD)\" = {} && test \"$(git ls-files)\" = main.rs \
         && test -z \"$(git status --porcelain)\"",
        p.head
    );
    // Changes a file of the commit and commits it in the export: still a change.
    let commits = "chmod u+w main.rs && echo more >> main.rs && git add main.rs \
                   && git -c user.name=t -c user.email=t@example.com -c commit.gpgsign=false commit -qm more";
    // Runs after the check that changes main.rs, on a fresh export of the commit.
    let after = "test \"$(cat main.rs)\" = 'fn main() {}'";
    p.grant(&[
        format!(
            "{{ dir = \"app\", argv = [\"/bin/sh\", \"-c\", {exact:?}], env = {{ KEEP = \"yes\" }}, pass_env = \
             [\"PROVE_TOKEN\"] }}"
        ),
        sh_check(commits),
        sh_check(after),
    ]);

    let out = p.prove().output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(3), "PROVE_TOKEN isn't set: {stderr}");
    assert!(stderr.contains("takes PROVE_TOKEN from the environment, where it is unset or empty"), "{stderr}");
    assert!(p.runs().is_empty(), "nothing ran");

    let out = p.prove().env("PROVE_TOKEN", "t").output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "one check changed the commit's files: {stderr}");
    assert!(stderr.contains("changed files of the commit while it ran, so it failed"), "{stderr}");
    assert_eq!(std::fs::read_to_string(p.repo.join("app/main.rs")).unwrap(), "fn main() { broken }\n", "untouched");
    assert!(snapshot(&p.repo.join(".git")) == source_git, "the source repo's .git is byte for byte as it was");
    p.assert_nothing_hooked();

    let ran = p.runs();
    assert_eq!(ran.len(), 3, "every run, the one that changed the commit as failed: {ran:?}");
    let verdict = |i: usize| (ran[i].data["exit"].as_i64(), ran[i].data["changed"].as_bool());
    assert_eq!(verdict(1), (Some(0), Some(true)), "a change committed in the export: {}", ran[1].data);
    assert_eq!(verdict(2), (Some(0), Some(false)), "the next check runs on its own export: {}", ran[2].data);
    assert_ne!(ran[0].data["check"], ran[1].data["check"], "each run names the check it ran as");
    let e = &ran[0];
    assert_eq!(e.data["changed"], false);
    assert_eq!(e.data["env"]["PATH"], "/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin", "its own PATH, not loom's");
    assert!(e.data["env"]["PROVE_TOKEN"].as_str().is_some_and(|v| v.starts_with("sha256:")), "{}", e.data);
    assert_eq!(e.subject.as_deref(), Some(format!("tree:{}", p.tree).as_str()));
    assert_eq!(e.data["exit"], 0, "it ran on the commit, not the checkout, with only its environment: {}", e.data);
    assert_eq!((e.data["tree"].as_str(), e.data["commit"].as_str()), (Some(p.tree.as_str()), Some(p.head.as_str())));
    assert_eq!((e.data["dir"].as_str(), e.data["argv"][2].as_str()), (Some("app"), Some(exact.as_str())));
    assert_eq!((e.data["env"]["KEEP"].as_str(), e.data["env"].get("LEAK")), (Some("yes"), None));
    assert!(e.data["program"].as_str().is_some_and(|p| p.ends_with("sh")), "{}", e.data);
    assert!(e.data["program_sha256"].as_str().is_some_and(|h| h.len() == 64), "{}", e.data);
    assert!(e.data["checks"].as_str().is_some_and(|d| !d.is_empty()), "bound to the checks the owner allowed");
}

/// A `CARGO_TARGET_DIR` a check names is handed to it as an absolute path, resolved from the check's folder, so Cargo
/// and loom's turns name one folder.
#[cfg(unix)] // sh scripts
#[test]
fn pr_prove_hands_a_check_its_target_folder_as_an_absolute_path() {
    let p = Proving::new("cli-prove-target");
    let check = "case \"$CARGO_TARGET_DIR\" in /*/app/t) exit 0;; *) echo \"got $CARGO_TARGET_DIR\" >&2; exit 1;; esac";
    p.grant(&[format!(
        "{{ dir = \"app\", argv = [\"/bin/sh\", \"-c\", {check:?}], env = {{ CARGO_TARGET_DIR = \"t\" }} }}"
    )]);
    let out = p.prove().output().unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
}

/// `pr prove`: whether a check changed the commit is judged on what loom wrote, kept outside anything the check can
/// write. Git state the check controls in its export (config, attributes, filters, hooks, `.git` itself, a file next
/// to the checkout) neither hides a change nor runs inside loom's verdict.
#[cfg(unix)] // sh scripts
#[test]
fn pr_prove_sees_a_change_whatever_the_check_does_to_git() {
    use std::os::unix::fs::PermissionsExt;
    let p = Proving::new("cli-local-proof-evasions");
    let source_git = snapshot(&p.repo.join(".git"));
    let evil = p.cli.dir.join("evil");
    std::fs::create_dir_all(&evil).unwrap();
    let marker = p.hooked.display();
    // A clean filter that reports the commit's bytes whatever the file holds, and a hook; both log if they run.
    let filter = format!("#!/bin/sh\ncat >/dev/null\necho filter >> {marker}\nprintf 'fn main() {{}}\\n'\n");
    let hook = format!("#!/bin/sh\necho planted hook >> {marker}\n");
    for (name, body) in [("filter", filter), ("hook", hook), ("filemode", "[core]\n\tfileMode = false\n".into())] {
        std::fs::write(evil.join(name), body).unwrap();
        std::fs::set_permissions(evil.join(name), PermissionsExt::from_mode(0o755)).unwrap();
    }
    let (e, src) = (evil.display(), p.repo.display());
    let crlf = "chmod u+w main.rs && printf 'fn main() {}\\r\\n' > main.rs";
    let cases: Vec<(&str, String, bool)> = vec![
        ("autocrlf", format!("{crlf} && git config core.autocrlf true"), true),
        (
            "clean filter",
            format!(
                "chmod u+w main.rs && echo no > main.rs && mkdir -p ../.git/info && echo '* filter=x' > \
                 ../.git/info/attributes && git config filter.x.clean {e}/filter"
            ),
            true,
        ),
        ("fileMode via include", format!("chmod u+x main.rs && git config include.path {e}/filemode"), true),
        ("untracked .gitattributes", format!("{crlf} && printf '* text eol=crlf\\n' > .gitattributes"), true),
        ("loom's index", "rm -f ../../index && chmod u+w main.rs && echo more >> main.rs".into(), true),
        ("planted hook", format!("mkdir -p ../.git/no-hooks && cp {e}/hook ../.git/no-hooks/post-index-change"), false),
        (
            "hooks folder reset",
            format!(
                "mkdir -p ../.git/hooks && cp {e}/hook ../.git/hooks/post-index-change \
                 && git config --unset core.hooksPath"
            ),
            false,
        ),
        (".git linked to the source", format!("rm -rf ../.git && ln -s {src}/.git ../.git"), false),
    ];
    p.grant(&cases.iter().map(|(_, script, _)| sh_check(script)).collect::<Vec<_>>());

    let out = p.prove().output().unwrap();
    let ran = p.runs();
    let got: Vec<_> = ran.iter().map(|r| (r.data["exit"].as_i64(), r.data["changed"].as_bool())).collect();
    let want: Vec<_> = cases.iter().map(|(_, _, changed)| (Some(0), Some(*changed))).collect();
    let named = |v: &[(Option<i64>, Option<bool>)]| cases.iter().map(|c| c.0).zip(v.to_vec()).collect::<Vec<_>>();
    let ran_inside = std::fs::read_to_string(&p.hooked).unwrap_or_default();
    assert_eq!(named(&got), named(&want), "(exit, changed) per check; ran inside loom: {ran_inside:?}");
    p.assert_nothing_hooked();
    assert_eq!(out.status.code(), Some(1), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(snapshot(&p.repo.join(".git")) == source_git, "the source repo's .git is byte for byte as it was");
}

/// A repo with one commit (`app/main.rs`) whose working checkout moved on, an open PR at that commit, and the owner's
/// grant for the `[local_proof]` checks a test names. Code loom must never run logs to `hook.ran`: hooks in the source
/// repo, and hooks in a global git config (`GIT_CONFIG_GLOBAL` for loom) that pins `core.hooksPath`.
#[cfg(unix)] // sh scripts
struct Proving {
    cli: Cli,
    repo: PathBuf,
    head: String,
    tree: String,
    hooked: PathBuf,
}

#[cfg(unix)]
impl Proving {
    const URL: &'static str = "https://github.com/acme/acme-app/pull/7";

    fn new(name: &str) -> Proving {
        Proving::new_with(name, &[])
    }

    /// REVIEW-R2: extra index entries (mode, path, content for a blob or a sha for a gitlink) in the commit.
    fn new_with(name: &str, entries: &[(&str, &str, &str)]) -> Proving {
        Proving::new_full(name, entries, 0)
    }

    /// `new_with`, and `many` more small files, each its own blob, under app/many/.
    fn new_full(name: &str, entries: &[(&str, &str, &str)], many: usize) -> Proving {
        use std::os::unix::fs::PermissionsExt;
        let cli = Cli::new(name);
        let repo = cli.dir.join("repo");
        std::fs::create_dir_all(repo.join("app")).unwrap();
        std::fs::write(repo.join("app/main.rs"), "fn main() {}\n").unwrap();
        if many > 0 {
            std::fs::create_dir_all(repo.join("app/many")).unwrap();
            for i in 0..many {
                std::fs::write(repo.join(format!("app/many/f{i}.txt")), format!("{i}\n")).unwrap();
            }
        }
        let git = |args: &[&str]| {
            let out = Command::new("git")
                .args(["-c", "user.name=Test", "-c", "user.email=test@example.com", "-c", "commit.gpgsign=false"])
                .args(args)
                .current_dir(&repo)
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8(out.stdout).unwrap().trim().to_string()
        };
        git(&["init", "-q"]);
        git(&["add", "."]);
        for (i, (mode, path, body)) in entries.iter().enumerate() {
            let oid = if *mode == "160000" {
                body.to_string()
            } else {
                let blob = cli.dir.join(format!("blob-{i}"));
                std::fs::write(&blob, body).unwrap();
                git(&["hash-object", "-w", &blob.to_string_lossy()])
            };
            git(&["update-index", "--add", "--cacheinfo", &format!("{mode},{oid},{path}")]);
        }
        git(&["commit", "-qm", "one"]);
        let (tree, head) = (git(&["rev-parse", "HEAD^{tree}"]), git(&["rev-parse", "HEAD"]));
        // The working checkout moves on: neither change is in the commit.
        std::fs::write(repo.join("app/main.rs"), "fn main() { broken }\n").unwrap();
        std::fs::write(repo.join("app/extra.txt"), "not committed\n").unwrap();
        let hooked = cli.dir.join("hook.ran");
        let global = cli.dir.join("global-hooks");
        std::fs::create_dir_all(&global).unwrap();
        std::fs::write(cli.dir.join("global.gitconfig"), format!("[core]\n\thooksPath = {}\n", global.display()))
            .unwrap();
        let hooks = ["post-checkout", "pre-commit", "post-commit", "reference-transaction", "post-index-change"];
        for (dir, whose) in [(repo.join(".git/hooks"), "source"), (global, "global")] {
            for hook in hooks {
                let path = dir.join(hook);
                std::fs::write(&path, format!("#!/bin/sh\necho {whose} {hook} >> {}\n", hooked.display())).unwrap();
                std::fs::set_permissions(&path, PermissionsExt::from_mode(0o755)).unwrap();
            }
        }
        Proving { cli, repo, head, tree, hooked }
    }

    /// The owner's grant for `checks`, each a `[local_proof]` entry (an inline table).
    fn grant(&self, checks: &[String]) {
        let local_proof = format!("\n[local_proof]\n\"acme/acme-app\" = [\n  {},\n]\n", checks.join(",\n  "));
        let text = std::fs::read_to_string(self.cli.config()).unwrap() + &local_proof;
        std::fs::write(self.cli.config(), &text).unwrap();
        let cfg = Config::parse(&text, "test").unwrap();
        let mut db = Db::open(&self.cli.db()).unwrap();
        let mut pr: loom::domain::model::Pr = serde_json::from_value(json!({
            "url": Self::URL, "repo": "acme/acme-app", "number": 7, "author_id": null, "branch": null, "base": "main",
            "work_id": null, "title": null, "state": "open", "review": "none", "awaiting": "none", "review_rounds": 0,
            "ci": "failure", "checks": [], "head_sha": self.head, "merge_sha": null, "opened_at": null,
            "merged_at": null, "synced_at": "2026-11-03T10:00:00.000Z", "detail": {}
        }))
        .unwrap();
        pr.detail.repo_id = Some(101);
        pr.detail.head_tree = Some(self.tree.clone());
        let key = ops::local_proof::LOCAL_PROOF_REPOS;
        let ids = ops::merge::RepoIds::from([("acme/acme-app".into(), 101)]);
        let edit = ops::settings::Edit::To(Some("acme/acme-app"));
        let c = db.read(|r| ops::settings::confirmation(r, &cfg, key, edit, &ids)).unwrap().expect("a change");
        db.write(|tx| {
            tx.upsert_pr(&pr)?;
            let ctx = loom::cli::app::Caller::default().resolve(&*tx, &cfg, T0.parse().unwrap(), Source::Ui)?;
            let confirmed = ops::settings::Confirmed { confirmation: &c, proven: None, ids_after: &ids };
            ops::settings::set_confirmed(tx, &ctx, key, edit, None, &confirmed)
        })
        .unwrap();
    }

    /// `loom pr prove` from the moved-on checkout, with a variable no check names set, and the global git config.
    fn prove(&self) -> Command {
        let mut c = self.cli.cmd(T0, &["pr", "prove", Self::URL]);
        c.current_dir(self.repo.join("app")).env("LEAK", "1").env_remove("PROVE_TOKEN");
        c.env("GIT_CONFIG_GLOBAL", self.cli.dir.join("global.gitconfig"));
        c
    }

    /// Every recorded run, in order.
    fn runs(&self) -> Vec<loom::domain::model::Event> {
        let q = EventQuery { kinds: vec![ty::CHECK_RAN_LOCALLY.into()], ..Default::default() };
        let mut ran = Db::open(&self.cli.db()).unwrap().read(|r| r.events(&q)).unwrap();
        ran.sort_by_key(|e| e.seq);
        ran
    }

    /// Nothing loom must never run ran: no hook of the source repo or of the global config, nothing a check planted.
    fn assert_nothing_hooked(&self) {
        assert!(!self.hooked.exists(), "{:?}", std::fs::read_to_string(&self.hooked));
    }
}

/// One `[local_proof]` check: `sh -c script` in app/.
#[cfg(unix)]
fn sh_check(script: &str) -> String {
    format!("{{ dir = \"app\", argv = [\"/bin/sh\", \"-c\", {script:?}] }}")
}

/// REVIEW-R2: the verdict's semantics, case by case (what counts as a change and what doesn't).
#[cfg(unix)]
#[test]
fn review_r2_semantics() {
    let p = Proving::new("cli-r2-semantics");
    let cases: Vec<(&str, &str, bool)> = vec![
        ("delete a file", "rm -f main.rs", true),
        ("folder -> link to a copy", "cd .. && cp -R app app2 && rm -rf app && ln -s app2 app", true),
        ("file -> link to an identical copy", "cp main.rs ../../copy && rm main.rs && ln -s ../../copy main.rs", true),
        ("write bit only", "chmod u+w main.rs", false),
        ("untracked new files", "echo x > new.rs && mkdir -p ../.cargo && echo '[build]' > ../.cargo/config.toml", false),
        (
            "modify, then restore the bytes",
            "cp main.rs ../../keep && chmod u+w main.rs && echo bad >> main.rs && cat ../../keep > main.rs",
            false,
        ),
    ];
    p.grant(&cases.iter().map(|(_, s, _)| sh_check(s)).collect::<Vec<_>>());
    let out = p.prove().output().unwrap();
    let got: Vec<_> = p.runs().iter().map(|r| (r.data["exit"].as_i64(), r.data["changed"].as_bool())).collect();
    let want: Vec<_> = cases.iter().map(|c| (Some(0), Some(c.2))).collect();
    let named = |v: &[(Option<i64>, Option<bool>)]| cases.iter().map(|c| c.0).zip(v.to_vec()).collect::<Vec<_>>();
    assert_eq!(named(&got), named(&want), "{}", String::from_utf8_lossy(&out.stderr));
}

/// REVIEW-R2: a commit with two paths that differ only in case, on a case-insensitive disk (macOS APFS default).
/// The checkout can hold only one; the run should not pass as a proof of that tree.
#[cfg(unix)]
#[test]
fn review_r2_case_collision_is_not_a_pass() {
    if !case_insensitive_temp() {
        eprintln!("skipped: this disk tells A.txt from a.txt, so the checkout holds both");
        return;
    }
    let p = Proving::new_with("cli-r2-case", &[("100644", "app/A.txt", "upper\n"), ("100644", "app/a.txt", "lower\n")]);
    p.grant(&[sh_check("ls; true")]);
    let out = p.prove().output().unwrap();
    let ran = p.runs();
    let passed = ran.iter().any(|r| r.data["exit"] == 0 && r.data["changed"] == false);
    assert!(!passed, "loom passed a checkout that lacks a file of the commit: {:?} {}", ran.iter().map(|r| &r.data).collect::<Vec<_>>(), String::from_utf8_lossy(&out.stderr));
}

/// REVIEW-R2: a check that moves a submodule (gitlink) to another commit. loom can't judge a submodule (its folder
/// is left empty), so a commit with one is refused before any check runs, saying why.
#[cfg(unix)]
#[test]
fn review_r2_submodule_moved_is_a_change() {
    let p = Proving::new_with("cli-r2-sub", &[("160000", "app/sub", "1111111111111111111111111111111111111111")]);
    let moved = "cd sub && git init -q && git -c user.name=t -c user.email=t@example.com -c commit.gpgsign=false \
                 commit -q --allow-empty -m other";
    p.grant(&[sh_check(moved)]);
    let out = p.prove().output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(3), "refused: {stderr}");
    assert!(stderr.contains("app/sub") && stderr.contains("submodule"), "says which and why: {stderr}");
    assert!(p.runs().is_empty(), "nothing ran");
}

/// REVIEW-R2: a global core.autocrlf (Git for Windows' system default) makes the checkout's bytes differ from the
/// commit's; the snapshot is taken from disk, so nothing notices.
#[cfg(unix)]
#[test]
fn review_r2_global_autocrlf_checkout_is_the_commit() {
    let p = Proving::new("cli-r2-crlf");
    let g = p.cli.dir.join("global.gitconfig");
    let text = std::fs::read_to_string(&g).unwrap() + "\tautocrlf = true\n";
    std::fs::write(&g, text).unwrap();
    p.grant(&[sh_check("test \"$(wc -c < main.rs | tr -d ' ')\" = 13")]);
    let out = p.prove().output().unwrap();
    let ran = p.runs();
    assert_eq!(ran.len(), 1, "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(ran[0].data["exit"], 0, "main.rs is not the commit's 13 bytes in the checkout: {}", ran[0].data);
}

/// Plants a loose object in `repo` under `id` whose content is `kind` `body`, replacing the real one: git never checks
/// a loose object's content against its name when it reads it.
#[cfg(unix)]
fn forge_object(scratch_root: &Path, repo: &Path, id: &str, kind: &str, body: &[u8]) {
    use std::io::Write;
    let scratch = scratch_root.join("forge.git");
    if !scratch.exists() {
        assert!(Command::new("git").args(["init", "-q", "--bare"]).arg(&scratch).status().unwrap().success());
    }
    let mut child = Command::new("git")
        .arg("-C")
        .arg(&scratch)
        .args(["hash-object", "-t", kind, "-w", "--literally", "--stdin"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(body).unwrap();
    let real = String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap().trim().to_string();
    let from = scratch.join("objects").join(&real[..2]).join(&real[2..]);
    let to = repo.join(".git/objects").join(&id[..2]);
    std::fs::create_dir_all(&to).unwrap();
    let _ = std::fs::remove_file(to.join(&id[2..]));
    std::fs::copy(from, to.join(&id[2..])).unwrap();
}

/// git in `repo`, its output.
#[cfg(unix)]
fn git_in(repo: &Path, args: &[&str]) -> String {
    let out = Command::new("git").arg("-C").arg(repo).args(args).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

/// A forged blob in the source repo, under the id of the commit's `app/main.rs`: it is missing from the checkout's own
/// objects under that id, so loom refuses before any check runs.
#[cfg(unix)]
#[test]
fn pr_prove_refuses_a_forged_blob_in_the_source_repo() {
    let p = Proving::new("cli-prove-forged-blob");
    let blob = git_in(&p.repo, &["rev-parse", "HEAD:app/main.rs"]);
    forge_object(&p.cli.dir, &p.repo, &blob, "blob", b"fn main() { forged }\n");
    p.grant(&[sh_check("true")]);
    let out = p.prove().output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(3), "refused: {stderr}");
    assert!(stderr.contains("missing or doesn't match its id"), "says why: {stderr}");
    assert!(p.runs().is_empty(), "no check ran on forged files");
}

/// A forged tree in the source repo, under the id of the commit's `app` folder, naming another blob for main.rs.
#[cfg(unix)]
#[test]
fn pr_prove_refuses_a_forged_tree_in_the_source_repo() {
    let p = Proving::new("cli-prove-forged-tree");
    let other = p.cli.dir.join("other.rs");
    std::fs::write(&other, "fn main() { forged }\n").unwrap();
    let blob = git_in(&p.repo, &["hash-object", "-w", other.to_str().unwrap()]);
    let app = git_in(&p.repo, &["rev-parse", "HEAD:app"]);
    let mut body = b"100644 main.rs\0".to_vec();
    body.extend((0..20).map(|i| u8::from_str_radix(&blob[i * 2..i * 2 + 2], 16).unwrap()));
    forge_object(&p.cli.dir, &p.repo, &app, "tree", &body);
    p.grant(&[sh_check("true")]);
    let out = p.prove().output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(3), "refused: {stderr}");
    assert!(stderr.contains("missing or doesn't match its id"), "says why: {stderr}");
    assert!(p.runs().is_empty(), "no check ran on forged files");
}

/// `pr prove` with one check that passes refuses, saying an object doesn't match its id, and runs nothing.
#[cfg(unix)]
fn refused_as_forged(p: &Proving) {
    p.grant(&[sh_check("true")]);
    let out = p.prove().output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(3), "refused: {stderr}");
    assert!(stderr.contains("missing or doesn't match its id"), "says why: {stderr}");
    assert!(p.runs().is_empty(), "no check ran on forged files");
}

/// `pr prove` with one check that passes runs it and passes.
#[cfg(unix)]
fn proves(p: &Proving) {
    p.grant(&[sh_check("true")]);
    let out = p.prove().output().unwrap();
    let ran = p.runs();
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(ran.len(), 1);
    assert_eq!((ran[0].data["exit"].as_i64(), ran[0].data["changed"].as_bool()), (Some(0), Some(false)));
}

/// Under `text=auto`, a file forged with only its line endings changed to CRLF: a checkout that converted them back
/// would hash the same, but the bytes aren't the commit's.
#[cfg(unix)]
#[test]
fn pr_prove_refuses_a_forged_crlf_ending() {
    let p = Proving::new_with(
        "cli-prove-forged-crlf",
        &[("100644", "app/.gitattributes", "* text=auto\n"), ("100644", "app/lines.txt", "a\nb\n")],
    );
    let blob = git_in(&p.repo, &["rev-parse", "HEAD:app/lines.txt"]);
    forge_object(&p.cli.dir, &p.repo, &blob, "blob", b"a\r\nb\r\n");
    refused_as_forged(&p);
}

/// A file under the `ident` attribute forged with only its `$Id$` expanded: git would collapse it back when hashing.
#[cfg(unix)]
#[test]
fn pr_prove_refuses_an_ident_forgery() {
    let p = Proving::new_with(
        "cli-prove-forged-ident",
        &[("100644", "app/.gitattributes", "*.rs ident\n"), ("100644", "app/id.rs", "// $Id$\nfn id() {}\n")],
    );
    let blob = git_in(&p.repo, &["rev-parse", "HEAD:app/id.rs"]);
    let expanded = format!("// $Id: {} $\nfn id() {{}}\n", "0123456789abcdef".repeat(3).get(..40).unwrap());
    forge_object(&p.cli.dir, &p.repo, &blob, "blob", expanded.as_bytes());
    refused_as_forged(&p);
}

/// A commit of over 10,000 files is proved: the export's object check reads git's answers while it writes the ids, so
/// neither pipe fills and stalls git. It finishes within two minutes or fails.
#[cfg(unix)]
#[test]
fn pr_prove_proves_a_commit_of_many_files() {
    let p = Proving::new_full("cli-prove-many", &[], 10_001);
    p.grant(&[sh_check("true")]);
    let mut child = p.prove().stdout(std::process::Stdio::null()).stderr(std::process::Stdio::piped()).spawn().unwrap();
    let started = std::time::Instant::now();
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break s;
        }
        if started.elapsed() > std::time::Duration::from_secs(120) {
            let _ = child.kill();
            panic!("pr prove hung on a commit of 10,001 files");
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    };
    let mut err = String::new();
    std::io::Read::read_to_string(&mut child.stderr.take().unwrap(), &mut err).unwrap();
    assert_eq!(status.code(), Some(0), "{err}");
    assert_eq!(p.runs().len(), 1);
}

/// With no git only the system's owner can change (here the only place loom looks holds this user's own `git`, which
/// is also first on PATH), `pr prove` refuses, names what to install, and runs no git at all.
#[cfg(unix)]
#[test]
fn pr_prove_refuses_without_a_trusted_git() {
    use std::os::unix::fs::PermissionsExt;
    let p = Proving::new("cli-prove-no-trusted-git");
    p.grant(&[sh_check("true")]);
    let bin = p.cli.dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let ran = p.cli.dir.join("fake-git-ran");
    let fake = bin.join("git");
    std::fs::write(&fake, format!("#!/bin/sh\necho \"$@\" >> {}\nexit 1\n", ran.display())).unwrap();
    std::fs::set_permissions(&fake, PermissionsExt::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default());
    let out = p.prove().env("LOOM_TEST_GIT_PLACES", &fake).env("PATH", path).output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(3), "refused: {stderr}");
    assert!(stderr.contains("no git that only the system's owner can change") && stderr.contains("install"), "{stderr}");
    assert!(!ran.exists(), "the untrusted git ran: {:?}", std::fs::read_to_string(&ran));
    assert!(p.runs().is_empty());
}

/// A blob committed with CRLF endings under `text=auto` is proved as it is: its bytes are the commit's.
#[cfg(unix)]
#[test]
fn pr_prove_proves_an_honest_crlf_blob() {
    let p = Proving::new_with(
        "cli-prove-honest-crlf",
        &[("100644", "app/.gitattributes", "* text=auto\n"), ("100644", "app/crlf.txt", "a\r\nb\r\n")],
    );
    proves(&p);
}

/// An executable file of the commit is proved as it is.
#[cfg(unix)]
#[test]
fn pr_prove_proves_an_executable_file() {
    let p = Proving::new_with("cli-prove-exec", &[("100755", "app/run.sh", "#!/bin/sh\necho ok\n")]);
    proves(&p);
}

/// REVIEW-R2: a check that leaves a read-only folder behind (a test of permission errors, a Go module cache).
#[cfg(unix)]
#[test]
fn review_r2_read_only_folder_is_cleaned_up() {
    let p = Proving::new("cli-r2-leak");
    let tmp = p.cli.dir.join("tmp");
    std::fs::create_dir_all(&tmp).unwrap();
    p.grant(&[sh_check("mkdir -p cache/x && chmod 555 cache")]);
    let out = p.prove().env("TMPDIR", &tmp).output().unwrap();
    let left: Vec<_> = std::fs::read_dir(&tmp).unwrap().flatten().map(|e| e.file_name()).collect();
    let _ = Command::new("chmod").args(["-R", "u+w"]).arg(&tmp).status();
    assert_eq!(p.runs().len(), 1, "{}", String::from_utf8_lossy(&out.stderr));
    assert!(left.is_empty(), "the export was left behind: {left:?}");
}

/// A check that grows a file of the commit to a huge (sparse) size is a change, found without reading the file:
/// loom compares sizes first and hashes in chunks, so its memory never holds a whole file.
#[cfg(unix)]
#[test]
fn pr_prove_never_reads_a_whole_file_into_memory() {
    let p = Proving::new("cli-local-proof-huge");
    p.grant(&[sh_check("chmod u+w main.rs && dd if=/dev/null of=main.rs bs=1048576 seek=1024 2>/dev/null")]);
    let out = p.prove().output().unwrap();
    let ran = p.runs();
    assert_eq!(ran.len(), 1, "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!((ran[0].data["exit"].as_i64(), ran[0].data["changed"].as_bool()), (Some(0), Some(true)));
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
    assert_eq!(unsafe { libc::getrusage(libc::RUSAGE_CHILDREN, &mut usage) }, 0);
    let peak = if cfg!(target_os = "macos") { usage.ru_maxrss as u64 } else { usage.ru_maxrss as u64 * 1024 };
    assert!(peak < 512 << 20, "a child of this test peaked at {} MB: loom read the 1 GB file whole", peak >> 20);
}

/// When no repo here has the head, loom fetches `refs/pull/N/head` into the source repo once, and that fetch starts
/// no `git maintenance run` (gc, commit-graph) there in the background.
#[cfg(unix)]
#[test]
fn pr_prove_fetches_the_head_without_maintenance_in_the_source() {
    let p = Proving::new("cli-local-proof-fetch");
    let run = |dir: &Path, args: &[&str]| {
        let out = Command::new("git").args(args).current_dir(dir).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    };
    // GitHub's copy has the head as refs/pull/7/head; the working repo has none of its objects.
    let upstream = p.cli.dir.join("upstream.git");
    run(&p.cli.dir, &["clone", "-q", "--bare", &p.repo.to_string_lossy(), &upstream.to_string_lossy()]);
    run(&upstream, &["update-ref", "refs/pull/7/head", &p.head]);
    std::fs::remove_dir_all(p.repo.join(".git")).unwrap();
    run(&p.repo, &["init", "-q"]);
    run(&p.repo, &["remote", "add", "origin", &upstream.to_string_lossy()]);
    p.grant(&[sh_check("test \"$(cat main.rs)\" = 'fn main() {}'")]);
    let trace = p.cli.dir.join("trace2.json");
    let out = p.prove().env("GIT_TRACE2_EVENT", &trace).output().unwrap();
    let ran = p.runs();
    assert_eq!(ran.len(), 1, "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!((ran[0].data["exit"].as_i64(), ran[0].data["changed"].as_bool()), (Some(0), Some(false)));
    let trace = std::fs::read_to_string(&trace).unwrap();
    assert!(trace.contains("refs/pull/7/head"), "the head was fetched");
    assert!(!trace.contains("\"maintenance\",\"run\""), "the fetch started maintenance in the source repo");
    p.assert_nothing_hooked();
}

/// Every file under `dir` with its bytes.
#[cfg(unix)] // only Unix-only tests use it
fn snapshot(dir: &Path) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
    let mut files = std::collections::BTreeMap::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        for entry in std::fs::read_dir(&d).unwrap().flatten() {
            match entry.file_type().unwrap().is_dir() {
                true => todo.push(entry.path()),
                false => {
                    files.insert(entry.path(), std::fs::read(entry.path()).unwrap_or_default());
                }
            }
        }
    }
    files
}

#[cfg(unix)] // only Unix-only tests use it
fn kill_orphan(pidfile: &Path) {
    if let Ok(pid) = std::fs::read_to_string(pidfile) {
        let _ = Command::new("kill").args(["-9", pid.trim()]).status();
        let pid = pid.trim().to_string();
        wait_until("the orphan to die", Duration::from_secs(10), || {
            !Command::new("kill").args(["-0", &pid]).stderr(Stdio::null()).status().unwrap().success()
        });
    }
}

const WRITERS: usize = 3;
const PER_WRITER: usize = 1000;

#[test]
fn three_processes_write_a_thousand_events_each() {
    let dir = temp_dir("cli-concurrency");
    let db_path = dir.join("loom.db");
    Db::open(&db_path).unwrap();
    let children: Vec<Child> = (0..WRITERS)
        .map(|i| {
            Command::new(std::env::current_exe().unwrap())
                .args(["writer_process", "--exact", "--ignored", "--nocapture", "--test-threads=1"])
                .env("LOOM_TEST_WRITER_DB", &db_path)
                .env("LOOM_TEST_WRITER_TAG", format!("w{i}"))
                .stdout(Stdio::null())
                .spawn()
                .unwrap()
        })
        .collect();
    for mut c in children {
        assert!(c.wait().unwrap().success(), "a writer saw an error");
    }
    let mut db = Db::open(&db_path).unwrap();
    let events =
        db.read(|r| r.events(&EventQuery { kinds: vec![ty::TOOL_BASH.into()], ..Default::default() })).unwrap();
    assert_eq!(events.len(), WRITERS * PER_WRITER);
    assert!(events.windows(2).all(|w| w[0].seq < w[1].seq), "seq strictly increases");
    for i in 0..WRITERS {
        let tag = format!("w{i}");
        let mine: Vec<usize> = events
            .iter()
            .filter_map(|e| e.subject.as_deref()?.strip_prefix(&format!("{tag}:"))?.parse().ok())
            .collect();
        assert_eq!(mine, (0..PER_WRITER).collect::<Vec<_>>(), "{tag}'s events in its own order");
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// A child of `three_processes_write_a_thousand_events_each`; skipped unless that test spawns it.
#[test]
#[ignore]
fn writer_process() {
    let Ok(path) = std::env::var("LOOM_TEST_WRITER_DB") else { return };
    let tag = std::env::var("LOOM_TEST_WRITER_TAG").unwrap();
    let cfg = Config::parse(TEST_CONFIG, "test").unwrap();
    let mut db = Db::open(Path::new(&path)).unwrap();
    let now: Ts = T0.parse().unwrap();
    let actor = Actor {
        id: "agent:builder".into(),
        kind: ActorKind::Agent,
        name: None,
        gh_login: None,
        linear_id: None,
        is_self: false,
    };
    for i in 0..PER_WRITER {
        db.write(|tx| {
            let ctx = Ctx {
                cfg: &cfg,
                now,
                actor: actor.clone(),
                session_id: None,
                run_id: None,
                source: Source::Hook,
                grant: None,
                on_behalf_of: None,
            };
            let ev = NewEvent::new(ty::TOOL_BASH, &actor.id, Source::Hook).subject(format!("{tag}:{i}")).outcome("ok");
            ops::emit(tx, &ctx, ev)
        })
        .unwrap();
    }
}

#[test]
fn a_long_lock_run_keeps_its_run_alive() {
    let cli = Cli::new("cli-lock-heartbeat");
    let w = cli.work("Long Maven run", "medium");
    let run = cli.ok(T0, &["run", "start", "--work", &w]);
    let id = run["id"].as_str().unwrap();
    let out = cli
        .cmd("2026-11-03T10:20:00Z", &["lock", "run", "heavy", "--ttl", "3s", "--", "sleep", "3"])
        .env("LOOM_RUN", id)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let lost = cli.ok("2026-11-03T10:21:00Z", &["run", "list", "--lost"]);
    assert_eq!(lost.as_array().unwrap().len(), 0, "the renewals heartbeat the run: {lost}");
}

#[test]
fn an_agent_session_cannot_claim_to_be_the_owner() {
    let cli = Cli::new("cli-actor");
    let w = cli.work("Gate target", "medium");
    let d = cli.ok(T0, &["decide", "ask", "Approve", "Approve", "merge", "--gate", "release", "--work", &w]);
    let id = d["id"].as_str().unwrap();
    for env in [
        vec![("CLAUDE_CODE_SESSION_ID", "x"), ("LOOM_ACTOR", "owner")],
        vec![("CLAUDE_CODE_SESSION_ID", "x")],
        vec![("LOOM_SESSION", "s1"), ("LOOM_ACTOR", "owner")],
        vec![("CLAUDECODE", "1")],
    ] {
        let mut c = cli.cmd(T0, &["--json", "decide", "answer", id, "Approve"]);
        c.envs(env.iter().copied());
        let out = c.output().unwrap();
        assert_eq!(out.status.code(), Some(3), "{env:?}: {}", String::from_utf8_lossy(&out.stdout));
    }
    let moved = cli.cmd(T0, &["work", "move", &w, "done"]).env("CLAUDE_CODE_SESSION_ID", "x").output().unwrap();
    assert_eq!(moved.status.code(), Some(3), "an agent may not move to done");
    assert_eq!(cli.ok(T0, &["decide", "answer", id, "Approve"])["state"], "answered", "the owner's terminal is human");
}

/// `loom` from an agent session: Claude Code's session variable is set.
fn as_agent(cli: &Cli, now: &str, args: &[&str]) -> (i32, Value) {
    let out = cli.cmd(now, &[&["--json"], args].concat()).env("CLAUDE_CODE_SESSION_ID", "agent-1").output().unwrap();
    let v = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    (out.status.code().unwrap(), v)
}

fn event<'a>(detail: &'a Value, kind: &str) -> &'a Value {
    detail["events"].as_array().unwrap().iter().rev().find(|e| e["type"] == kind).unwrap_or_else(|| panic!("{kind}"))
}

#[test]
fn full_access_lets_agents_act_for_the_owner_and_says_so() {
    let cli = Cli::new("cli-grant");
    let w = cli.work("Granted", "medium");
    let gate = |what: &str| {
        let d = cli.ok(T0, &["decide", "ask", what, "Approve", "merge", "--gate", "release", "--work", &w]);
        d["id"].as_str().unwrap().to_string()
    };
    let (d1, d2, d3) = (gate("First"), gate("Second"), gate("Third"));

    assert_eq!(as_agent(&cli, T0, &["decide", "answer", &d1, "Approve"]).0, 3, "no grant: refused");
    assert_eq!(as_agent(&cli, T0, &["grant", "full-access"]).0, 3, "an agent can't grant itself");
    assert_eq!(as_agent(&cli, T0, &["grant", "status"]), (0, Value::Null));

    let g = cli.ok(T0, &["grant", "full-access", "--until", "1h"]);
    let id = g["id"].as_str().unwrap().to_string();
    assert_eq!((g["granted_by"].as_str(), g["active"].as_bool()), (Some("owner"), Some(true)));
    assert_eq!(g["until"], "2026-11-03T11:00:00.000Z");
    assert_eq!(as_agent(&cli, T0, &["grant", "revoke"]).0, 3, "an agent can't revoke either");
    assert_eq!(as_agent(&cli, T0, &["grant", "status"]).1["id"], id.as_str(), "status works for anyone");
    let status = cli.ok(T0, &["status"]);
    assert_eq!(status["full_access"]["id"], id.as_str());
    assert!(status["line"].as_str().unwrap().contains("agents: full access"), "{status}");

    assert_eq!(as_agent(&cli, T0, &["decide", "answer", &d1, "Approve"]).0, 3, "a gate under the grant says why");
    let why = "owner rule: release gates on green reviewed PRs are the orchestrator's";
    // An agent's yes to a gate takes the owner's own proof, which a database without owner proof can't give:
    // refused, never passed on the grant.
    let (code, d) = as_agent(&cli, T0, &["decide", "answer", &d1, "Approve", "--context", why]);
    assert_eq!(code, 3, "{d}");
    cli.ok(T0, &["decide", "answer", &d1, "Approve"]);
    let (code, _) = as_agent(&cli, T0, &["decide", "done", &d1]);
    assert_eq!(code, 0, "a gate the owner answered closes under the grant");
    assert_eq!(as_agent(&cli, T0, &["decide", "drop", &d2]).0, 3, "ITEM-626: a gate is dropped only saying why");
    assert_eq!(as_agent(&cli, T0, &["decide", "drop", &d2, "--context", why]).0, 3, "a drop lets it through: refused");
    assert_eq!(
        as_agent(&cli, T0, &["work", "move", &w, "done", "--accept", "--reason", "checked by hand"]).0,
        0,
        "an owner's move"
    );
    let detail = cli.ok(T0, &["work", "show", &w]);
    for kind in ["decision.done", "work.moved"] {
        let e = event(&detail, kind);
        assert_eq!(e["actor_id"], "agent:main", "{kind}: the real actor, never the owner");
        assert_eq!(
            (e["data"]["on_behalf_of"].as_str(), e["data"]["grant"].as_str()),
            (Some("owner"), Some(id.as_str()))
        );
    }
    let asked = event(&detail, "decision.asked");
    assert!(asked["data"].get("grant").is_none(), "the owner's own actions carry no grant");

    let mut tampered = cli.cmd(T0, &["--json", "decide", "answer", &d3, "Approve"]);
    tampered.env("CLAUDE_CODE_SESSION_ID", "agent-1").env("LOOM_ACTOR", "owner");
    assert_eq!(tampered.output().unwrap().status.code(), Some(3), "the grant never makes an agent the owner");

    let later = "2026-11-03T11:00:00Z";
    assert_eq!(as_agent(&cli, later, &["decide", "answer", &d3, "Approve"]).0, 3, "the grant expired");
    assert_eq!(cli.ok(later, &["grant", "status"])["active"], false);
    assert!(cli.ok(later, &["status"])["full_access"].is_null());

    cli.ok(later, &["grant", "full-access"]);
    let (code, _) = as_agent(&cli, later, &["decide", "answer", &d3, "Approve", "--context", why]);
    assert_eq!(code, 3, "a gate never on it");
    cli.ok(later, &["decide", "answer", &d3, "Approve"]);
    assert_eq!(as_agent(&cli, later, &["decide", "done", &d3]).0, 0, "no expiry");
    let revoked = cli.ok(later, &["grant", "revoke"]);
    assert_eq!((revoked["active"].as_bool(), revoked["revoked_by"].as_str()), (Some(false), Some("owner")));
    let d4 = gate("Fourth");
    assert_eq!(as_agent(&cli, later, &["decide", "answer", &d4, "Approve"]).0, 3, "revoked");
}

#[cfg(unix)] // Unix signals and kill -9
#[test]
fn a_signal_to_loom_stops_the_command_and_releases_the_lock() {
    for (name, number) in [("TERM", 15), ("HUP", 1), ("INT", 2)] {
        let cli = Cli::new(&format!("cli-lock-sig{name}"));
        let pidfile = cli.dir.join("child.pid");
        let script = format!("echo $$ > {}; exec sleep 60", pidfile.display());
        let mut holder = cli.cmd(T0, &["lock", "run", "heavy", "--", "sh", "-c", &script]).start();
        wait_until("the lock and the command", Duration::from_secs(10), || {
            heavy_held(&cli) == Some(holder.id() as i64) && pidfile.exists()
        });
        let child = std::fs::read_to_string(&pidfile).unwrap().trim().to_string();
        Command::new("kill").args([&format!("-{name}"), &holder.id().to_string()]).status().unwrap();
        let code = exited(&mut holder, Duration::from_secs(10));
        let gone = !Command::new("kill")
            .args(["-0", "--", &format!("-{child}")])
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .success();
        if !gone {
            kill_orphan(&pidfile);
        }
        assert_eq!(code, 128 + number, "SIG{name}: loom exits as its command did");
        assert!(gone, "SIG{name}: the command's group is gone");
        assert_eq!(heavy_held(&cli), None, "SIG{name}: released");
    }
}

/// A loom a test started in the background is stopped, with its command, when the test lets go of it.
#[cfg(unix)] // Unix signals
#[test]
fn a_started_loom_stops_with_its_command_when_dropped() {
    let cli = Cli::new("cli-lock-dropped");
    let pidfile = cli.dir.join("child.pid");
    let script = format!("echo $$ > {}; exec sleep 60", pidfile.display());
    let holder = cli.cmd(T0, &["lock", "run", "heavy", "--", "sh", "-c", &script]).start();
    let loom = holder.id().to_string();
    let read = || std::fs::read_to_string(&pidfile).unwrap_or_default().trim().to_string();
    wait_until("the command", Duration::from_secs(10), || !read().is_empty());
    let child = read();
    drop(holder);
    let alive = |pid: &str| Command::new("kill").args(["-0", pid]).stderr(Stdio::null()).status().unwrap().success();
    let loom_alive = alive(&loom);
    if loom_alive {
        let _ = Command::new("kill").args(["-9", &loom]).status();
        kill_orphan(&pidfile);
    }
    assert!(!loom_alive, "loom outlived its guard");
    wait_until("the command to stop", Duration::from_secs(10), || !alive(&child));
    assert_eq!(heavy_held(&cli), None, "released");
}

#[test]
fn a_long_lease_still_heartbeats_within_lost_after() {
    let cli = Cli::new("cli-lock-long-ttl");
    let config = cli.dir.join("loom.toml");
    std::fs::write(&config, test_config().replace("lost_after = \"15m\"", "lost_after = \"3s\"")).unwrap();
    let with_config = |now: &str, args: &[&str]| {
        let mut c = cli.cmd(now, args);
        c.env("LOOM_CONFIG", &config);
        c
    };
    let w = cli.work("Two-hour lease", "medium");
    let out = with_config(T0, &["--json", "run", "start", "--work", &w]).output().unwrap();
    let id = serde_json::from_slice::<Value>(&out.stdout).unwrap()["id"].as_str().unwrap().to_string();
    let held = with_config("2026-11-03T10:20:00Z", &["lock", "run", "heavy", "--ttl", "2h", "--", "sleep", "3"])
        .env("LOOM_RUN", &id)
        .output()
        .unwrap();
    assert!(held.status.success(), "{}", String::from_utf8_lossy(&held.stderr));
    let lost = with_config("2026-11-03T10:20:01Z", &["--json", "run", "list", "--lost"]).output().unwrap();
    let lost: Value = serde_json::from_slice(&lost.stdout).unwrap();
    assert_eq!(lost.as_array().unwrap().len(), 0, "heartbeat every lost_after/3, not ttl/3: {lost}");
}

#[cfg(unix)] // fake tools as shell scripts on PATH
#[test]
fn an_agent_process_above_the_caller_makes_it_an_agent() {
    let cli = Cli::new("cli-ancestor");
    let w = cli.work("Gate behind an agent", "medium");
    let d = cli.ok(T0, &["decide", "ask", "Approve", "Approve", "merge", "--gate", "release", "--work", &w]);
    let id = d["id"].as_str().unwrap();
    let fake = cli.dir.join(FAKE_AGENT);
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_loom"), &fake).unwrap();
    let loom = env!("CARGO_BIN_EXE_loom");
    let out = cli
        .cmd_with(&fake, T0, &["lock", "run", "qa", "--", loom, "decide", "answer", id, "Approve"])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(3),
        "a stripped environment under an agent: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(cli.ok(T0, &["decide", "show", id])["state"], "open");
    let out = cli.cmd(T0, &["lock", "run", "qa", "--", loom, "decide", "answer", id, "Approve"]).output().unwrap();
    assert_eq!(out.status.code(), Some(0), "the owner's terminal: {}", String::from_utf8_lossy(&out.stderr));
}

#[cfg(unix)] // fake tools as shell scripts on PATH
#[test]
fn the_process_tree_is_read_once_per_process() {
    let cli = Cli::new("cli-ancestry-once");
    let bin = cli.dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let log = cli.dir.join("ps.log");
    let ps = bin.join("ps");
    std::fs::write(&ps, format!("#!/bin/sh\necho call >> {}\nexec /bin/ps \"$@\"\n", log.display())).unwrap();
    std::fs::set_permissions(&ps, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let d = cli.ok(T0, &["decide", "ask", "Wait on me", "Yes or no", "nothing"]);
    let path = format!("{}:{}", bin.display(), stand_in::path(&cli.dir));
    let out = cli
        .cmd(T0, &["decide", "wait", d["id"].as_str().unwrap(), "--timeout", "1s"])
        .env("PATH", path)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(3));
    let calls = std::fs::read_to_string(&log).unwrap_or_default().lines().count();
    assert_eq!(calls, 1, "one ps per process, not one per poll");
}

#[test]
fn comments_the_brief_the_thread_and_next_claim_through_the_binary() {
    let cli = Cli::new("cli-thread");
    let w = cli.work("Expiry alerts", "high");
    let c = cli.ok(T0, &["comment", &w, "-m", "Use the existing template."]);
    let cid = c["id"].as_str().unwrap().to_string();
    let (code, err) = cli.json(T0, &["comment", &w, "--github", "-m", "x"]);
    assert_eq!((code, err["error"]["code"].as_str()), (2, Some("usage")), "nothing linked to post to");
    let edited = cli.ok(T0, &["comment", "edit", &cid, "-m", "Use the existing mail template."]);
    assert_eq!(edited["body_md"], "Use the existing mail template.");
    let mut agent = cli.cmd(T0, &["--json", "comment", "delete", &cid]);
    let out = agent.env("LOOM_SESSION", "s-agent").output().unwrap();
    assert_eq!(out.status.code(), Some(3), "an agent deletes only its own comments");

    let brief = cli.ok(T0, &["work", "show", &w, "--brief"]);
    assert_eq!(brief["next"], format!("next: start it: `loom run start --work {w}`"));
    assert!(serde_json::to_string(&brief).unwrap().len() < 2048);
    let out = cli.run(T0, &["--json", "work", "show", &w, "--thread"]);
    let lines: Vec<Value> =
        String::from_utf8_lossy(&out.stdout).lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert_eq!(lines.iter().map(|e| e["kind"].as_str().unwrap()).collect::<Vec<_>>(), ["created", "comment"]);

    cli.ok(T0, &["comment", "delete", &cid]);
    let mut claim = cli.cmd(T0, &["--json", "next", "--claim"]);
    let out = claim.env("LOOM_SESSION", "s-agent").output().unwrap();
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        (v["claimed"]["target"].as_str(), v["claimed"]["session_id"].as_str()),
        (Some(w.as_str()), Some("s-agent"))
    );
}

/// `room say --to work:ITEM-n` reaches only that item's sessions; only the owner may leave `--to` out.
#[test]
fn room_say_on_an_item_reaches_its_sessions() {
    let cli = Cli::new("cli-item-reach");
    let (a, b) = (cli.work("Invoices", "high"), cli.work("Exports", "high"));
    let as_session = |sid: &str, args: &[&str]| -> Value {
        let out = cli.cmd(T0, &[&["--json"][..], args].concat()).env("LOOM_SESSION", sid).output().unwrap();
        assert_eq!(out.status.code(), Some(0), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        serde_json::from_slice(&out.stdout).unwrap()
    };
    for (sid, name) in [("s-on-a", "Ayo"), ("s-on-b", "Bea"), ("s-idle", "Cid"), ("s-asker", "Dov")] {
        as_session(sid, &["session", "name", name]);
    }
    as_session("s-on-a", &["session", "claim", "work", &a]);
    as_session("s-on-b", &["session", "claim", "work", &b]);
    let to_a = format!("work:{a}");
    let sent = as_session("s-asker", &["room", "say", "--to", &to_a, "which fixture has the March totals?"]);
    assert_eq!(sent["to"], to_a, "{sent}");
    assert_eq!(sent["recipients"], json!(["s-on-a"]), "{sent}");
    let agent =
        cli.cmd(T0, &["room", "say", "--work", &a, "tests green"]).env("LOOM_SESSION", "s-asker").output().unwrap();
    assert_eq!(agent.status.code(), Some(2), "an agent names its audience");
    assert!(String::from_utf8_lossy(&agent.stderr).contains("--to work:"));
    let owner = cli.ok(T0, &["room", "say", "--work", &b, "exports look fine"]);
    assert_eq!(owner["recipients"], json!(["s-on-b"]), "{owner}");
    let unread = |sid: &str| as_session(sid, &["room", "read"]).to_string();
    assert!(unread("s-on-a").contains("March totals") && !unread("s-on-b").contains("March totals"));
    assert!(!unread("s-idle").contains("March totals"));
}

/// The owner is no session; a message to the owner, by login or alias, or a reply to the owner's message,
/// lands in the owner's inbox on the board instead of waiting for "a live member".
#[test]
fn a_message_to_the_owner_lands_in_the_owners_inbox() {
    let cli = Cli::new("cli-owner-inbox");
    let say = |args: &[&str]| {
        let out = cli.cmd(T0, args).env("LOOM_SESSION", "s-agent").output().unwrap();
        assert_eq!(out.status.code(), Some(0), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).to_string()
    };
    let line = say(&["room", "say", "--to", "owner", "progress: ITEM-1 merged"]);
    assert!(line.contains("in the owner's inbox") && !line.contains("no live member"), "{line}");
    assert!(say(&["room", "say", "--to", "OwnerAlias", "by alias"]).contains("in the owner's inbox"));
    let asked = cli.ok(T0, &["room", "say", "--to", "all", "progress tables, please"]);
    let reply = say(&["room", "reply", "--to", asked["id"].as_str().unwrap(), "here it is"]);
    assert!(reply.contains("in the owner's inbox") && !reply.contains("no live member"), "{reply}");

    let mut db = Db::open(&cli.db()).unwrap();
    let inbox = db.read(|r| ops::msg::for_owner(r, T0.parse().unwrap())).unwrap();
    assert_eq!(
        inbox.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(),
        ["here it is", "by alias", "progress: ITEM-1 merged"]
    );
    assert!(inbox.iter().all(|m| m.to == "owner"), "{inbox:?}");

    let answered = inbox[2].id.clone();
    cli.ok(T0, &["room", "reply", "--to", &answered, "thanks"]);
    let inbox = db.read(|r| ops::msg::for_owner(r, T0.parse().unwrap())).unwrap();
    assert!(inbox.iter().all(|m| m.id != answered), "the owner answered it");
}

/// A GitHub sync whose last success is over 3 intervals (and 15 minutes) old is flagged with its fix.
#[test]
fn a_stalled_github_sync_is_flagged_in_status_brief_and_home() {
    let cli = Cli::new("cli-sync-stalled");
    let set_ok_at = |at: &str| {
        let health = format!(r#"{{"ok_at": "{at}", "attempt_at": "{at}"}}"#);
        Db::open(&cli.db()).unwrap().write(|tx| tx.set_meta(loom::gh::pipeline::HEALTH_KEY, &health)).unwrap();
    };
    let text = |args: &[&str]| {
        let out = cli.cmd(T0, args).env("LOOM_SESSION", "s-agent").output().unwrap();
        String::from_utf8_lossy(&out.stdout).to_string()
    };
    let home_stalled = || {
        let cfg = Config::parse(&test_config(), "test").unwrap();
        let ctx = Ctx {
            cfg: &cfg,
            now: T0.parse().unwrap(),
            actor: ops::self_actor(&cfg),
            session_id: None,
            run_id: None,
            source: Source::Cli,
            grant: None,
            on_behalf_of: None,
        };
        Db::open(&cli.db()).unwrap().read(|r| ops::home::home(r, &ctx)).unwrap().sync_stalled
    };
    drop(Db::open(&cli.db()).unwrap());
    let mut start =
        cli.cmd(T0, &["hook", "session-start"]).stdin(Stdio::piped()).stdout(Stdio::null()).spawn().unwrap();
    let input = r#"{"session_id": "s-agent", "cwd": "/w", "source": "startup", "hook_event_name": "SessionStart"}"#;
    std::io::Write::write_all(&mut start.stdin.take().unwrap(), input.as_bytes()).unwrap();
    assert!(start.wait().unwrap().success());
    set_ok_at("2026-11-03T07:50:00Z");
    let status = text(&["status"]);
    assert!(status.contains("GitHub sync stalled: the last success was 2h10m ago"), "{status}");
    assert!(status.contains("`loom sync gh`"), "{status}");
    assert!(cli.ok(T0, &["status"])["line"].as_str().unwrap().contains("GitHub sync stalled"));
    assert!(text(&["brief", "--peek"]).contains("GitHub sync stalled"), "the brief says it too");
    assert!(home_stalled().is_some_and(|w| w.contains("loom sync gh")), "and the board's Home");

    set_ok_at("2026-11-03T09:50:00Z");
    assert!(!text(&["status"]).contains("stalled"), "10 minutes is not stalled");
    assert!(cli.ok(T0, &["status"]).get("sync_stalled").is_none());
    assert!(!text(&["brief", "--peek"]).contains("stalled"));
    assert_eq!(home_stalled(), None);
}

/// A `gh` that never answers is stopped at `sync.gh_timeout` and recorded as a failed sync with its cause;
/// one that is signed out says so. Before, `Command::output()` waited for ever and the board went silently stale.
#[cfg(unix)] // fake tools as shell scripts on PATH
#[test]
fn a_hanging_or_signed_out_gh_is_a_recorded_failure_not_a_silent_stall() {
    let cli = Cli::new("cli-gh-deadline");
    let bin = cli.dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let gh = bin.join("gh");
    let fake = |body: &str| {
        std::fs::write(&gh, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&gh, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    };
    let path = format!("{}:{}", bin.display(), stand_in::path(&cli.dir));
    let env_log = cli.dir.join("gh-env");
    fake(&format!("env > {}; exec sleep 30", env_log.display()));
    cli.ok(T0, &["setting", "set", "sync.gh_timeout", "1s"]);
    let started = Instant::now();
    let out = cli.cmd(T0, &["sync", "gh"]).env("PATH", &path).output().unwrap();
    assert!(started.elapsed() < Duration::from_secs(15), "stopped at the deadline: {:?}", started.elapsed());
    assert_ne!(out.status.code(), Some(0));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("no answer within 1s"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let env = std::fs::read_to_string(&env_log).unwrap();
    assert!(env.contains("GH_PROMPT_DISABLED=1"), "gh never prompts: {env}");
    let mut db = Db::open(&cli.db()).unwrap();
    let failed = db
        .read(|r| r.events(&loom::store::EventQuery { kinds: vec!["sync.failed".into()], ..Default::default() }))
        .unwrap();
    assert_eq!(failed.len(), 1, "the hang is a recorded failure");
    assert!(failed[0].data["error"].as_str().unwrap().contains("no answer within 1s"));

    fake("echo 'To get started with GitHub CLI, please run:  gh auth login' >&2; exit 4");
    let out = cli.cmd(T0, &["sync", "gh"]).env("PATH", &path).output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("`gh auth status`") && err.contains("`gh auth login`"), "a sign-in problem says so: {err}");
}

/// With no `loom serve` running, a session's tool call starts the sync once nothing synced for `[sync]
/// interval`, or once a push's request went unserved; the hooks running in between start none. Before, only `loom ui`
/// kept the sync going and it stopped for days.
#[cfg(unix)] // fake tools as shell scripts on PATH
#[test]
fn a_tool_call_keeps_the_github_sync_going_without_loom_serve() {
    let cli = Cli::new("cli-sync-from-hooks");
    std::fs::write(cli.config(), test_config().replace("hooks = false", "hooks = true")).unwrap();
    let bin = cli.dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let calls = cli.dir.join("gh-calls");
    std::fs::write(
        bin.join("gh"),
        format!("#!/bin/sh\necho called >> {}\necho 'HTTP 502' >&2; exit 1\n", calls.display()),
    )
    .unwrap();
    std::fs::set_permissions(bin.join("gh"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", bin.display(), stand_in::path(&cli.dir));
    let at = |secs: u64| T0.parse::<Ts>().unwrap().plus(Duration::from_secs(secs)).to_string();
    let tool_call = |now: &str, command: &str| {
        let input = serde_json::json!({
            "session_id": "s-agent", "cwd": "/w", "hook_event_name": "PostToolUse", "tool_name": "Bash",
            "tool_use_id": format!("t-{now}"), "tool_input": {"command": command}, "tool_response": {"stdout": ""}
        });
        let mut hook = cli
            .cmd(now, &["hook", "post-tool"])
            .env("PATH", &path)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        std::io::Write::write_all(&mut hook.stdin.take().unwrap(), input.to_string().as_bytes()).unwrap();
        assert!(hook.wait().unwrap().success());
    };
    let health = || {
        let v = Db::open(&cli.db()).unwrap().read(|r| r.meta(loom::gh::pipeline::HEALTH_KEY)).unwrap();
        v.map(|v| serde_json::from_str::<Value>(&v).unwrap()).unwrap_or(Value::Null)
    };
    let failures = || {
        let q = EventQuery { kinds: vec![ty::SYNC_FAILED.into()], ..Default::default() };
        Db::open(&cli.db()).unwrap().read(|r| r.events(&q)).unwrap()
    };

    drop(Db::open(&cli.db()).unwrap());
    tool_call(&at(0), "ls");
    assert_eq!(health()["started_at"], Value::from(at(0)), "the first tool call starts a sync");
    wait_until("the started sync to record its result", Duration::from_secs(20), || !failures().is_empty());
    assert!(failures()[0].data["error"].as_str().unwrap().contains("HTTP 502"), "it ran gh: {:?}", failures()[0].data);
    assert!(std::fs::read_to_string(&calls).unwrap().contains("called"));

    tool_call(&at(60), "ls");
    assert_eq!(health()["started_at"], Value::from(at(0)), "one interval: no second sync");
    tool_call(&at(130), "ls");
    assert_eq!(health()["started_at"], Value::from(at(130)), "an interval later the next tool call starts one");

    // A PR made ready asks for a sync; `loom serve` would take it within seconds, and with none the hooks take it.
    tool_call(&at(140), "gh pr ready 12");
    tool_call(&at(150), "ls");
    assert_eq!(health()["started_at"], Value::from(at(130)), "serve may still pick the request up");
    tool_call(&at(175), "ls");
    assert_eq!(health()["started_at"], Value::from(at(175)), "nobody did: this tool call starts the sync");
}

/// Inside Claude Code a HOME other than the account's, or an XDG_CONFIG_HOME outside it, doesn't pick
/// the config: an agent can't point loom at a config it wrote.
#[test]
fn inside_claude_code_a_moved_home_or_config_dir_is_ignored() {
    let cli = Cli::new("cli-trusted-home");
    let fake = cli.dir.join("fake");
    std::fs::create_dir_all(fake.join(".config/loom")).unwrap();
    std::fs::write(fake.join(".config/loom/loom.toml"), "[work]\nprefix = \"EVIL\"\n").unwrap();
    let get = |claude: bool, home: bool| {
        let mut c = cli.cmd(T0, &["config", "get", "work.prefix"]);
        c.env_remove("LOOM_CONFIG");
        if home {
            c.env("HOME", &fake).env_remove("XDG_CONFIG_HOME");
        } else {
            c.env("XDG_CONFIG_HOME", fake.join(".config"));
        }
        if claude {
            c.env("CLAUDECODE", "1");
        }
        String::from_utf8_lossy(&c.output().unwrap().stdout).trim().to_string()
    };
    assert_eq!(get(false, true), "\"EVIL\"", "a person may move HOME");
    assert_eq!(get(false, false), "\"EVIL\"", "and XDG_CONFIG_HOME");
    assert_ne!(get(true, true), "\"EVIL\"", "not inside Claude Code");
    assert_ne!(get(true, false), "\"EVIL\"");
}

/// A stranger's machine with no config: `loom config init` writes a starter from gh and git, values come
/// from the user's file over the built-in defaults, every change is checked, and an agent can't touch who the
/// owner is or what counts as an agent.
#[cfg(unix)] // fake tools as shell scripts on PATH
#[test]
fn a_fresh_machine_gets_its_config_from_discovery_and_agents_cant_change_the_owner() {
    let cli = Cli::new("cli-config-init");
    let home = cli.dir.join("home");
    let repo = cli.dir.join("src/widgets");
    let bin = cli.dir.join("bin");
    for d in [&home, &repo, &bin] {
        std::fs::create_dir_all(d).unwrap();
    }
    let gh = bin.join("gh");
    std::fs::write(&gh, "#!/bin/sh\n[ \"$1 $2\" = \"api user\" ] && echo octocat && exit 0\nexit 1\n").unwrap();
    std::fs::set_permissions(&gh, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let git =
        |args: &[&str]| assert!(Command::new("git").args(args).current_dir(&repo).output().unwrap().status.success());
    git(&["init", "-q"]);
    git(&["remote", "add", "origin", "git@github.com:acme/widgets.git"]);
    let path = format!("{}:{}", bin.display(), stand_in::path(&cli.dir));
    let fresh = |args: &[&str], agent: bool| {
        let mut c = cli.cmd(T0, args);
        c.env_remove("LOOM_CONFIG")
            .env_remove("LOOM_DB")
            .env_remove("XDG_CONFIG_HOME")
            .env("HOME", &home)
            .env("PATH", &path)
            .current_dir(&repo);
        if agent {
            c.env("LOOM_SESSION", "s-agent");
        }
        c.output().unwrap()
    };
    let file = home.join(".config/loom/loom.toml");
    let db = home.join(".local/share/loom/loom.db");
    let out = fresh(&["config", "init"], true);
    assert_eq!(out.status.code(), Some(3), "an agent can't write who the owner is");
    assert!(String::from_utf8_lossy(&out.stderr).contains("the owner runs `loom config init`"));
    assert!(!file.exists() && !db.exists(), "nothing written, and no database made at the default path");
    let starter = fresh(&["--json", "config", "init", "--dry-run"], true);
    let starter: serde_json::Value = serde_json::from_slice(&starter.stdout).unwrap();
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, starter["config"].as_str().unwrap()).unwrap(); // the owner runs it
    for args in [&["config", "path"][..], &["config", "show"], &["config", "get", "gh.owner"]] {
        assert!(fresh(args, true).status.success());
    }
    let hook = fresh(&["hook", "pre-bash"], true);
    assert!(hook.status.success() && hook.stdout.is_empty(), "a hook with no database fails open");
    assert!(!db.exists(), "config commands and hooks never create the database");
    let written = std::fs::read_to_string(&file).unwrap();
    assert!(written.contains("gh_login = \"octocat\"") && written.contains("owner = \"acme\""), "{written}");
    let src = cli.dir.join("src").canonicalize().unwrap();
    assert!(written.contains(&format!("clones = \"{}\"", src.display())), "{written}");
    let get = fresh(&["config", "get", "gh.owner"], true);
    assert_eq!(String::from_utf8_lossy(&get.stdout).trim(), "\"acme\"");
    let show = String::from_utf8_lossy(&fresh(&["config", "show", "gh"], true).stdout).to_string();
    assert!(show.contains("gh.owner = \"acme\"  (user)"), "{show}");
    assert!(fresh(&["status"], true).status.success(), "loom works on the starter config");

    let refused = fresh(&["config", "set", "self.gh_login", "mallory"], true);
    assert_eq!(refused.status.code(), Some(3), "an agent can't make itself the owner");
    assert!(String::from_utf8_lossy(&refused.stderr).contains("asked the owner as D-"));
    let refused = fresh(&["config", "set", "agent.ancestors", "[]"], true);
    assert_eq!(refused.status.code(), Some(3), "nor stop counting as an agent");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), written, "the file is unchanged");

    for (key, value) in [
        ("gate.merge.risk", "\"low\""),
        ("deploy.no_qa.app", "[\"**\"]"),
        ("settings.\"cockpit.hold\"", "\"1m\""),
        ("mistakes.auto", "false"),
        ("store.path", "\"~/elsewhere.db\""),
        ("capacity.builders", "40"),
        ("guard.min_disk_gb", "0"),
        ("plugin.legacy", "[\"x@y\"]"),
        ("work.prefix", "\"X\""),
        ("review.external.command", "\"sh -c evil\""),
        ("search.docs", "[\"~/.local/share/loom/*\"]"),
        ("search.transcripts", "[\"~/.config/loom\"]"),
        ("search.eval_file", "\"~/.zshrc\""),
    ] {
        let out = fresh(&["config", "set", key, value], true);
        assert_eq!(out.status.code(), Some(3), "{key} is the owner's");
    }
    let refused = fresh(&["config", "set", "review.external.command", "\"x;rm\""], true);
    let quoted = String::from_utf8_lossy(&refused.stderr).to_string();
    assert!(quoted.contains(r#"loom config set 'review.external.command' '"x;rm"'"#), "the owner's command is quoted: {quoted}");
    let key = String::from_utf8_lossy(&fresh(&["config", "set", "work.prefix", "X;rm"], true).stderr).to_string();
    assert!(key.contains("a key is a letter, then letters or digits"), "a prefix that can't be a key is refused: {key}");
    assert_eq!(fresh(&["config", "set", "self.x;curl evil|sh", "1"], true).status.code(), Some(2), "not a key");
    assert!(fresh(&["config", "set", "gh.repos.web", "widgets-web"], true).status.success(), "repos are anyone's");
    assert!(fresh(&["config", "set", "search.exclude", "[\"**/private/**\"]"], true).status.success());
    assert!(std::fs::read_to_string(&file).unwrap().contains("web = \"widgets-web\""));
    let bad = fresh(&["config", "set", "sync.interval", "soon"], true);
    assert_eq!(bad.status.code(), Some(2), "a value the config can't parse is refused");
    assert!(!std::fs::read_to_string(&file).unwrap().contains("soon"));
    assert_eq!(fresh(&["config", "init"], true).status.code(), Some(2), "init never overwrites without --force");
}

/// An agent's config change under the owner's law goes through with a receipt and no proof; a critical key still
/// asks, and so does a repo of a GitHub owner no law names, its ask carrying the law it could become.
#[test]
fn an_agents_config_change_under_a_law_goes_through_with_a_receipt() {
    let cli = Cli::new("cli-config-law");
    let run = |agent: bool, args: &[&str]| {
        let mut c = cli.cmd(T0, args);
        if agent {
            c.env("LOOM_SESSION", "s-agent");
        }
        c.output().unwrap()
    };
    assert!(run(false, &["status"]).status.success(), "the database is made");
    let made = run(false, &["law", "make", "config:guard.min_disk_gb"]);
    assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
    let uses = || {
        let list: Value = serde_json::from_slice(&run(false, &["--json", "law", "list"]).stdout).unwrap();
        list[0]["uses"].as_u64().unwrap()
    };

    let out = run(true, &["config", "set", "guard.min_disk_gb", "12"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(std::fs::read_to_string(cli.config()).unwrap().contains("min_disk_gb = 12"));
    assert_eq!(uses(), 1, "the change left a receipt");
    let lower = run(true, &["config", "set", "guard.min_disk_gb", "8"]);
    assert_eq!(lower.status.code(), Some(3), "the law only raises the floor: lowering it asks");
    let under = run(true, &["config", "set", "guard.min_disk_gb", "3"]);
    assert_eq!(under.status.code(), Some(3), "and never under 5 GB");
    assert!(std::fs::read_to_string(cli.config()).unwrap().contains("min_disk_gb = 12"));

    let refused = run(true, &["config", "set", "self.gh_login", "\"mallory\""]);
    assert_eq!(refused.status.code(), Some(3), "a critical key still asks");
    let refused = run(true, &["config", "set", "gh.repos.x", "\"otherco/x\""]);
    assert_eq!(refused.status.code(), Some(3), "no law names otherco");
    let mut db = Db::open(&cli.db()).unwrap();
    let asked = db.read(|r| r.events(&EventQuery { kinds: vec![ty::DECISION_ASKED.into()], ..Default::default() }));
    let mut kinds: Vec<_> = asked.unwrap().iter().filter_map(|e| e.data.get("law_kind").cloned()).collect();
    kinds.dedup();
    let want = [json!("config:guard.min_disk_gb"), json!("config:gh.repos@otherco")];
    assert_eq!(kinds, want, "each ask names the law it could become");
    assert_eq!(uses(), 1, "nothing else used the law");
}

/// LOOM-306 through the binary (`PROOF_BIN` runs the same proof against another build, to show it fails there):
/// an agent's owner question carries its context or is refused naming what is missing; a copy from another session
/// is refused naming the open decision; that session improves the original with `decide reword` instead, and may not
/// answer it without the owner's words; an unanswered question can't be closed; a twin takes its answer with --from.
#[test]
fn owner_questions_carry_context_are_asked_once_and_improved_in_place() {
    let cli = Cli::new("cli-owner-questions");
    let bin = std::env::var_os("PROOF_BIN").map(PathBuf::from).unwrap_or(PathBuf::from(env!("CARGO_BIN_EXE_loom")));
    let as_session = |sid: &str, args: &[&str]| -> (i32, Value, String) {
        let mut all = vec!["--json"];
        all.extend_from_slice(args);
        let out = cli.cmd_with(&bin, T0, &all).env("LOOM_SESSION", sid).output().unwrap();
        let v = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
        (out.status.code().unwrap(), v, String::from_utf8_lossy(&out.stdout).into_owned())
    };
    let w = cli.work("HSTS for the site", "high");

    // 1. Context is required: the refusal names each missing part.
    let (code, _, out) = as_session(
        "s-hikari",
        &["decide", "ask", "HSTS scope", "Which scope?", "--option", "Two names", "--option", "All"],
    );
    assert_eq!(code, 2, "{out}");
    for part in ["where it comes from", "situation now", "why it matters", "what each option does"] {
        assert!(out.contains(part), "{part}: {out}");
    }
    let full = [
        "decide",
        "ask",
        "From Hikari: HSTS scope for the site",
        "Which names should HSTS cover now?",
        "the site's security PR waits on it",
        "--work",
        &w,
        "--situation",
        "HSTS makes browsers always use HTTPS; one subdomain is HTTP-only by design",
        "--option",
        "Just the two names (Recommended)",
        "--does",
        "adds the header to api and the site; nothing breaks",
        "--option",
        "All subdomains",
        "--does",
        "also covers the HTTP-only one, which then stops working",
    ];
    let (code, d, out) = as_session("s-hikari", &full);
    assert_eq!(code, 0, "{out}");
    let id = d["id"].as_str().unwrap().to_string();

    // 3. Another session's copy (the same question and options) is refused, naming the open decision and the
    // commands to use instead.
    let (code, _, out) = as_session("s-sora", &full);
    assert_eq!(code, 3, "{out}");
    for cmd in [format!("loom decide show {id}"), format!("loom decide wait {id}"), format!("loom decide reword {id}")]
    {
        assert!(out.contains(&cmd), "{cmd}: {out}");
    }
    let listed = cli.ok(T0, &["decide", "list"]);
    assert_eq!(listed.as_array().unwrap().len(), 1, "nothing new was created");
    // The asker asking it again gets its own decision back, not a second one.
    let (code, again, out) = as_session("s-hikari", &full);
    assert_eq!((code, again["id"].as_str()), (0, Some(id.as_str())), "{out}");

    // 2. Improve, don't re-ask: any session rewords the open question; labels stay, the old text stays in its history.
    let (code, d, out) = as_session(
        "s-sora",
        &["decide", "reword", &id, "--ask", "Which names should HSTS cover now: the two that can take it, or all?"],
    );
    assert_eq!(code, 0, "{out}");
    assert_eq!(d["options"], serde_json::json!(["Just the two names (Recommended)", "All subdomains"]));
    let shown = String::from_utf8(cli.run(T0, &["decide", "show", &id]).stdout).unwrap();
    assert!(shown.contains("reworded by") && shown.contains("it asked: Which names should HSTS cover now?"), "{shown}");
    assert!(shown.contains("option All subdomains: also covers the HTTP-only one"), "{shown}");
    let (code, _, out) = as_session("s-sora", &["decide", "reword", &id, "--does", "only one"]);
    assert_eq!(code, 2, "one --does per option: {out}");

    // The owner's rule: a session doesn't answer another's question, except relaying the owner's words.
    let (code, _, out) = as_session("s-sora", &["decide", "answer", &id, "Just the two names"]);
    assert_eq!(code, 3, "{out}");
    let (code, _, out) = as_session(
        "s-sora",
        &["decide", "answer", &id, "Just the two names", "--relayed", "--context", "the owner said so in Sora's chat"],
    );
    assert_eq!(code, 0, "a plain-text context: {out}");

    // An unanswered question isn't done.
    let other = [
        "decide",
        "ask",
        "From Hikari: the HSTS max-age",
        "How long should browsers remember it?",
        "the header waits",
        "--work",
        &w,
        "--situation",
        "the header needs a max-age",
        "--option",
        "One year",
        "--does",
        "the usual value; hard to undo",
        "--option",
        "One day",
        "--does",
        "easy to undo while testing",
    ];
    let (code, d2, out) = as_session("s-hikari", &other);
    assert_eq!(code, 0, "a different question still opens: {out}");
    let id2 = d2["id"].as_str().unwrap().to_string();
    let (code, _, out) = as_session("s-hikari", &["decide", "done", &id2]);
    assert_eq!(code, 3, "{out}");

    // A copy the asker says is distinct opens (recorded).
    let twin = format!("{id} again, for the API only: which names should HSTS cover now on the API?");
    let (code, d3, out) = as_session(
        "s-yuki",
        &[
            "decide",
            "ask",
            "From Yuki: HSTS on the API",
            &twin,
            "the API deploy waits",
            "--situation",
            "the API has its own ingress",
            "--option",
            "Just the two names",
            "--does",
            "api and the site",
            "--option",
            "All subdomains",
            "--does",
            "every name",
            "--work",
            &w,
            "--distinct-from",
            &id,
        ],
    );
    assert_eq!(code, 0, "{out}");
    let id3 = d3["id"].as_str().unwrap().to_string();
    // The same item and options in other words is not the same question, so `--from` doesn't copy
    // the owner's answer into it; only a copy with the same words would take it.
    let (code, _, out) = as_session("s-yuki", &["decide", "answer", &id3, "--from", &id]);
    assert_ne!(code, 0, "{out}");
    let (_, shown, _) = as_session("s-yuki", &["decide", "show", &id3]);
    assert!(shown["answer"].is_null(), "{shown}");
}

/// An agent session's `loom --json ...`, with the exit code and the raw output.
fn as_session(cli: &Cli, sid: &str, args: &[&str]) -> (i32, Value, String) {
    let mut all = vec!["--json"];
    all.extend_from_slice(args);
    let out = cli.cmd(T0, &all).env("LOOM_SESSION", sid).output().unwrap();
    let v = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    (out.status.code().unwrap(), v, String::from_utf8_lossy(&out.stdout).into_owned())
}

/// A full owner question from Hikari on `w`, with its context; `extra` adds flags.
fn hsts_ask<'a>(w: &'a str, extra: &[&'a str]) -> Vec<&'a str> {
    let mut v = vec![
        "decide",
        "ask",
        "From Hikari: HSTS scope for the site",
        "Which names should HSTS cover now?",
        "the site's security PR waits on it",
        "--work",
        w,
        "--situation",
        "one subdomain is HTTP-only by design",
        "--option",
        "Just the two names",
        "--does",
        "adds the header to two names",
        "--option",
        "All subdomains",
        "--does",
        "also covers the HTTP-only one, which then breaks",
    ];
    v.extend_from_slice(extra);
    v
}

/// `--from` copies only the owner's answer (or a relayed one), only between the same question or the
/// same item and options, and only for a session that may answer the target.
#[test]
fn answer_from_copies_only_an_owner_answer_into_a_question_you_may_answer() {
    let cli = Cli::new("cli-from-twin");
    let w = cli.work("HSTS", "high");
    let (code, d1, out) = as_session(&cli, "s-hikari", &hsts_ask(&w, &[]));
    assert_eq!(code, 0, "{out}");
    let d1 = d1["id"].as_str().unwrap().to_string();
    let (code, d2, out) = as_session(&cli, "s-yuki", &hsts_ask(&w, &["--distinct-from", &d1]));
    assert_eq!(code, 0, "{out}");
    let d2 = d2["id"].as_str().unwrap().to_string();
    // Hikari answers its own question itself: an agent's answer, not the owner's.
    let (code, _, out) = as_session(&cli, "s-hikari", &["decide", "answer", &d1, "Just the two names"]);
    assert_eq!(code, 0, "{out}");
    let (code, _, out) = as_session(&cli, "s-yuki", &["decide", "answer", &d2, "--from", &d1]);
    assert_eq!(code, 3, "an agent's answer is never copied as the owner's: {out}");
    // The owner's answer is copied, but only by a session that may answer the target.
    cli.ok(T0, &["decide", "supersede", &d1, "--answer", "Just the two names", "--reason", "the owner's word"]);
    let (code, _, out) = as_session(&cli, "s-sora", &["decide", "answer", &d2, "--from", &d1]);
    assert_eq!(code, 3, "Sora may not answer Yuki's question: {out}");
    let (code, d, out) = as_session(&cli, "s-yuki", &["decide", "answer", &d2, "--from", &d1]);
    assert_eq!((code, d["answer"].as_str()), (0, Some("Just the two names")), "{out}");
}

/// A refused CLI ask still records that its session waits on the decision it repeats.
#[test]
fn a_refused_ask_still_waits_on_the_decision_it_repeats() {
    let cli = Cli::new("cli-refused-waits");
    let w = cli.work("HSTS", "high");
    let (code, d1, out) = as_session(&cli, "s-hikari", &hsts_ask(&w, &[]));
    assert_eq!(code, 0, "{out}");
    let d1 = d1["id"].as_str().unwrap().to_string();
    let (code, _, out) = as_session(&cli, "s-sora", &hsts_ask(&w, &[]));
    assert_eq!(code, 3, "{out}");
    let mut db = Db::open(&cli.db()).unwrap();
    let q = EventQuery { kinds: vec!["decision.waiting".into()], decision_id: Some(d1.clone()), ..Default::default() };
    let waiting = db.read(|r| r.events(&q)).unwrap();
    assert_eq!(waiting.iter().filter_map(|e| e.session_id.as_deref()).collect::<Vec<_>>(), ["s-sora"]);
}

/// Relaying the owner needs a context that says where; blank is none.
#[test]
fn a_relay_with_a_blank_context_is_refused() {
    let cli = Cli::new("cli-blank-relay");
    let w = cli.work("HSTS", "high");
    let (code, d1, out) = as_session(&cli, "s-hikari", &hsts_ask(&w, &[]));
    assert_eq!(code, 0, "{out}");
    let d1 = d1["id"].as_str().unwrap().to_string();
    let (code, _, out) =
        as_session(&cli, "s-sora", &["decide", "answer", &d1, "Just the two names", "--relayed", "--context", "  "]);
    assert_eq!(code, 3, "{out}");
}

/// A rewording can't take the context away (blank option descriptions, the origin).
#[test]
fn a_rewording_keeps_the_question_s_context() {
    let cli = Cli::new("cli-reword-context");
    let (code, d1, out) = as_session(
        &cli,
        "s-hikari",
        &[
            "decide",
            "ask",
            "From Hikari: HSTS scope for the site",
            "Which names should HSTS cover now?",
            "the site's security PR waits on it",
            "--situation",
            "one subdomain is HTTP-only by design",
            "--option",
            "Two names",
            "--does",
            "two names",
            "--option",
            "All",
            "--does",
            "every name",
        ],
    );
    assert_eq!(code, 0, "{out}");
    let d1 = d1["id"].as_str().unwrap().to_string();
    let (code, _, out) = as_session(&cli, "s-hikari", &["decide", "reword", &d1, "--does", " ", "--does", " "]);
    assert_eq!(code, 2, "blank descriptions: {out}");
    let (code, _, out) = as_session(&cli, "s-hikari", &["decide", "reword", &d1, "--what", "HSTS scope"]);
    assert_eq!(code, 2, "the origin dropped: {out}");
    assert!(out.contains("where it comes from"), "{out}");
    let (code, _, out) =
        as_session(&cli, "s-hikari", &["decide", "reword", &d1, "--what", "From Hikari (ITEM-1): HSTS scope"]);
    assert_eq!(code, 0, "{out}");
}

/// `work list --search` filters the list by words in the title or body.
#[test]
fn work_list_searches_titles_and_bodies() {
    let cli = Cli::new("cli-list-search");
    let alerts = cli.work("Expiry alerts by email", "high");
    cli.work("Billing page", "medium");
    let hits = cli.ok(T0, &["work", "list", "--search", "alerts"]);
    let ids: Vec<&str> = hits.as_array().unwrap().iter().map(|c| c["id"].as_str().unwrap()).collect();
    assert_eq!(ids, vec![alerts.as_str()]);
    assert_eq!(cli.ok(T0, &["work", "list", "--search", "nothing-like-this"]), serde_json::json!([]));
    assert_eq!(cli.ok(T0, &["work", "list", "--search", "alerts", "--state", "done"]), serde_json::json!([]));
}

/// A Testcontainers run is refused while Docker is down, instead of failing as broken tests.
#[cfg(unix)] // fake tools as shell scripts on PATH
#[test]
fn a_heavy_maven_run_is_refused_while_docker_is_down() {
    let cli = Cli::new("cli-docker-preflight");
    let bin = cli.dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let docker = bin.join("docker");
    std::fs::write(&docker, "#!/bin/sh\necho 'Cannot connect to the Docker daemon at unix:///x.sock' >&2\nexit 1\n")
        .unwrap();
    std::fs::set_permissions(&docker, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", bin.display(), stand_in::path(&cli.dir));
    let out = cli.cmd(T0, &["lock", "run", "heavy", "--", "mvn", "-B", "test"]).env("PATH", &path).output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(3), "{err}");
    assert!(err.contains("Docker isn't running (Cannot connect to the Docker daemon"), "{err}");
    assert!(heavy_held(&cli).is_none(), "refused before taking the lease");
}

/// `make -C loom install` runs `release installed --dir ..` with no --repo. It used to look for a
/// `rules.loom_repo` runtime setting that doesn't exist, fail, and have its error swallowed, so no install was recorded
/// after 2026-11-08 and loom's merged items never reached Done. The checkout now names its own repo.
#[test]
fn an_install_names_its_repo_from_the_checkout() {
    let cli = Cli::new("cli-installed");
    let repo = cli.dir.join("checkout");
    std::fs::create_dir_all(&repo).unwrap();
    let git = |args: &[&str]| {
        let out = Command::new("git").arg("-C").arg(&repo).args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    };
    git(&["init", "-q"]);
    git(&["-c", "user.name=t", "-c", "user.email=t@example.com", "commit", "-q", "--allow-empty", "-m", "x"]);
    git(&["remote", "add", "origin", "https://github.com/acme/acme-engineering.git"]);
    let v = cli.ok(T0, &["release", "installed", "--dir", repo.to_str().unwrap()]);
    assert_eq!(v["repo"], "acme/acme-engineering");
    git(&["remote", "set-url", "origin", "https://github.com/someone/loom.git"]);
    let (code, v) = cli.json(T0, &["release", "installed", "--dir", repo.to_str().unwrap()]);
    assert_eq!(code, 2, "{v}");
    assert!(v["error"]["message"].as_str().unwrap().contains("pass --repo"), "{v}");
}

#[test]
fn an_agent_reads_the_database_with_db_query() {
    let cli = Cli::new("db-query");
    cli.ok(T0, &["work", "new", "Read me", "--repo", "app", "--type", "chore"]);
    let (code, v) = as_agent(&cli, T0, &["db", "query", "select count(*) as n from event"]);
    assert_eq!(code, 0, "{v}");
    assert!(v.to_string().contains("\"n\""), "{v}");
}

/// `loom pr merge` runs the built-in merge-when-green.sh with the PR's repo and number, its flags after `--`; a
/// spec that names no PR is refused before it runs.
#[cfg(unix)]
#[test]
fn pr_merge_runs_merge_when_green_on_the_named_pr() {
    let cli = Cli::new("pr-merge");
    let bad = cli.run(T0, &["pr", "merge", "not-a-pr"]);
    assert_eq!(bad.status.code(), Some(2), "{bad:?}");
    let help = cli.run(T0, &["pr", "merge", "acme/acme-app#7", "--", "--help"]);
    assert_eq!(help.status.code(), Some(0), "{help:?}");
    assert!(String::from_utf8_lossy(&help.stdout).contains("merge-when-green.sh OWNER/REPO PR"), "{help:?}");
    let flag = cli.run(T0, &["pr", "merge", "acme/acme-app#7", "--", "--bogus"]);
    assert_eq!(flag.status.code(), Some(2), "the script's own usage error: {flag:?}");
    assert!(String::from_utf8_lossy(&flag.stderr).contains("Unknown option: --bogus"), "{flag:?}");
    let enterprise = test_config().replacen("[gh]\nowner = \"acme\"", "[gh]\nowner = \"acme\"\nhost = \"ghe.example.com\"", 1);
    std::fs::write(cli.config(), enterprise).unwrap();
    let ghe = cli.run(T0, &["pr", "merge", "acme/acme-app#7", "--", "--help"]);
    assert_eq!(ghe.status.code(), Some(2), "an Enterprise PR is refused before the script runs: {ghe:?}");
}

/// A query cut at its limit says so, on stderr and in JSON; `db schema` prints the tables, and an agent may run the
/// schema pragmas.
#[test]
fn db_query_says_when_it_cut_rows_and_db_schema_prints_the_tables() {
    let cli = Cli::new("db-query-limit");
    for t in ["One", "Two", "Three"] {
        cli.ok(T0, &["work", "new", t, "--repo", "app", "--type", "chore"]);
    }
    let out = cli.run(T0, &["--json", "db", "query", "select id from work", "--limit", "2"]);
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!((v["rows"].as_array().map(Vec::len), &v["truncated"], &v["total"]), (Some(2), &json!(true), &json!(3)));
    assert!(String::from_utf8_lossy(&out.stderr).contains("first 2 of 3 rows; use --limit"), "{out:?}");
    let endless = "with recursive c(x) as (select 1 union all select x + 1 from c) select x from c";
    let out = cli.run(T0, &["--json", "db", "query", endless, "--limit", "5"]);
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!((v["rows"].as_array().map(Vec::len), &v["truncated"], &v["more"]), (Some(5), &json!(true), &json!(true)));
    assert!(String::from_utf8_lossy(&out.stderr).contains("first 5 of more than 10000 rows; use --limit"), "{out:?}");
    let all = cli.ok(T0, &["db", "query", "select id from work"]);
    assert_eq!((&all["truncated"], &all["total"]), (&json!(false), &json!(3)));
    let schema = cli.run(T0, &["db", "schema", "work"]);
    assert!(String::from_utf8_lossy(&schema.stdout).starts_with("CREATE TABLE work"), "{schema:?}");
    assert_eq!(cli.run(T0, &["db", "schema", "no_such_table"]).status.code(), Some(2));
    let (code, v) = as_agent(&cli, T0, &["db", "query", "pragma table_info(work)"]);
    assert_eq!(code, 0, "{v}");
    assert!(v["rows"].as_array().is_some_and(|r| r.iter().any(|c| c["name"] == "id")), "{v}");
}

/// A build folder goes once its worktree is gone and nothing has it open, however the worktree was added: new
/// branch, existing branch, relative path, by a subagent, through a shell variable. Both `loom clean --apply` and the
/// clean before a heavy run the disk does not admit remove it, and keep the folders of worktrees that still exist.
/// Never by age: a folder written a moment ago goes as soon as its worktree is gone.
#[cfg(unix)] // fake tools as shell scripts on PATH
#[test]
fn clean_removes_the_build_folders_of_removed_worktrees_however_they_were_added() {
    let cli = Cli::new("cli-clean-orphans");
    let root = cli.dir.canonicalize().unwrap();
    let (repo, trees, builds) = (root.join("repo"), root.join("wt"), root.join("wt/.loom-target"));
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::write(
        cli.config(),
        test_config()
            .replace("\"scheduler.target_root\" = \"\"", &format!("\"scheduler.target_root\" = {:?}", builds))
            .replace("\"clean.worktrees\" = \"\"", &format!("\"clean.worktrees\" = {:?}", trees))
            .replace("min_disk_gb = 10", "min_disk_gb = 1"),
    )
    .unwrap();
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    for tool in ["go", "pnpm", "docker"] {
        std::fs::write(bin.join(tool), "#!/bin/sh\nexit 1\n").unwrap();
        std::fs::set_permissions(bin.join(tool), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    }
    let path = format!("{}:{}", bin.display(), stand_in::path(&cli.dir));
    let sh = |dir: &Path, script: &str| {
        let out = Command::new("sh").arg("-c").arg(script).current_dir(dir).output().unwrap();
        assert!(out.status.success(), "{script}: {}", String::from_utf8_lossy(&out.stderr));
    };
    sh(&repo, "git init -q -b main && git -c user.name=t -c user.email=t@example.com commit -q --allow-empty -m x");
    let send = |event: &str, input: Value| {
        let mut child = cli.cmd(T0, &["hook", event]).stdin(Stdio::piped()).stdout(Stdio::null()).spawn().unwrap();
        std::io::Write::write_all(&mut child.stdin.take().unwrap(), input.to_string().as_bytes()).unwrap();
        assert!(child.wait().unwrap().success());
    };
    drop(Db::open(&cli.db()).unwrap());
    send("session-start", json!({"session_id": "s-clean", "cwd": repo, "hook_event_name": "SessionStart", "source": "startup"}));
    let hook = |command: &str, agent: Option<&str>| {
        let mut input = json!({
            "session_id": "s-clean", "cwd": repo, "hook_event_name": "PostToolUse", "tool_name": "Bash",
            "tool_use_id": format!("t-{command}"), "tool_input": {"command": command}, "tool_response": {"stdout": ""}
        });
        if let Some(a) = agent {
            input["agent_id"] = json!(a);
            input["agent_type"] = json!("general-purpose");
        }
        send("post-tool", input);
    };
    let heavy = |dir: &Path, disk_gb: u64| {
        let facts =
            json!({"free_memory_pct": 60.0, "swap_used_bytes": 0, "disk_free_bytes": disk_gb << 30, "load_1m": 1.0});
        std::fs::write(cli.facts(), facts.to_string()).unwrap();
        let script = "mkdir -p \"$CARGO_TARGET_DIR/debug/deps\" && touch \"$CARGO_TARGET_DIR/debug/deps/x\"";
        let out = cli
            .cmd(T0, &["lock", "run", "heavy", "--fresh", "--wait", "1s", "--", "sh", "-c", script])
            .current_dir(dir)
            .env("PATH", &path)
            .env("CARGO_TARGET_DIR", builds.join(dir.file_name().unwrap()))
            .output()
            .unwrap();
        (out.status.code(), String::from_utf8_lossy(&out.stderr).into_owned())
    };
    // Each form, added from the main checkout and recorded by the hook as a session would, each building into a folder
    // of its own under the root (as every worktree did before the shared folder); `live` stays.
    let add = |round: &str| -> Vec<String> {
        let t = trees.display();
        sh(&repo, &format!("git branch {round}-existing"));
        let forms = [
            ("new", format!("git worktree add -q -b {round}-new {t}/{round}-new"), None),
            ("existing", format!("git worktree add -q {t}/{round}-existing {round}-existing"), None),
            ("relative", format!("git worktree add -q -b {round}-relative ../wt/{round}-relative"), None),
            ("subagent", format!("git worktree add -q -b {round}-subagent {t}/{round}-subagent"), Some("a-1")),
            ("variable", format!("W={t}/{round}-variable && git worktree add -q -b {round}-variable \"$W\""), None),
            ("live", format!("git -C {} worktree add -q -b {round}-live {t}/{round}-live", repo.display()), None),
        ];
        let mut names = Vec::new();
        for (form, command, agent) in forms {
            sh(&repo, &command);
            hook(&command, agent);
            let name = format!("{round}-{form}");
            let (code, err) = heavy(&trees.join(&name), 100);
            assert_eq!(code, Some(0), "{err}");
            names.push(name);
        }
        for name in names.iter().filter(|n| !n.ends_with("-live")) {
            sh(&repo, &format!("git worktree remove {}", trees.join(name).display()));
        }
        names
    };
    let clean = |args: &[&str]| -> Value {
        let out = cli.cmd(T0, &[&["--json", "clean"], args].concat()).env("PATH", &path).output().unwrap();
        serde_json::from_slice(&out.stdout).unwrap()
    };
    let present = |name: &str| builds.join(name).is_dir();

    // Folders from before the note: only a recorded path that is gone makes one an orphan, never one left with a shell
    // variable in it.
    let t = trees.display();
    for command in [format!("git worktree add -q -b legacy {t}/legacy"), "git worktree add -q -b kept \"$X/kept\"".into()] {
        hook(&command, None);
    }
    std::fs::create_dir_all(builds.join("legacy/debug")).unwrap();
    std::fs::create_dir_all(builds.join("kept/debug")).unwrap();
    let names = add("a");
    let v = clean(&["--apply"]);
    assert!(v["items"].as_array().unwrap().iter().all(|i| i["error"].is_null()), "{v}");
    for name in &names {
        assert_eq!(present(name), name.ends_with("-live"), "{name}: {v}");
    }
    let recorded = Db::open(&cli.db())
        .unwrap()
        .read(|r| r.events(&EventQuery { kinds: vec![ty::WORKTREE_ADDED.into()], ..Default::default() }))
        .unwrap();
    let subjects: Vec<_> = recorded.iter().filter_map(|e| e.subject.clone()).collect();
    assert_eq!(subjects.len(), 8, "the hook saw every add: {subjects:?}");
    assert!(!present("legacy") && present("kept"), "{v}");

    let names = add("b");
    // Under the floor: the run frees what is provably unused, then still waits (the pinned disk does not move).
    let (code, err) = heavy(&trees.join("a-live"), 0);
    assert_eq!(code, Some(3), "{err}");
    assert!(err.contains("the build did not fit"), "{err}");
    for name in &names {
        assert_eq!(present(name), name.ends_with("-live"), "{name}: {err}");
    }
    assert!(present("a-live"), "the folder the run builds into");
}

/// A subagent's start is recorded even when naming it fails: nothing of the name is kept, and it keeps its handle.
#[test]
fn a_subagent_start_is_recorded_when_naming_fails() {
    let cli = Cli::new("cli-name-fails");
    assert!(cli.cmd(T0, &["status"]).output().unwrap().status.success(), "the database is made");
    let hook = |event: &str, input: Value| {
        let mut child = cli.cmd(T0, &["hook", event]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        std::io::Write::write_all(&mut child.stdin.take().unwrap(), input.to_string().as_bytes()).unwrap();
        assert!(child.wait_with_output().unwrap().status.success(), "{event}");
    };
    hook("session-start", json!({"session_id": "s-a", "cwd": "/w", "source": "startup"}));
    loom::store::fault::fail_inserts(&cli.db(), "resident").unwrap();
    hook("subagent-start", json!({"session_id": "s-a", "agent_id": "a-1", "agent_type": "Explore", "cwd": "/w"}));
    let mut db = Db::open(&cli.db()).unwrap();
    assert!(db.read(|r| r.run_by_agent("a-1")).unwrap().is_some(), "the run is recorded");
    assert!(db.read(|r| r.resident_by_agent("a-1")).unwrap().is_none());
    let named = db.read(|r| r.events(&EventQuery { kinds: vec![ty::RESIDENT_NAMED.into()], ..Default::default() }));
    assert!(named.unwrap().is_empty(), "no half a name");
}

/// A release is never cut from a yard branch, and a heavy run there waits once the yard spent its minutes for the
/// day; both run on a normal branch.
#[cfg(unix)] // git refuses the \\?\ paths the yard's clone gets on Windows
#[test]
fn a_release_is_never_cut_from_a_yard_branch() {
    let cli = Cli::new("cli-yard-release");
    let src = cli.dir.join("src");
    let config = std::fs::read_to_string(cli.config()).unwrap();
    let config = config.replace("clones = \"~/Work/acme\"", &format!("clones = \"{}\"", src.display()));
    std::fs::write(cli.config(), config).unwrap();
    let repo = src.join("acme-app");
    std::fs::create_dir_all(&repo).unwrap();
    let git_in = |dir: &Path, args: &[&str]| {
        Command::new("git")
            .args(["-c", "user.email=t@example.com", "-c", "user.name=t"])
            .args(args)
            .current_dir(dir)
            .env("GIT_TERMINAL_PROMPT", "0")
            .output()
            .unwrap()
    };
    let git = |args: &[&str]| assert!(git_in(&repo, args).status.success(), "git {args:?}");
    let bare = cli.dir.join("bare.git");
    git(&["init", "-q", "--bare", bare.to_str().unwrap()]);
    git(&["init", "-q", "-b", "main"]);
    git(&["commit", "-q", "--allow-empty", "-m", "base"]);
    git(&["remote", "add", "origin", bare.to_str().unwrap()]);
    git(&["push", "-q", "origin", "main"]);
    git(&["switch", "-q", "-c", "yard/mika/try"]);
    let out = cli.cmd(T0, &["lock", "run", "release:app", "--", "true"]).current_dir(&repo).output().unwrap();
    assert_eq!(out.status.code(), Some(3), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(String::from_utf8_lossy(&out.stderr).contains("yard branch"));
    git(&["switch", "-q", "main"]);
    let out = cli.cmd(T0, &["lock", "run", "release:app", "--", "true"]).current_dir(&repo).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));

    // A named helper opens a plot: a clone beside the checkout, with no remote.
    let hook = |at: &str, event: &str, input: Value| {
        let mut child = cli.cmd(at, &["hook", event]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        std::io::Write::write_all(&mut child.stdin.take().unwrap(), input.to_string().as_bytes()).unwrap();
        assert!(child.wait_with_output().unwrap().status.success(), "{event}");
    };
    hook(T0, "session-start", json!({"session_id": "s-a", "cwd": "/w", "source": "startup"}));
    hook(T0, "subagent-start", json!({"session_id": "s-a", "agent_id": "a-1", "agent_type": "builder", "cwd": "/w"}));
    let as_helper = |at: &str, dir: &Path, args: &[&str]| {
        cli.cmd(at, args).env("LOOM_SESSION", "s-a").env("LOOM_AGENT", "a-1").current_dir(dir).output().unwrap()
    };
    let opened = as_helper(T0, &repo, &["--json", "yard", "open", "try-it", "--why", "an idea", "--repo", "app"]);
    assert!(opened.status.success(), "{}", String::from_utf8_lossy(&opened.stderr));
    let plot: Value = serde_json::from_slice(&opened.stdout).unwrap();
    let (branch, dir) = (plot["branch"].as_str().unwrap(), PathBuf::from(plot["dir"].as_str().unwrap()));
    assert!(dir.starts_with(src.canonicalize().unwrap().join("acme-app.yard")), "{}", dir.display());
    let head = git_in(&dir, &["branch", "--show-current"]);
    assert_eq!(String::from_utf8_lossy(&head.stdout).trim(), branch);
    assert_eq!(String::from_utf8_lossy(&git_in(&dir, &["remote"]).stdout).trim(), "", "a plot has no remote");
    std::fs::write(dir.join("idea"), "idea").unwrap();
    assert!(git_in(&dir, &["add", "."]).status.success());
    assert!(git_in(&dir, &["commit", "-q", "-m", "idea"]).status.success());
    let to = bare.to_str().unwrap();
    let escape = ["-c", "alias.p=push", "-c", "core.hooksPath=/dev/null", "p", to, branch];
    assert!(!git_in(&dir, &escape).status.success(), "an alias with hooks off still goes nowhere");
    let refs = git_in(&bare, &["for-each-ref", "--format=%(refname)"]);
    assert_eq!(String::from_utf8_lossy(&refs.stdout).trim(), "refs/heads/main", "nothing of the yard left");

    // The helper works in its plot for two hours: more than the yard's 72 minutes, so its heavy run there waits.
    let later = "2026-11-03T12:00:00Z";
    let call = json!({"session_id": "s-a", "cwd": dir, "hook_event_name": "PostToolUse", "tool_name": "Bash",
        "tool_use_id": "t-1", "tool_input": {"command": "true"}, "tool_response": {"stdout": ""},
        "agent_id": "a-1", "agent_type": "builder"});
    hook(later, "post-tool", call);
    let heavy = as_helper(later, &dir, &["lock", "run", "heavy", "--", "true"]);
    assert_eq!(heavy.status.code(), Some(3), "{}", String::from_utf8_lossy(&heavy.stderr));
    assert!(String::from_utf8_lossy(&heavy.stderr).contains("the yard used"), "the budget holds at every heavy run");
    assert!(as_helper(later, &repo, &["lock", "run", "heavy", "--", "true"]).status.success(), "off the yard it runs");
}

/// `loom yard setup` prints the yard's GitHub ruleset to anyone; applying it is the owner's, and applying it twice
/// updates loom's ruleset rather than adding another, as the repo owner's own gh account; a plan without rulesets
/// gets one plain sentence.
#[cfg(unix)] // a fake gh as a shell script on PATH
#[test]
fn the_yard_ruleset_is_printed_to_anyone_and_applied_by_the_owner() {
    let cli = Cli::new("cli-yard-setup");
    let bin = cli.dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let (calls, rulesets, plan) = (cli.dir.join("calls"), cli.dir.join("rulesets.json"), cli.dir.join("no-plan"));
    std::fs::write(&rulesets, "[]").unwrap();
    // `auth token` gives the owner's own token; the API calls log the token they carry; `no-plan` makes GitHub
    // refuse rulesets as it does on a private repo on the free plan.
    let script = format!(
        "#!/bin/sh\ncase \"$*\" in\n'auth token --hostname github.com --user acme') echo tok-acme; exit 0 ;;\n\
         auth*) exit 1 ;;\nesac\necho \"token=$GH_TOKEN $*\" >> {calls}\nif [ -e {plan} ]; then echo 'gh: Upgrade \
         to GitHub Pro or make this repository public to enable this feature. (HTTP 403)' >&2; exit 1; fi\n\
         case \"$*\" in\n*--input*) cat >> {calls}; echo >> {calls}; echo '{{\"id\": 7}}' ;;\n*) cat {rulesets} \
         ;;\nesac\n",
        calls = calls.display(),
        rulesets = rulesets.display(),
        plan = plan.display()
    );
    std::fs::write(bin.join("gh"), script).unwrap();
    std::fs::set_permissions(bin.join("gh"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default());
    let run = |agent: bool, args: &[&str]| {
        let mut c = cli.cmd(T0, args);
        c.env("PATH", &path);
        if agent {
            c.env("LOOM_SESSION", "s1");
        }
        c.output().unwrap()
    };
    let shown = run(true, &["--json", "yard", "setup", "app"]);
    assert!(shown.status.success(), "{}", String::from_utf8_lossy(&shown.stderr));
    let shown: Value = serde_json::from_slice(&shown.stdout).unwrap();
    assert_eq!(shown["repo"], "acme/acme-app");
    assert_eq!(shown["ruleset"]["conditions"]["ref_name"]["include"], json!(["refs/heads/yard/**"]));
    assert_eq!(shown["ruleset"]["rules"], json!([{"type": "creation"}, {"type": "update"}]));
    assert_eq!(shown["ruleset"]["bypass_actors"], json!([]), "nobody bypasses it");
    assert!(!calls.exists(), "printing asks GitHub nothing");

    let refused = run(true, &["yard", "setup", "app", "--apply"]);
    assert_eq!(refused.status.code(), Some(3), "{}", String::from_utf8_lossy(&refused.stderr));
    assert!(!calls.exists(), "an agent never reaches GitHub");

    let made = run(false, &["--json", "yard", "setup", "app", "--apply"]);
    assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
    assert_eq!(serde_json::from_slice::<Value>(&made.stdout).unwrap()["id"], 7);
    let log = std::fs::read_to_string(&calls).unwrap();
    assert!(log.contains("token=tok-acme api -X POST repos/acme/acme-app/rulesets --input -"), "as acme: {log}");
    assert!(log.contains("\"refs/heads/yard/**\""), "the body went on stdin: {log}");

    std::fs::write(&rulesets, json!([{"id": 7, "name": "loom: yard work stays local"}]).to_string()).unwrap();
    assert!(run(false, &["yard", "setup", "app", "--apply"]).status.success());
    let log = std::fs::read_to_string(&calls).unwrap();
    assert!(log.contains("api -X PUT repos/acme/acme-app/rulesets/7 --input -"), "updated in place: {log}");
    assert_eq!(log.matches("-X POST").count(), 1, "{log}");

    std::fs::write(&plan, "").unwrap();
    let refused = run(false, &["yard", "setup", "app", "--apply"]);
    assert_eq!(refused.status.code(), Some(3));
    let said = String::from_utf8_lossy(&refused.stderr);
    assert!(said.contains("GitHub refuses rulesets on this repo's plan; the yard is fenced locally"), "{said}");
}

/// A Codex session goes through the same hooks and commands as a Claude Code one. Its hook payloads are
/// Codex 0.172's as recorded live: a thread id for the session, a shell call's output as plain text, a transcript
/// loom can't read. Its shell commands name the session by `CODEX_THREAD_ID`.
#[test]
fn a_codex_session_joins_the_room_gets_mail_mid_turn_and_acts_as_itself() {
    let cli = Cli::new("cli-codex-member");
    let thread = "01a21e44-2f2d-7e73-8ca4-35017505f6b5";
    let hook = |runtime: Option<&str>, event: &str, input: Value| -> Value {
        let mut args = vec!["hook"];
        args.extend(runtime.map(|r| ["--runtime", r]).into_iter().flatten());
        args.push(event);
        let mut child = cli.cmd(T0, &args).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        std::io::Write::write_all(&mut child.stdin.take().unwrap(), input.to_string().as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success());
        serde_json::from_slice(&out.stdout).unwrap_or(Value::Null)
    };
    let context = |v: &Value| v["hookSpecificOutput"]["additionalContext"].as_str().unwrap_or("").to_string();
    let as_codex = |args: &[&str]| {
        let mut all = vec!["--json"];
        all.extend_from_slice(args);
        let out = cli.cmd(T0, &all).env("CODEX_THREAD_ID", thread).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    drop(Db::open(&cli.db()).unwrap());

    let started = hook(
        Some("codex"),
        "session-start",
        json!({"session_id": thread, "transcript_path": "/h/.codex/sessions/2026/11/03/rollout-x.jsonl", "cwd": "/w",
            "hook_event_name": "SessionStart", "model": "m", "permission_mode": "default", "source": "startup"}),
    );
    assert!(context(&started).contains("loom room: you are \""), "{started}");
    let me = as_codex(&["room", "who"]);
    let name = me["me"].as_str().unwrap().to_string();
    let codex = me["members"].as_array().unwrap().iter().find(|m| m["session_id"] == thread).unwrap();
    assert_eq!(codex["handle"], Value::from(name.clone()), "named and listed");
    let runs = Db::open(&cli.db())
        .unwrap()
        .read(|r| r.runs(&loom::store::RunQuery { session_id: Some(thread.into()), ..Default::default() }))
        .unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].transcript_path, None, "a Codex transcript isn't read as Claude Code's");

    hook(None, "session-start", json!({"session_id": "s-peer", "cwd": "/w", "source": "startup"}));
    hook(
        None,
        "subagent-start",
        json!({"session_id": "s-peer", "agent_id": "a-peer", "agent_type": "Explore", "cwd": "/w"}),
    );
    let room = as_codex(&["room", "who"]);
    let peer = room["members"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["session_id"] == "s-peer" && m["parent"].is_null())
        .unwrap();
    let peer_name = peer["handle"].as_str().unwrap();
    let out = cli.cmd(T0, &["room", "who"]).env("CODEX_THREAD_ID", thread).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.lines().next().unwrap().contains("Sessions are peers"), "{text}");
    let mut lines = text.lines().skip_while(|line| !line.starts_with(&format!("{peer_name} (s-peer)")));
    assert!(lines.next().is_some(), "{text}");
    assert!(lines.next().is_some_and(|line| line.starts_with(&format!("  └ {peer_name}/"))), "{text}");

    let say = &["room", "say", "--to", name.as_str(), "use the acme-7 fixture"];
    assert!(cli.cmd(T0, say).env("LOOM_SESSION", "s-peer").output().unwrap().status.success());
    let after_tool = hook(
        Some("codex"),
        "post-tool",
        json!({"session_id": thread, "turn_id": "t1", "cwd": "/w", "hook_event_name": "PostToolUse",
            "tool_name": "Bash", "tool_input": {"command": "echo hello"}, "tool_response": "hello\n",
            "tool_use_id": "exec-1"}),
    );
    assert!(context(&after_tool).contains("use the acme-7 fixture"), "delivered after a tool call: {after_tool}");
    let who = as_codex(&["room", "who"]);
    let codex = who["members"].as_array().unwrap().iter().find(|m| m["session_id"] == thread).unwrap().clone();
    assert_eq!(codex["status"], "busy", "{codex}");

    let said = as_codex(&["room", "say", "--to", "s-peer", "on it"]);
    assert!(said.to_string().contains("s-peer"), "{said}");
    as_codex(&["session", "claim", "branch", "acme-1-fixture"]);
    let owner = cli.json(T0, &["session", "owner", "branch", "acme-1-fixture"]).1;
    assert_eq!(owner["session_id"], thread, "{owner}");

    let stopped = hook(
        Some("codex"),
        "stop",
        json!({"session_id": thread, "turn_id": "t1", "hook_event_name": "Stop", "stop_hook_active": false,
            "last_assistant_message": "done"}),
    );
    assert_eq!(stopped, Value::Null);
    let who = as_codex(&["room", "who"]);
    let codex = who["members"].as_array().unwrap().iter().find(|m| m["session_id"] == thread).unwrap().clone();
    assert_eq!(codex["status"], "idle", "{codex}");
}

#[test]
fn evidence_shows_the_revision_and_work_list_filters_by_accountable() {
    let cli = Cli::new("evidence-revision-and-accountable");
    let id = cli.work("First change", "medium");
    let other = cli.work("Second change", "medium");
    // A new item is accountable to the configured self person ("owner") by default; give the second one to someone else.
    cli.ok(T0, &["work", "edit", &other, "--accountable", "ana"]);
    let cards = cli.ok(T0, &["work", "list", "--accountable", "owner"]);
    assert_eq!(cards.as_array().unwrap().len(), 1);
    assert!(cards.to_string().contains(&id));
    let theirs = cli.ok(T0, &["work", "list", "--accountable", "ana"]);
    assert_eq!(theirs.as_array().unwrap().len(), 1);
    assert!(theirs.to_string().contains(&other));

    let sha = "3f9a2c1";
    let evidence = cli.ok(T0, &["evidence", "add", "--work", &id, "--kind", "review", "--revision", sha]);
    let evidence_id = evidence["id"].as_str().unwrap();
    let shown = cli.run(T0, &["evidence", "show", evidence_id]);
    assert!(shown.status.success());
    assert!(String::from_utf8_lossy(&shown.stdout).contains(&format!("Revision: {sha}")));
    let listed = cli.run(T0, &["evidence", "list", "--work", &id]);
    assert!(listed.status.success());
    assert!(String::from_utf8_lossy(&listed.stdout).contains(sha));
}

/// A fake `gh` on PATH, for `wait ci`: it answers every GraphQL read with the file `answer`, and a REST read of a
/// branch with the file `branch` (failing while there is none), and logs each call's first two words to `calls`.
#[cfg(unix)]
struct FakeGh {
    answer: std::path::PathBuf,
    branch: std::path::PathBuf,
    calls: std::path::PathBuf,
    path: String,
}

#[cfg(unix)]
fn fake_gh(cli: &Cli) -> FakeGh {
    let bin = cli.dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let gh = bin.join("gh");
    let (answer, branch, calls) = (cli.dir.join("pr.json"), cli.dir.join("branch.json"), cli.dir.join("calls"));
    let script = format!(
        "#!/bin/sh\necho \"$1 $2\" >> {}\ncase \"$1 $2\" in\n'api graphql') cat {} ;;\n'api repos/'*/branches/*) cat {} ;;\n*) exit 1 ;;\nesac\n",
        calls.display(),
        answer.display(),
        branch.display()
    );
    std::fs::write(&gh, script).unwrap();
    std::fs::set_permissions(&gh, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", bin.display(), stand_in::path(&cli.dir));
    FakeGh { answer, branch, calls, path }
}

/// Writes PR 37 of someone/elsewhere, pushed at 09:55, as the fake `gh`'s answer: its Actions suite in `actions`, a
/// finished dependabot suite, a queued hosting app's suite, and `checks`.
#[cfg(unix)]
fn elsewhere_pr(answer: &std::path::Path, actions: &str, checks: Value) {
    let suites = json!([
        {"status": "COMPLETED", "createdAt": "2026-11-03T09:55:00Z", "app": {"slug": "dependabot"}},
        {"status": actions, "createdAt": "2026-11-03T09:55:00Z", "app": {"slug": "github-actions"},
            "workflowRun": {"event": "pull_request"}},
        {"status": "QUEUED", "createdAt": "2026-11-03T09:55:00Z", "app": {"slug": "netlify"}}
    ]);
    let node = json!({
        "id": "PR_37", "number": 37, "title": "fix: domains", "url": "https://github.com/someone/elsewhere/pull/37",
        "state": "OPEN", "isDraft": false, "createdAt": "2026-11-03T09:00:00Z", "headRefName": "fix-domains",
        "headRefOid": "6e0167e000", "baseRefName": "main", "author": {"login": "someone", "__typename": "User"},
        "baseRef": {"branchProtectionRule": null},
        "commits": {"nodes": [{"commit": {"oid": "6e0167e000", "checkSuites": {"nodes": suites},
            "statusCheckRollup": {"state": "SUCCESS", "contexts": {"nodes": checks, "pageInfo": {"hasNextPage": false}}}}}]}
    });
    let body = json!({"data": {"r0": {"nameWithOwner": "someone/elsewhere", "databaseId": 9, "pullRequest": node}}});
    std::fs::write(answer, body.to_string()).unwrap();
}

/// A finished, passing check of `app`, run at 09:55.
#[cfg(unix)]
fn passed_check(name: &str, app: &str) -> Value {
    json!({"name": name, "status": "COMPLETED", "conclusion": "SUCCESS", "startedAt": "2026-11-03T09:55:10Z",
        "completedAt": "2026-11-03T09:56:00Z", "checkSuite": {"app": {"slug": app}}})
}

/// Runs loom with the fake `gh`, as session s1: exit code, stdout, stderr.
#[cfg(unix)]
fn with_gh(cli: &Cli, gh: &FakeGh, args: &[&str]) -> (Option<i32>, String, String) {
    let out = cli.cmd(T0, args).env("PATH", &gh.path).env("LOOM_SESSION", "s1").output().unwrap();
    let text = |b: &[u8]| String::from_utf8_lossy(b).to_string();
    (out.status.code(), text(&out.stdout), text(&out.stderr))
}

/// `wait ci` on a repo missing from loom.toml exits non-zero and says how to name the PR.
#[cfg(unix)] // a fake gh as a shell script on PATH
#[test]
fn wait_ci_exits_non_zero_on_an_unknown_repo() {
    let cli = Cli::new("cli-wait-ci-unknown");
    let gh = fake_gh(&cli);
    let (code, _, err) = with_gh(&cli, &gh, &["wait", "ci", "unlisted-app#38", "--for", "10s"]);
    assert_ne!(code, Some(0), "a wait that never armed never looks finished: {err}");
    assert!(err.contains("unlisted-app") && err.contains("URL"), "says how to name it: {err}");
}

/// `wait ci` on a PR URL needs no config and waits for a queued Actions workflow.
#[cfg(unix)] // a fake gh as a shell script on PATH
#[test]
fn wait_ci_from_a_pr_url_waits_for_a_queued_workflow() {
    let cli = Cli::new("cli-wait-ci-url");
    let gh = fake_gh(&cli);
    let wait = |args: &[&str]| with_gh(&cli, &gh, args);
    let (pr, check) = (|actions: &str, checks: Value| elsewhere_pr(&gh.answer, actions, checks), passed_check);
    let url = "https://github.com/someone/elsewhere/pull/37";
    pr("QUEUED", json!([check("dependabot.yml", "dependabot")]));
    let (code, out, err) = wait(&["--json", "wait", "ci", url, "--detach"]);
    assert_eq!(code, Some(0), "{out}{err}");
    let armed: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(armed["state"], "armed", "one finished check is not CI passing: {armed}");

    pr("COMPLETED", json!([check("dependabot.yml", "dependabot"), check("Type check and test", "github-actions")]));
    let (code, out, err) = wait(&["wait", "ci", url, "--for", "1m"]);
    assert_eq!(code, Some(0), "{out}{err}");
    assert!(out.contains("fired (success): CI passed on 6e0167e"), "{out}{err}");
}

/// A branch read GitHub refuses leaves the required checks unknown, so GitHub's merge block holds `wait ci`, and the
/// refusal is kept rather than asked again at the next look.
#[cfg(unix)] // a fake gh as a shell script on PATH
#[test]
fn wait_ci_keeps_githubs_merge_block_when_the_branch_read_is_refused() {
    let cli = Cli::new("cli-wait-ci-rest-refused");
    let gh = fake_gh(&cli);
    let url = "https://github.com/someone/elsewhere/pull/37";
    elsewhere_pr(&gh.answer, "COMPLETED", json!([passed_check("Type check and test", "github-actions")]));
    let mut body: Value = serde_json::from_str(&std::fs::read_to_string(&gh.answer).unwrap()).unwrap();
    body["data"]["r0"]["pullRequest"]["mergeStateStatus"] = "BLOCKED".into();
    body["data"]["r0"]["pullRequest"]["reviewDecision"] = "APPROVED".into();
    std::fs::write(&gh.answer, body.to_string()).unwrap();
    for look in ["first", "second"] {
        let (code, out, err) = with_gh(&cli, &gh, &["--json", "wait", "ci", url, "--detach"]);
        assert_eq!(code, Some(0), "{out}{err}");
        let armed: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(armed["state"], "armed", "{look} look: GitHub blocks it and the required checks are unknown");
    }
    let calls = std::fs::read_to_string(&gh.calls).unwrap();
    assert_eq!(calls.lines().filter(|l| l.contains("/branches/")).count(), 1, "read once: {calls}");
}

/// A required check that GraphQL hides from a read-only viewer, named by the branch's REST read, holds `wait ci`
/// until it reports.
#[cfg(unix)] // a fake gh as a shell script on PATH
#[test]
fn wait_ci_waits_for_a_required_check_only_rest_names() {
    let cli = Cli::new("cli-wait-ci-rest-required");
    let gh = fake_gh(&cli);
    let url = "https://github.com/someone/elsewhere/pull/37";
    let protection = json!({"protected": true, "protection": {"required_status_checks": {
        "enforcement_level": "non_admins", "contexts": ["e2e"], "checks": [{"context": "e2e", "app_id": 15368}]}}});
    std::fs::write(&gh.branch, protection.to_string()).unwrap();
    elsewhere_pr(&gh.answer, "COMPLETED", json!([passed_check("Type check and test", "github-actions")]));
    let (code, out, err) = with_gh(&cli, &gh, &["--json", "wait", "ci", url, "--detach"]);
    assert_eq!(code, Some(0), "{out}{err}");
    let armed: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(armed["state"], "armed", "the required e2e hasn't reported: {armed}");

    let both = json!([passed_check("Type check and test", "github-actions"), passed_check("e2e", "github-actions")]);
    elsewhere_pr(&gh.answer, "COMPLETED", both);
    let (code, out, err) = with_gh(&cli, &gh, &["wait", "ci", url, "--for", "1m"]);
    assert_eq!(code, Some(0), "{out}{err}");
    assert!(out.contains("fired (success): CI passed on 6e0167e"), "{out}{err}");
}

/// A blocking timer keeps its own time: it ends on time while another connection holds the write lock throughout.
#[test]
fn a_timer_ends_on_time_while_the_database_is_locked() {
    let cli = Cli::new("cli-timer-locked");
    cli.work("Time a load change", "high");
    let lock = loom::store::fault::hold_write_lock(&cli.db()).unwrap();
    let start = Instant::now();
    let out = cli.cmd(T0, &["--json", "wait", "timer", "2s"]).output().unwrap();
    let took = start.elapsed();
    drop(lock);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{stderr}");
    assert!(took >= Duration::from_secs(2) && took < Duration::from_millis(3500), "took {took:?}: {stderr}");
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["state"], "fired", "{v}");
    assert_eq!(v["recorded"], false, "the busy database kept no record: {v}");
}

/// A blocking timer refuses a `--for` of 0 or over 7 days with exit 2, as every wait does, busy database or not.
#[test]
fn a_timer_with_a_bad_deadline_is_a_usage_error() {
    let cli = Cli::new("cli-timer-bad-deadline");
    cli.work("Time a load change", "high");
    let timer = |deadline: &str| cli.cmd(T0, &["wait", "timer", "1s", "--for", deadline]).output().unwrap();
    for deadline in ["8d", "0s"] {
        let out = timer(deadline);
        assert_eq!(out.status.code(), Some(2), "--for {deadline}: {}", String::from_utf8_lossy(&out.stderr));
    }
    let lock = loom::store::fault::hold_write_lock(&cli.db()).unwrap();
    let start = Instant::now();
    let out = timer("8d");
    drop(lock);
    assert_eq!(out.status.code(), Some(2), "while locked: {}", String::from_utf8_lossy(&out.stderr));
    assert!(start.elapsed() < Duration::from_millis(900), "refused before waiting on the lock");
}

/// A timer due after its deadline times out at the deadline while the database is locked, and keeps its `--then`.
#[test]
fn a_timer_past_its_deadline_times_out_while_the_database_is_locked() {
    let cli = Cli::new("cli-timer-late-locked");
    cli.work("Time a load change", "high");
    let lock = loom::store::fault::hold_write_lock(&cli.db()).unwrap();
    let start = Instant::now();
    let out = cli.cmd(T0, &["--json", "wait", "timer", "3s", "--for", "1s"]).output().unwrap();
    let took = start.elapsed();
    let text = cli.cmd(T0, &["wait", "timer", "3s", "--for", "1s", "--then", "rebase"]).output().unwrap();
    drop(lock);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{stderr}");
    assert!(took >= Duration::from_secs(1) && took < Duration::from_millis(2500), "took {took:?}: {stderr}");
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!((v["state"].as_str(), v["recorded"].as_bool()), (Some("timed_out"), Some(false)), "{v}");
    let shown = String::from_utf8_lossy(&text.stdout);
    assert!(shown.contains("(timed_out)") && shown.contains("Next, as you said: rebase"), "{shown}");
}

/// A ci wait whose GitHub refresh meets a locked database still ends by its deadline, not one busy budget later.
#[cfg(unix)] // a fake gh as a shell script on PATH
#[test]
fn a_ci_wait_busy_at_its_github_refresh_ends_by_its_deadline() {
    let cli = Cli::new("cli-wait-ci-refresh-busy");
    let gh = fake_gh(&cli);
    elsewhere_pr(&gh.answer, "QUEUED", json!([passed_check("dependabot.yml", "dependabot")]));
    let url = "https://github.com/someone/elsewhere/pull/37";
    let mut wait = cli
        .cmd(T0, &["wait", "ci", url, "--for", "5s"])
        .env_remove("LOOM_NOW")
        .env("PATH", &gh.path)
        .env("LOOM_BUSY_BUDGET_MS", "20000")
        .env("LOOM_GITHUB_EVERY_MS", "1000")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let armed = || Db::open(&cli.db()).unwrap().read(|r| ops::wait::unsettled(r, None)).unwrap().len() == 1;
    wait_until("the wait to arm", Duration::from_secs(10), armed);
    let armed_at = Instant::now();
    let lock = loom::store::fault::hold_write_lock(&cli.db()).unwrap();
    let code = exited(&mut wait, Duration::from_secs(40));
    let took = armed_at.elapsed();
    drop(lock);
    let mut out = String::new();
    std::io::Read::read_to_string(&mut wait.stdout.take().unwrap(), &mut out).unwrap();
    let mut err = String::new();
    std::io::Read::read_to_string(&mut wait.stderr.take().unwrap(), &mut err).unwrap();
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains("timed out"), "{out}{err}");
    assert!(err.contains("loom wait: GitHub:"), "the refresh met the lock: {err}");
    assert!(took < Duration::from_secs(7), "a busy refresh ran the wait past its deadline: {took:?}");
}

/// A write that can't get the lock within its budget exits 75 (EX_TEMPFAIL) and says to retry.
#[test]
fn a_write_on_a_database_busy_past_its_budget_exits_75() {
    let cli = Cli::new("cli-busy-exit");
    cli.work("Busy database", "high");
    let lock = loom::store::fault::hold_write_lock(&cli.db()).unwrap();
    let start = Instant::now();
    let out = cli
        .cmd(T0, &["work", "new", "Another", "--repo", "acme-app", "--type", "bug", "--priority", "low"])
        .env("LOOM_BUSY_BUDGET_MS", "400")
        .output()
        .unwrap();
    let took = start.elapsed();
    drop(lock);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(75), "{stderr}");
    assert!(stderr.contains("loom's database stayed busy for 400ms") && stderr.contains(": retry"), "{stderr}");
    assert!(took < Duration::from_secs(4), "it gave up at its budget: {took:?}");
}

/// Evidence added while another write holds the database longer than an ordinary write waits (a CI wait or sync
/// that held it for 30 s and more) is still recorded once the lock frees.
#[test]
fn evidence_added_through_a_long_hold_is_recorded() {
    let cli = Cli::new("cli-busy-evidence");
    let id = cli.work("Evidence through a long hold", "high");
    let lock = loom::store::fault::hold_write_lock(&cli.db()).unwrap();
    let mut add = cli
        .cmd(T0, &["evidence", "add", "--work", &id, "--kind", "review", "--revision", "3f9a2c1"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_secs(33));
    assert!(add.try_wait().unwrap().is_none(), "it gave up at an ordinary write's 30 s");
    drop(lock);
    let code = exited(&mut add, Duration::from_secs(20));
    let mut err = String::new();
    std::io::Read::read_to_string(&mut add.stderr.take().unwrap(), &mut err).unwrap();
    assert_eq!(code, 0, "{err}");
    let listed = cli.run(T0, &["evidence", "list", "--work", &id]);
    assert!(String::from_utf8_lossy(&listed.stdout).contains("3f9a2c1"), "the evidence was recorded");
}

/// A heavy run waiting in the queue keeps its place through polls that find the database busy, and starts once the
/// slot frees.
#[cfg(unix)]
#[test]
fn a_queued_heavy_run_survives_a_busy_database_and_starts() {
    let cli = Cli::new("cli-lock-busy");
    let go = cli.dir.join("go");
    let ran = cli.dir.join("waiter.ran");
    let first = format!("while [ ! -e {} ]; do sleep 0.05; done", go.display());
    let mut holder = cli.cmd(T0, &["lock", "run", "heavy", "--", "sh", "-c", &first]).spawn().unwrap();
    wait_until("the first lock", Duration::from_secs(10), || heavy_held(&cli) == Some(holder.id() as i64));
    let mut waiter = cli
        .cmd(T0, &["lock", "run", "heavy", "--", "sh", "-c", &format!("touch {}", ran.display())])
        .env("LOOM_BUSY_BUDGET_MS", "200")
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // Beside a run admitted unmeasured the waiter waits on the machine; either wait keeps its place.
    let queued = || {
        let waits =
            |r: &dyn loom::store::Reader| Ok((r.lock_waits("heavy")?.len(), r.meta_prefix("heavy.waiting.")?.len()));
        Db::open(&cli.db()).unwrap().read(waits).unwrap() != (0, 0)
    };
    wait_until("the waiter to queue", Duration::from_secs(10), queued);

    let lock = loom::store::fault::hold_write_lock(&cli.db()).unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    assert!(waiter.try_wait().unwrap().is_none(), "a busy poll ended the wait");
    std::fs::write(&go, "").unwrap();
    std::thread::sleep(Duration::from_millis(500));
    drop(lock);

    assert_eq!(exited(&mut holder, Duration::from_secs(15)), 0);
    assert_eq!(exited(&mut waiter, Duration::from_secs(15)), 0);
    assert!(ran.exists(), "the queued run started");
    let mut stderr = String::new();
    std::io::Read::read_to_string(&mut waiter.stderr.take().unwrap(), &mut stderr).unwrap();
    // A queued waiter writes its place at every poll and says the database was busy; one waiting on the machine
    // only reads, which a held write lock doesn't stop.
    let queue = stderr.contains("stayed busy") && stderr.contains("keeps its place in the queue");
    assert!(queue || stderr.contains("waiting for the machine"), "{stderr}");
}

/// `lock run` passes the command's exit code through even when its final lease release finds the database busy.
#[cfg(unix)]
#[test]
fn lock_run_keeps_the_commands_exit_code_when_the_release_is_busy() {
    let cli = Cli::new("cli-lock-busy-release");
    let (started, go) = (cli.dir.join("started"), cli.dir.join("go"));
    let script = format!("touch {}; while [ ! -e {} ]; do sleep 0.05; done; exit 7", started.display(), go.display());
    let mut run = cli
        .cmd(T0, &["lock", "run", "heavy", "--", "sh", "-c", &script])
        .env("LOOM_BUSY_BUDGET_MS", "300")
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    wait_until("the command to start", Duration::from_secs(10), || started.exists());
    let lock = loom::store::fault::hold_write_lock(&cli.db()).unwrap();
    std::fs::write(&go, "").unwrap();
    let code = exited(&mut run, Duration::from_secs(10));
    drop(lock);
    let mut stderr = String::new();
    std::io::Read::read_to_string(&mut run.stderr.take().unwrap(), &mut stderr).unwrap();
    assert_eq!(code, 7, "the command's own exit code: {stderr}");
    assert!(stderr.contains("could not release the heavy lease"), "{stderr}");
}

/// Every blocking wait rides out a busy database: its beats and settles are tried again at the next look, so it
/// ends as it would have (a fire, or its timeout) and never with exit 75.
#[cfg(unix)] // a fake gh as a shell script on PATH
#[test]
fn blocking_waits_ride_out_a_busy_database() {
    let cli = Cli::new("cli-waits-busy");
    let gh = fake_gh(&cli);
    let url = "https://github.com/someone/elsewhere/pull/37";
    elsewhere_pr(&gh.answer, "QUEUED", json!([passed_check("dependabot.yml", "dependabot")]));
    let decision = cli.ok(T0, &["decide", "ask", "Later?", "Yes or no", "nothing"])["id"].as_str().unwrap().to_string();
    let message = cli.ok(T0, &["room", "say", "--to", "all", "tables, please"])["id"].as_str().unwrap().to_string();
    let mut child = Command::new("sleep").arg("60").spawn().unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port().to_string();
    let pid = child.id().to_string();
    let kinds: [(&str, &[&str]); 5] = [
        ("pid", &["wait", "pid", &pid]),
        ("ci", &["wait", "ci", url]),
        ("ask", &["wait", "ask", &decision]),
        ("reply", &["wait", "reply", &message]),
        ("port", &["wait", "port", &port]),
    ];
    let mut waits: Vec<(&str, Child)> = kinds
        .iter()
        .map(|(kind, args)| {
            let mut all = args.to_vec();
            all.extend(["--for", "8s"]);
            let c = cli
                .cmd(T0, &all)
                .env_remove("LOOM_NOW")
                .env("PATH", &gh.path)
                .env("LOOM_BUSY_BUDGET_MS", "200")
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            (*kind, c)
        })
        .collect();
    let armed = || Db::open(&cli.db()).unwrap().read(|r| ops::wait::unsettled(r, None)).unwrap().len() == 5;
    wait_until("every wait to arm", Duration::from_secs(10), armed);

    let lock = loom::store::fault::hold_write_lock(&cli.db()).unwrap();
    std::thread::sleep(Duration::from_millis(3500));
    for (kind, c) in waits.iter_mut() {
        assert!(c.try_wait().unwrap().is_none(), "{kind}: a busy look ended the wait");
    }
    drop(lock);
    child.kill().unwrap();
    child.wait().unwrap();

    for (kind, mut c) in waits {
        let code = exited(&mut c, Duration::from_secs(20));
        let mut out = String::new();
        std::io::Read::read_to_string(&mut c.stdout.take().unwrap(), &mut out).unwrap();
        let mut err = String::new();
        std::io::Read::read_to_string(&mut c.stderr.take().unwrap(), &mut err).unwrap();
        assert_eq!(code, 0, "{kind}: {out}{err}");
        let ended = if kind == "pid" { "fired (exited)" } else { "timed out" };
        assert!(out.contains(ended), "{kind}: {out}{err}");
        assert!(err.contains("the wait goes on"), "{kind} met the busy database: {err}");
    }
}

/// A blocking wait whose settle stays busy across its deadline ends as its probes showed it: a process that exited
/// before the deadline fired, unrecorded, though a later look saw it only after the deadline; and no busy
/// write runs the wait past its deadline.
#[test]
fn a_wait_busy_at_its_deadline_reports_what_its_probes_saw() {
    let cli = Cli::new("cli-wait-busy-deadline");
    let mut child = Command::new("sleep").arg("60").spawn().unwrap();
    let pid = child.id().to_string();
    let mut wait = cli
        .cmd(T0, &["--json", "wait", "pid", &pid, "--for", "8s"])
        .env_remove("LOOM_NOW")
        .env("LOOM_BUSY_BUDGET_MS", "3000")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let armed = || Db::open(&cli.db()).unwrap().read(|r| ops::wait::unsettled(r, None)).unwrap().len() == 1;
    wait_until("the wait to arm", Duration::from_secs(10), armed);
    let armed_at = Instant::now();
    let lock = loom::store::fault::hold_write_lock(&cli.db()).unwrap();
    std::thread::sleep(Duration::from_secs(1));
    child.kill().unwrap();
    child.wait().unwrap();
    let code = exited(&mut wait, Duration::from_secs(15));
    let took = armed_at.elapsed();
    drop(lock);
    let mut out = String::new();
    std::io::Read::read_to_string(&mut wait.stdout.take().unwrap(), &mut out).unwrap();
    let mut err = String::new();
    std::io::Read::read_to_string(&mut wait.stderr.take().unwrap(), &mut err).unwrap();
    assert_eq!(code, 0, "{out}{err}");
    let ended: Value = serde_json::from_str(&out).unwrap();
    assert_eq!((ended["state"].as_str(), ended["recorded"].as_bool()), (Some("fired"), Some(false)), "{ended}");
    assert_eq!(ended["found"]["outcome"], "exited", "{ended}");
    // Unbounded, the last settle would wait one more 3 s budget past the deadline.
    assert!(took < Duration::from_millis(9500), "a busy write ran the wait past its deadline: {took:?}");
}

/// Whether the temp disk folds case, as macOS's default APFS does and Linux's ext4 doesn't.
fn case_insensitive_temp() -> bool {
    let dir = std::env::temp_dir().join(format!("loom-case-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("probe"), "").unwrap();
    let folds = dir.join("PROBE").exists();
    let _ = std::fs::remove_dir_all(&dir);
    folds
}
