//! CER-585: a report that says the tests pass is checked against the test runs loom recorded; without a passing one
//! after the run's last edit it is "claimed, not proven" on the item's card. A commit that weakens tests shows too.

mod common;

use common::*;
use loom::domain::event::{NewEvent, ty};
use loom::domain::model::*;
use loom::domain::ops;
use loom::store::Store;

fn fact(env: &mut Env, run: &Run, kind: &str, outcome: Option<&str>) {
    let (rid, sid, kind, outcome) =
        (run.id.clone(), run.session_id.clone().unwrap(), kind.to_string(), outcome.map(str::to_string));
    env.emit(&session(&sid), Source::Hook, move |ctx| {
        let mut e = NewEvent::new(&kind, &ctx.actor.id, Source::Hook)
            .session(Some(&sid))
            .run(Some(&rid))
            .subject("src/billing.rs");
        if let Some(o) = outcome {
            e = e.outcome(o);
        }
        e
    });
}

fn card_flags(env: &mut Env, id: &str) -> (Option<String>, Option<String>) {
    let id = id.to_string();
    let cfg = env.cfg.clone();
    env.db.read(|r| ops::claim_check::flags(r, &cfg, &id)).unwrap()
}

#[test]
fn tests_pass_without_a_recorded_passing_run_is_claimed_not_proven() {
    let mut env = Env::new("claims-unproven");
    env.start_session("s1");
    let w = env.work("Invoice totals");
    let run = env.builder("s1", &w).unwrap();
    fact(&mut env, &run, ty::TEST_RAN, Some("ok"));
    fact(&mut env, &run, ty::FILE_CHANGED, None);
    let report = "Done: totals fixed. All tests pass.\n\nOwner needed: None";
    let rid = run.id.clone();
    let recorded = env.as_(&session("s1"), |tx, ctx| ops::claim_check::check_report(tx, ctx, &rid, report));
    assert_eq!(recorded, vec!["All tests pass".to_string()], "the passing run came before the last edit");
    assert_eq!(card_flags(&mut env, &w).0.as_deref(), Some("All tests pass"), "the card says claimed, not proven");

    // A passing test run after the edit proves it: the flag clears, and a new claim is accepted.
    fact(&mut env, &run, ty::TEST_RAN, Some("ok"));
    assert_eq!(card_flags(&mut env, &w).0, None);
    let again = env.as_(&session("s1"), |tx, ctx| ops::claim_check::check_report(tx, ctx, &rid, report));
    assert!(again.is_empty(), "proven by the run after the edit");
}

#[test]
fn a_commit_that_weakens_tests_is_on_the_items_card() {
    let mut env = Env::new("claims-weakened");
    let w = env.work("Invoice totals");
    let diff = "+++ b/tests/totals.rs\n-    assert_eq!(total, 12);\n+#[ignore]\n";
    let findings = ops::claim_check::weakened_tests(diff);
    let wid = w.clone();
    env.as_(&human(), |tx, ctx| ops::claim_check::record_weakened(tx, ctx, Some(&wid), Some("abc1234"), &findings));
    assert_eq!(card_flags(&mut env, &w).1.as_deref(), Some("tests/totals.rs: 1 assertion(s) removed"));
}

/// Review PR #106 r1 A-S9: deleting a whole test file deletes its assertions: flagged too.
#[test]
fn r1_a_s9_deleting_a_test_file_is_flagged() {
    let diff = "diff --git a/tests/a.rs b/tests/a.rs\ndeleted file mode 100644\n--- a/tests/a.rs\n+++ /dev/null\n\
                @@ -1,3 +0,0 @@\n-#[test]\n-fn t() {\n-    assert_eq!(1, 1);\n";
    assert_eq!(ops::claim_check::weakened_tests(diff), vec!["tests/a.rs: 2 assertion(s) removed".to_string()]);
    // A deleted non-test file next to it is not read, and a later file's state starts fresh.
    let two = "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ /dev/null\n-    assert!(x);\n\
               diff --git a/tests/b.rs b/tests/b.rs\n--- a/tests/b.rs\n+++ b/tests/b.rs\n+    assert!(y);\n";
    assert!(ops::claim_check::weakened_tests(two).is_empty());
}

/// Review PR #106 r1 A-S10: a failing run of the same tests after a pass means they don't pass now.
#[test]
fn r1_a_s10_a_later_failing_run_undoes_an_earlier_pass() {
    let mut env = Env::new("claims-later-fail");
    env.start_session("s1");
    let w = env.work("Invoice totals");
    let run = env.builder("s1", &w).unwrap();
    fact(&mut env, &run, ty::FILE_CHANGED, None);
    fact(&mut env, &run, ty::TEST_RAN, Some("ok"));
    fact(&mut env, &run, ty::TEST_RAN, Some("fail"));
    let rid = run.id.clone();
    let report = "Done. All tests pass.";
    let recorded = env.as_(&session("s1"), |tx, ctx| ops::claim_check::check_report(tx, ctx, &rid, report));
    assert_eq!(recorded, vec!["All tests pass".to_string()], "the newest run failed");
    assert_eq!(card_flags(&mut env, &w).0.as_deref(), Some("All tests pass"));
    fact(&mut env, &run, ty::TEST_RAN, Some("ok"));
    assert_eq!(card_flags(&mut env, &w).0, None, "passing again proves it");
}

/// A command's test run on the run, with its command as the subject.
fn ran(env: &mut Env, run: &Run, cmd: &str, ok: bool) {
    let (rid, sid, cmd) = (run.id.clone(), run.session_id.clone().unwrap(), cmd.to_string());
    env.emit(&session(&sid), Source::Hook, move |ctx| {
        NewEvent::new(ty::TEST_RAN, &ctx.actor.id, Source::Hook)
            .session(Some(&sid))
            .run(Some(&rid))
            .subject(cmd)
            .outcome(if ok { "ok" } else { "fail" })
    });
}

/// Review PR #106 r2 A-S10: the card's flag and the report check read the same results since the last edit: a
/// failing `cargo test` before the claim isn't hidden by a later run of another command.
#[test]
fn r2_a_s10_the_card_and_the_report_check_agree() {
    let mut env = Env::new("claims-agree");
    env.start_session("s1");
    let w = env.work("Invoice totals");
    let run = env.builder("s1", &w).unwrap();
    fact(&mut env, &run, ty::FILE_CHANGED, None);
    ran(&mut env, &run, "cargo test", true);
    ran(&mut env, &run, "cargo test", false);
    let rid = run.id.clone();
    let recorded =
        env.as_(&session("s1"), |tx, ctx| ops::claim_check::check_report(tx, ctx, &rid, "Done. All tests pass."));
    assert_eq!(recorded.len(), 1);
    ran(&mut env, &run, "cargo test --lib", true);
    let proven = env.db.read(|r| ops::claim_check::tests_proven(r, &rid)).unwrap();
    assert!(!proven, "cargo test still fails");
    assert_eq!(card_flags(&mut env, &w).0.as_deref(), Some("All tests pass"), "the card agrees");
    ran(&mut env, &run, "cargo test", true);
    assert_eq!(card_flags(&mut env, &w).0, None);
}

fn commit_on(env: &mut Env, work: &str, sha: &str) {
    let (w, sha) = (work.to_string(), sha.to_string());
    env.emit(&human(), Source::Hook, move |ctx| {
        NewEvent::new(ty::GIT_COMMIT, &ctx.actor.id, Source::Hook).work(Some(&w)).subject(sha).outcome("ok")
    });
}

/// Review PR #106 r3 S2: a weakening clears only on a passing review of a revision that has the weakening commit as a
/// proper ancestor, read in the repo's clone; a PR refresh, a review of an older head or of the weakening commit
/// itself, or a revision the clone doesn't have clears nothing.
#[test]
fn r3_s2_a_weakening_clears_only_on_a_review_of_a_descendant() {
    use loom::domain::input::EvidenceAdd;
    let mut env = Env::new("claims-ancestry");
    env.start_session("s1");
    let w = env.work("Invoice totals");
    let root = env.dir.join("clones");
    let clone = root.join("acme-app");
    std::fs::create_dir_all(&clone).unwrap();
    let git = |args: &[&str]| -> String {
        let out = std::process::Command::new("git").arg("-C").arg(&clone).args(args).output().unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["config", "user.email", "t@example.com"]);
    git(&["config", "user.name", "t"]);
    let commit = |name: &str| {
        std::fs::write(clone.join(format!("{name}.txt")), name).unwrap();
        git(&["add", "."]);
        git(&["commit", "-q", "-m", name]);
        git(&["rev-parse", "HEAD"])
    };
    let (a, weak, c) = (commit("a"), commit("weak"), commit("c"));
    env.cfg.gh.clones = Some(root.to_string_lossy().into_owned());
    for sha in [&a, &weak, &c] {
        commit_on(&mut env, &w, sha);
    }
    let review = |rev: &str| EvidenceAdd {
        work_id: w.clone(),
        kind: EvidenceKind::Review,
        proof_n: None,
        revision: Some(rev.into()),
        reference: None,
        body_md: "two reviewers".into(),
        ok: true,
        flags: vec![],
    };
    let old = review(&a);
    env.as_(&session("s1"), |tx, ctx| ops::evidence::add(tx, ctx, &old));
    let findings = vec!["tests/totals.rs: 1 assertion(s) removed".to_string()];
    let (wid, ws) = (w.clone(), weak.clone());
    env.as_(&human(), |tx, ctx| ops::claim_check::record_weakened(tx, ctx, Some(&wid), Some(&ws), &findings));
    // The still-unpushed PR refreshed after the weakening, its head the old reviewed one.
    let now = env.now();
    let pr = Pr {
        also_work: vec![],
        url: "https://github.com/acme/acme-app/pull/7".into(),
        repo: "acme/acme-app".into(),
        number: 7,
        author_id: Some("owner".into()),
        branch: Some(format!("{}-x", w.to_lowercase())),
        base: Some("main".into()),
        work_id: Some(w.clone()),
        title: Some("Totals".into()),
        state: PrState::Open,
        review: PrReview::Approved,
        awaiting: PrAwaiting::None,
        review_rounds: 1,
        ci: CiState::Success,
        checks: serde_json::json!([]),
        head_sha: Some(a.clone()),
        merge_sha: None,
        opened_at: Some(now),
        merged_at: None,
        synced_at: now,
        detail: Default::default(),
    };
    env.as_(&human(), |tx, _| tx.upsert_pr(&pr));
    assert!(card_flags(&mut env, &w).1.is_some(), "a refresh of an older reviewed head clears nothing");
    let same = review(&weak);
    env.as_(&session("s1"), |tx, ctx| ops::evidence::add(tx, ctx, &same));
    assert!(card_flags(&mut env, &w).1.is_some(), "the weakening commit itself clears nothing");
    let failed = EvidenceAdd { ok: false, ..review(&c) };
    env.as_(&session("s1"), |tx, ctx| ops::evidence::add(tx, ctx, &failed));
    assert!(card_flags(&mut env, &w).1.is_some(), "a failing review clears nothing");
    let next = review(&c);
    env.as_(&session("s1"), |tx, ctx| ops::evidence::add(tx, ctx, &next));
    assert_eq!(card_flags(&mut env, &w).1, None, "a review of a descendant clears it");
}

/// A file written to a scratchpad or a temporary folder (a report, a log) is no edit to what the tests test: a
/// passing run before it still proves the claim; an edit to a source file after it does not.
#[test]
fn a_note_in_a_scratchpad_leaves_a_passing_run_standing() {
    let mut env = Env::new("claims-scratchpad");
    env.start_session("s1");
    let w = env.work("Invoice totals");
    let run = env.builder("s1", &w).unwrap();
    let wrote = |env: &mut Env, path: &str| {
        let (rid, sid, path) = (run.id.clone(), run.session_id.clone().unwrap(), path.to_string());
        env.emit(&session(&sid), Source::Hook, move |ctx| {
            NewEvent::new(ty::FILE_CHANGED, &ctx.actor.id, Source::Hook).session(Some(&sid)).run(Some(&rid)).subject(path)
        });
    };
    wrote(&mut env, "/Users/me/Work/acme/loom/src/totals.rs");
    ran(&mut env, &run, "cargo test", true);
    wrote(&mut env, "/private/tmp/claude-501/-Users-me/abc/scratchpad/report.md");
    wrote(&mut env, "/tmp/run.log");
    let rid = run.id.clone();
    assert!(env.db.read(|r| ops::claim_check::tests_proven(r, &rid)).unwrap(), "notes are not edits");
    wrote(&mut env, "/Users/me/Work/acme/loom/src/totals.rs");
    assert!(!env.db.read(|r| ops::claim_check::tests_proven(r, &rid)).unwrap(), "a source edit after the run is");

    // A checkout that sits in a temporary folder (or under `.claude/`) is still the run's source.
    let mut input = start(&w);
    input.cwd = Some("/private/tmp/wt/acme".into());
    input.enforce = false;
    let run = env.as_(&session("s1"), |tx, ctx| ops::run::start(tx, ctx, &input)).unwrap();
    let (rid, sid) = (run.id.clone(), run.session_id.clone().unwrap());
    ran(&mut env, &run, "cargo test", true);
    env.emit(&session(&sid), Source::Hook, |ctx| {
        NewEvent::new(ty::FILE_CHANGED, &ctx.actor.id, Source::Hook)
            .session(Some(&sid))
            .run(Some(&rid))
            .subject("/private/tmp/wt/acme/src/totals.rs")
    });
    assert!(!env.db.read(|r| ops::claim_check::tests_proven(r, &rid)).unwrap(), "an edit in the run's checkout is");
}

/// CER-856: a hand-back that says the tests pass with no passing run after the last edit is sent back once, with the
/// claim, the last edit and the failing commands; the next hand-back of the run goes through.
#[test]
fn an_unproven_claim_is_sent_back_once_per_run_with_what_is_missing() {
    let mut env = Env::new("claims-gate");
    env.start_session("s1");
    let w = env.work("Invoice totals");
    let run = env.builder("s1", &w).unwrap();
    let rid = run.id.clone();
    let report = "Done: totals fixed. All tests pass.\n\nOwner needed: None";
    let gate = |env: &mut Env, report: &str| {
        let (rid, report) = (rid.clone(), report.to_string());
        env.as_(&session("s1"), move |tx, _| ops::claim_check::gate(tx, &rid, &report))
    };

    assert_eq!(gate(&mut env, "Done: copy changed.\n\nOwner needed: None"), None, "no test claim, nothing to prove");
    fact(&mut env, &run, ty::FILE_CHANGED, None);
    ran(&mut env, &run, "cargo test", false);
    let why = gate(&mut env, report).expect("unproven: sent back");
    assert!(why.contains("\"All tests pass\""), "{why}");
    assert!(why.contains("your last edit, src/billing.rs"), "{why}");
    assert!(why.contains("the newest run of `cargo test` failed"), "{why}");
    assert!(why.contains("once per run"), "{why}");
    assert_eq!(gate(&mut env, report), None, "asked once per run: the second hand-back goes through");

    // Another run is asked on its own; one with no test run since its last edit says so.
    let other = env.builder("s1", &w).unwrap();
    let oid = other.id.clone();
    fact(&mut env, &other, ty::FILE_CHANGED, None);
    let unproven = env.db.read(|r| ops::claim_check::unproven(r, &oid, report)).unwrap().unwrap();
    assert!(unproven.contains("loom recorded no test run after your last edit"), "{unproven}");
    ran(&mut env, &other, "cargo test", true);
    assert_eq!(env.db.read(|r| ops::claim_check::unproven(r, &oid, report)).unwrap(), None, "proven: nothing asked");
    let oid2 = oid.clone();
    let asked = env.as_(&session("s1"), move |tx, _| ops::claim_check::gate(tx, &oid2, report));
    assert_eq!(asked, None, "a proven claim is never refused");

    // Review of #9 round 2, S6: a claim whose sentence looks like it holds a credential is never repeated, in the
    // reason or in the recorded claim; it is withheld before it is clipped, so a long one is too.
    let third = env.builder("s1", &w).unwrap();
    fact(&mut env, &third, ty::FILE_CHANGED, None);
    let long = format!("All tests pass {} with API_TOKEN=EXAMPLE_VALUE", "and the build is clean ".repeat(8));
    for leak in ["All tests pass with API_TOKEN=EXAMPLE_VALUE", long.as_str(), "Tests pass, password: Hunter22x"] {
        let tid = third.id.clone();
        let why = env.db.read(|r| ops::claim_check::unproven(r, &tid, leak)).unwrap().unwrap();
        assert!(why.contains(ops::claim_check::WITHHELD_CLAIM), "{why}");
        assert!(!why.contains("EXAMPLE_VALUE") && !why.contains("Hunter22x") && !why.contains("API_TOKEN"), "{why}");
        assert_eq!(ops::claim_check::test_claims(leak), vec![ops::claim_check::WITHHELD_CLAIM.to_string()]);
    }
}

/// The real binary: pre-handback refuses an unproven hand-back once, SubagentStop keeps a plain-text final report
/// going once, and a background test job read back finished is the passing run that proves a claim.
mod through_the_hooks {
    use std::io::Write;
    use std::path::PathBuf;
    use std::process::{Command, Stdio};

    use loom::store::{Db, EventQuery, Store};
    use serde_json::{Value, json};

    use super::common::{T0, temp_dir};

    const SID: &str = "s-claims-0001";

    struct Bin {
        dir: PathBuf,
    }

    impl Drop for Bin {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    impl Bin {
        fn new(name: &str) -> Bin {
            let dir = temp_dir(name);
            let cfg = include_str!("../fixtures/test-loom.toml")
                .replace("ancestors = [\"claude\"]", "ancestors = [\"loom-test-claude\"]");
            std::fs::write(dir.join("loom.toml"), cfg).unwrap();
            drop(Db::open(&dir.join("data/loom.db")).unwrap());
            let b = Bin { dir };
            b.hook("session-start", json!({"session_id": SID, "cwd": b.dir, "source": "startup"}));
            b
        }

        fn hook(&self, name: &str, input: Value) -> Value {
            let mut child = Command::new(env!("CARGO_BIN_EXE_loom"))
                .args(["hook", name])
                .env("LOOM_DB", self.dir.join("data/loom.db"))
                .env("LOOM_CONFIG", self.dir.join("loom.toml"))
                .env("LOOM_NOW", T0)
                .env_remove("LOOM_SESSION")
                .env_remove("LOOM_AGENT")
                .env_remove("LOOM_RUN")
                .env_remove("LOOM_ACTOR")
                .env_remove("CLAUDE_CODE_SESSION_ID")
                .env_remove("CLAUDECODE")
                .env_remove("CODEX_THREAD_ID")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            child.stdin.take().unwrap().write_all(input.to_string().as_bytes()).unwrap();
            let out = child.wait_with_output().unwrap();
            let text = String::from_utf8_lossy(&out.stdout);
            if text.trim().is_empty() { Value::Null } else { serde_json::from_str(&text).unwrap() }
        }

        /// A builder subagent `agent`, started through pre-agent and SubagentStart.
        fn builder(&self, agent: &str) {
            self.hook(
                "pre-agent",
                json!({"session_id": SID, "cwd": self.dir, "hook_event_name": "PreToolUse", "tool_name": "Agent",
                       "tool_use_id": format!("t-{agent}"),
                       "tool_input": {"prompt": "Kind: builder\nBuild the refunds",
                                      "subagent_type": "general-purpose"}}),
            );
            self.hook(
                "subagent-start",
                json!({"session_id": SID, "agent_id": agent, "agent_type": "general-purpose",
                       "hook_event_name": "SubagentStart"}),
            );
        }

        fn post(&self, agent: &str, id: &str, tool: &str, input: Value, response: Value) {
            self.hook(
                "post-tool",
                json!({"session_id": SID, "agent_id": agent, "cwd": self.dir, "hook_event_name": "PostToolUse",
                       "tool_name": tool, "tool_use_id": id, "tool_input": input, "tool_response": response}),
            );
        }

        fn edit(&self, agent: &str, id: &str) {
            self.post(agent, id, "Edit", json!({"file_path": "/w/acme/src/refunds.rs"}), json!({}));
        }

        fn hand_back(&self, agent: &str, id: &str, report: &str) -> Value {
            self.hook(
                "pre-handback",
                json!({"session_id": SID, "agent_id": agent, "cwd": self.dir, "hook_event_name": "PreToolUse",
                       "tool_name": "SubagentHandback", "tool_use_id": id, "tool_input": {"message": report}}),
            )
        }

        fn stop(&self, agent: &str, report: &str, again: bool) -> Value {
            self.hook(
                "subagent-stop",
                json!({"session_id": SID, "agent_id": agent, "hook_event_name": "SubagentStop",
                       "stop_hook_active": again, "last_assistant_message": report}),
            )
        }

        fn count(&self, kind: &str) -> usize {
            let mut db = Db::open(&self.dir.join("data/loom.db")).unwrap();
            db.read(|r| r.events(&EventQuery { kinds: vec![kind.to_string()], ..Default::default() })).unwrap().len()
        }
    }

    fn denial(v: &Value) -> Option<String> {
        v.pointer("/hookSpecificOutput/permissionDecisionReason").and_then(Value::as_str).map(str::to_string)
    }

    const REPORT: &str = "Done: refunds built. All tests pass.\n\nOwner needed: None";

    #[test]
    fn a_hand_back_with_an_unproven_claim_is_refused_once() {
        let b = Bin::new("claims-handback");
        b.builder("a1");
        b.edit("a1", "e1");
        let refused = denial(&b.hand_back("a1", "h1", REPORT)).expect("refused");
        assert!(refused.contains("\"All tests pass\"") && refused.contains("/w/acme/src/refunds.rs"), "{refused}");
        assert_eq!(b.hand_back("a1", "h2", REPORT), Value::Null, "once per run");
        assert_eq!(b.hand_back("a9", "h3", REPORT), Value::Null, "an agent loom has no run for goes through");
    }

    #[test]
    fn a_background_test_job_read_back_finished_proves_the_claim() {
        let b = Bin::new("claims-job");
        b.builder("a1");
        b.edit("a1", "e1");
        b.post(
            "a1",
            "c1",
            "Bash",
            json!({"command": "cargo test -p loom", "run_in_background": true}),
            json!({"backgroundTaskId": "job-1"}),
        );
        assert_eq!(b.count("test.ran"), 0, "a launch is no run");
        b.post("a1", "c2", "TaskOutput", json!({"task_id": "job-1"}), json!({"task": {"status": "running"}}));
        assert_eq!(b.count("test.ran"), 0, "still running");
        b.post(
            "a1",
            "c3",
            "TaskOutput",
            json!({"task_id": "job-1"}),
            json!({"task": {"status": "completed", "exitCode": 0}}),
        );
        assert_eq!(b.count("test.ran"), 1, "read back finished: one run");
        b.post(
            "a1",
            "c4",
            "TaskOutput",
            json!({"task_id": "job-1"}),
            json!({"task": {"status": "completed", "exitCode": 0}}),
        );
        assert_eq!(b.count("test.ran"), 1, "a second read of the same job is no new run");
        assert_eq!(b.hand_back("a1", "h1", REPORT), Value::Null, "proven: the hand-back goes through");

        // Review of #9 round 2, S7: a read that proves nothing (an exit with no code) leaves a later read that shows
        // exit 0 to count.
        b.builder("a3");
        b.edit("a3", "e3");
        let job = json!({"command": "cargo test -p loom", "run_in_background": true});
        b.post("a3", "c7", "Bash", job, json!({"backgroundTaskId": "job-3"}));
        let before = b.count("test.ran");
        b.post("a3", "c8", "BashOutput", json!({"bash_id": "job-3"}), json!({"status": "exited"}));
        assert_eq!(b.count("test.ran"), before, "an exit with no code proves nothing");
        b.post("a3", "c9", "BashOutput", json!({"bash_id": "job-3"}), json!({"status": "exited", "exitCode": 0}));
        assert_eq!(b.count("test.ran"), before + 1, "the later read with exit 0 is the run");
        assert_eq!(b.hand_back("a3", "h3", REPORT), Value::Null, "proven");

        // A failing job is a failing run: the claim is sent back.
        b.builder("a2");
        b.edit("a2", "e2");
        let go = json!({"command": "go test ./...", "run_in_background": true});
        b.post("a2", "c5", "Bash", go, json!({"backgroundTaskId": "job-2"}));
        let failed = json!({"task": {"status": "failed", "exitCode": 1}});
        b.post("a2", "c6", "TaskOutput", json!({"task_id": "job-2"}), failed);
        let refused = denial(&b.hand_back("a2", "h2", REPORT)).expect("refused");
        assert!(refused.contains("the newest run of `go test ./...` failed"), "{refused}");
    }

    /// A job launched before the last edit never proves it, however late it is read back.
    #[test]
    fn a_test_job_launched_before_the_last_edit_proves_nothing() {
        let b = Bin::new("claims-job-before-edit");
        b.builder("a1");
        let job = json!({"command": "cargo test -p loom", "run_in_background": true});
        b.post("a1", "c1", "Bash", job, json!({"backgroundTaskId": "job-1"}));
        b.edit("a1", "e1");
        let done = json!({"task": {"status": "completed", "exitCode": 0}});
        b.post("a1", "c2", "TaskOutput", json!({"task_id": "job-1"}), done);
        assert_eq!(b.count("test.ran"), 1, "the job's run is recorded");
        let refused = denial(&b.hand_back("a1", "h1", REPORT)).expect("the run started before the edit");
        assert!(refused.contains("no test run after your last edit"), "{refused}");
    }

    /// The builder that launched a test job keeps its proof when its parent reads the job back.
    #[test]
    fn a_job_read_back_by_the_parent_proves_the_builder_that_launched_it() {
        let b = Bin::new("claims-job-parent");
        b.builder("a1");
        b.edit("a1", "e1");
        let job = json!({"command": "cargo test -p loom", "run_in_background": true});
        b.post("a1", "c1", "Bash", job, json!({"backgroundTaskId": "job-1"}));
        b.hook(
            "post-tool",
            json!({"session_id": SID, "cwd": b.dir, "hook_event_name": "PostToolUse", "tool_name": "TaskOutput",
                   "tool_use_id": "p1", "tool_input": {"task_id": "job-1"},
                   "tool_response": {"task": {"status": "completed", "exitCode": 0}}}),
        );
        assert_eq!(b.hand_back("a1", "h1", REPORT), Value::Null, "the builder's own run is proven");
    }

    /// A hand-back the hook refused was never delivered: the plain-text report after it is the final one.
    #[test]
    fn a_refused_hand_back_is_not_the_final_report() {
        let b = Bin::new("claims-refused-handback");
        b.builder("a1");
        b.edit("a1", "e1");
        assert!(denial(&b.hand_back("a1", "h1", REPORT)).is_some(), "refused");
        let transcript = b.dir.join("a1.jsonl");
        let lines = [
            json!({"type": "assistant", "message": {"content": [
                {"type": "tool_use", "id": "h1", "name": "SubagentHandback", "input": {"message": REPORT}}]}}),
            json!({"type": "user", "message": {"content": [
                {"type": "tool_result", "tool_use_id": "h1", "is_error": true, "content": "loom: run the tests"}]}}),
        ];
        std::fs::write(&transcript, lines.map(|l| l.to_string()).join("\n")).unwrap();
        let corrected = "Done: refunds built. I did not run the tests.\n\nOwner needed: None";
        b.hook(
            "subagent-stop",
            json!({"session_id": SID, "agent_id": "a1", "hook_event_name": "SubagentStop", "stop_hook_active": false,
                   "last_assistant_message": corrected, "agent_transcript_path": transcript}),
        );
        assert_eq!(b.count("claim.unproven"), 0, "the corrected report claims nothing");
    }

    #[test]
    fn a_plain_text_final_report_is_kept_going_once_then_recorded() {
        let b = Bin::new("claims-stop");
        b.builder("a1");
        b.edit("a1", "e1");
        assert_eq!(b.stop("a1", "Still working on it; tests pass so far.", false), Value::Null, "a progress note");
        let kept = b.stop("a1", REPORT, false);
        assert_eq!(kept["decision"], json!("block"), "{kept}");
        assert!(kept["reason"].as_str().unwrap().contains("\"All tests pass\""), "{kept}");
        assert_eq!(b.count("claim.unproven"), 0, "not recorded while it can still run them");
        assert_eq!(b.stop("a1", REPORT, false), Value::Null, "once per run");
        assert_eq!(b.count("claim.unproven"), 1, "the claim that still stands is recorded");

        b.builder("a2");
        b.edit("a2", "e2");
        b.post("a2", "c1", "Bash", json!({"command": "cargo test"}), json!({"stdout": "test result: ok. 3 passed"}));
        assert_eq!(b.stop("a2", REPORT, false), Value::Null, "proven by a foreground run after the edit");
        b.builder("a3");
        b.edit("a3", "e3");
        assert_eq!(b.stop("a3", REPORT, true), Value::Null, "a stop the hook already kept going is never blocked");
    }
}
