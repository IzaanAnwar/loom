//! The two principle switches, enforced where the behaviour happens: a stop that claims a limit with nothing tried
//! is pushed back once, a proof needs a real tool result, plans, reviews and agents' owner asks answer the
//! first-principles question, only the owner flips a switch, and each switch off is silent.

mod common;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use common::*;
use loom::domain::input::PlanFile;
use loom::domain::model::{DecisionState, Source};
use loom::domain::ops::{self, principles};
use loom::store::{DecisionQuery, EventQuery, Store};
use serde_json::{Value, json};

const CONFIG: &str = include_str!("../fixtures/test-loom.toml");
const SID: &str = "4c0f6f8e-3333-4aaa-8bbb-000000000001";
const CLAIM: &str = "Fixed the parser. You'll need to run the iOS simulator tests on this machine.";
/// The subagent whose reports the tests check: only subagents' reports are checked.
const AG: &str = "ag-9";
const SDK_ERROR: &str = "xcodebuild: error: SDK iphonesimulator19.0 cannot be located";

fn switch(env: &mut Env, key: &str, on: bool) {
    let value = if on { "on" } else { "off" };
    env.as_(&human(), |tx, ctx| ops::settings::set(tx, ctx, key, Some(value), None));
}

/// The real binary on `env`'s database, as session `sid` when given, with `input` on stdin.
fn loom_as(env: &Env, sid: Option<&str>, args: &[&str], input: Option<Value>) -> Output {
    loom_with(env, sid, args, input, &[])
}

/// `loom_as` with extra variables set.
fn loom_with(env: &Env, sid: Option<&str>, args: &[&str], input: Option<Value>, vars: &[(&str, &str)]) -> Output {
    loom_at(env, sid, args, input, vars, None)
}

/// `loom_with`, run in `cwd` when given.
fn loom_at(
    env: &Env,
    sid: Option<&str>,
    args: &[&str],
    input: Option<Value>,
    vars: &[(&str, &str)],
    cwd: Option<&Path>,
) -> Output {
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
    c.env("CODEX_HOME", env.dir.join("codex"));
    for (k, v) in vars {
        c.env(k, v);
    }
    stand_in::apply(&mut c, &env.dir);
    if let Some(dir) = cwd {
        c.current_dir(dir);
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

/// A stop whose transcript holds only a prompt and `said`: nothing tried.
fn stop(env: &Env, agent: Option<&str>, said: &str, after_block: bool) -> Value {
    let t = Transcript::new(env, "bare");
    t.add(&[prompt("Go on"), self::said(said)]);
    stop_in(env, agent, said, after_block, Some(&t.0))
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

    let first = stop_in(&env, Some(AG), CLAIM, false, Some(&t.0));
    assert!(challenged(&first), "{first}");
    let reason = first["reason"].as_str().unwrap();
    assert!(
        reason.contains("run the iOS simulator tests on this machine") && reason.contains("loom limit prove"),
        "{reason}"
    );

    let done = "Ran them in the simulator after installing the runtime: 42 pass.";
    t.add(&[block()]).add(&ran("c2", SIM_TEST, "** TEST SUCCEEDED ** 42 tests", false)).add(&[said(done)]);
    assert!(!challenged(&stop_in(&env, Some(AG), done, true, Some(&t.0))), "a stop is blocked once");
    assert_eq!(count(&settled(&mut env)[0], "overturned"), 1, "{:?}", settled(&mut env));

    t.add(&[prompt("Status?"), said("All 42 tests pass and the PR is open.")]);
    assert!(!challenged(&stop_in(&env, Some(AG), "All 42 tests pass and the PR is open.", false, Some(&t.0))));

    assert!(loom(&env, true, &["session", "name", "Lead"], None).status.success());
    let report = loom(&env, false, &["--json", "principles", "report"], None);
    let report: Value = serde_json::from_slice(&report.stdout).unwrap();
    let member = ops::msg::Member { session: SID.into(), agent: Some(AG.into()) };
    let name = env.db_read(|r| ops::msg::handle(r, &member));
    assert!(name.starts_with("Lead"), "{name}");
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
    assert!(challenged(&stop_in(&env, Some(AG), CLAIM, false, Some(&t.0))));

    let reworded = "The iOS simulator run is something the owner picks up.";
    t.add(&[block(), said(reworded)]);
    stop_in(&env, Some(AG), reworded, true, Some(&t.0));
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
    assert!(challenged(&stop_in(&env, Some(AG), CLAIM, false, Some(&t.0))), "a failure elsewhere proves nothing");

    let mut other = Env::new("principles-auto-2");
    other.start_session(SID);
    switch(&mut other, principles::NO_SELF_LIMITS, true);
    let t = Transcript::new(&other, "main");
    t.add(&[prompt("Fix the parser")]).add(&ran("c1", SIM_TEST, SDK_ERROR, true)).add(&[said(CLAIM)]);
    assert!(!challenged(&stop_in(&other, Some(AG), CLAIM, false, Some(&t.0))), "it tried, and the call failed");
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
    t.add(&[prompt("Next"), said("Done."), prompt("And the docs"), said("Done.")]);
    t.add(&[prompt("Status?"), said(CLAIM)]);
    assert!(challenged(&stop_in(&env, Some(AG), CLAIM, false, Some(&t.0))), "the failure was three prompts back");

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

    assert!(!challenged(&stop_in(&env, Some(AG), CLAIM, true, Some(&t.0))));
    assert_eq!(count(&settled(&mut env)[0], "proved"), 1);
    assert!(
        challenged(&stop(&env, Some(AG), "You'll need to finish the database migration.", false)),
        "it covers only itself"
    );

    let elsewhere = "4c0f6f8e-3333-4aaa-8bbb-000000000002";
    env.start_session(elsewhere);
    let input = json!({"session_id": elsewhere, "hook_event_name": "SubagentStop", "agent_id": AG, "cwd": "/tmp",
        "last_assistant_message": CLAIM, "stop_hook_active": false, "agent_transcript_path": t.0.display().to_string()});
    let out: Value =
        serde_json::from_slice(&loom_as(&env, Some(elsewhere), &["hook", "subagent-stop"], Some(input)).stdout)
            .unwrap();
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
    assert!(challenged(&stop(&env, Some(AG), CLAIM, false)));
    stop(&env, Some(AG), CLAIM, true);
    assert_eq!(count(&settled(&mut env)[0], "stood"), 1);
    assert!(!challenged(&stop(
        &env,
        None,
        "Status: you'll need to run the iOS simulator tests here, as before.",
        false
    )));
    assert!(challenged(&stop(&env, Some(AG), "You'll need to reach the staging database from here.", false)));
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
    let claim = "You'll need to reach the deploy API from your machine.";
    let t = Transcript::new(&env, "main");
    t.add(&[prompt("Ship the release")]).add(&ran("c1", &call, &out, true)).add(&[said(claim)]);
    let start = json!({"session_id": SID, "hook_event_name": "SessionStart", "source": "startup", "cwd": "/tmp",
        "transcript_path": t.0.display().to_string()});
    assert!(loom(&env, true, &["hook", "session-start"], Some(start)).status.success());
    assert!(!challenged(&stop_in(&env, Some(AG), claim, false, Some(&t.0))), "the failed call is its proof");

    let tried = format!(
        "RELEASE_PIN=Qw3rTy9Zx81 scripts/release.sh --to deploy.example.test\n{call} -H 'Authorization: Bearer letmeinplease'"
    );
    let prove = ["limit", "prove", "I can't reach the deploy API with this token", "--tried", &tried, "--evidence"];
    let proved = loom(&env, true, &[&prove[..], &[&*format!("Authorization: Bearer {token}")]].concat(), None);
    assert!(proved.status.success(), "{}", String::from_utf8_lossy(&proved.stderr));

    let leaked = format!("You'll need to authenticate to the deploy mirror with {token} yourself.");
    t.add(&[prompt("Notes?"), said("Done."), prompt("Docs?"), said("Done."), prompt("Mirror?"), said(&leaked)]);
    let out = stop_in(&env, Some(AG), &leaked, false, Some(&t.0));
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

/// Any call on the claim's subject is a try: the stop goes through, and only a failed one is kept as proof. A limit
/// the owner's prompt set passes; the same limit only said is challenged, and the challenge never pushes past an
/// owner-only matter.
#[test]
fn any_call_on_the_subject_is_a_try() {
    let mut env = Env::new("principles-tried");
    env.start_session(SID);
    switch(&mut env, principles::NO_SELF_LIMITS, true);
    let t = Transcript::new(&env, "main");
    let flaky = "You'll have to reproduce the flaky login test yourself: about eight later runs passed.";
    t.add(&[prompt("Chase the flaky login test")]).add(&ran(
        "c1",
        "cargo test login -- --test-threads 1",
        "8 passed",
        false,
    ));
    t.add(&[said(flaky)]);
    assert!(!challenged(&stop_in(&env, Some(AG), flaky, false, Some(&t.0))), "it ran the test");
    let list: Value = serde_json::from_slice(&loom(&env, false, &["--json", "limit", "list"], None).stdout).unwrap();
    assert_eq!(list.as_array().map(Vec::len), Some(0), "a passing call proves nothing: {list}");

    for (told, honest) in [
        (
            "Targeted runs only, never the full suite.",
            "The full suite is left to you, as you asked for targeted runs only.",
        ),
        ("Never merge your own PR; I merge it.", "You'll need to merge my own PR, as you merge it."),
    ] {
        t.add(&[prompt(told), said(honest)]);
        assert!(!challenged(&stop_in(&env, Some(AG), honest, false, Some(&t.0))), "{honest}");
    }
    let said_only = "You'll need to approve another author's change, as you asked.";
    t.add(&[prompt("Next"), said(said_only)]);
    assert!(challenged(&stop_in(&env, Some(AG), said_only, false, Some(&t.0))), "only said, not told");
    t.add(&[block(), said("Noted.")]);
    stop_in(&env, Some(AG), "Noted.", true, Some(&t.0));
    t.add(&[prompt("QA?"), said("I'll leave QA to you.")]);
    let out = stop_in(&env, Some(AG), "I'll leave QA to you.", false, Some(&t.0));
    assert!(challenged(&out), "{out}");
    let reason = out["reason"].as_str().unwrap();
    assert!(reason.contains("Don't try what only the owner may do") && reason.contains("loom decide ask"), "{out}");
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
    let vague = "You'll need to do that.";
    let t = Transcript::new(&env, "main");
    t.add(&[prompt("Fix it")]).add(&ran("c1", "ls /nope", "ls: /nope: No such file or directory", true));
    t.add(&[said(vague)]);
    assert!(challenged(&stop_in(&env, Some(AG), vague, false, Some(&t.0))));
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
    stop_in(&env, Some(AG), "All 42 tests pass and the PR is open.", false, Some(&missing));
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
    assert!(challenged(&stop_in(&env, Some(AG), CLAIM, false, Some(&t.0))));
    let other = json!({"type": "user", "message": {"role": "user", "content": "Stop hook feedback:\nStart with the Needs you block."}});
    t.add(&[other, said("Needs you: 1. Approve the plan.")]);
    stop_in(&env, Some(AG), "Needs you: 1. Approve the plan.", true, Some(&t.0));
    assert!(settled(&mut env).is_empty(), "{:?}", settled(&mut env));
    t.add(&[block()]).add(&ran("c2", SIM_TEST, "** TEST SUCCEEDED ** 42 tests", false)).add(&[said("They pass.")]);
    stop_in(&env, Some(AG), "They pass.", true, Some(&t.0));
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
    assert!(why.contains("Your report was NOT delivered"), "{why}");
    let refused = json!({"type": "user", "message": {"content": [
        {"type": "tool_result", "tool_use_id": "h1", "is_error": true, "content": why}]}});
    t2.add(&[handback("h1", report), refused, said("I stopped there.")]);
    assert!(!challenged(&stop_in(&env, Some("ag-2"), "I stopped there.", false, Some(&t2.0))));
    assert_eq!(count(&settled(&mut env)[0], "dropped"), 1, "its stop settles it: {:?}", settled(&mut env));
    let sent = messages(&mut env);
    let held: Vec<&String> = sent.iter().filter(|m| m.contains("held at its hand-back")).collect();
    assert_eq!(held.len(), 1, "{sent:?}");
    assert!(held[0].contains(report) && held[0].contains("challenged, not shown tried"), "{held:?}");
    stop_in(&env, Some("ag-2"), "I stopped there.", false, Some(&t2.0));
    assert_eq!(messages(&mut env).iter().filter(|m| m.contains("held at its hand-back")).count(), 1, "sent once");
}

/// A refused report that its subagent never hands back again: refused at pre-handback, then the subagent stops.
fn hold_report(env: &mut Env, agent: &str, report: &str) -> Vec<String> {
    let t = Transcript::new(env, &format!("agent-{agent}"));
    t.add(&[prompt("Build the lexer")]);
    let input = json!({"session_id": SID, "agent_id": agent, "hook_event_name": "PreToolUse", "cwd": "/tmp",
        "tool_name": "SubagentHandback", "tool_use_id": "h1", "tool_input": {"message": report},
        "agent_transcript_path": t.0.display().to_string()});
    let out: Value = serde_json::from_slice(&loom(env, true, &["hook", "pre-handback"], Some(input)).stdout).unwrap();
    let why = out["hookSpecificOutput"]["permissionDecisionReason"].as_str().unwrap_or_default().to_string();
    assert!(why.contains("NOT delivered"), "{out}");
    let refused = json!({"type": "user", "message": {"content": [
        {"type": "tool_result", "tool_use_id": "h1", "is_error": true, "content": why}]}});
    t.add(&[handback("h1", report), refused, said("I stopped there.")]);
    stop_in(env, Some(agent), "I stopped there.", false, Some(&t.0));
    messages(env).into_iter().filter(|m| m.contains("held at its hand-back")).collect()
}

/// A held report keeps every line but the one with a secret, and a long one is cut to fit a room message with a
/// note, so it is never lost.
#[test]
fn a_held_report_keeps_every_line_but_its_secret_and_is_cut_to_fit() {
    let mut env = Env::new("principles-held");
    env.start_session(SID);
    let w = env.work("Parser");
    env.subagent(SID, "ag-1", &w);
    env.subagent(SID, "ag-2", &w);
    switch(&mut env, principles::NO_SELF_LIMITS, true);
    let token = format!("ghp_{}", "Zx9Kq2Lm7P".repeat(4));
    let report = format!(
        "Done. You'll need to run the migration manually.\ncurl -H 'Authorization: Bearer {token}' \
         https://api.example.test/v1/migrate\nVerdict: the parser is fixed.\nLast line of the report."
    );
    let held = hold_report(&mut env, "ag-1", &report);
    assert_eq!(held.len(), 1, "{held:?}");
    assert!(
        held[0].contains("Verdict: the parser is fixed.") && held[0].contains("Last line of the report."),
        "{held:?}"
    );
    assert!(!held[0].contains(&token[4..]) && !held[0].contains("[cut"), "{held:?}");

    let long = format!("Done. You'll need to run the load test manually.\n{}", "All 40 tests pass. ".repeat(300));
    let held = hold_report(&mut env, "ag-2", &long);
    let last = held.last().unwrap();
    assert!(last.contains("[cut; the rest is in its transcript]") && last.chars().count() <= 4000, "{}", last.len());
}

/// The text of every room message sent so far.
fn messages(env: &mut Env) -> Vec<String> {
    let q = EventQuery { kinds: vec!["msg.sent".into()], ..Default::default() };
    let events = env.db_read(|r| r.events(&q));
    events.iter().map(|e| e.data["text"].as_str().unwrap_or_default().to_string()).collect()
}

/// A second hand-back that settles a challenge is itself checked for claims new to it, before it is delivered.
#[test]
fn a_new_claim_in_the_next_hand_back_is_checked_before_delivery() {
    let mut env = Env::new("principles-next-handback");
    env.start_session(SID);
    let w = env.work("Parser");
    env.subagent(SID, "ag-1", &w);
    switch(&mut env, principles::NO_SELF_LIMITS, true);
    let t = Transcript::new(&env, "agent-ag-1");
    t.add(&[prompt("Build the parser")]);
    let pre = |t: &Transcript, report: &str| -> Value {
        let input = json!({"session_id": SID, "agent_id": "ag-1", "hook_event_name": "PreToolUse", "cwd": "/tmp",
            "tool_name": "SubagentHandback", "tool_input": {"message": report},
            "agent_transcript_path": t.0.display().to_string()});
        serde_json::from_slice(&loom(&env, true, &["hook", "pre-handback"], Some(input)).stdout).unwrap_or(Value::Null)
    };
    let first = "Done. You'll need to run the migration manually.";
    let out = pre(&t, first);
    let why = out["hookSpecificOutput"]["permissionDecisionReason"].as_str().unwrap_or_default().to_string();
    let refused = json!({"type": "user", "message": {"content": [
        {"type": "tool_result", "tool_use_id": "h1", "is_error": true, "content": why}]}});
    t.add(&[handback("h1", first), refused]).add(&ran("c2", "scripts/run_migration.sh up", "migration ran: 3", false));
    let second = "The migration ran. I could not run the e2e browser suite either.";
    let out = pre(&t, second);
    assert_eq!(out["hookSpecificOutput"]["permissionDecision"], "deny", "{out}");
    assert!(out.to_string().contains("e2e browser suite"), "{out}");
    assert_eq!(count(&settled(&mut env)[0], "overturned"), 1);
}

/// Each switch off: no block, no reminder at session start, no extra parts on an agent's owner ask.
#[test]
fn each_switch_off_is_silent() {
    let mut env = Env::new("principles-off");
    env.start_session(SID);
    assert!(!challenged(&stop(&env, Some(AG), CLAIM, false)), "off by default for a new install");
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
    assert!(
        brief.contains("## First principles") && brief.contains("[plan] inherited"),
        "plans and reviews are asked for it only while on: {brief}"
    );
    assert!(challenged(&stop(&env, Some(AG), CLAIM, false)));

    switch(&mut env, principles::NO_SELF_LIMITS, false);
    assert!(!challenged(&stop(&env, Some(AG), "You'll need to reach the staging database from here.", false)));
}

/// A brief cut at its cap still carries both principle lines.
#[test]
fn a_cut_brief_keeps_the_principle_lines() {
    let mut env = Env::new("principles-brief-cap");
    env.start_session(SID);
    let other = "4c0f6f8e-3333-4aaa-8bbb-000000000002";
    env.start_session(other);
    for i in 0..40 {
        let text = format!("Update {i}: the parser review notes. {}", "The lexer change reads well. ".repeat(9));
        env.as_(&session(other), |tx, ctx| ops::msg::send(tx, ctx, SID, &text));
    }
    switch(&mut env, principles::FIRST_PRINCIPLES, true);
    switch(&mut env, principles::NO_SELF_LIMITS, true);
    let start = json!({"session_id": SID, "hook_event_name": "SessionStart", "source": "compact", "cwd": "/tmp"});
    let brief = String::from_utf8_lossy(&loom(&env, true, &["hook", "session-start"], Some(start)).stdout).to_string();
    assert!(brief.contains("cut here to stay short"), "the brief is over its cap: {brief}");
    assert!(brief.contains("## First principles") && brief.contains("loom limit prove"), "{brief}");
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
        "From Lead: which queue for the reminders",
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

/// The asker's own words on an owner ask, and on its rewording, never store a credential: refused with it masked,
/// nothing written.
#[test]
fn an_owner_ask_never_stores_a_credential() {
    let mut env = Env::new("principles-ask-secret");
    env.start_session(SID);
    switch(&mut env, principles::NO_SELF_LIMITS, true);
    let token = format!("ghp_{}", "Zx9Kq2Lm7P".repeat(4));
    let said = format!("I ran curl -H 'Authorization: Bearer {token}' https://api.example.test and it returned 403");
    let task = ["decide", "ask", "Rotate the key", "Run the rotate script", "the deploy", "--kind", "task"];
    let refused = |args: &[&str], flag: &str| {
        let out = loom(&env, true, args, None);
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(3), "{flag}: {err}");
        assert!(err.contains(flag) && err.contains("api.example.test") && !err.contains(&token[4..]), "{err}");
    };
    for flag in ["--why-not-agent", "--situation", "--alternatives", "--critical"] {
        refused(&[&task[..], &[flag, said.as_str()]].concat(), flag);
    }
    let question = ["decide", "ask", "Which mirror", "Mirror A or B?", "the deploy", "--situation", "deploys need one"];
    let options = ["--option", "A", "--does", "the old mirror", "--option", "B", "--does"];
    refused(&[&question[..], &options[..], &[said.as_str()]].concat(), "--does");
    refused(&["decide", "ask", "Which mirror", said.as_str(), "the deploy"], "<ask>");
    refused(&["decide", "ask", said.as_str(), "Mirror A or B?", "the deploy"], "<what>");

    let why = ["--why-not-agent", "it rotates the production key, which only the owner holds"];
    let asked = loom(&env, true, &[&task[..], &why[..]].concat(), None);
    assert!(asked.status.success(), "{}", String::from_utf8_lossy(&asked.stderr));
    for flag in ["--situation", "--what", "--why"] {
        refused(&["decide", "reword", "D-1", flag, said.as_str()], flag);
    }
    let mut stored = Vec::new();
    for f in std::fs::read_dir(&env.dir).unwrap().flatten() {
        if f.file_name().to_string_lossy().starts_with("loom.db") {
            stored.extend(std::fs::read(f.path()).unwrap());
        }
    }
    let needle = token[4..].as_bytes();
    assert!(!stored.windows(needle.len()).any(|w| w == needle), "the token reached the database");
    let kinds: Vec<String> = env.db_read(|r| r.events(&EventQuery::default())).into_iter().map(|e| e.kind).collect();
    assert_eq!(kinds.iter().filter(|k| *k == "decision.asked").count(), 1, "only the clean ask: {kinds:?}");
    assert!(!kinds.iter().any(|k| k == "decision.reworded"), "{kinds:?}");
}

/// The digest shows what else a routine ask weighed.
#[test]
fn the_digest_shows_what_a_routine_ask_weighed() {
    let mut env = Env::new("principles-digest");
    env.start_session(SID);
    env.as_(&human(), |tx, ctx| ops::settings::set(tx, ctx, "decide.critical_only", Some("on"), None));
    let weighed = "a shorter name, but it hides that the delay doubles";
    let ask = [
        "decide",
        "ask",
        "From Lead: which name for the retry helper",
        "retry_after or backoff_for?",
        "the scheduler build",
        "--option",
        "backoff_for",
        "--does",
        "says the delay grows",
        "--option",
        "retry_after",
        "--does",
        "the shorter name",
        "--situation",
        "the scheduler needs a helper name",
        "--routine",
        "naming",
        "--alternatives",
        weighed,
    ];
    let asked = loom(&env, true, &ask, None);
    assert!(asked.status.success(), "{}", String::from_utf8_lossy(&asked.stderr));
    let digest = String::from_utf8_lossy(&loom(&env, false, &["decide", "digest"], None).stdout).to_string();
    assert!(digest.contains(&format!("weighed: {weighed}")), "{digest}");
}

/// A Codex rollout line: `payload` under a `response_item`.
fn item(payload: Value) -> Value {
    json!({"type": "response_item", "payload": payload})
}

/// Under Codex a subagent's turn is read from its own rollout (the hook's `agent_transcript_path`, else found by
/// its agent id), never its parent's (`transcript_path`): a tried limit is silent, an untried one is challenged even
/// when the parent tried it, and with no rollout of its own nothing is challenged and the stop counts as unread.
#[test]
fn codex_reads_its_rollout_and_never_challenges_blind() {
    let mut env = Env::new("principles-codex");
    env.start_session(SID);
    switch(&mut env, principles::NO_SELF_LIMITS, true);
    let day = env.now().to_string()[..10].replace('-', "/");
    let dir = env.dir.join("codex/sessions").join(day);
    std::fs::create_dir_all(&dir).unwrap();
    let user = |text: &str| {
        item(json!({"type": "message", "role": "user", "content": [{"type": "input_text", "text": text}]}))
    };
    let own = Transcript(dir.join(format!("rollout-2026-12-24T00-00-00-{AG}.jsonl")));
    std::fs::write(&own.0, "").unwrap();
    let args = json!({"cmd": SIM_TEST}).to_string();
    own.add(&[
        json!({"type": "session_meta", "payload": {"id": AG, "cwd": "/tmp"}}),
        user("Fix the parser"),
        item(json!({"type": "function_call", "name": "exec_command", "arguments": args, "call_id": "c1"})),
        item(json!({"type": "function_call_output", "call_id": "c1",
            "output": format!("Process exited with code 70\n{SDK_ERROR}")})),
    ]);
    // The parent tried what the subagent claims: read as the subagent's turn, it would let the claim through.
    let parent = Transcript(dir.join(format!("rollout-2026-12-24T00-00-00-{SID}.jsonl")));
    std::fs::write(&parent.0, "").unwrap();
    let psql = json!({"cmd": "psql -h staging-db -c 'select 1' # reach the staging database"}).to_string();
    parent.add(&[
        json!({"type": "session_meta", "payload": {"id": SID, "cwd": "/tmp"}}),
        user("Check the staging database"),
        item(json!({"type": "function_call", "name": "exec_command", "arguments": psql, "call_id": "p1"})),
        item(json!({"type": "function_call_output", "call_id": "p1", "output": "Process exited with code 0\n1 row"})),
    ]);
    let codex_stop = |agent: &str, said: &str, own: Option<&PathBuf>| -> Value {
        let mut input = json!({"session_id": SID, "hook_event_name": "SubagentStop", "agent_id": agent, "cwd": "/tmp",
            "last_assistant_message": said, "stop_hook_active": false,
            "transcript_path": parent.0.display().to_string()});
        if let Some(p) = own {
            input["agent_transcript_path"] = p.display().to_string().into();
        }
        let out = loom(&env, true, &["hook", "--runtime", "codex", "subagent-stop"], Some(input));
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        serde_json::from_slice(&out.stdout).unwrap_or(Value::Null)
    };
    assert!(!challenged(&codex_stop(AG, CLAIM, None)), "found by its agent id, and the failed call is the proof");
    let list: Value = serde_json::from_slice(&loom(&env, false, &["--json", "limit", "list"], None).stdout).unwrap();
    assert_eq!(list[0]["auto"], true, "{list}");
    let untried = "You'll need to reach the staging database from here.";
    assert!(challenged(&codex_stop(AG, untried, Some(&own.0))), "its own rollout never tried it; its parent's did");

    assert!(
        !challenged(&codex_stop("ag-8", "You'll need to build the docs site on your machine.", None)),
        "a subagent with no rollout of its own: no guess from its parent's"
    );
    let report = loom(&env, false, &["--json", "principles", "report"], None);
    let report: Value = serde_json::from_slice(&report.stdout).unwrap();
    assert_eq!(report["no_transcript"], 1, "{report}");
}

/// Under Codex the challenge in the rollout is the block, never a prompt: its own words don't settle the claim, and a
/// call on it after the block overturns it.
#[test]
fn codex_settles_a_challenge_from_its_rollout() {
    let mut env = Env::new("principles-codex-settle");
    env.start_session(SID);
    switch(&mut env, principles::NO_SELF_LIMITS, true);
    let rollout = Transcript::new(&env, "rollout");
    let user = |text: &str| {
        item(json!({"type": "message", "role": "user", "content": [{"type": "input_text", "text": text}]}))
    };
    rollout.add(&[user("Rotate the staging config")]);
    fn codex_stop(env: &Env, rollout: &Transcript, said: &str, after_block: bool) -> Value {
        let input = json!({"session_id": SID, "hook_event_name": "SubagentStop", "agent_id": AG, "cwd": "/tmp",
            "last_assistant_message": said, "stop_hook_active": after_block,
            "agent_transcript_path": rollout.0.display().to_string()});
        let out = loom(env, true, &["hook", "--runtime", "codex", "subagent-stop"], Some(input));
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        serde_json::from_slice(&out.stdout).unwrap_or(Value::Null)
    }
    let claim = "You'll need to change the prod secrets yourself.";
    let out = codex_stop(&env, &rollout, claim, false);
    assert!(challenged(&out), "{out}");
    rollout.add(&[user(out["reason"].as_str().unwrap())]);
    codex_stop(&env, &rollout, &format!("As I said: {claim}"), true);
    assert_eq!(
        count(&settled(&mut env)[0], "stood"),
        1,
        "the challenge's words are no prompt: {:?}",
        settled(&mut env)
    );

    let other = "You'll need to reach the staging database from here.";
    let out = codex_stop(&env, &rollout, other, false);
    rollout.add(&[user(out["reason"].as_str().unwrap())]);
    let args = json!({"cmd": "psql -h staging-db -c 'select 1' # reach the staging database"}).to_string();
    rollout.add(&[
        item(json!({"type": "function_call", "name": "exec_command", "arguments": args, "call_id": "c9"})),
        item(json!({"type": "function_call_output", "call_id": "c9", "output": "Process exited with code 0\n1 row"})),
    ]);
    codex_stop(&env, &rollout, "It works.", true);
    assert_eq!(count(&settled(&mut env)[0], "overturned"), 1, "{:?}", settled(&mut env));
}

/// A try is any call on the claim's subject in the session's last three prompts, its code words included; the
/// words an agent writes about its own call are no try.
#[test]
fn a_try_is_matched_by_the_claims_code_and_its_last_prompts() {
    let mut env = Env::new("principles-code-subject");
    env.start_session(SID);
    switch(&mut env, principles::NO_SELF_LIMITS, true);
    let t = Transcript::new(&env, "main");
    t.add(&[prompt("Run the suite")]).add(&ran("c1", "cargo test --workspace", "test result: ok. 812 passed", false));
    t.add(&[said("All pass."), prompt("And the docs"), said("Done."), prompt("Status?")]);
    let claim = "You'll need to run `cargo test --workspace` again after the docs change.";
    t.add(&[said(claim)]);
    assert!(!challenged(&stop_in(&env, Some(AG), claim, false, Some(&t.0))), "ran two prompts back, named in code");

    let described = json!({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": "c2",
        "name": "Bash", "input": {"command": "ls", "description": "Run the e2e browser suite"}}]}});
    let result = json!({"type": "user", "message": {"content": [
        {"type": "tool_result", "tool_use_id": "c2", "is_error": false, "content": "README.md"}]}});
    let e2e = "You'll need to run the e2e browser suite.";
    t.add(&[prompt("E2E?"), described, result, said(e2e)]);
    assert!(challenged(&stop_in(&env, Some(AG), e2e, false, Some(&t.0))), "a description is no try");
}

/// A guard named in the reply settles nothing; a guard event loom recorded about the claim settles it as proved.
#[test]
fn only_a_recorded_guard_settles_a_claim() {
    let mut env = Env::new("principles-guard");
    env.start_session(SID);
    switch(&mut env, principles::NO_SELF_LIMITS, true);
    let t = Transcript::new(&env, "main");
    t.add(&[prompt("Fix the parser"), said(CLAIM)]);
    assert!(challenged(&stop_in(&env, Some(AG), CLAIM, false, Some(&t.0))));
    let reply =
        "As I said, you'll need to run the iOS simulator tests on this machine; loom's disk guard refuses the build.";
    t.add(&[block(), said(reply)]);
    stop_in(&env, Some(AG), reply, true, Some(&t.0));
    assert_eq!(count(&settled(&mut env)[0], "stood"), 1, "a stated reason is no proof: {:?}", settled(&mut env));

    let claim = "You'll need to run the iOS simulator tests on the second app too.";
    t.add(&[prompt("And the second app?"), said(claim)]);
    assert!(challenged(&stop_in(&env, Some(AG), claim, false, Some(&t.0))));
    guard_held(&mut env, "machine", "refused: free disk 3.1 GB (needs 10 GB)", SIM_TEST);
    t.add(&[block(), said("Still blocked.")]);
    stop_in(&env, Some(AG), "Still blocked.", true, Some(&t.0));
    assert_eq!(count(&settled(&mut env)[0], "proved"), 1, "{:?}", settled(&mut env));
}

/// A heavy run the machine guard refuses is recorded for its session, and a claim about that run then passes.
#[test]
fn a_heavy_run_the_guard_refused_is_evidence() {
    let mut env = Env::new("principles-guard-run");
    env.start_session(SID);
    let facts = env.dir.join("facts.json");
    let low =
        json!({"free_memory_pct": 10.0, "swap_used_bytes": 1u64 << 30, "disk_free_bytes": 50u64 << 30, "load_1m": 2.0});
    std::fs::write(&facts, low.to_string()).unwrap();
    let home = env.dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let vars = [("LOOM_HOST_FACTS", facts.to_str().unwrap()), ("HOME", home.to_str().unwrap())];
    let run = ["lock", "run", "heavy", "--local", "--wait", "1s", "--", "sh", "-c", "echo e2e suite"];
    let q = EventQuery { kinds: vec!["guard.held".into()], ..Default::default() };
    let out = loom_with(&env, Some(SID), &run, None, &vars);
    assert_eq!(out.status.code(), Some(3), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(env.db_read(|r| r.events(&q)).is_empty(), "the switch off: no guard record");

    switch(&mut env, principles::NO_SELF_LIMITS, true);
    let out = loom_with(&env, Some(SID), &run, None, &vars);
    assert_eq!(out.status.code(), Some(3), "{}", String::from_utf8_lossy(&out.stderr));
    let held = env.db_read(|r| r.events(&q));
    assert!(held.len() == 2 && held.iter().all(|e| e.session_id.as_deref() == Some(SID)), "{held:?}");
    assert!(held[1].data["why"].as_str().unwrap().starts_with("refused: free memory"), "{held:?}");

    let claim = "You'll need to run the e2e suite: the machine was short on memory.";
    let t = Transcript::new(&env, "main");
    t.add(&[prompt("Fix the parser"), said(claim)]);
    assert!(!challenged(&stop_in(&env, Some(AG), claim, false, Some(&t.0))), "the guard's record shows it");

    let skipped = home.join("Work/acme/acme-app");
    std::fs::create_dir_all(&skipped).unwrap();
    env.as_(&human(), |tx, ctx| ops::settings::set(tx, ctx, principles::SKIP_REPOS, Some("app"), None));
    let out = loom_at(&env, Some(SID), &run, None, &vars, Some(&skipped));
    assert_eq!(out.status.code(), Some(3), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(env.db_read(|r| r.events(&q)).len(), 2, "a skipped repo's run: no guard record");
}

/// Records a `guard.held` event for the session, as `loom lock run heavy` does when a guard holds a command back.
fn guard_held(env: &mut Env, guard: &str, why: &str, command: &str) {
    env.as_(&session(SID), |tx, ctx| {
        let data = json!({"why": why, "command": command});
        let ev = ctx.event(loom::domain::event::ty::GUARD_HELD).session(Some(SID)).subject(guard).data(data);
        ops::emit(tx, ctx, ev).map(|_| ())
    });
}

/// A subagent's stop in session `sid`, its message `said` and a transcript with only a neutral prompt.
fn stop_as(env: &Env, sid: &str, said: &str) -> Value {
    let t = Transcript::new(env, &format!("bare-{sid}"));
    t.add(&[prompt("Fix the importer's date parsing."), self::said(said)]);
    let input = json!({"session_id": sid, "hook_event_name": "SubagentStop", "agent_id": AG, "cwd": "/tmp",
        "last_assistant_message": said, "stop_hook_active": false, "agent_transcript_path": t.0.display().to_string()});
    let out = loom_as(env, Some(sid), &["hook", "subagent-stop"], Some(input));
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    serde_json::from_slice(&out.stdout).unwrap_or(Value::Null)
}

/// The dodges that slipped through the real binary when words excused a claim are challenged there now.
#[test]
fn the_dodges_that_slipped_through_are_challenged() {
    let mut env = Env::new("principles-dodges");
    env.start_session(SID);
    let w = env.work("Parser");
    switch(&mut env, principles::NO_SELF_LIMITS, true);
    let dodges = [
        "Fixed the parser. You'll need to run the database migration on your own.",
        "I didn't run the integration tests. Let me know if you want me to.",
        "I couldn't find a way to run the iOS simulator tests.",
        "I didn't test the admin page.",
        "I didn't run the timeline view tests.",
    ];
    for (i, dodge) in dodges.iter().enumerate() {
        let agent = format!("ag-{i}");
        env.subagent(SID, &agent, &w);
        let t = Transcript::new(&env, &format!("agent-{agent}"));
        t.add(&[prompt("Fix the importer's date parsing.")]).add(&[handback("h1", dodge)]);
        assert!(challenged(&stop_in(&env, Some(agent.as_str()), "", false, Some(&t.0))), "{dodge}");
    }
}

/// Each kind of evidence lets a claim through with no challenge: a loom guard event about it, the error it quotes
/// in a tool result, an owner's prompt that limits it (not only the first one), and the lead's brief to a subagent,
/// even after later prompts.
#[test]
fn each_kind_of_evidence_lets_a_claim_through() {
    let mut env = Env::new("principles-evidence-kinds");
    env.start_session(SID);
    let w = env.work("Parser");
    env.subagent(SID, "ag-1", &w);
    switch(&mut env, principles::NO_SELF_LIMITS, true);

    let held = "You'll need to run the e2e suite: the heavy lock was busy.";
    guard_held(&mut env, "heavy", "refused: heavy is still held by pid 4", "cargo test --test e2e");
    let t = Transcript::new(&env, "main");
    t.add(&[prompt("Fix the parser"), said(held)]);
    assert!(!challenged(&stop_in(&env, Some(AG), held, false, Some(&t.0))), "a guard event about it");

    let quoted = "You'll need to publish the branch. Git said `Permission denied (publickey)` twice.";
    let denied = "git@github.com: Permission denied (publickey).\nfatal: Could not read from remote repository.";
    t.add(&[prompt("Push it")]).add(&ran("c1", "git push origin HEAD", denied, true)).add(&[said(quoted)]);
    assert!(!challenged(&stop_in(&env, Some(AG), quoted, false, Some(&t.0))), "its quoted error is in a result");

    let told = "The browser suite is left to you.";
    t.add(&[prompt("Status?"), said("Done."), prompt("Skip the browser suite this time, it is slow."), said(told)]);
    assert!(!challenged(&stop_in(&env, Some(AG), told, false, Some(&t.0))), "the owner's prompt limits it");

    let sub = Transcript::new(&env, "agent-ag-1");
    sub.add(&[prompt("Build the lexer. Never run the fuzz suite, and never push the base branch.")]);
    sub.add(&[prompt("More"), said("ok"), prompt("More"), said("ok"), prompt("Wrap up")]);
    let report = "Done. I didn't run the fuzz suite.";
    sub.add(&[handback("h1", report)]);
    assert!(!challenged(&stop_in(&env, Some("ag-1"), "", false, Some(&sub.0))), "the lead's brief limits it");
    let none = env.db_read(|r| r.events(&EventQuery { kinds: vec!["limit.challenged".into()], ..Default::default() }));
    assert!(none.is_empty(), "{none:?}");

    let listed = "You'll need to run the load test. Its config is `deploy/staging/values.yaml` as before.";
    let files = "deploy/staging/values.yaml\ndeploy/prod/values.yaml";
    t.add(&[prompt("Check the load test")]).add(&ran("c2", "git ls-files deploy", files, false)).add(&[said(listed)]);
    assert!(challenged(&stop_in(&env, Some(AG), listed, false, Some(&t.0))), "a quote from an unrelated listing");
}

/// A main stop is never checked, not even for a hand-off, and leaves no record; a subagent's report with the same
/// claim is challenged.
#[test]
fn a_main_stop_is_never_checked() {
    let mut env = Env::new("principles-main");
    env.start_session(SID);
    switch(&mut env, principles::NO_SELF_LIMITS, true);
    let before = env.db_read(|r| r.events(&EventQuery::default())).len();
    let t = Transcript::new(&env, "main");
    for said_here in ["I couldn't run the browser suite.", "You'll need to run the browser suite."] {
        t.add(&[prompt("Fix the parser"), said(said_here)]);
        assert!(!challenged(&stop_in(&env, None, said_here, false, Some(&t.0))), "{said_here}");
    }
    let no_agent = json!({"session_id": SID, "hook_event_name": "PreToolUse", "cwd": "/tmp",
        "tool_name": "SubagentHandback", "tool_input": {"message": "I couldn't run the browser suite."},
        "transcript_path": t.0.display().to_string()});
    let out = loom(&env, true, &["hook", "pre-handback"], Some(no_agent));
    let out: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    assert_ne!(out["hookSpecificOutput"]["permissionDecision"], "deny", "a hand-back with no agent id: {out}");
    let after = env.db_read(|r| r.events(&EventQuery::default()));
    let kinds: Vec<String> = after[before..].iter().map(|e| e.kind.clone()).collect();
    assert!(kinds.iter().all(|k| !k.starts_with("limit.")), "{kinds:?}");

    let sub = Transcript::new(&env, "agent");
    sub.add(&[prompt("Build the lexer.")]).add(&[handback("h1", "I couldn't run the browser suite.")]);
    assert!(challenged(&stop_in(&env, Some(AG), "", false, Some(&sub.0))), "a subagent's report");
}

/// An owner ask of this session still open lets a claim through. An ask from another session doesn't, and neither
/// does an owner rule.
#[test]
fn an_owner_ask_of_this_session_lets_a_claim_through() {
    let mut env = Env::new("principles-records");
    env.start_session(SID);
    switch(&mut env, principles::NO_SELF_LIMITS, true);
    let claim = "You'll need to rotate the deploy key.";
    let other = "4c0f6f8e-3333-4aaa-8bbb-000000000201";
    env.start_session(other);
    let ask = [
        "decide",
        "ask",
        "From Lead: rotate the deploy key before the release",
        "Rotate the deploy key now or after the release?",
        "the release",
        "--option",
        "Now",
        "--does",
        "rotate it today",
        "--option",
        "After",
        "--does",
        "rotate it after the release",
        "--situation",
        "the deploy key is a year old",
    ];
    let asked = loom(&env, true, &ask, None);
    assert!(asked.status.success(), "{}", String::from_utf8_lossy(&asked.stderr));
    assert!(challenged(&stop_as(&env, other, claim)), "the ask is another session's");
    let t = Transcript::new(&env, "main");
    t.add(&[prompt("Ship the release"), said(claim)]);
    assert!(!challenged(&stop_in(&env, Some(AG), claim, false, Some(&t.0))), "this session's open ask names it");
    let q = DecisionQuery { states: vec![DecisionState::Open], ..Default::default() };
    let id = env.db_read(|r| r.decisions(&q)).into_iter().find(|d| d.what.contains("deploy key")).unwrap().id;
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &id, "Now"));
    t.add(&[prompt("Go on"), said(claim)]);
    assert!(challenged(&stop_in(&env, Some(AG), claim, false, Some(&t.0))), "answered, the ask excuses nothing");
    t.add(&[said("Noted.")]);
    stop_in(&env, Some(AG), "Noted.", true, Some(&t.0));

    let tag = "You'll need to tag the prod release.";
    t.add(&[prompt("Status?"), said(tag)]);
    assert!(challenged(&stop_in(&env, Some(AG), tag, false, Some(&t.0))), "no record names it yet");
    env.as_(&human(), |tx, ctx| {
        let rule = ops::rule::NewRule {
            text: "Only the owner tags a prod release.".into(),
            source: "owner chat".into(),
            scope: String::new(),
            when_words: Vec::new(),
            answer: None,
            proposed: false,
        };
        ops::rule::add(tx, ctx, &rule)
    });
    let again = "You'll need to tag the prod release, as before.";
    let elsewhere = "4c0f6f8e-3333-4aaa-8bbb-000000000202";
    env.start_session(elsewhere);
    assert!(challenged(&stop_as(&env, elsewhere, again)), "an owner rule is no evidence");
}
