//! Runs are supervised by progress: a run repeating one failing command five times is looping; one with no tool
//! call for its kind's limit that waits on nothing loom tracks is stalled. Each is said once, to the run's lead.

mod common;

use std::time::Duration;

use common::*;
use loom::cli::app::Caller;
use loom::clock::Ts;
use loom::domain::event::{NewEvent, ty};
use loom::domain::model::*;
use loom::domain::ops::call::Call;
use loom::domain::ops::wait::{self, Arm, Probes, Trigger};
use loom::domain::ops::{self, supervise};
use loom::store::{EventQuery, Store};
use serde_json::json;

fn tool(env: &mut Env, run: &Run, cmd: &str, ok: bool) {
    let (rid, sid, cmd) = (run.id.clone(), run.session_id.clone().unwrap(), cmd.to_string());
    env.emit(&session(&sid), Source::Hook, move |ctx| {
        NewEvent::new(ty::TOOL_BASH, &ctx.actor.id, Source::Hook)
            .session(Some(&sid))
            .run(Some(&rid))
            .subject(cmd)
            .outcome(if ok { "ok" } else { "fail" })
    });
}

fn sweep(env: &mut Env) -> Vec<supervise::Flag> {
    env.as_(&human(), supervise::sweep)
}

#[test]
fn the_same_failing_command_five_times_is_a_loop_said_once() {
    let mut env = Env::new("supervise-loop");
    env.start_session("s1");
    let w = env.work("Totals");
    let run = env.builder("s1", &w).unwrap();
    for _ in 0..4 {
        tool(&mut env, &run, "cargo test -p acme-core totals", false);
        env.advance(1);
    }
    assert!(sweep(&mut env).iter().all(|f| f.kind != "looping"), "four is not yet a loop");
    tool(&mut env, &run, "cargo  test -p acme-core totals", false);
    let flags = sweep(&mut env);
    assert_eq!(flags.iter().filter(|f| f.kind == "looping").count(), 1, "{flags:?}");
    assert!(sweep(&mut env).is_empty(), "said once");
    tool(&mut env, &run, "cargo test -p acme-core totals", true);
    let rid = run.id.clone();
    assert!(env.db.read(|r| supervise::looping(r, &rid)).unwrap().is_none(), "a pass ends the loop");
}

// With a laptop-wide limit set, builders in every pool count against it: a third builder in another pool
// is refused when the laptop allows two.
#[test]
fn the_laptop_wide_builder_limit_holds_across_pools() {
    let mut env = Env::new("supervise-laptop");
    for s in ["s1", "s2", "s3"] {
        env.start_session(s);
    }
    env.as_(&human(), |tx, ctx| {
        loom::domain::ops::settings::set(tx, ctx, "capacity.laptop_builders", Some("2"), Some("test"))
    });
    let a = env.work("One");
    let b = env.work("Two");
    let c = env.work("Three");
    env.builder("s1", &a).unwrap();
    env.builder("s2", &b).unwrap();
    let err = env.builder("s3", &c).unwrap_err();
    assert!(err.message.contains("builders on this laptop 2/2"), "{}", err.message);
}

const LIMIT: Duration = Duration::from_secs(20 * 60);

/// Five finished builder runs of `mins` minutes each, in session "s0": the kind's history.
fn history(env: &mut Env, mins: u64) {
    env.start_session("s0");
    for n in 0..5 {
        let w = env.work(&format!("History {n}"));
        let r = env.builder("s0", &w).unwrap();
        env.advance(mins);
        env.as_(&session("s0"), |tx, ctx| ops::run::stop(tx, ctx, &r.id, RunOutcome::Completed, None));
    }
}

/// Lead "s1" with subagent "a1" on an item, another live session "s2", and a 20-minute limit for builders.
fn setup(name: &str) -> (Env, Run) {
    let mut env = Env::new(name);
    history(&mut env, 5);
    env.start_session("s1");
    env.start_session("s2");
    let w = env.work("Totals");
    let run = env.subagent("s1", "a1", &w);
    (env, run)
}

/// The run's stall flag now, if it has one.
fn stall(env: &mut Env, run: &Run) -> Option<supervise::Flag> {
    let (now, cfg) = (env.now(), env.cfg.clone());
    let flags = env.db.read(|r| supervise::flags(r, &cfg, now)).unwrap();
    flags.into_iter().find(|f| f.run_id == run.id && f.kind == "stalled")
}

fn call(env: &mut Env, id: &str, agent: Option<&str>, command: &str, waits: bool) {
    let c = Call {
        tool_use_id: id.into(),
        session: "s1".into(),
        agent: agent.map(str::to_string),
        command: command.into(),
        calls_loom: command.starts_with("loom"),
        waits,
        at: env.now(),
    };
    env.as_(&human(), |tx, _| ops::call::start(tx, &c));
}

fn end_call(env: &mut Env, id: &str) {
    env.as_(&human(), |tx, _| ops::call::finish(tx, id));
}

fn fact(env: &mut Env, run: &Run, kind: &'static str, subject: &str) {
    let (rid, subject) = (run.id.clone(), subject.to_string());
    env.emit(&agent("s1", "a1"), Source::Hook, move |ctx| {
        NewEvent::new(kind, &ctx.actor.id, Source::Hook).session(Some("s1")).run(Some(&rid)).subject(subject)
    });
}

fn beat(env: &mut Env, run: &Run) {
    let (id, now) = (run.id.clone(), env.now());
    env.as_(&human(), |tx, _| tx.touch_run(&id, now));
}

fn transcript_line(name: &str, at: Ts) -> String {
    json!({
        "type": "assistant",
        "timestamp": at.to_string(),
        "message": {"content": [{"type": "tool_use", "name": name, "input": {}}]},
    })
    .to_string()
}

fn subagent_with_transcript(env: &mut Env, agent_id: &str, work: &str, path: &std::path::Path) -> Run {
    let mut input = start(work);
    input.agent_id = Some(agent_id.to_string());
    input.enforce = false;
    input.transcript_path = Some(path.display().to_string());
    let who = Caller { actor_id: Some("agent:builder".into()), ..session("s1") };
    env.as_(&who, |tx, ctx| ops::run::start(tx, ctx, &input)).unwrap()
}

/// The limit is twice the kind's 85th-percentile run, never under 20 minutes, and an hour with no history.
#[test]
fn the_limit_is_twice_the_kinds_p85_and_at_least_twenty_minutes() {
    let mut env = Env::new("supervise-limit");
    let now = env.now();
    let none = env.db.read(|r| supervise::stall_after(r, RunKind::Builder, now)).unwrap();
    assert_eq!(none, Duration::from_secs(3600), "no history");
    history(&mut env, 5);
    let now = env.now();
    let short = env.db.read(|r| supervise::stall_after(r, RunKind::Builder, now)).unwrap();
    assert_eq!(short, LIMIT, "5-minute runs: twice is 10, the floor is 20");
    let mut env = Env::new("supervise-limit-long");
    history(&mut env, 15);
    let now = env.now();
    let long = env.db.read(|r| supervise::stall_after(r, RunKind::Builder, now)).unwrap();
    assert_eq!(long, Duration::from_secs(30 * 60), "15-minute runs: twice is 30");
}

/// A run queued for the heavy lease, holding it, or in a `loom lock run` call loom can't tie to the run is waiting.
#[test]
fn a_run_queued_for_or_holding_a_lease_is_not_stalled() {
    let (mut env, run) = setup("supervise-lock");
    env.advance(25);
    let now = env.now();
    let wait = LockWait {
        domain: "heavy".into(),
        pid: 4242,
        host: "here".into(),
        run_id: Some(run.id.clone()),
        session_id: Some("s1".into()),
        priority: 0,
        command: Some("cargo test".into()),
        queued_at: now.minus(Duration::from_secs(20 * 60)),
        seen_at: now,
    };
    env.as_(&human(), |tx, _| tx.put_lock_wait(&wait));
    assert_eq!(stall(&mut env, &run), None, "queued behind other runs");
    env.as_(&human(), |tx, _| tx.delete_lock_wait("heavy", 4242, "here"));
    let lease = Lock {
        domain: "heavy#2".into(),
        run_id: Some(run.id.clone()),
        pid: 4242,
        child_pid: Some(4243),
        host: "here".into(),
        command: Some("cargo test".into()),
        acquired_at: now,
        lease_until: now.plus(Duration::from_secs(1800)),
        pr: None,
    };
    env.as_(&human(), |tx, _| tx.put_lock(&lease));
    assert_eq!(stall(&mut env, &run), None, "holding a slot");
    env.as_(&human(), |tx, _| tx.delete_lock("heavy#2", 4242, "here"));
    assert!(stall(&mut env, &run).is_some(), "with no lease, 25 quiet minutes are a stall");
    env.advance(1);
    call(&mut env, "tu-lock", Some("a1"), "loom lock run heavy -- cargo test", true);
    env.advance(25);
    assert_eq!(stall(&mut env, &run), None, "a lease call in flight, its row under another run");
}

/// Tool calls that only read code or write outside any repo (reports, the scratchpad) are activity.
#[test]
fn a_run_working_outside_a_repo_is_not_stalled() {
    let (mut env, run) = setup("supervise-outside");
    for n in 1..=4 {
        env.advance(9);
        if n % 2 == 1 {
            fact(&mut env, &run, ty::TOOL_BASH, "screencapture -l 12 /briefs/reports/shot.png");
        } else {
            fact(&mut env, &run, ty::FILE_CHANGED, "/tmp/scratchpad/report.md");
        }
        assert_eq!(stall(&mut env, &run), None, "Bash and file writes only, after {} min", n * 9);
    }
    // Read-only calls record no event; each one beats the run.
    for n in 1..=3 {
        env.advance(9);
        beat(&mut env, &run);
        assert_eq!(stall(&mut env, &run), None, "reads only, {} min after the last write", n * 9);
    }
    env.advance(21);
    assert!(stall(&mut env, &run).is_some(), "21 minutes with no tool call at all");
}

/// A run whose last call handed back, or that ended, is done; a newer call in its transcript is activity.
#[test]
fn a_run_that_handed_back_or_ended_is_not_stalled() {
    let (mut env, _) = setup("supervise-handback");
    let path = env.dir.join("agent-h1.jsonl");
    let w = env.work("Review");
    let run = subagent_with_transcript(&mut env, "h1", &w, &path);
    let at = env.now();
    std::fs::write(&path, [transcript_line("Bash", at), transcript_line("SubagentHandback", at)].join("\n")).unwrap();
    env.advance(40);
    assert_eq!(stall(&mut env, &run), None, "handed back");
    std::fs::write(&path, transcript_line("Bash", at)).unwrap();
    assert!(stall(&mut env, &run).is_some(), "the same quiet without the hand-back");
    let recent = env.now().minus(Duration::from_secs(5 * 60));
    std::fs::write(&path, transcript_line("Bash", recent)).unwrap();
    assert_eq!(stall(&mut env, &run), None, "a call 5 minutes ago, seen only in its transcript");
    std::fs::write(&path, transcript_line("Bash", at)).unwrap();
    let id = run.id.clone();
    env.as_(&session("s1"), |tx, ctx| ops::run::stop(tx, ctx, &id, RunOutcome::Completed, None));
    assert_eq!(stall(&mut env, &run), None, "completed");
    let (ended, now, cfg) = (env.run(&run.id), env.now(), env.cfg.clone());
    let direct = env.db.read(|r| supervise::stalled(r, &cfg, &ended, now, LIMIT)).unwrap();
    assert_eq!(direct, None, "an ended run, even when asked about directly");
}

/// An armed `loom wait`, or a blocking wait call in flight, is waiting on something loom tracks.
#[test]
fn a_run_in_a_loom_wait_is_not_stalled() {
    let (mut env, run) = setup("supervise-wait");
    let arm = Arm {
        trigger: Trigger::Timer { at: env.now().plus(Duration::from_secs(3600)) },
        deadline: Duration::from_secs(2 * 3600),
        detached: false,
        then: None,
        fetched_at: None,
        pinned_by: None,
    };
    let probes = Probes::none(env.now());
    let w = env.as_(&agent("s1", "a1"), |tx, ctx| wait::arm(tx, ctx, arm, &probes));
    assert_eq!(w.run.as_deref(), Some(run.id.as_str()));
    env.advance(25);
    assert_eq!(stall(&mut env, &run), None, "an armed timer wait");
    env.as_(&agent("s1", "a1"), |tx, ctx| wait::cancel(tx, ctx, &w.id));
    assert!(stall(&mut env, &run).is_some(), "the wait gone, 25 quiet minutes are a stall");
    env.advance(1);
    call(&mut env, "tu-wait", Some("a1"), "loom wait pid 4242 --for 30m", true);
    env.advance(25);
    assert_eq!(stall(&mut env, &run), None, "a blocking wait call in flight");
}

/// A call hung past the limit with nothing to wait on is a stall: said once per quiet stretch, again after new
/// activity goes quiet as long.
#[test]
fn a_hung_call_is_a_stall_said_once_per_quiet_stretch() {
    let (mut env, run) = setup("supervise-hung");
    call(&mut env, "tu-hung", Some("a1"), "cargo test -p acme-core", false);
    env.advance(19);
    assert!(sweep(&mut env).is_empty(), "under the limit");
    env.advance(2);
    let flags = sweep(&mut env);
    assert_eq!(flags.iter().filter(|f| f.kind == "stalled").count(), 1, "{flags:?}");
    env.advance(30);
    assert!(sweep(&mut env).is_empty(), "the same quiet stretch is said once");
    end_call(&mut env, "tu-hung");
    beat(&mut env, &run);
    env.advance(21);
    assert_eq!(sweep(&mut env).len(), 1, "a new quiet stretch after new activity");
}

/// The notice goes from loom to the run's lead only, whichever session's command ran the sweep.
#[test]
fn a_stall_is_said_by_loom_to_the_lead_only() {
    let (mut env, first) = setup("supervise-route");
    env.advance(21);
    let by_lead = env.as_(&session("s1"), supervise::sweep);
    assert_eq!(by_lead.len(), 1);
    let w = env.work("Second");
    let second = env.subagent("s1", "a2", &w);
    env.advance(21);
    let by_other = env.as_(&session("s2"), supervise::sweep);
    assert_eq!(by_other.iter().map(|f| f.run_id.as_str()).collect::<Vec<_>>(), vec![second.id.as_str()]);
    let sent = env
        .db
        .read(|r| r.events(&EventQuery { kinds: vec![ty::MSG_SENT.into()], ..Default::default() }))
        .unwrap()
        .into_iter()
        .filter(|e| e.data["text"].as_str().is_some_and(|t| t.contains("looks stalled")))
        .collect::<Vec<_>>();
    assert_eq!(sent.len(), 2, "{sent:?}");
    for (e, run) in sent.iter().zip([&first, &second]) {
        assert!(e.data["text"].as_str().unwrap().contains(&run.id));
        assert_eq!(e.data["recipients"], json!(["s1"]), "only the lead");
        assert_eq!(e.session_id, None, "sent by loom, not by the session that swept");
        assert_eq!(e.actor_id, "service:loom");
    }
}

/// A stretch already said stays said when its start moves back, as when the transcript can no longer be read.
#[test]
fn a_stall_is_not_said_again_when_its_transcript_goes_unreadable() {
    let (mut env, _) = setup("supervise-unreadable");
    let path = env.dir.join("agent-u1.jsonl");
    let w = env.work("Report");
    let run = subagent_with_transcript(&mut env, "u1", &w, &path);
    env.advance(2);
    std::fs::write(&path, transcript_line("Bash", env.now())).unwrap();
    env.advance(21);
    let first = sweep(&mut env);
    assert_eq!(first.iter().filter(|f| f.run_id == run.id).count(), 1, "{first:?}");
    std::fs::remove_file(&path).unwrap();
    env.advance(5);
    let again = sweep(&mut env);
    assert!(again.iter().all(|f| f.run_id != run.id), "{again:?}");
}
