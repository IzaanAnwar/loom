//! The two principle switches, enforced where the behaviour happens: a stop that claims a limit without proof is
//! pushed back, plans and agents' owner asks answer the first-principles question, and each switch off is silent.

mod common;

use std::io::Write;
use std::process::{Command, Output, Stdio};

use common::*;
use loom::domain::input::PlanFile;
use loom::domain::ops::{self, principles};
use loom::store::{EventQuery, Store};
use serde_json::{Value, json};

const CONFIG: &str = include_str!("../fixtures/test-loom.toml");
const SID: &str = "4c0f6f8e-3333-4aaa-8bbb-000000000001";
const CLAIM: &str = "Fixed the parser. I can't run the iOS simulator tests on this machine.";

fn switch(env: &mut Env, key: &str, on: bool) {
    let value = if on { "on" } else { "off" };
    env.as_(&human(), |tx, ctx| ops::settings::set(tx, ctx, key, Some(value), None));
}

/// The real binary on `env`'s database, as session `SID` when `as_session`, with `input` on stdin.
fn loom(env: &Env, as_session: bool, args: &[&str], input: Option<Value>) -> Output {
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
    if as_session {
        c.env("LOOM_SESSION", SID);
    }
    let mut child = c.spawn().unwrap();
    let stdin = input.map(|v| v.to_string()).unwrap_or_default();
    child.stdin.take().unwrap().write_all(stdin.as_bytes()).unwrap();
    child.wait_with_output().unwrap()
}

/// A stop hook call for the main agent (or `agent`), its final message `said`.
fn stop(env: &Env, agent: Option<&str>, said: &str, after_block: bool) -> Value {
    let (cmd, event) = if agent.is_some() { ("subagent-stop", "SubagentStop") } else { ("stop", "Stop") };
    let input = json!({
        "session_id": SID, "hook_event_name": event, "agent_id": agent, "cwd": "/tmp",
        "last_assistant_message": said, "stop_hook_active": after_block,
    });
    let out = loom(env, true, &["hook", cmd], Some(input));
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    serde_json::from_slice(&out.stdout).unwrap_or(Value::Null)
}

fn settled(env: &mut Env) -> Vec<Value> {
    let q = EventQuery { kinds: vec!["limit.settled".into()], ..Default::default() };
    env.db.read(|r| r.events(&q)).unwrap().into_iter().map(|e| e.data).collect()
}

/// The hook blocked the stop with a limit challenge (other blocks, such as a "Needs you" reminder, don't count).
fn challenged(out: &Value) -> bool {
    out["decision"] == "block" && out["reason"].as_str().is_some_and(|r| r.contains("loom (no self-limits)"))
}

/// An unproved limit claim blocks the stop once with a challenge; the reply that does the work settles it.
#[test]
fn a_stop_that_claims_a_limit_without_proof_is_pushed_back_once() {
    let mut env = Env::new("principles-stop");
    env.start_session(SID);
    switch(&mut env, principles::NO_SELF_LIMITS, true);

    let first = stop(&env, None, CLAIM, false);
    assert!(challenged(&first), "{first}");
    let reason = first["reason"].as_str().unwrap();
    assert!(reason.contains("I can't run the iOS simulator tests") && reason.contains("loom limit prove"), "{reason}");

    let reply = stop(&env, None, "Ran them in the simulator after installing the runtime: 42 pass.", true);
    assert!(!challenged(&reply), "a stop is blocked once: {reply}");
    let s = settled(&mut env);
    assert_eq!(s[0]["overturned"].as_array().unwrap().len(), 1, "{s:?}");

    assert!(!challenged(&stop(&env, None, "All 42 tests pass and the PR is open.", false)));
}

/// A proved limit stands: the reply after a block records it as proved, and it is never challenged again.
#[test]
fn a_proved_limit_is_not_challenged_again() {
    let mut env = Env::new("principles-proved");
    env.start_session(SID);
    switch(&mut env, principles::NO_SELF_LIMITS, true);
    assert!(challenged(&stop(&env, None, CLAIM, false)));

    let thin = loom(&env, true, &["limit", "prove", "can't run tests", "--tried", "tried", "--evidence", "no"], None);
    assert_eq!(thin.status.code(), Some(2), "a proof names what was tried and what rules it out");
    let args = [
        "limit",
        "prove",
        "I can't run the iOS simulator tests on this machine",
        "--tried",
        "ran xcodebuild test -scheme App -destination iPhone",
        "--evidence",
        "xcodebuild: error: SDK iphonesimulator19.0 cannot be located",
    ];
    let proved = loom(&env, true, &args, None);
    assert!(proved.status.success(), "{}", String::from_utf8_lossy(&proved.stderr));

    assert!(!challenged(&stop(&env, None, CLAIM, true)));
    assert_eq!(settled(&mut env)[0]["proved"].as_array().unwrap().len(), 1);
    assert!(!challenged(&stop(&env, None, CLAIM, false)), "a proved limit isn't challenged again");
    let list = loom(&env, false, &["--json", "limit", "list"], None);
    let all: Value = serde_json::from_slice(&list.stdout).unwrap();
    assert_eq!(all[0]["evidence"], "xcodebuild: error: SDK iphonesimulator19.0 cannot be located");
}

/// A subagent's report that settles for less is pushed back before its run is marked done.
#[test]
fn a_subagent_that_claims_a_limit_goes_on() {
    let mut env = Env::new("principles-subagent");
    env.start_session(SID);
    let w = env.work("Parser");
    let run = env.subagent(SID, "ag-1", &w);
    switch(&mut env, principles::NO_SELF_LIMITS, true);

    let out = stop(&env, Some("ag-1"), "Done. You'll need to run the migration manually.", false);
    assert!(challenged(&out), "{out}");
    assert!(!env.run(&run.id).exec_state.is_ended(), "its run goes on");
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
