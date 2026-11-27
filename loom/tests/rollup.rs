//! CER-574: the rollups the board reads are kept in the same write as each event, and a rebuild from the log gives the
//! same rows, also after old tool calls move to the archive.

mod common;

use common::*;
use loom::domain::event::{NewEvent, ty};
use loom::domain::model::*;
use loom::domain::ops::{self, msg};
use loom::store::Store;

fn tool(env: &mut Env, sid: &str, run: &str, cmd: &str, ok: bool) {
    let (sid, run, cmd) = (sid.to_string(), run.to_string(), cmd.to_string());
    env.emit(&session(&sid), Source::Hook, move |ctx| {
        NewEvent::new(ty::TOOL_BASH, &ctx.actor.id, Source::Hook)
            .session(Some(&sid))
            .run(Some(&run))
            .subject(cmd)
            .outcome(if ok { "ok" } else { "fail" })
    });
}

/// A history touching every rollup: items, sessions, a builder, tool calls, tests, messages read and unread.
fn history(name: &str) -> (Env, String, Run) {
    let mut env = Env::new(name);
    env.start_session("s1");
    env.start_session("s2");
    env.as_(&session("s1"), |tx, ctx| ops::claim::name_session(tx, ctx, None, "acme-12"));
    env.as_(&session("s2"), |tx, ctx| ops::claim::name_session(tx, ctx, None, "acme-a0"));
    let w = env.work("speed up the export");
    env.advance(5);
    let run = env.builder("s1", &w).unwrap();
    tool(&mut env, "s1", &run.id, "cargo test -p acme-core export", false);
    env.advance(60 * 24);
    tool(&mut env, "s1", &run.id, "cargo test -p acme-core export", true);
    env.emit(&session("s1"), Source::Hook, |ctx| {
        NewEvent::new(ty::TEST_RAN, &ctx.actor.id, Source::Hook).session(Some("s1")).outcome("fail")
    });
    env.as_(&session("s1"), |tx, ctx| msg::send(tx, ctx, "acme-a0", "the export test is red again"));
    env.as_(&session("s2"), |tx, ctx| msg::send(tx, ctx, "acme-12", "which test?"));
    env.as_(&session("s2"), |tx, ctx| msg::ack(tx, ctx, "s2", &[]));
    (env, w, run)
}

fn check(env: &mut Env) -> Vec<String> {
    env.db.write(loom::cli::core::rollup::check).unwrap()
}

#[test]
fn rollups_kept_as_events_arrive_equal_a_rebuild_from_the_log() {
    let (mut env, w, run) = history("rollup-equal");
    assert_eq!(check(&mut env), Vec::<String>::new(), "incremental rows equal a rebuild");

    let (touched, acted, act, days, inbox) = env
        .db
        .read(|r| {
            Ok((
                r.work_touched()?,
                r.work_acted()?,
                r.run_activity(std::slice::from_ref(&run.id))?,
                r.activity_days("all", Some(""), "2026-11-01")?,
                r.inbox_counts("s1")?,
            ))
        })
        .unwrap();
    assert!(touched.contains_key(&w) && acted.contains_key(&w), "{touched:?} {acted:?}");
    assert_eq!(act[0].doing_subject.as_deref(), Some("cargo test -p acme-core export"));
    assert!(act[0].action_at.is_some());
    assert_eq!(days.len(), 2, "two days of activity: {days:?}");
    assert_eq!((days[0].tools, days[0].tool_fails), (1, 1));
    assert_eq!((days[1].tools, days[1].tool_fails, days[1].tests, days[1].test_fails), (1, 0, 1, 1));
    assert_eq!(days.iter().map(|d| d.messages).sum::<i64>(), 2);
    assert_eq!(inbox.iter().map(|(_, _, n)| n).sum::<i64>(), 1, "s1 has not read s2's question: {inbox:?}");
    assert!(env.db.read(|r| r.inbox_counts("s2")).unwrap().is_empty(), "s2 read its message");
    let unread = env
        .db
        .read(|r| {
            let counts = r.inbox_counts("s1")?;
            Ok((msg::unread_of(r, &msg::Member::main("s1"), &counts), msg::list(r, env_now(), "s1", false)?.len()))
        })
        .unwrap();
    assert_eq!(unread.0, unread.1, "the counted unread equals the listed unread");

    // A row that drifts is found and a rebuild puts it right.
    loom::store::fault::corrupt_rollup(&env.dir.join("loom.db")).unwrap();
    assert!(!check(&mut env).is_empty(), "a drifted rollup row is reported");
    env.db.write(|tx| tx.rebuild_rollups()).unwrap();
    assert_eq!(check(&mut env), Vec::<String>::new());
    env.db.maintain().unwrap();
    assert_eq!(check(&mut env), Vec::<String>::new(), "housekeeping leaves the rollups as they were");
}

fn env_now() -> loom::clock::Ts {
    "2026-11-05T00:00:00Z".parse().unwrap()
}

#[test]
fn stage_facts_and_room_search_come_from_the_rollups() {
    let (mut env, w, _) = history("rollup-stage");
    env.as_(&human(), |tx, ctx| ops::work::move_to(tx, ctx, &w, WorkState::Done));
    let facts = env.db.read(|r| r.stage_facts(None)).unwrap();
    assert!(facts.iter().any(|f| f.work_id == w && f.stage == "building"), "{facts:?}");
    let found = env.db.read(|r| r.search_events("export tes", &[ty::MSG_SENT.into()], 10)).unwrap();
    assert_eq!(found.len(), 1, "the message by its words, the last one a prefix");
    let items = env.db.read(|r| r.search_events("speed export", &[], 10)).unwrap();
    assert!(!items.is_empty(), "an item's title is searchable history");
    assert_eq!(check(&mut env), Vec::<String>::new());
}

#[test]
fn archived_tool_calls_keep_their_rows_and_a_rebuild_still_matches() {
    let (mut env, _, run) = history("rollup-archive");
    env.advance(60 * 24 * 40);
    let moved = env.db.write(|tx| tx.archive_tool_calls(env_later(), 100)).unwrap();
    assert_eq!(moved, 2);
    let (events, archived) = env
        .db
        .read(|r| {
            let q = loom::store::EventQuery {
                run_id: Some(run.id.clone()),
                kinds: vec![ty::TOOL_BASH.into()],
                ..Default::default()
            };
            let ev = r.events(&q)?;
            let a = r.archived(ev[0].seq)?;
            Ok((ev, a))
        })
        .unwrap();
    assert_eq!(events.len(), 2, "the rows stay");
    assert!(events.iter().all(|e| e.subject.is_none()));
    assert_eq!(archived.and_then(|a| a.0).as_deref(), Some("cargo test -p acme-core export"));
    assert_eq!(check(&mut env), Vec::<String>::new(), "the rebuild reads the archived commands back");
}

fn env_later() -> loom::clock::Ts {
    "2026-12-30T00:00:00Z".parse().unwrap()
}

#[test]
fn opening_a_database_from_before_the_rollups_fills_them_from_its_log() {
    let (mut env, w, _) = history("rollup-migrate");
    let path = env.dir.join("loom.db");
    let kept = env.db.read(|r| r.work_touched()).unwrap();
    loom::store::fault::before_rollups(&path).unwrap();
    env.db = loom::store::Db::open(&path).unwrap();
    assert_eq!(env.db.read(|r| r.work_touched()).unwrap(), kept, "the migration rebuilt the rollups");
    assert!(env.db.read(|r| r.work_touched()).unwrap().contains_key(&w));
    assert_eq!(check(&mut env), Vec::<String>::new());
}

#[test]
fn an_older_binary_in_between_leaves_no_stale_rollups() {
    let (mut env, _, _) = history("rollup-older-binary");
    let path = env.dir.join("loom.db");
    // An older loom writes without keeping the rollups, and sets its own schema version.
    loom::store::fault::corrupt_rollup(&path).unwrap();
    loom::store::fault::set_schema_version(&path, 21).unwrap();
    env.db = loom::store::Db::open(&path).unwrap();
    assert_eq!(check(&mut env), Vec::<String>::new(), "reopening rebuilt them from the log");
}
