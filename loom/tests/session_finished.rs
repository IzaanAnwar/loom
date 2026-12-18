//! A session's page lists the items it moved to done in the last week and that are done still, newest first.

mod common;

use common::*;
use loom::domain::model::{Source, WorkState};
use loom::domain::ops::{self, Ctx, epic_rows};

/// The owner moves `work` from inside `session`, so the state change is that session's.
fn move_in(env: &mut Env, session: &str, work: &str, to: WorkState) {
    env.try_as(&human(), Source::Cli, |tx, ctx| {
        let ctx = Ctx { session_id: Some(session.to_owned()), ..ctx.clone() };
        ops::work::move_to(tx, &ctx, work, to)
    })
    .unwrap();
}

#[test]
fn a_session_lists_what_it_finished_this_week() {
    let mut env = Env::new("session-finished");
    let old = env.work("Old export");
    let csv = env.work("Export: CSV");
    let pdf = env.work("Export: PDF");
    let reopened = env.work("Reopened");
    let theirs = env.work("Someone else's");
    move_in(&mut env, "s1", &old, WorkState::Done);
    env.advance(6 * 24 * 60);
    move_in(&mut env, "s1", &csv, WorkState::Done);
    move_in(&mut env, "s2", &theirs, WorkState::Done);
    env.advance(60);
    move_in(&mut env, "s1", &pdf, WorkState::Done);
    move_in(&mut env, "s1", &reopened, WorkState::Done);
    move_in(&mut env, "s1", &reopened, WorkState::Todo);
    env.advance(24 * 60);
    let now = env.now();

    let finished = env.db_read(|r| ops::session::finished(r, "s1", now));
    let got: Vec<(&str, &str, String)> =
        finished.iter().map(|f| (f.id.as_str(), f.title.as_str(), f.short.clone())).collect();
    assert_eq!(
        got,
        [
            (pdf.as_str(), "Export: PDF", epic_rows::short_name("Export: PDF")),
            (csv.as_str(), "Export: CSV", epic_rows::short_name("Export: CSV")),
        ],
        "the week's, newest first: not one a week and an hour old, not a reopened one, not another session's"
    );
    assert!(finished[0].finished_at > finished[1].finished_at);
    assert!(env.db_read(|r| ops::session::finished(r, "s9", now)).is_empty(), "a session that finished nothing");
}
