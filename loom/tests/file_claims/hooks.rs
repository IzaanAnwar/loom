//! Claims through the hooks as they are installed: the plugin's own hook manifests (`hooks/hooks.json` for Claude
//! Code, `hooks/codex-hooks.json` for Codex) run through its launcher against the built binary.

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};

use super::repo::{FILE, Repo, git, with_line};

pub(super) const BIN: &str = env!("CARGO_BIN_EXE_loom");
pub(super) const NOW: &str = "2026-11-06T09:00:00Z";

/// The git config every process of a bench reads as the user's: an identity, and settings a user may have that the
/// reflog reading must not depend on (`log.showRoot`, `log.showSignature`, `core.abbrev`).
const GITCONFIG: &str = "[user]\n\tname = t\n\temail = t@example.com\n[log]\n\tshowRoot = false\n\tshowSignature = true\n[core]\n\tabbrev = 7\n[advice]\n\tdetachedHead = false\n[gc]\n\tauto = 0\n";

/// A loom data folder, a clone with a worktree per session, and both sessions started through their hooks.
pub(super) struct Bench {
    pub(super) dir: PathBuf,
    pub(super) repo: Repo,
    /// The moment the bench's hooks run at (`bench::Bench::at`); the bench's own `NOW` until a test moves it.
    pub(super) clock: std::cell::RefCell<String>,
    /// A folder put first on every process's PATH (a git wrapper), when a test sets one.
    pub(super) path_front: std::cell::RefCell<Option<PathBuf>>,
}

impl Drop for Bench {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Bench {
    pub(super) fn new(name: &str) -> Bench {
        let dir = std::fs::canonicalize(super::common::temp_dir(name)).unwrap();
        std::fs::create_dir_all(dir.join("data")).unwrap();
        std::fs::create_dir_all(dir.join("work")).unwrap();
        let cfg = include_str!("../../fixtures/test-loom.toml")
            .replace("ancestors = [\"claude\"]", "ancestors = [\"loom-test-claude\"]")
            .replace("clones = \"~/Work/acme\"", &format!("clones = \"{}\"", super::common::toml_path(&dir)));
        std::fs::write(dir.join("data/loom.toml"), cfg).unwrap();
        // Hooks never create the database; the session that runs them has one.
        drop(loom::store::Db::open(&dir.join("data/loom.db")).unwrap());
        let roomy =
            json!({"free_memory_pct": 60.0, "swap_used_bytes": 0, "disk_free_bytes": 100u64 << 30, "load_1m": 1.0});
        std::fs::write(dir.join("data/host-facts.json"), roomy.to_string()).unwrap();
        std::fs::write(dir.join("gitconfig"), GITCONFIG).unwrap();
        let repo = Repo::new(&dir.join("work"));
        let b = Bench { dir, repo, clock: std::cell::RefCell::new(NOW.to_string()), path_front: Default::default() };
        for sid in ["s1", "s2"] {
            b.hook(
                "hooks.json",
                "SessionStart",
                None,
                &json!({"session_id": sid, "cwd": b.repo.root, "source": "startup"}),
            );
        }
        b
    }

    /// loom with this bench's data on the test stand-in, as any of its processes runs.
    pub(super) fn stand_in(&self, c: &mut Command) {
        let mut path =
            format!("{}:{}", Path::new(BIN).parent().unwrap().display(), super::common::stand_in::path(&self.dir));
        if let Some(front) = self.path_front.borrow().as_ref() {
            path = format!("{}:{path}", front.display());
        }
        c.env("LOOM_DB", self.dir.join("data/loom.db"))
            .env("LOOM_NOW", NOW)
            .env("LOOM_CONFIG", self.dir.join("data/loom.toml"))
            .env("LOOM_HOST_FACTS", self.dir.join("data/host-facts.json"))
            .env("LOOM_BIN", BIN)
            .env("PATH", path)
            .env("GIT_CONFIG_GLOBAL", self.dir.join("gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env_remove("LOOM_SESSION")
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env_remove("CLAUDECODE")
            .env_remove("CODEX_THREAD_ID");
        super::common::stand_in::apply(c, &self.dir);
    }

    /// Runs the command `manifest` registers for `event` (and the tool `matcher` names), as the runtime would.
    pub(super) fn hook(&self, manifest: &str, event: &str, tool: Option<&str>, input: &Value) -> Value {
        let out = self.spawn_hook(manifest, event, tool, input).wait_with_output().unwrap();
        serde_json::from_slice(&out.stdout).unwrap_or(Value::Null)
    }

    pub(super) fn spawn_hook(
        &self,
        manifest: &str,
        event: &str,
        tool: Option<&str>,
        input: &Value,
    ) -> std::process::Child {
        self.spawn_hook_at(NOW, manifest, event, tool, input)
    }

    /// `hook` at another moment than the bench's.
    pub(super) fn hook_at(&self, now: &str, manifest: &str, event: &str, tool: Option<&str>, input: &Value) -> Value {
        let out = self.spawn_hook_at(now, manifest, event, tool, input).wait_with_output().unwrap();
        // Shown only when a test fails: what the hook printed to stderr.
        if !out.stderr.is_empty() {
            eprintln!("{event} stderr: {}", String::from_utf8_lossy(&out.stderr));
        }
        serde_json::from_slice(&out.stdout).unwrap_or(Value::Null)
    }

    pub(super) fn spawn_hook_at(
        &self,
        now: &str,
        manifest: &str,
        event: &str,
        tool: Option<&str>,
        input: &Value,
    ) -> std::process::Child {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let m: Value =
            serde_json::from_str(&std::fs::read_to_string(root.join("hooks").join(manifest)).unwrap()).unwrap();
        let entry = m["hooks"][event]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| match (tool, e["matcher"].as_str()) {
                (Some(t), Some(matcher)) => matcher.split('|').any(|x| x == t),
                (None, _) => e["hooks"][0]["command"].as_str().is_some_and(|c| c.contains("loom-hook.sh")),
                _ => false,
            })
            .unwrap_or_else(|| panic!("{manifest} registers no {event} hook for {tool:?}"));
        let command = entry["hooks"][0]["command"].as_str().unwrap();
        let mut c = Command::new("bash");
        c.arg("-c").arg(command).env("CLAUDE_PLUGIN_ROOT", root).env("PLUGIN_ROOT", root);
        self.stand_in(&mut c);
        c.env("LOOM_NOW", now);
        let mut child = c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        use std::io::Write;
        child.stdin.take().unwrap().write_all(input.to_string().as_bytes()).unwrap();
        child
    }

    pub(super) fn loom(&self, args: &[&str]) -> Output {
        let mut c = Command::new(BIN);
        self.stand_in(&mut c);
        c.args(args).output().unwrap()
    }

    /// Session `sid`'s Write of line 3 in `dir` through its PreToolUse hook at `now`, then, when it went through,
    /// the bytes written and its PostToolUse hook: the refusal, if any.
    pub(super) fn write_at(&self, now: &str, sid: &str, dir: &Path, text: &str, call: &str) -> Option<String> {
        let input = edit_input(sid, dir, text, call);
        let out = self.hook_at(now, "hooks.json", "PreToolUse", Some("Write"), &input);
        if let Some(why) = denied(&out) {
            return Some(why.to_string());
        }
        std::fs::write(dir.join(FILE), input["tool_input"]["content"].as_str().unwrap()).unwrap();
        let mut post = input.clone();
        post["hook_event_name"] = json!("PostToolUse");
        post["tool_response"] = json!({"success": true});
        self.hook_at(now, "hooks.json", "PostToolUse", None, &post);
        None
    }
}

/// A moment `mins` minutes after the bench's.
pub(super) fn later(mins: u64) -> String {
    let t: loom::clock::Ts = NOW.parse().unwrap();
    t.plus(std::time::Duration::from_secs(mins * 60)).to_string()
}

pub(super) fn denied(out: &Value) -> Option<&str> {
    let h = &out["hookSpecificOutput"];
    (h["permissionDecision"] == "deny").then(|| h["permissionDecisionReason"].as_str().unwrap_or_default())
}

/// An Edit tool call's PreToolUse input in `dir`, changing line 3 to `text`.
pub(super) fn edit_input(sid: &str, dir: &Path, text: &str, call: &str) -> Value {
    json!({"session_id": sid, "cwd": dir, "hook_event_name": "PreToolUse", "tool_name": "Write", "tool_use_id": call,
        "tool_input": {"file_path": dir.join(FILE), "content": with_line(dir, 3, text)}})
}

/// Two sessions' conflicting edits of one file, their hook processes run at the same moment: exactly one goes
/// through, whichever reserves first (S1, through the installed hooks).
#[test]
fn two_sessions_racing_through_their_hooks_never_both_pass() {
    let b = Bench::new("claims-hook-race");
    let (one, two) = (b.repo.branch("item-1-a", "main"), b.repo.branch("item-2-b", "main"));
    let first = b.spawn_hook("hooks.json", "PreToolUse", Some("Write"), &edit_input("s1", &one, "one", "toolu_a"));
    let second = b.spawn_hook("hooks.json", "PreToolUse", Some("Write"), &edit_input("s2", &two, "two", "toolu_b"));
    let outs: Vec<Value> = [first, second]
        .into_iter()
        .map(|c| serde_json::from_slice(&c.wait_with_output().unwrap().stdout).unwrap_or(Value::Null))
        .collect();
    let refused = outs.iter().filter(|o| denied(o).is_some()).count();
    assert_eq!(refused, 1, "{outs:?}");
}

/// Codex's patch tool goes through the same guard: its manifest registers `apply_patch`, and a patch that would
/// conflict with a reserved change is denied (S8).
#[test]
fn a_codex_patch_is_judged_through_the_installed_plugin() {
    let b = Bench::new("claims-hook-codex");
    let (one, two) = (b.repo.branch("item-1-a", "main"), b.repo.branch("item-2-b", "main"));
    let theirs = b.hook("hooks.json", "PreToolUse", Some("Write"), &edit_input("s2", &two, "theirs", "toolu_t"));
    assert_eq!(denied(&theirs), None, "{theirs}");
    let patch = "*** Begin Patch\n*** Update File: src/app.rs\n@@\n line 2\n-line 3\n+mine\n*** End Patch";
    let input = json!({"session_id": "s1", "cwd": one, "hook_event_name": "PreToolUse", "tool_name": "apply_patch",
        "tool_use_id": "call_1", "turn_id": "t1", "tool_input": {"command": patch}});
    let out = b.hook("codex-hooks.json", "PreToolUse", Some("apply_patch"), &input);
    assert!(denied(&out).is_some_and(|r| r.contains("item-2-b")), "{out}");
    let elsewhere = patch.replace("line 2\n-line 3\n+mine", "line 29\n-line 30\n+mine");
    let input = json!({"session_id": "s1", "cwd": one, "hook_event_name": "PreToolUse", "tool_name": "apply_patch",
        "tool_use_id": "call_2", "turn_id": "t1", "tool_input": {"command": elsewhere}});
    assert_eq!(denied(&b.hook("codex-hooks.json", "PreToolUse", Some("apply_patch"), &input)), None);
}

// Round 3 (PR #17 review r2): a claim is either enforced, or the guard says loudly that it isn't. Never silent.

/// Another process holds loom's database writer for longer than the tool's hook may take: the edit is refused as
/// busy before the runtime's timeout, never let through unreserved (S15).
#[test]
fn a_held_writer_refuses_the_edit_as_busy_in_time() {
    let b = Bench::new("claims-hook-held-writer");
    let one = b.repo.branch("item-1-a", "main");
    use loom::store::Store;
    let mut db = loom::store::SqliteStore::open(&b.dir.join("data/loom.db")).unwrap();
    let (out, took) = db
        .write(|_| {
            let started = std::time::Instant::now();
            let out = b.hook("hooks.json", "PreToolUse", Some("Write"), &edit_input("s1", &one, "mine", "toolu_held"));
            Ok((out, started.elapsed()))
        })
        .unwrap();
    assert!(denied(&out).is_some_and(|r| r.contains("busy")), "{out}");
    assert!(took < std::time::Duration::from_secs(10), "answered in {took:?}, past the runtime's 10 s");
}

/// Four sessions edit four different files at the same moment: each edit is reserved or refused as busy, never let
/// through without its reservation (S15).
#[test]
fn concurrent_edits_of_other_files_are_each_reserved_or_refused() {
    let b = Bench::new("claims-hook-disjoint");
    let mut sids = Vec::new();
    for n in 3..=6 {
        let sid = format!("s{n}");
        b.hook(
            "hooks.json",
            "SessionStart",
            None,
            &json!({"session_id": sid, "cwd": b.repo.root, "source": "startup"}),
        );
        sids.push(sid);
    }
    let dirs: Vec<PathBuf> = (3..=6).map(|n| b.repo.branch(&format!("item-{n}-x"), "main")).collect();
    let children: Vec<_> = sids
        .iter()
        .zip(&dirs)
        .enumerate()
        .map(|(i, (sid, dir))| {
            let input = json!({"session_id": sid, "cwd": dir, "hook_event_name": "PreToolUse", "tool_name": "Write",
                "tool_use_id": format!("toolu_d{i}"), "tool_input": {"file_path": dir.join(format!("src/f{i}.rs")), "content": "x\n"}});
            b.spawn_hook("hooks.json", "PreToolUse", Some("Write"), &input)
        })
        .collect();
    let outs: Vec<Value> = children
        .into_iter()
        .map(|c| serde_json::from_slice(&c.wait_with_output().unwrap().stdout).unwrap_or(Value::Null))
        .collect();
    let takes = b.loom(&["db", "query", "SELECT subject FROM event WHERE type = 'claim.take'"]);
    let takes = String::from_utf8_lossy(&takes.stdout).to_string();
    for (i, out) in outs.iter().enumerate() {
        match denied(out) {
            Some(why) => assert!(why.contains("busy"), "{why}"),
            None => assert!(takes.contains(&format!("src/f{i}.rs")), "edit {i} passed unreserved: {takes}"),
        }
    }
}

/// s2's commit was made in its own command and reserved; s1 stacked its branch on s2's: the commit is in s1's
/// history, so s1 changing those lines again is a later change, not a rival one.
#[test]
fn a_branch_stacked_on_a_reserved_commit_edits_freely() {
    let b = Bench::new("claims-hook-stacked");
    let (one, two) = (b.repo.branch("item-1-a", "main"), b.repo.branch("item-2-b", "main"));
    std::fs::write(two.join(FILE), with_line(&two, 3, "theirs")).unwrap();
    b.bash(super::bench::S2, &two, "git commit -qam theirs");
    assert!(
        b.commit_takes().iter().any(|t| t.path == FILE && t.session.as_deref() == Some("s2")),
        "s2's commit is reserved"
    );
    git(&one, &["rebase", "-q", "item-2-b"]);
    assert_eq!(b.write_at(NOW, "s1", &one, "mine on theirs", "toolu_stacked"), None);
}

/// A file holding the same line under two anchors: Codex's patch with `@@ fn second` changes the one after it, so
/// loom judges that one, against s2's reservation of exactly that line (S8).
#[test]
fn a_codex_patch_is_placed_after_its_anchor_as_codex_places_it() {
    let b = Bench::new("claims-hook-anchor");
    let base = "fn first\n    same\nfn second\n    same\n".to_string()
        + &(5..=40).map(|n| format!("line {n}\n")).collect::<String>();
    std::fs::write(b.repo.root.join(FILE), &base).unwrap();
    git(&b.repo.root, &["commit", "-q", "-am", "anchors"]);
    let (one, two) = (b.repo.branch("item-1-a", "main"), b.repo.branch("item-2-b", "main"));
    let theirs = base.replacen("fn second\n    same", "fn second\n    theirs", 1);
    let input = json!({"session_id": "s2", "cwd": two, "hook_event_name": "PreToolUse", "tool_name": "Write",
        "tool_use_id": "toolu_t", "tool_input": {"file_path": two.join(FILE), "content": theirs}});
    assert_eq!(denied(&b.hook("hooks.json", "PreToolUse", Some("Write"), &input)), None);
    let patch = "*** Begin Patch\n*** Update File: src/app.rs\n@@ fn second\n-    same\n+    mine\n*** End Patch";
    let input = json!({"session_id": "s1", "cwd": one, "hook_event_name": "PreToolUse", "tool_name": "apply_patch",
        "tool_use_id": "call_a", "turn_id": "t1", "tool_input": {"command": patch}});
    let out = b.hook("codex-hooks.json", "PreToolUse", Some("apply_patch"), &input);
    assert!(denied(&out).is_some_and(|r| r.contains("item-2-b")), "{out}");
}

/// One repo is one identity whichever clone or spelling of its remote: a second clone whose origin spells the repo
/// in other case meets the first's reservation; another owner's repo of the same name is another repo (S9).
#[test]
fn a_repo_is_one_identity_across_clones_and_never_two_owners() {
    let b = Bench::new("claims-hook-identity");
    let one = b.repo.branch("item-1-a", "main");
    let cased = super::repo::Repo::cloned(&b.repo, &b.dir.join("work/cased"));
    git(&cased.root, &["remote", "set-url", "origin", "https://github.com/Acme/Acme-App.git"]);
    let two = cased.branch("item-2-b", "main");
    let other = super::repo::Repo::cloned(&b.repo, &b.dir.join("work/other"));
    git(&other.root, &["remote", "set-url", "origin", "https://github.com/someone-else/acme-app.git"]);
    let three = other.branch("item-3-c", "main");
    b.hook("hooks.json", "SessionStart", None, &json!({"session_id": "s3", "cwd": three, "source": "startup"}));
    assert_eq!(b.write_at(NOW, "s2", &two, "theirs", "toolu_two"), None);
    let mine = b.write_at(NOW, "s1", &one, "mine", "toolu_one");
    assert!(mine.as_deref().is_some_and(|r| r.contains("item-2-b")), "the same repo, another spelling: {mine:?}");
    assert_eq!(b.write_at(NOW, "s3", &three, "another repo", "toolu_three"), None, "another owner's repo");
}

/// An uncontended edit of one file costs a handful of git processes: the worktree is read once, then its proposal
/// (S11).
#[test]
fn an_uncontended_edit_runs_few_git_processes() {
    let b = Bench::new("claims-hook-git-count");
    let one = b.repo.branch("item-1-a", "main");
    let wrap = b.dir.join("gitwrap");
    std::fs::create_dir_all(&wrap).unwrap();
    let real = String::from_utf8(Command::new("sh").args(["-c", "command -v git"]).output().unwrap().stdout).unwrap();
    let log = b.dir.join("git-calls.log");
    let script = format!("#!/bin/sh\necho \"$*\" >> '{}'\nexec '{}' \"$@\"\n", log.display(), real.trim());
    std::fs::write(wrap.join("git"), script).unwrap();
    std::fs::set_permissions(wrap.join("git"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let m: Value = serde_json::from_str(&std::fs::read_to_string(root.join("hooks/hooks.json")).unwrap()).unwrap();
    let entry = m["hooks"]["PreToolUse"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["matcher"].as_str().is_some_and(|x| x.split('|').any(|t| t == "Write")))
        .unwrap();
    let mut c = Command::new("bash");
    c.arg("-c")
        .arg(entry["hooks"][0]["command"].as_str().unwrap())
        .env("CLAUDE_PLUGIN_ROOT", root)
        .env("PLUGIN_ROOT", root);
    b.stand_in(&mut c);
    let path = format!("{}:{}", wrap.display(), super::common::stand_in::path(&b.dir));
    let path = format!("{}:{path}", Path::new(BIN).parent().unwrap().display());
    c.env("PATH", path);
    let mut child = c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    use std::io::Write;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(edit_input("s1", &one, "mine", "toolu_count2").to_string().as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(denied(&serde_json::from_slice(&out.stdout).unwrap_or(Value::Null)), None);
    let calls = std::fs::read_to_string(&log).unwrap_or_default();
    assert!(calls.lines().count() <= 6, "{} git processes:\n{calls}", calls.lines().count());
}
