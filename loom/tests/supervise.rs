//! CER-586: runs are supervised by progress: a run repeating one failing command five times is looping; one with
//! signs of life but no progress for its kind's 85th-percentile run time is stalled. Each is said once.

mod common;

use common::*;
use loom::domain::event::{NewEvent, ty};
use loom::domain::model::*;
use loom::domain::ops::supervise;
use loom::store::Store;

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

#[test]
fn alive_without_progress_past_the_kinds_p85_is_stalled_unless_it_waits_on_the_owner() {
    let mut env = Env::new("supervise-stall");
    env.start_session("s1");
    let w = env.work("Totals");
    let run = env.builder("s1", &w).unwrap();
    let (rid, sid) = (run.id.clone(), "s1".to_string());
    env.emit(&session(&sid), Source::Hook, move |ctx| {
        NewEvent::new(ty::FILE_CHANGED, &ctx.actor.id, Source::Hook)
            .session(Some(&sid))
            .run(Some(&rid))
            .subject("src/a.rs")
    });
    // Heartbeats keep it alive for 70 minutes, with no progress: past the one-hour fallback (no history yet).
    for _ in 0..7 {
        env.advance(10);
        let (id, now) = (run.id.clone(), env.now());
        env.as_(&session("s1"), |tx, _| tx.touch_run(&id, now));
        tool(&mut env, &run, "git status", true);
    }
    let flags = sweep(&mut env);
    assert_eq!(flags.iter().filter(|f| f.kind == "stalled").count(), 1, "{flags:?}");
    // A progress fact clears it.
    let (rid, sid) = (run.id.clone(), "s1".to_string());
    env.emit(&session(&sid), Source::Hook, move |ctx| {
        NewEvent::new(ty::TEST_RAN, &ctx.actor.id, Source::Hook).session(Some(&sid)).run(Some(&rid)).outcome("ok")
    });
    let now = env.now();
    let r2 = env.run(&run.id);
    assert!(env.db.read(|r| supervise::stalled(r, &r2, now, std::time::Duration::from_secs(3600))).unwrap().is_none());
}

// CER-586: with a laptop-wide limit set, builders in every pool count against it: a third builder in another pool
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
