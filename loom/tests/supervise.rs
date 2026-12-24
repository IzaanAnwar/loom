//! Runs are supervised by progress: a run repeating one failing command five times is looping; one with no tool
//! call for its kind's limit that waits on nothing loom tracks, or holds a lease or a wait past that hold's limit, is
//! stalled; one lost with no tool call is lost. Each is said once, by loom, to the run's lead.

mod common;

use std::time::Duration;

use common::*;
use loom::cli::app::Caller;
use loom::clock::Ts;
use loom::domain::event::{NewEvent, ty};
use loom::domain::model::*;
use loom::domain::ops::call::{Block, Call};
use loom::domain::ops::supervise::Transcripts;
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
    env.as_(&human(), |tx, ctx| supervise::sweep(tx, ctx, &Transcripts::Unread))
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
const RENEW: u64 = 5;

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

/// The transcripts the sweep's verdicts need, read as a sweep outside its transaction reads them.
fn seen(env: &mut Env) -> Transcripts {
    let (now, cfg) = (env.now(), env.cfg.clone());
    let candidates = env.db.read(|r| supervise::transcript_candidates(r, &cfg, now)).unwrap();
    supervise::read_transcripts(&candidates, std::slice::from_ref(&env.dir))
}

/// The run's stall flag now, if it has one.
fn stall(env: &mut Env, run: &Run) -> Option<supervise::Flag> {
    let t = seen(env);
    let (now, cfg) = (env.now(), env.cfg.clone());
    let flags = env.db.read(|r| supervise::flags(r, &cfg, now, &t)).unwrap();
    flags.into_iter().find(|f| f.run_id == run.id && f.kind == "stalled")
}

/// The whole run sweep (lost runs, then flags) with transcripts read first, run by session "s2".
fn full_sweep(env: &mut Env) -> Vec<Run> {
    let t = seen(env);
    env.as_(&session("s2"), |tx, ctx| ops::run::sweep_seen(tx, ctx, &t))
}

/// Loom's notices about `run` so far, with who got each.
fn notices(env: &mut Env, run: &Run) -> Vec<(String, serde_json::Value)> {
    let sent = env.db.read(|r| r.events(&EventQuery { kinds: vec![ty::MSG_SENT.into()], ..Default::default() }));
    sent.unwrap()
        .into_iter()
        .filter(|e| e.actor_id == "service:loom")
        .filter_map(|e| Some((e.data["text"].as_str()?.to_string(), e.data["recipients"].clone())))
        .filter(|(t, _)| t.contains(&format!("({})", run.id)))
        .collect()
}

fn call(env: &mut Env, id: &str, agent: &str, command: &str, blocks: Option<Block>) {
    let c = Call {
        tool_use_id: id.into(),
        session: "s1".into(),
        agent: Some(agent.into()),
        command: command.into(),
        calls_loom: command.contains("loom"),
        blocks,
        at: env.now(),
    };
    env.as_(&human(), |tx, _| ops::call::start(tx, &c));
}

fn end_call(env: &mut Env, id: &str) {
    env.as_(&human(), |tx, _| ops::call::finish(tx, id));
}

/// A tool call the agent finished: its hook beats the run and records the call.
fn tool_call(env: &mut Env, run: &Run) {
    let (id, now) = (run.id.clone(), env.now());
    env.as_(&human(), |tx, _| {
        tx.touch_run(&id, now)?;
        supervise::tool_called(tx, &id, now)
    });
}

/// A beat from loom itself (a lease renewal, a blocking wait's loop): the run is alive, the agent did nothing.
fn loom_beat(env: &mut Env, run: &Run) {
    let (id, now) = (run.id.clone(), env.now());
    env.as_(&human(), |tx, _| tx.touch_run(&id, now));
}

/// `mins` minutes of loom's beats every `RENEW` minutes, renewing `lease` too when given.
fn renewing(env: &mut Env, run: &Run, mins: u64, lease: Option<&Lock>) {
    for _ in 0..mins / RENEW {
        env.advance(RENEW);
        loom_beat(env, run);
        if let Some(l) = lease {
            let renewed = Lock { lease_until: env.now().plus(Duration::from_secs(15 * 60)), ..l.clone() };
            env.as_(&human(), |tx, _| tx.put_lock(&renewed));
        }
    }
}

fn lease(env: &mut Env, run_id: &str, command: &str) -> Lock {
    let now = env.now();
    let l = Lock {
        domain: "heavy#2".into(),
        run_id: Some(run_id.into()),
        pid: 4242,
        child_pid: Some(4243),
        host: "here".into(),
        command: Some(command.into()),
        acquired_at: now,
        lease_until: now.plus(Duration::from_secs(15 * 60)),
        pr: None,
    };
    env.as_(&human(), |tx, _| tx.put_lock(&l));
    l
}

fn queued(env: &mut Env, run_id: &str, command: &str) {
    let now = env.now();
    let w = LockWait {
        domain: "heavy".into(),
        pid: 4242,
        host: "here".into(),
        run_id: Some(run_id.into()),
        session_id: Some("s1".into()),
        priority: 0,
        command: Some(command.into()),
        queued_at: now,
        seen_at: now,
    };
    env.as_(&human(), |tx, _| tx.put_lock_wait(&w));
}

/// Three released heavy holds of `mins` minutes: the domain's hold history.
fn holds(env: &mut Env, mins: i64) {
    for _ in 0..3 {
        env.emit(&human(), Source::Cli, move |ctx| {
            NewEvent::new(ty::LOCK_RELEASED, &ctx.actor.id, Source::Cli)
                .subject("heavy")
                .data(json!({"held_ms": mins * 60_000}))
        });
    }
}

fn session_run(env: &mut Env, sid: &str) -> String {
    let q = loom::store::RunQuery { session_id: Some(sid.into()), kind: Some(RunKind::Session), ..Default::default() };
    env.db.read(|r| r.runs(&q)).unwrap().pop().unwrap().id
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
    input.parent_run_id = Some(session_run(env, "s1"));
    let who = Caller { actor_id: Some("agent:builder".into()), ..session("s1") };
    env.as_(&who, |tx, ctx| ops::run::start(tx, ctx, &input)).unwrap()
}

/// The limit is twice the kind's 85th-percentile run, never under 20 minutes nor `runs.lost_after`, and an hour
/// with no history.
#[test]
fn the_limit_is_twice_the_kinds_p85_and_at_least_twenty_minutes_and_lost_after() {
    let limit = |env: &mut Env| {
        let (now, cfg) = (env.now(), env.cfg.clone());
        env.db.read(|r| supervise::stall_after(r, &cfg, RunKind::Builder, now)).unwrap()
    };
    let mut env = Env::new("supervise-limit");
    assert_eq!(limit(&mut env), Duration::from_secs(3600), "no history");
    history(&mut env, 5);
    assert_eq!(limit(&mut env), LIMIT, "5-minute runs: twice is 10, the floor is 20");
    let mut env = Env::new("supervise-limit-long");
    history(&mut env, 15);
    assert_eq!(limit(&mut env), Duration::from_secs(30 * 60), "15-minute runs: twice is 30");
    let mut env = Env::new("supervise-limit-lost");
    let text = include_str!("../fixtures/test-loom.toml").replace("lost_after = \"15m\"", "lost_after = \"45m\"");
    env.cfg = loom::config::Config::parse(&text, "test").unwrap();
    history(&mut env, 5);
    assert_eq!(limit(&mut env), Duration::from_secs(45 * 60), "never under lost_after");
}

/// A run queued for the heavy lease waits however long the queue is, even filed under its session's run.
#[test]
fn a_run_queued_for_a_lease_is_not_stalled() {
    let (mut env, run) = setup("supervise-queue");
    let parent = session_run(&mut env, "s1");
    call(&mut env, "tu-q", "a1", "loom lock run heavy -- cargo test -p acme", Some(Block::Lease("heavy".into())));
    renewing(&mut env, &run, 180, None);
    queued(&mut env, &parent, "cargo test -p acme");
    assert_eq!(stall(&mut env, &run), None, "three hours in the queue");
    env.as_(&human(), |tx, _| tx.delete_lock_wait("heavy", 4242, "here"));
    let f = stall(&mut env, &run).expect("out of the queue with no lease, past the most a lease call waits");
    assert!(f.why.contains("has waited for the heavy lease"), "{}", f.why);
}

/// A hung test under `loom lock run heavy`, its lease renewed and the run beaten by loom, alerts once past twice the
/// domain's 85th-percentile hold, naming the hold.
#[test]
fn a_hung_command_under_a_held_lease_alerts_past_the_holds_limit() {
    let (mut env, run) = setup("supervise-held");
    holds(&mut env, 30);
    let parent = session_run(&mut env, "s1");
    let line = "loom lock run heavy -- lockf -k /t.lock sh -c 'cargo test -p acme'";
    call(&mut env, "tu-h", "a1", line, Some(Block::Lease("heavy".into())));
    let held = lease(&mut env, &parent, "lockf -k /t.lock sh -c cargo test -p acme");
    renewing(&mut env, &run, 55, Some(&held));
    full_sweep(&mut env);
    assert!(notices(&mut env, &run).is_empty(), "55 minutes: under twice the 30-minute p85");
    renewing(&mut env, &run, 10, Some(&held));
    assert!(full_sweep(&mut env).is_empty(), "loom's beats keep it from being lost");
    let said = notices(&mut env, &run);
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(
        said[0].0.contains("looks stalled: no tool call for 65 min while it holds heavy for 65 min running `lockf"),
        "{said:?}"
    );
    assert!(said[0].0.contains("(its limit is 60 min)"), "{said:?}");
    renewing(&mut env, &run, 30, Some(&held));
    full_sweep(&mut env);
    assert_eq!(notices(&mut env, &run).len(), 1, "said once");
}

/// A lease filed under the run itself hides its quiet only up to the hold's limit, two hours with no history.
#[test]
fn a_lease_filed_under_the_run_hides_its_quiet_only_up_to_its_limit() {
    let (mut env, run) = setup("supervise-filed");
    call(&mut env, "tu-f", "a1", "./run-tests.sh", None);
    let held = lease(&mut env, &run.id, "cargo test");
    renewing(&mut env, &run, 115, Some(&held));
    assert_eq!(stall(&mut env, &run), None, "under two hours");
    renewing(&mut env, &run, 10, Some(&held));
    let f = stall(&mut env, &run).expect("past two hours");
    assert!(f.why.contains("holds heavy for 125 min running `cargo test` (its limit is 120 min)"), "{}", f.why);
}

/// Tool calls that only read code or write outside any repo (reports, the scratchpad) are activity.
#[test]
fn a_run_working_outside_a_repo_is_not_stalled_or_lost() {
    let (mut env, run) = setup("supervise-outside");
    for n in 1..=8 {
        env.advance(9);
        tool_call(&mut env, &run);
        assert!(full_sweep(&mut env).is_empty(), "after {} min", n * 9);
        assert_eq!(stall(&mut env, &run), None);
    }
    assert!(notices(&mut env, &run).is_empty());
}

/// A run with no tool call is lost past `runs.lost_after`, and its lead alone hears it once, from loom.
#[test]
fn a_run_with_no_tool_call_is_told_to_its_lead_as_lost() {
    let (mut env, run) = setup("supervise-lost");
    let path = env.dir.join("agent-t1.jsonl");
    std::fs::write(&path, transcript_line("Read", env.now())).unwrap();
    let w = env.work("Read");
    let read = subagent_with_transcript(&mut env, "t1", &w, &path);
    let w = env.work("Exit");
    let exited = env.subagent("s1", "x1", &w);
    env.advance(14);
    assert!(full_sweep(&mut env).is_empty());
    let key = format!("run.agent_pid.{}", exited.id);
    env.as_(&human(), |tx, _| tx.set_meta(&key, "4000000"));
    env.advance(2);
    let lost = full_sweep(&mut env);
    assert_eq!(lost.len(), 3, "{lost:?}");
    assert!(notices(&mut env, &read).is_empty(), "its transcript was not read before it was lost");
    full_sweep(&mut env);
    for quiet in [&run, &read] {
        let said = notices(&mut env, quiet);
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(said[0].0.contains("looks lost: no tool call for 16 min"), "{said:?}");
        assert_eq!(said[0].1, json!(["s1"]));
    }
    assert!(notices(&mut env, &exited).is_empty(), "lost for its process, not for quiet");
    let (now, cfg) = (env.now(), env.cfg.clone());
    let left = env.db.read(|r| supervise::transcript_candidates(r, &cfg, now)).unwrap();
    assert!(left.is_empty(), "a lost run told once is not read again: {left:?}");
    env.advance(5);
    full_sweep(&mut env);
    assert_eq!(notices(&mut env, &run).len(), 1, "said once");
}

/// A run whose last call handed back is done: never stalled, and never told as lost; a newer call seen only in its
/// transcript is activity; a transcript outside the agents' folders is not read.
#[test]
fn a_run_that_handed_back_or_ended_is_not_flagged() {
    let (mut env, _) = setup("supervise-handback");
    let path = env.dir.join("agent-h1.jsonl");
    let w = env.work("Review");
    let run = subagent_with_transcript(&mut env, "h1", &w, &path);
    let at = env.now();
    std::fs::write(&path, [transcript_line("Bash", at), transcript_line("SubagentHandback", at)].join("\n")).unwrap();
    call(&mut env, "tu-b", "h1", "cargo build", None);
    env.advance(40);
    assert_eq!(stall(&mut env, &run), None, "handed back");
    std::fs::write(&path, transcript_line("Bash", at)).unwrap();
    assert!(stall(&mut env, &run).is_some(), "the same quiet without the hand-back");
    std::fs::write(&path, transcript_line("Bash", env.now().minus(Duration::from_secs(5 * 60)))).unwrap();
    assert_eq!(stall(&mut env, &run), None, "a call 5 minutes ago, seen only in its transcript");
    let elsewhere = temp_dir("supervise-elsewhere").join("agent-h1.jsonl");
    std::fs::copy(&path, &elsewhere).unwrap();
    let w2 = env.work("Elsewhere");
    let outside = subagent_with_transcript(&mut env, "h2", &w2, &elsewhere);
    call(&mut env, "tu-o", "h2", "cargo build", None);
    env.advance(25);
    assert!(stall(&mut env, &outside).is_some(), "its transcript is not read");
    end_call(&mut env, "tu-b");
    std::fs::write(&path, [transcript_line("Bash", at), transcript_line("SubagentHandback", at)].join("\n")).unwrap();
    env.as_(&session("s2"), ops::run::sweep);
    assert!(env.run(&run.id).exec_state == ExecState::Lost);
    assert!(notices(&mut env, &run).is_empty(), "a sweep that read no transcript leaves it");
    full_sweep(&mut env);
    assert!(notices(&mut env, &run).is_empty(), "handed back, so not told as lost");
    let w3 = env.work("Done");
    let done = env.subagent("s1", "e1", &w3);
    call(&mut env, "tu-e", "e1", "cargo build", None);
    env.advance(25);
    env.as_(&session("s1"), |tx, ctx| ops::run::stop(tx, ctx, &done.id, RunOutcome::Completed, None));
    let (ended, now, cfg) = (env.run(&done.id), env.now(), env.cfg.clone());
    let direct = env.db.read(|r| supervise::stalled(r, &cfg, &ended, now, LIMIT, &Transcripts::Unread)).unwrap();
    assert_eq!(direct, None, "a completed run, even when asked about directly");
}

/// A detached wait waits without a bound; a blocking `loom wait` (its call and the wait it armed) up to two hours,
/// then alerts.
#[test]
fn a_run_in_a_loom_wait_is_not_stalled_until_the_wait_hangs() {
    let (mut env, run) = setup("supervise-wait");
    let arm = Arm {
        trigger: Trigger::Timer { at: env.now().plus(Duration::from_secs(6 * 3600)) },
        deadline: Duration::from_secs(7 * 3600),
        detached: true,
        then: None,
        fetched_at: None,
        pinned_by: None,
    };
    let probes = Probes::none(env.now());
    let w = env.as_(&agent("s1", "a1"), |tx, ctx| wait::arm(tx, ctx, arm, &probes));
    assert_eq!(w.run.as_deref(), Some(run.id.as_str()));
    call(&mut env, "tu-d", "a1", "./slow.sh", None);
    renewing(&mut env, &run, 180, None);
    assert_eq!(stall(&mut env, &run), None, "a detached wait, three hours in");
    env.as_(&agent("s1", "a1"), |tx, ctx| wait::cancel(tx, ctx, &w.id));
    assert!(stall(&mut env, &run).is_some(), "the wait gone");
    end_call(&mut env, "tu-d");
    tool_call(&mut env, &run);
    call(&mut env, "tu-w", "a1", "loom wait pid 4242 --for 3h", Some(Block::Wait));
    let blocking = Arm {
        trigger: Trigger::Timer { at: env.now().plus(Duration::from_secs(3 * 3600)) },
        deadline: Duration::from_secs(3 * 3600),
        detached: false,
        then: None,
        fetched_at: None,
        pinned_by: None,
    };
    let probes = Probes::none(env.now());
    env.as_(&agent("s1", "a1"), |tx, ctx| wait::arm(tx, ctx, blocking, &probes));
    renewing(&mut env, &run, 115, None);
    full_sweep(&mut env);
    assert!(notices(&mut env, &run).iter().all(|(t, _)| !t.contains("has waited")), "a blocking wait under two hours");
    renewing(&mut env, &run, 10, None);
    assert!(full_sweep(&mut env).is_empty(), "the wait's beats keep it from being lost");
    let said = notices(&mut env, &run);
    assert!(
        said.iter().any(|(t, _)| t.contains("while it has waited in `loom wait pid 4242 --for 3h` for 125 min")),
        "{said:?}"
    );
}

/// A `loom wait` run in the background leaves no call in flight: the wait it armed holds the run up to two hours.
#[test]
fn a_loom_wait_in_the_background_holds_the_run_up_to_two_hours() {
    let (mut env, run) = setup("supervise-background-wait");
    let arm = Arm {
        trigger: Trigger::Timer { at: env.now().plus(Duration::from_secs(3 * 3600)) },
        deadline: Duration::from_secs(3 * 3600),
        detached: false,
        then: None,
        fetched_at: None,
        pinned_by: None,
    };
    let probes = Probes::none(env.now());
    let w = env.as_(&agent("s1", "a1"), |tx, ctx| wait::arm(tx, ctx, arm, &probes));
    renewing(&mut env, &run, 115, None);
    assert_eq!(stall(&mut env, &run), None, "under two hours");
    renewing(&mut env, &run, 10, None);
    let f = stall(&mut env, &run).expect("past two hours");
    assert!(f.why.contains(&format!("has waited in loom wait {} for 125 min", w.id)), "{}", f.why);
}

/// A call hung past the limit with nothing to wait on is a stall: said once per quiet stretch, again after new
/// activity goes quiet as long.
#[test]
fn a_hung_call_is_a_stall_said_once_per_quiet_stretch() {
    let (mut env, run) = setup("supervise-hung");
    call(&mut env, "tu-hung", "a1", "cargo test -p acme-core", None);
    env.advance(19);
    full_sweep(&mut env);
    assert!(notices(&mut env, &run).is_empty(), "under the limit");
    env.advance(2);
    assert!(full_sweep(&mut env).is_empty(), "a call in flight is not lost");
    assert_eq!(notices(&mut env, &run).len(), 1);
    env.advance(30);
    full_sweep(&mut env);
    assert_eq!(notices(&mut env, &run).len(), 1, "the same quiet stretch is said once");
    tool_call(&mut env, &run);
    env.advance(21);
    full_sweep(&mut env);
    assert_eq!(notices(&mut env, &run).len(), 2, "a new quiet stretch after new activity");
}

/// The notice goes from loom to the run's lead only, whichever session's command ran the sweep.
#[test]
fn a_stall_is_said_by_loom_to_the_lead_only() {
    let (mut env, first) = setup("supervise-route");
    call(&mut env, "tu-r1", "a1", "cargo test", None);
    env.advance(21);
    let by_lead = env.as_(&session("s1"), |tx, ctx| supervise::sweep(tx, ctx, &Transcripts::Unread));
    assert_eq!(by_lead.len(), 1);
    let w = env.work("Second");
    let second = env.subagent("s1", "a2", &w);
    call(&mut env, "tu-r2", "a2", "cargo test", None);
    env.advance(21);
    let by_other = env.as_(&session("s2"), |tx, ctx| supervise::sweep(tx, ctx, &Transcripts::Unread));
    assert_eq!(by_other.iter().map(|f| f.run_id.as_str()).collect::<Vec<_>>(), vec![second.id.as_str()]);
    for run in [&first, &second] {
        let said = notices(&mut env, run);
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(said[0].0.contains("looks stalled"));
        assert_eq!(said[0].1, json!(["s1"]), "only the lead");
    }
    let sent = env.db.read(|r| r.events(&EventQuery { kinds: vec![ty::MSG_SENT.into()], ..Default::default() }));
    for e in sent.unwrap().iter().filter(|e| e.data["text"].as_str().is_some_and(|t| t.contains("looks stalled"))) {
        assert_eq!(e.session_id, None, "sent by loom, not by the session that swept");
    }
}

/// A stretch already said stays said when its start moves back, as when the transcript can no longer be read.
#[test]
fn a_stall_is_not_said_again_when_its_transcript_goes_unreadable() {
    let (mut env, _) = setup("supervise-unreadable");
    let path = env.dir.join("agent-u1.jsonl");
    let w = env.work("Report");
    let run = subagent_with_transcript(&mut env, "u1", &w, &path);
    call(&mut env, "tu-u", "u1", "cargo test", None);
    env.advance(2);
    std::fs::write(&path, transcript_line("Bash", env.now())).unwrap();
    env.advance(21);
    full_sweep(&mut env);
    assert_eq!(notices(&mut env, &run).len(), 1);
    std::fs::remove_file(&path).unwrap();
    env.advance(5);
    full_sweep(&mut env);
    assert_eq!(notices(&mut env, &run).len(), 1);
}

/// The sweep's cost with 200 live subagent runs, half of them quiet with a 2 MB transcript and a hung call:
/// the read, the file reads and the write transaction, each timed.
#[test]
#[ignore]
fn sweep_cost_with_two_hundred_runs() {
    let (mut env, _) = setup("supervise-cost");
    let filler = format!("{}\n", json!({"type": "user", "message": {"content": "x".repeat(1000)}}));
    for n in 0..200 {
        let w = env.work(&format!("Load {n}"));
        let agent = format!("c{n}");
        if n % 2 == 0 {
            let path = env.dir.join(format!("agent-{agent}.jsonl"));
            let mut text = filler.repeat(2 * 1024 * 1024 / filler.len());
            text.push_str(&transcript_line("Bash", env.now()));
            std::fs::write(&path, text).unwrap();
            subagent_with_transcript(&mut env, &agent, &w, &path);
            call(&mut env, &format!("tu-{agent}"), &agent, "cargo test", None);
        } else {
            let run = env.subagent("s1", &agent, &w);
            tool_call(&mut env, &run);
        }
    }
    env.advance(25);
    for n in (1..200).step_by(2) {
        let run = env.db.read(|r| r.run_by_agent(&format!("c{n}"))).unwrap().unwrap();
        tool_call(&mut env, &run);
    }
    let (now, cfg) = (env.now(), env.cfg.clone());
    let t0 = std::time::Instant::now();
    let candidates = env.db.read(|r| supervise::transcript_candidates(r, &cfg, now)).unwrap();
    let t1 = std::time::Instant::now();
    let read = supervise::read_transcripts(&candidates, std::slice::from_ref(&env.dir));
    let t2 = std::time::Instant::now();
    let lost = env.as_(&session("s2"), |tx, ctx| ops::run::sweep_seen(tx, ctx, &read));
    let t3 = std::time::Instant::now();
    let again = env.as_(&session("s2"), |tx, ctx| ops::run::sweep_seen(tx, ctx, &read));
    let t4 = std::time::Instant::now();
    let flagged =
        env.db.read(|r| r.events(&EventQuery { kinds: vec![supervise::RUN_FLAGGED.into()], ..Default::default() }));
    eprintln!(
        "COST candidates={} read_tx={:?} files={:?} write_tx={:?} repeat_write_tx={:?} lost={} flagged={}",
        candidates.len(),
        t1 - t0,
        t2 - t1,
        t3 - t2,
        t4 - t3,
        lost.len() + again.len(),
        flagged.unwrap().len()
    );
}
