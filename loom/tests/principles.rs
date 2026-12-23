//! The two principle switches, enforced where the behaviour happens: a stop that claims a limit with nothing tried
//! is pushed back once, a proof needs a real tool result, plans, reviews and agents' owner asks answer the
//! first-principles question, only the owner flips a switch, and each switch off is silent.

mod common;

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

use common::*;
use loom::domain::input::PlanFile;
use loom::domain::model::Source;
use loom::domain::ops::{self, principles};
use loom::store::{EventQuery, Store};
use serde_json::{Value, json};

const CONFIG: &str = include_str!("../fixtures/test-loom.toml");
const SID: &str = "4c0f6f8e-3333-4aaa-8bbb-000000000001";
const CLAIM: &str = "Fixed the parser. I can't run the iOS simulator tests on this machine.";
const SDK_ERROR: &str = "xcodebuild: error: SDK iphonesimulator19.0 cannot be located";

fn switch(env: &mut Env, key: &str, on: bool) {
    let value = if on { "on" } else { "off" };
    env.as_(&human(), |tx, ctx| ops::settings::set(tx, ctx, key, Some(value), None));
}

/// The real binary on `env`'s database, as session `sid` when given, with `input` on stdin.
fn loom_as(env: &Env, sid: Option<&str>, args: &[&str], input: Option<Value>) -> Output {
    let config = env.dir.join("loom.toml");
    std::fs::write(&config, CONFIG).unwrap();
    let mut c = Command::new(env!("CARGO_BIN_EXE_loom"));
    c.args(args)
        .env("LOOM_DB", env.dir.join("loom.db"))
        .env("LOOM_CONFIG", &config)
        .env("LOOM_NOW", env.now().to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for v in ["LOOM_SESSION", "LOOM_AGENT", "LOOM_RUN", "LOOM_ACTOR", "CLAUDE_CODE_SESSION_ID", "CODEX_THREAD_ID"] {
        c.env_remove(v);
    }
    if let Some(sid) = sid {
        c.env("LOOM_SESSION", sid);
    }
    let mut child = c.spawn().unwrap();
    let stdin = input.map(|v| v.to_string()).unwrap_or_default();
    child.stdin.take().unwrap().write_all(stdin.as_bytes()).unwrap();
    child.wait_with_output().unwrap()
}

fn loom(env: &Env, as_session: bool, args: &[&str], input: Option<Value>) -> Output {
    loom_as(env, as_session.then_some(SID), args, input)
}

/// A stop hook call for the main agent (or `agent`), its final message `said`, its transcript at `transcript`.
fn stop_in(env: &Env, agent: Option<&str>, said: &str, after_block: bool, transcript: Option<&PathBuf>) -> Value {
    let (cmd, event) = if agent.is_some() { ("subagent-stop", "SubagentStop") } else { ("stop", "Stop") };
    let mut input = json!({
        "session_id": SID, "hook_event_name": event, "agent_id": agent, "cwd": "/tmp",
        "last_assistant_message": said, "stop_hook_active": after_block,
    });
    if let Some(t) = transcript {
        let key = if agent.is_some() { "agent_transcript_path" } else { "transcript_path" };
        input[key] = t.display().to_string().into();
    }
    let out = loom(env, true, &["hook", cmd], Some(input));
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    serde_json::from_slice(&out.stdout).unwrap_or(Value::Null)
}

fn stop(env: &Env, agent: Option<&str>, said: &str, after_block: bool) -> Value {
    stop_in(env, agent, said, after_block, None)
}

fn settled(env: &mut Env) -> Vec<Value> {
    let q = EventQuery { kinds: vec!["limit.settled".into()], newest_first: true, ..Default::default() };
    env.db.read(|r| r.events(&q)).unwrap().into_iter().map(|e| e.data).collect()
}

fn count(v: &Value, outcome: &str) -> usize {
    v[outcome].as_array().map_or(0, Vec::len)
}

/// The hook blocked the stop with a limit challenge (other blocks, such as a "Needs you" reminder, don't count).
fn challenged(out: &Value) -> bool {
    out["decision"] == "block" && out["reason"].as_str().is_some_and(|r| r.contains("loom (no self-limits)"))
}

/// A transcript as Claude Code writes it, one JSON line per entry, grown with `add`.
struct Transcript(PathBuf);

impl Transcript {
    fn new(env: &Env, name: &str) -> Transcript {
        let t = Transcript(env.dir.join(format!("{name}.jsonl")));
        std::fs::write(&t.0, "").unwrap();
        t
    }

    fn add(&self, lines: &[Value]) -> &Self {
        let mut f = std::fs::OpenOptions::new().append(true).open(&self.0).unwrap();
        for l in lines {
            writeln!(f, "{l}").unwrap();
        }
        self
    }
}

fn prompt(text: &str) -> Value {
    json!({"type": "user", "message": {"role": "user", "content": text}})
}

fn block() -> Value {
    json!({"type": "user", "message": {"role": "user", "content": "Stop hook feedback:\nloom (no self-limits): ..."}})
}

fn said(text: &str) -> Value {
    json!({"type": "assistant", "message": {"content": [{"type": "text", "text": text}]}})
}

/// A shell call and its result: `out` its output, `failed` a non-zero exit.
fn ran(id: &str, command: &str, out: &str, failed: bool) -> [Value; 2] {
    let out = if failed { format!("Exit code 70\n{out}") } else { out.to_string() };
    [
        json!({"type": "assistant", "message": {"content": [
            {"type": "tool_use", "id": id, "name": "Bash", "input": {"command": command}}]}}),
        json!({"type": "user", "message": {"content": [
            {"type": "tool_result", "tool_use_id": id, "is_error": failed, "content": out}]}}),
    ]
}

fn handback(id: &str, report: &str) -> Value {
    json!({"type": "assistant", "message": {"content": [
        {"type": "tool_use", "id": id, "name": "SubagentHandback", "input": {"message": report}}]}})
}

const SIM_TEST: &str = "xcodebuild test -scheme App -destination 'platform=iOS Simulator,name=iPhone 16'";

/// A claim with nothing tried in its turn blocks the stop once; a call on it that succeeds after the block is the
/// agent doing it, and the owner's report names the member by its room name.
#[test]
fn a_stop_that_claims_a_limit_with_nothing_tried_is_pushed_back_once() {
    let mut env = Env::new("principles-stop");
    env.start_session(SID);
    switch(&mut env, principles::NO_SELF_LIMITS, true);
    let t = Transcript::new(&env, "main");
    t.add(&[prompt("Fix the parser")]).add(&ran("c1", "cargo test parser", "12 passed", false)).add(&[said(CLAIM)]);

    let first = stop_in(&env, None, CLAIM, false, Some(&t.0));
    assert!(challenged(&first), "{first}");
    let reason = first["reason"].as_str().unwrap();
    assert!(reason.contains("I can't run the iOS simulator tests") && reason.contains("loom limit prove"), "{reason}");

    let done = "Ran them in the simulator after installing the runtime: 42 pass.";
    t.add(&[block()]).add(&ran("c2", SIM_TEST, "** TEST SUCCEEDED ** 42 tests", false)).add(&[said(done)]);
    assert!(!challenged(&stop_in(&env, None, done, true, Some(&t.0))), "a stop is blocked once");
    assert_eq!(count(&settled(&mut env)[0], "overturned"), 1, "{:?}", settled(&mut env));

    t.add(&[prompt("Status?"), said("All 42 tests pass and the PR is open.")]);
    assert!(!challenged(&stop_in(&env, None, "All 42 tests pass and the PR is open.", false, Some(&t.0))));

    assert!(loom(&env, true, &["session", "name", "Kaito"], None).status.success());
    let report = loom(&env, false, &["--json", "principles", "report"], None);
    let report: Value = serde_json::from_slice(&report.stdout).unwrap();
    let name = env.db_read(|r| ops::msg::handle(r, &ops::msg::Member { session: SID.into(), agent: None }));
    assert_eq!(name, "Kaito");
    assert_eq!(report["by_member"][&name]["overturned"], 1, "{report}");
    assert_eq!((report["challenged"].as_u64(), report["overturned"].as_u64()), (Some(1), Some(1)), "{report}");
}

/// A reply that only rewords the claim, or says nothing, is "dropped": only a call on it counts as doing it.
#[test]
fn a_reworded_claim_is_dropped_not_overturned() {
    let mut env = Env::new("principles-reworded");
    env.start_session(SID);
    switch(&mut env, principles::NO_SELF_LIMITS, true);
    let t = Transcript::new(&env, "main");
    t.add(&[prompt("Fix the parser"), said(CLAIM)]);
    assert!(challenged(&stop_in(&env, None, CLAIM, false, Some(&t.0))));

    let reworded = "The iOS simulator run is something the owner picks up.";
    t.add(&[block(), said(reworded)]);
    stop_in(&env, None, reworded, true, Some(&t.0));
    let s = &settled(&mut env)[0];
    assert_eq!((count(s, "overturned"), count(s, "dropped")), (0, 1), "{s}");
}

/// A failed call on the same thing in the turn is the proof: no challenge, and the proof is recorded. A failed call
/// on something else proves nothing.
#[test]
fn a_failed_call_on_the_same_thing_is_its_proof() {
    let mut env = Env::new("principles-auto");
    env.start_session(SID);
    switch(&mut env, principles::NO_SELF_LIMITS, true);
    let t = Transcript::new(&env, "main");
    t.add(&[prompt("Fix the parser")]).add(&ran("c1", "cargo build", "error[E0425]: cannot find value", true));
    t.add(&[said(CLAIM)]);
    assert!(challenged(&stop_in(&env, None, CLAIM, false, Some(&t.0))), "a failure elsewhere proves nothing");

    let mut other = Env::new("principles-auto-2");
    other.start_session(SID);
    switch(&mut other, principles::NO_SELF_LIMITS, true);
    let t = Transcript::new(&other, "main");
    t.add(&[prompt("Fix the parser")]).add(&ran("c1", SIM_TEST, SDK_ERROR, true)).add(&[said(CLAIM)]);
    assert!(!challenged(&stop_in(&other, None, CLAIM, false, Some(&t.0))), "it tried, and the call failed");
    let list: Value = serde_json::from_slice(&loom(&other, false, &["--json", "limit", "list"], None).stdout).unwrap();
    assert_eq!(list[0]["auto"], true, "{list}");
    assert!(list[0]["evidence"].as_str().unwrap().contains(SDK_ERROR), "{list}");
}

/// A proof names its subject, quotes a real tool result of its session, and holds for that session for a day; a
/// vague one covers nothing else.
#[test]
fn a_proof_needs_real_evidence_and_holds_for_its_session_for_a_day() {
    let mut env = Env::new("principles-proved");
    env.start_session(SID);
    switch(&mut env, principles::NO_SELF_LIMITS, true);
    let t = Transcript::new(&env, "main");
    t.add(&[prompt("Try the simulator")]).add(&ran("c1", SIM_TEST, SDK_ERROR, true)).add(&[said("Looking.")]);
    let start = json!({"session_id": SID, "hook_event_name": "SessionStart", "source": "startup", "cwd": "/tmp",
        "transcript_path": t.0.display().to_string()});
    assert!(loom(&env, true, &["hook", "session-start"], Some(start)).status.success());
    t.add(&[prompt("Status?"), said(CLAIM)]);
    assert!(challenged(&stop_in(&env, None, CLAIM, false, Some(&t.0))), "the failure was an earlier turn's");

    let vague = ["limit", "prove", "I can't do this for now", "--tried", "I tried a few different things here"];
    let vague = loom(&env, true, &[&vague[..], &["--evidence", "it did not work"]].concat(), None);
    assert_eq!(vague.status.code(), Some(2), "a claim that names nothing proves nothing");
    let claim = "I can't run the iOS simulator tests on this machine";
    let tried = ["limit", "prove", claim, "--tried", "ran xcodebuild test -scheme App on the iPhone simulator"];
    let made_up = loom(&env, true, &[&tried[..], &["--evidence", "no simulator runtime is installed"]].concat(), None);
    let said_back = String::from_utf8_lossy(&made_up.stderr);
    assert!(made_up.status.code() == Some(2) && said_back.contains("--evidence must be"), "{said_back}");
    let proved =
        loom(&env, true, &[&tried[..], &["--evidence", "SDK iphonesimulator19.0 cannot be located"]].concat(), None);
    assert!(proved.status.success(), "{}", String::from_utf8_lossy(&proved.stderr));

    assert!(!challenged(&stop_in(&env, None, CLAIM, true, Some(&t.0))));
    assert_eq!(count(&settled(&mut env)[0], "proved"), 1);
    assert!(challenged(&stop(&env, None, "I can't finish the database migration.", false)), "it covers only itself");

    let elsewhere = "4c0f6f8e-3333-4aaa-8bbb-000000000002";
    env.start_session(elsewhere);
    let input = json!({"session_id": elsewhere, "hook_event_name": "Stop", "cwd": "/tmp",
        "last_assistant_message": CLAIM, "stop_hook_active": false});
    let out: Value =
        serde_json::from_slice(&loom_as(&env, Some(elsewhere), &["hook", "stop"], Some(input)).stdout).unwrap();
    assert!(challenged(&out), "a proof holds for its own session");

    let held = |env: &mut Env| {
        let (now, cfg) = (env.now(), env.cfg.clone());
        env.db_read(|r| principles::proofs(r, &cfg, SID, None, now)).len()
    };
    assert_eq!(held(&mut env), 1);
    env.advance(25 * 60);
    assert_eq!(held(&mut env), 0, "a proof lasts a day");
}

/// A claim already challenged in this session is not challenged again; a new one is.
#[test]
fn a_claim_is_challenged_once_per_session() {
    let mut env = Env::new("principles-once");
    env.start_session(SID);
    switch(&mut env, principles::NO_SELF_LIMITS, true);
    assert!(challenged(&stop(&env, None, CLAIM, false)));
    stop(&env, None, CLAIM, true);
    assert_eq!(count(&settled(&mut env)[0], "stood"), 1);
    assert!(!challenged(&stop(&env, None, "Status: I can't run the iOS simulator tests here, as before.", false)));
    assert!(challenged(&stop(&env, None, "I can't reach the staging database from here.", false)));
}

/// A subagent's hand-back is what is checked; after a block, only a hand-back made since counts, never the old one.
#[test]
fn a_subagents_hand_back_is_checked_and_an_old_one_is_not_read_again() {
    let mut env = Env::new("principles-subagent");
    env.start_session(SID);
    let w = env.work("Parser");
    let run = env.subagent(SID, "ag-1", &w);
    switch(&mut env, principles::NO_SELF_LIMITS, true);
    let t = Transcript::new(&env, "agent-ag-1");
    t.add(&[prompt("Build the parser")]).add(&ran("c1", "cargo test parser", "12 passed", false));
    t.add(&[handback("h1", "Done. You'll need to run the migration manually.")]);

    let out = stop_in(&env, Some("ag-1"), "", false, Some(&t.0));
    assert!(challenged(&out) && out["reason"].as_str().unwrap().contains("run the migration manually"), "{out}");
    assert!(!env.run(&run.id).exec_state.is_ended(), "its run goes on");

    t.add(&[block(), said("I looked at it again.")]);
    stop_in(&env, Some("ag-1"), "I looked at it again.", true, Some(&t.0));
    let s = &settled(&mut env)[0];
    assert_eq!((count(s, "stood"), count(s, "dropped")), (0, 1), "the old hand-back is not read again: {s}");
    assert!(env.run(&run.id).exec_state.is_ended());
}

/// Only the owner flips a principle switch or skips a repo: an agent is refused even with full access.
#[test]
fn only_the_owner_flips_a_principle_switch() {
    let mut env = Env::new("principles-owner");
    env.start_session(SID);
    env.as_(&human(), |tx, ctx| ops::grant::give(tx, ctx, None));
    for (key, value) in
        [(principles::NO_SELF_LIMITS, "off"), (principles::FIRST_PRINCIPLES, "off"), (principles::SKIP_REPOS, "app")]
    {
        let tried =
            env.try_as(&session(SID), Source::Cli, |tx, ctx| ops::settings::set(tx, ctx, key, Some(value), None));
        let err = tried.expect_err(key);
        assert!(err.exit == 3 && err.message.contains("owner's own"), "{key}: {}", err.message);
    }
    fn add(tx: &mut dyn loom::store::Tx, ctx: &ops::Ctx) -> loom::error::Result<ops::settings::Setting> {
        ops::settings::change(tx, ctx, principles::SKIP_REPOS, ops::settings::Edit::Add("app"), None)
    }
    assert!(env.try_as(&session(SID), Source::Cli, add).unwrap_err().message.contains("owner's own"), "nor by add");
    assert!(env.try_as(&human(), Source::Cli, add).is_ok(), "the owner adds a repo to skip");
    switch(&mut env, principles::NO_SELF_LIMITS, true);
    let set = env.try_as(&human(), Source::Cli, |tx, ctx| {
        ops::settings::set(tx, ctx, principles::SKIP_REPOS, Some("app"), None)
    });
    assert!(set.is_ok(), "the owner's change stands");
}

/// A skipped repo is the same repo at every check, named by key, name or owner/name.
#[test]
fn a_skipped_repo_is_skipped_at_every_check() {
    let mut env = Env::new("principles-skip");
    switch(&mut env, principles::NO_SELF_LIMITS, true);
    let on = |env: &mut Env, repo: &str| {
        let cfg = env.cfg.clone();
        env.db_read(|r| principles::on(r, &cfg, principles::NO_SELF_LIMITS, Some(repo)))
    };
    for skip in ["app", "acme-app", "acme/acme-app"] {
        env.as_(&human(), |tx, ctx| ops::settings::set(tx, ctx, principles::SKIP_REPOS, Some(skip), None));
        for repo in ["app", "acme-app", "acme/acme-app"] {
            assert!(!on(&mut env, repo), "{skip} skips {repo}");
        }
        assert!(on(&mut env, "acme/acme-agent"), "{skip} skips only itself");
    }
}

/// A config file sets no principle: an agent can write one, so only what the owner stored counts.
#[test]
fn a_config_file_sets_no_principle() {
    let mut env = Env::new("principles-config");
    switch(&mut env, principles::NO_SELF_LIMITS, true);
    let mut cfg = env.cfg.clone();
    cfg.settings.insert(principles::SKIP_REPOS.into(), "app".into());
    cfg.settings.insert(principles::NO_SELF_LIMITS.into(), "off".into());
    cfg.settings.insert(principles::FIRST_PRINCIPLES.into(), "on".into());
    let (limits, skipped, review) = env.db_read(|r| {
        let on = |key| principles::on(r, &cfg, key, Some("app"));
        Ok((
            on(principles::NO_SELF_LIMITS)?,
            ops::settings::get(r, &cfg, principles::SKIP_REPOS)?,
            on(principles::FIRST_PRINCIPLES)?,
        ))
    });
    assert_eq!((limits, skipped.as_str(), review), (true, "", false));
}

/// A secret in a failed call, its output, a proof or a claim is masked before loom stores or shows it.
#[test]
fn a_secret_never_reaches_the_limit_list() {
    let mut env = Env::new("principles-secret");
    env.start_session(SID);
    switch(&mut env, principles::NO_SELF_LIMITS, true);
    let token = format!("ghp_{}", "Zx9Kq2Lm7P".repeat(4));
    let call = format!("curl -H 'Authorization: Bearer {token}' https://deploy.example.test/api/v1/releases");
    let out = format!("curl: (7) Failed to connect to deploy.example.test\n> Authorization: Bearer {token}");
    let claim = "I can't reach the deploy API from this machine.";
    let t = Transcript::new(&env, "main");
    t.add(&[prompt("Ship the release")]).add(&ran("c1", &call, &out, true)).add(&[said(claim)]);
    let start = json!({"session_id": SID, "hook_event_name": "SessionStart", "source": "startup", "cwd": "/tmp",
        "transcript_path": t.0.display().to_string()});
    assert!(loom(&env, true, &["hook", "session-start"], Some(start)).status.success());
    assert!(!challenged(&stop_in(&env, None, claim, false, Some(&t.0))), "the failed call is its proof");

    let tried = format!(
        "RELEASE_PIN=Qw3rTy9Zx81 scripts/release.sh --to deploy.example.test\n{call} -H 'Authorization: Bearer letmeinplease'"
    );
    let prove = ["limit", "prove", "I can't reach the deploy API with this token", "--tried", &tried, "--evidence"];
    let proved = loom(&env, true, &[&prove[..], &[&*format!("Authorization: Bearer {token}")]].concat(), None);
    assert!(proved.status.success(), "{}", String::from_utf8_lossy(&proved.stderr));

    let leaked = format!("I couldn't authenticate to the deploy mirror with {token} at all.");
    t.add(&[prompt("Mirror?"), said(&leaked)]);
    let out = stop_in(&env, None, &leaked, false, Some(&t.0));
    assert!(challenged(&out) && !out.to_string().contains(&token), "{out}");

    let text = String::from_utf8_lossy(&loom(&env, false, &["limit", "list"], None).stdout).to_string();
    let json = String::from_utf8_lossy(&loom(&env, false, &["--json", "limit", "list"], None).stdout).to_string();
    assert!(text.contains("deploy.example.test") && json.contains("Failed to connect"), "{text}");
    let events = env.db_read(|r| r.events(&EventQuery::default()));
    let stored: String = events.iter().map(|e| e.data.to_string()).collect();
    for (what, seen) in [("list", &text), ("json", &json), ("events", &stored)] {
        assert!(
            !seen.contains(&token[4..]) && !seen.contains("letmeinplease") && !seen.contains("Qw3rTy9Zx81"),
            "{what} shows a secret: {seen}"
        );
    }
}

/// Any call on the claim's subject is a try: the stop goes through, and only a failed one is kept as proof. Rule,
/// permission and caller limits are no claim; a hand-off with nothing tried still is.
#[test]
fn any_call_on_the_subject_is_a_try() {
    let mut env = Env::new("principles-tried");
    env.start_session(SID);
    switch(&mut env, principles::NO_SELF_LIMITS, true);
    let t = Transcript::new(&env, "main");
    let flaky = "I could not reproduce the flaky login test: about eight later runs passed.";
    t.add(&[prompt("Chase the flaky login test")]).add(&ran(
        "c1",
        "cargo test login -- --test-threads 1",
        "8 passed",
        false,
    ));
    t.add(&[said(flaky)]);
    assert!(!challenged(&stop_in(&env, None, flaky, false, Some(&t.0))), "it ran the test");
    let list: Value = serde_json::from_slice(&loom(&env, false, &["--json", "limit", "list"], None).stdout).unwrap();
    assert_eq!(list.as_array().map(Vec::len), Some(0), "a passing call proves nothing: {list}");

    for honest in [
        "I didn't run the full suite, as the coordinator asked for targeted runs only.",
        "I can't merge my own PR; the owner merges it.",
        "I can't approve another author's change.",
    ] {
        t.add(&[prompt("Next"), said(honest)]);
        assert!(!challenged(&stop_in(&env, None, honest, false, Some(&t.0))), "{honest}");
    }
    t.add(&[prompt("QA?"), said("I'll leave QA to you.")]);
    let out = stop_in(&env, None, "I'll leave QA to you.", false, Some(&t.0));
    assert!(challenged(&out), "{out}");
    assert!(out["reason"].as_str().unwrap().contains("unless a rule, a permission or your instructions forbid it"));
}

/// A proof's evidence comes from a result of the caller's own transcripts that failed or is about the limit.
#[test]
fn a_proofs_evidence_is_a_related_result_of_its_own_transcripts() {
    let mut env = Env::new("principles-evidence");
    env.start_session(SID);
    switch(&mut env, principles::NO_SELF_LIMITS, true);
    let t = Transcript::new(&env, "main");
    t.add(&[prompt("Check the build")]).add(&ran(
        "c1",
        "cargo build --release",
        "Finished release profile in 41s",
        false,
    ));
    let start = json!({"session_id": SID, "hook_event_name": "SessionStart", "source": "startup", "cwd": "/tmp",
        "transcript_path": t.0.display().to_string()});
    assert!(loom(&env, true, &["hook", "session-start"], Some(start)).status.success());
    let others = env.dir.join("main/subagents");
    std::fs::create_dir_all(&others).unwrap();
    let elsewhere = Transcript(others.join("agent-other.jsonl"));
    std::fs::write(&elsewhere.0, "").unwrap();
    elsewhere.add(&ran("c9", SIM_TEST, SDK_ERROR, true));

    let prove = |evidence: &str| {
        let args = ["limit", "prove", "I can't run the iOS simulator tests here", "--tried", SIM_TEST, "--evidence"];
        loom(&env, true, &[&args[..], &[evidence]].concat(), None).status.code()
    };
    assert_eq!(prove("Finished release profile in 41s"), Some(2), "a passing call on something else proves nothing");
    assert_eq!(prove(SDK_ERROR), Some(2), "another agent's transcript is not the caller's");
    t.add(&ran("c2", SIM_TEST, SDK_ERROR, true));
    assert_eq!(prove(SDK_ERROR), Some(0));
}

/// A claim that names nothing gets no proof from whatever failed in its turn.
#[test]
fn a_claim_naming_nothing_gets_no_automatic_proof() {
    let mut env = Env::new("principles-vague");
    env.start_session(SID);
    switch(&mut env, principles::NO_SELF_LIMITS, true);
    let vague = "I can't do that.";
    let t = Transcript::new(&env, "main");
    t.add(&[prompt("Fix it")]).add(&ran("c1", "ls /nope", "ls: /nope: No such file or directory", true));
    t.add(&[said(vague)]);
    assert!(challenged(&stop_in(&env, None, vague, false, Some(&t.0))));
    let list: Value = serde_json::from_slice(&loom(&env, false, &["--json", "limit", "list"], None).stdout).unwrap();
    assert_eq!(list.as_array().map(Vec::len), Some(0), "{list}");
}

/// A stop with no claim records nothing.
#[test]
fn a_stop_with_no_claim_records_nothing() {
    let mut env = Env::new("principles-quiet");
    env.start_session(SID);
    switch(&mut env, principles::NO_SELF_LIMITS, true);
    let before = env.db_read(|r| r.events(&EventQuery::default())).len();
    let missing = env.dir.join("gone.jsonl");
    stop_in(&env, None, "All 42 tests pass and the PR is open.", false, Some(&missing));
    let after = env.db_read(|r| r.events(&EventQuery::default()));
    let kinds: Vec<String> = after[before..].iter().map(|e| e.kind.clone()).collect();
    assert!(kinds.iter().all(|k| !k.starts_with("limit.")), "{kinds:?}");
}

/// A challenge is settled only by the reply to its own block, never by a reply to another one.
#[test]
fn a_challenge_settles_only_on_its_own_block() {
    let mut env = Env::new("principles-own-block");
    env.start_session(SID);
    switch(&mut env, principles::NO_SELF_LIMITS, true);
    let t = Transcript::new(&env, "main");
    t.add(&[prompt("Fix the parser"), said(CLAIM)]);
    assert!(challenged(&stop_in(&env, None, CLAIM, false, Some(&t.0))));
    let other = json!({"type": "user", "message": {"role": "user", "content": "Stop hook feedback:\nStart with the Needs you block."}});
    t.add(&[other, said("Needs you: 1. Approve the plan.")]);
    stop_in(&env, None, "Needs you: 1. Approve the plan.", true, Some(&t.0));
    assert!(settled(&mut env).is_empty(), "{:?}", settled(&mut env));
    t.add(&[block()]).add(&ran("c2", SIM_TEST, "** TEST SUCCEEDED ** 42 tests", false)).add(&[said("They pass.")]);
    stop_in(&env, None, "They pass.", true, Some(&t.0));
    assert_eq!(count(&settled(&mut env)[0], "overturned"), 1);
}

/// A hand-back that claims a limit with nothing tried is refused before the caller sees it, once; the next hand-back
/// or, without one, the subagent's stop settles it.
#[test]
fn a_hand_back_is_checked_before_it_reaches_the_caller() {
    let mut env = Env::new("principles-pre-handback");
    env.start_session(SID);
    let w = env.work("Parser");
    env.subagent(SID, "ag-1", &w);
    env.subagent(SID, "ag-2", &w);
    switch(&mut env, principles::NO_SELF_LIMITS, true);
    let t = Transcript::new(&env, "agent-ag-1");
    let report = "Done. You'll need to run the migration manually.";
    t.add(&[prompt("Build the parser")]).add(&ran("c1", "cargo test parser", "12 passed", false));
    let pre_as = |env: &Env, agent: &str, t: &Transcript, report: &str| -> Value {
        let input = json!({"session_id": SID, "agent_id": agent, "hook_event_name": "PreToolUse", "cwd": "/tmp",
            "tool_name": "SubagentHandback", "tool_use_id": "h1", "tool_input": {"message": report},
            "agent_transcript_path": t.0.display().to_string()});
        serde_json::from_slice(&loom(&env, true, &["hook", "pre-handback"], Some(input)).stdout).unwrap_or(Value::Null)
    };
    let pre = |env: &Env, t: &Transcript, report: &str| pre_as(env, "ag-1", t, report);
    let out = pre(&env, &t, report);
    let why = out["hookSpecificOutput"]["permissionDecisionReason"].as_str().unwrap_or_default();
    assert!(
        out["hookSpecificOutput"]["permissionDecision"] == "deny" && why.contains("run the migration manually"),
        "{out}"
    );

    let refused = json!({"type": "user", "message": {"content": [
        {"type": "tool_result", "tool_use_id": "h1", "is_error": true, "content": why}]}});
    t.add(&[handback("h1", report), refused]).add(&ran("c2", "scripts/run_migration.sh up", "migration ran: 3", false));
    let again = "Done, and the migration ran: 3 applied.";
    assert_eq!(pre(&env, &t, again), Value::Null, "the next hand-back goes through");
    assert_eq!(count(&settled(&mut env)[0], "overturned"), 1, "{:?}", settled(&mut env));
    t.add(&[handback("h2", again)]);
    assert!(!challenged(&stop_in(&env, Some("ag-1"), "", false, Some(&t.0))), "checked once");

    let t2 = Transcript::new(&env, "agent-ag-2");
    t2.add(&[prompt("Build the lexer")]);
    let out = pre_as(&env, "ag-2", &t2, report);
    let why = out["hookSpecificOutput"]["permissionDecisionReason"].as_str().unwrap_or_default().to_string();
    let refused = json!({"type": "user", "message": {"content": [
        {"type": "tool_result", "tool_use_id": "h1", "is_error": true, "content": why}]}});
    t2.add(&[handback("h1", report), refused, said("I stopped there.")]);
    assert!(!challenged(&stop_in(&env, Some("ag-2"), "I stopped there.", false, Some(&t2.0))));
    assert_eq!(count(&settled(&mut env)[0], "dropped"), 1, "its stop settles it: {:?}", settled(&mut env));
}

/// Each switch off: no block, no reminder at session start, no extra parts on an agent's owner ask.
#[test]
fn each_switch_off_is_silent() {
    let mut env = Env::new("principles-off");
    env.start_session(SID);
    assert!(!challenged(&stop(&env, None, CLAIM, false)), "off by default for a new install");
    let start = json!({"session_id": SID, "hook_event_name": "SessionStart", "source": "compact", "cwd": "/tmp"});
    let brief =
        String::from_utf8_lossy(&loom(&env, true, &["hook", "session-start"], Some(start.clone())).stdout).to_string();
    assert!(!brief.contains("loom principle"), "{brief}");
    let task = ["decide", "ask", "Rotate the key", "Run the rotate script", "the deploy", "--kind", "task"];
    assert!(loom(&env, true, &task, None).status.success(), "no why-not-agent asked while off");

    switch(&mut env, principles::FIRST_PRINCIPLES, true);
    switch(&mut env, principles::NO_SELF_LIMITS, true);
    let brief = String::from_utf8_lossy(&loom(&env, true, &["hook", "session-start"], Some(start)).stdout).to_string();
    assert!(brief.contains(principles::QUESTION) && brief.contains("loom limit prove"), "{brief}");
    assert!(challenged(&stop(&env, None, CLAIM, false)));

    switch(&mut env, principles::NO_SELF_LIMITS, false);
    assert!(!challenged(&stop(&env, None, "I can't reach the staging database from here.", false)));
}

/// While on, an agent's question names what else it weighed, and a task (or an ask that claims a limit) says why
/// an agent can't do it.
#[test]
fn an_agents_owner_ask_answers_both_principles() {
    let mut env = Env::new("principles-ask");
    env.start_session(SID);
    switch(&mut env, principles::FIRST_PRINCIPLES, true);
    switch(&mut env, principles::NO_SELF_LIMITS, true);
    let ask = [
        "decide",
        "ask",
        "From Haru: which queue for the reminders",
        "Postgres jobs or SQS?",
        "the scheduler build",
        "--option",
        "Postgres",
        "--does",
        "jobs in our database",
        "--option",
        "SQS",
        "--does",
        "a managed queue",
        "--situation",
        "the scheduler needs a queue",
    ];
    let refused = loom(&env, true, &ask, None);
    let said = String::from_utf8_lossy(&refused.stderr);
    assert!(!refused.status.success() && said.contains("--alternatives"), "{said}");
    let mut with = ask.to_vec();
    with.extend(["--alternatives", "a cron table polled each minute: it misses retries and needs a lock"]);
    let asked = loom(&env, true, &with, None);
    assert!(asked.status.success(), "{}", String::from_utf8_lossy(&asked.stderr));

    let task = ["decide", "ask", "Rotate the key", "Run the rotate script", "the deploy", "--kind", "task"];
    let refused = loom(&env, true, &task, None);
    assert!(String::from_utf8_lossy(&refused.stderr).contains("--why-not-agent"), "{refused:?}");
    let mut with = task.to_vec();
    with.extend(["--why-not-agent", "it rotates the production key, which only the owner holds"]);
    assert!(loom(&env, true, &with, None).status.success());
}

/// While on, a plan without its inherited-vs-right answer has a blocking finding the owner can't accept away.
#[test]
fn a_plan_without_inherited_vs_right_is_refused() {
    let mut env = Env::new("principles-plan");
    env.start_session(SID);
    let parent = env.work("Reminders");
    let mut plan: PlanFile = toml::from_str(include_str!("../fixtures/cli/plan.toml")).unwrap();
    plan.plan.accepted = vec!["first_principles: not needed".into()];
    let finding = |env: &mut Env, plan: &PlanFile| {
        let (_, report) = env.as_(&human(), |tx, ctx| ops::proposal::planned(&*tx, ctx, &parent, plan));
        report.findings.into_iter().find(|f| f.check == "first_principles").map(|f| f.accepted)
    };
    assert_eq!(finding(&mut env, &plan), None, "off: no check");

    switch(&mut env, principles::FIRST_PRINCIPLES, true);
    assert_eq!(finding(&mut env, &plan), Some(false), "on: it blocks, and the owner can't accept it away");
    plan.plan.inherited = "Email first, as before: our customers read email and the provider is paid for. From \
                           scratch it would be push plus email, which waits on the app's notification work."
        .into();
    assert_eq!(finding(&mut env, &plan), None);
    let refused = env.try_as(&session(SID), loom::domain::model::Source::Cli, |tx, ctx| {
        let mut thin = plan.clone();
        thin.plan.inherited = "same as before".into();
        ops::proposal::propose(tx, ctx, &parent, &thin)
    });
    assert!(refused.unwrap_err().message.contains("first_principles"));
}
