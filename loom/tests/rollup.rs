//! CER-574: the rollups the board reads are kept in the same write as each event, and a rebuild from the log gives the
//! same rows.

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

/// CER-572: the board's "last fact" comes from the rollup's `fact_seq`, the same event the log walk finds
/// (`truth::last_fact_event` with echoes skipped), for every item.
#[test]
fn the_rollups_last_fact_is_the_logs() {
    let (mut env, w, _) = history("rollup-last-fact");
    let other = env.work("an item with only its creation");
    let seqs = env.db.read(|r| r.work_fact_seqs()).unwrap();
    for id in [w.as_str(), other.as_str()] {
        let walked = env.db.read(|r| ops::truth::last_fact_event(r, id, ops::truth::ECHOES)).unwrap().map(|e| e.seq);
        assert_eq!(seqs.get(id).copied(), walked, "{id}");
    }
    assert!(seqs.contains_key(&w));
    assert_eq!(check(&mut env), Vec::<String>::new(), "a rebuild gives the same fact_seq");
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
    let found = env.db.read(|r| r.search_events("export tes", &[ty::MSG_SENT.into()], None, 10)).unwrap();
    assert_eq!(found.len(), 1, "the message by its words, the last one a prefix");
    let items = env.db.read(|r| r.search_events("speed export", &[], None, 10)).unwrap();
    assert!(!items.is_empty(), "an item's title is searchable history");
    assert_eq!(check(&mut env), Vec::<String>::new());
}

/// Review PR #106 r1 D-S2: full history is a hard requirement, so nothing moves an old tool call's command out of
/// the log: there is no `rollup archive`, and a run's 40-day-old commands still read back from its events.
#[test]
fn r1_d_s2_old_tool_calls_keep_their_commands_and_nothing_archives_them() {
    use clap::Parser;
    let (mut env, _, run) = history("rollup-no-archive");
    env.advance(60 * 24 * 40);
    assert!(
        loom::cli::Cli::try_parse_from(["loom", "rollup", "archive", "--older-than", "30d"]).is_err(),
        "no command archives tool calls"
    );
    let events = env
        .db
        .read(|r| {
            r.events(&loom::store::EventQuery {
                run_id: Some(run.id.clone()),
                kinds: vec![ty::TOOL_BASH.into()],
                ..Default::default()
            })
        })
        .unwrap();
    assert_eq!(events.len(), 2);
    assert!(events.iter().any(|e| e.subject.as_deref() == Some("cargo test -p acme-core export")), "{events:?}");
    assert_eq!(check(&mut env), Vec::<String>::new());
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

/// Review PR #106 r1 D-S3: a v21 writer still running across the migration appends events without keeping the
/// rollups and leaves the version at 22. The rollups keep a watermark of the log they hold, so the next open sees it
/// is behind and rebuilds, and a v22 write after the gap marks them stale for the next open too.
#[test]
fn r1_d_s3_an_older_writer_across_the_migration_leaves_no_stale_rollups() {
    let (mut env, w, _) = history("rollup-old-writer");
    let path = env.dir.join("loom.db");
    loom::store::fault::older_writer_appends(&path, &w, 5).unwrap();
    assert!(!check(&mut env).is_empty(), "the old writer's event is missing from the rollups");
    env.db = loom::store::Db::open(&path).unwrap();
    assert_eq!(check(&mut env), Vec::<String>::new(), "the next open rebuilt them");
    // An old write, then a v22 write before any open: the v22 write sees the gap and the next open rebuilds.
    loom::store::fault::older_writer_appends(&path, &w, 10).unwrap();
    env.work("after the old write");
    env.db = loom::store::Db::open(&path).unwrap();
    assert_eq!(check(&mut env), Vec::<String>::new(), "a gap behind a newer write is caught too");
}

/// Review PR #106 r1 D-S5: item history is searchable as promised: a comment's words, an edited comment's new words
/// (its old ones no longer), an edited title, and nothing of a deleted comment; a rebuild gives the same index.
#[test]
fn r1_d_s5_comments_edits_and_deletes_are_indexed_as_they_stand() {
    let mut env = Env::new("rollup-fts-comments");
    let w = env.work("plain item");
    let find = |env: &mut Env, q: &str| env.db.read(|r| r.search_events(q, &[], None, 10)).unwrap();
    let c = env.as_(&human(), |tx, ctx| ops::comment::add(tx, ctx, &w, "the walrusfirst idea", false));
    assert!(!find(&mut env, "walrusfirst").is_empty(), "a comment's words are indexed");
    env.as_(&human(), |tx, ctx| ops::comment::edit(tx, ctx, &c.id, "the narwhalsecond idea"));
    assert!(!find(&mut env, "narwhalsecond").is_empty(), "an edit's words are indexed");
    assert!(find(&mut env, "walrusfirst").is_empty(), "the replaced words are not");
    env.as_(&human(), |tx, ctx| {
        ops::work::edit(tx, ctx, &w, &loom::domain::input::WorkEdit { title: Some("otterthird title".into()), ..Default::default() })
    });
    assert!(!find(&mut env, "otterthird").is_empty(), "an edited title is indexed");
    assert_eq!(check(&mut env), Vec::<String>::new(), "a rebuild gives the same index");
    env.as_(&human(), |tx, ctx| ops::comment::delete(tx, ctx, &c.id));
    assert!(find(&mut env, "narwhalsecond").is_empty(), "a deleted comment's words are gone");
    assert_eq!(check(&mut env), Vec::<String>::new());
}

/// Review PR #106 r2 D-S5: a rebuild indexes comments from their stored bodies, as they stand now (edits applied,
/// deletes left out), also when their events come from before the text was in the payload.
#[test]
fn r2_d_s5_a_rebuild_indexes_comments_from_their_stored_bodies() {
    let mut env = Env::new("rollup-legacy-comments");
    let w = env.work("plain item");
    let c = env.as_(&human(), |tx, ctx| ops::comment::add(tx, ctx, &w, "the walrusfirst idea", false));
    env.as_(&human(), |tx, ctx| ops::comment::edit(tx, ctx, &c.id, "the narwhalsecond idea"));
    let gone = env.as_(&human(), |tx, ctx| ops::comment::add(tx, ctx, &w, "the pelicanthird idea", false));
    env.as_(&human(), |tx, ctx| ops::comment::delete(tx, ctx, &gone.id));
    let path = env.dir.join("loom.db");
    loom::store::fault::legacy_comment_events(&path).unwrap();
    env.db.write(|tx| tx.rebuild_rollups()).unwrap();
    let find = |env: &mut Env, q: &str| env.db.read(|r| r.search_events(q, &[], None, 10)).unwrap();
    assert!(!find(&mut env, "narwhalsecond").is_empty(), "the comment as it stands");
    assert!(find(&mut env, "walrusfirst").is_empty(), "not its replaced words");
    assert!(find(&mut env, "pelicanthird").is_empty(), "not a deleted comment");
}

/// Review PR #106 r2 D-S3: an older binary that changes rows without an event (a legacy `room ack`) leaves counts
/// the log no longer says; reconciling compares cheap counts with their sources and rebuilds what drifted.
#[test]
fn r2_d_s3_a_legacy_update_without_an_event_is_reconciled() {
    let (mut env, _, _) = history("rollup-legacy-update");
    let path = env.dir.join("loom.db");
    loom::store::fault::legacy_deliver_all(&path).unwrap();
    assert!(!check(&mut env).is_empty(), "the inbox counts drifted from the log");
    let rebuilt = env.db.write(|tx| tx.reconcile_rollups()).unwrap();
    assert!(rebuilt, "the drift was found");
    assert_eq!(check(&mut env), Vec::<String>::new());
    assert!(!env.db.write(|tx| tx.reconcile_rollups()).unwrap(), "nothing drifted the second time");
}

/// Re-review PR #106 F-S3: rows an earlier build computed under other rules (a desk file's name kept as a run's
/// "doing") are recomputed at the next open, though the log and the watermark agree.
#[test]
fn f_s3_rows_from_earlier_rules_are_rebuilt_at_open() {
    let (mut env, _, run) = history("rollup-earlier-rules");
    let path = env.dir.join("loom.db");
    loom::store::fault::earlier_rules_row(&path, &run.id).unwrap();
    assert!(!check(&mut env).is_empty(), "the stale row differs from the log");
    env.db = loom::store::Db::open(&path).unwrap();
    assert_eq!(check(&mut env), Vec::<String>::new(), "the next open rebuilt it");
}
