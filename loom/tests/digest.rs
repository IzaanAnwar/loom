//! The owner's digest comes from facts: what reached prod today, aging decisions, items the owner holds
//! that nobody touched for a week; and a plan's burn-up counts its scope and what reached prod.

mod common;

use common::*;
use loom::domain::event::{NewEvent, ty};
use loom::domain::input::{DecisionAsk, WorkCreate};
use loom::domain::model::*;
use loom::domain::ops;
use loom::store::Store;

fn ctx_read<T>(env: &mut Env, f: impl FnOnce(&dyn loom::store::Reader, &ops::Ctx) -> loom::error::Result<T>) -> T {
    let (cfg, now) = (env.cfg.clone(), env.now());
    env.db
        .read(|r| {
            let ctx = ops::Ctx {
                cfg: &cfg,
                now,
                actor: ops::self_actor(&cfg),
                session_id: None,
                run_id: None,
                source: Source::Cli,
                grant: None,
                on_behalf_of: None,
            };
            f(r, &ctx)
        })
        .unwrap()
}

#[test]
fn the_digest_names_what_shipped_aging_decisions_and_stale_owned_items_and_a_plan_burns_up() {
    let mut env = Env::new("digest");
    env.start_session("s1");
    let me = env.cfg.me.id.clone();
    let stale =
        env.work_with(WorkCreate { title: "Old idea".into(), accountable_id: Some(me.clone()), ..Default::default() });
    let parent = env.work("Renewals epic");
    let child = env.work_with(WorkCreate {
        title: "Renewal email".into(),
        parent_id: Some(parent.clone()),
        ..Default::default()
    });
    let _other = env.work_with(WorkCreate {
        title: "Renewal page".into(),
        parent_id: Some(parent.clone()),
        ..Default::default()
    });
    let d = env.as_(&session("s1"), |tx, ctx| {
        ops::decide::ask(
            tx,
            ctx,
            &DecisionAsk {
                kind: DecisionKind::Decision,
                what: "Pick the digest day".into(),
                ask: "Which day?".into(),
                unblocks: "the digest".into(),
                options: vec![],
                gate_for: None,
                work_id: None,
            },
        )
    });
    env.advance(60 * 24 * 8);
    let c = child.clone();
    env.emit(&human(), Source::Sync, move |ctx| {
        NewEvent::new(ty::WORK_STAGE_CHANGED, &ctx.actor.id, Source::Sync)
            .work(Some(&c))
            .data(serde_json::json!({"from": "building", "to": "in_prod"}))
    });
    let digest = ctx_read(&mut env, ops::digest::digest);
    assert!(digest.reached_prod.iter().any(|l| l.id == child), "{digest:?}");
    assert!(digest.aging_decisions.iter().any(|l| l.id == d.id && l.note == "open 8 days"), "{digest:?}");
    assert!(digest.stale_owned.iter().any(|l| l.id == stale && l.note.contains("keep, re-plan or drop")), "{digest:?}");
    let burn = ctx_read(&mut env, |r, ctx| ops::digest::burn_up(r, ctx, &parent));
    assert_eq!(burn.scope.last(), Some(&2));
    assert_eq!(burn.done.last(), Some(&1));
    assert_eq!(burn.done.first(), Some(&0), "nothing had shipped on the first day");
}

/// Each digest line carries an owner note with no loom command, and a gate whose item is done with is no aging ask.
#[test]
fn the_owner_reads_plain_notes_and_no_moot_gate() {
    let mut env = Env::new("digest-owner");
    env.start_session("s1");
    let shipped = env.work("Renewal email");
    let ask = |env: &mut Env, what: &str, gate_for: Option<GateFor>, work_id: Option<String>| {
        let input = DecisionAsk {
            kind: DecisionKind::Approval,
            what: what.into(),
            ask: format!("{what}?"),
            unblocks: "the release".into(),
            options: vec!["Approve".into(), "Hold".into()],
            gate_for,
            work_id,
        };
        env.as_(&session("s1"), |tx, ctx| ops::decide::ask(tx, ctx, &input)).id
    };
    // A gate opened after its item was done with is left open; only Today's rule keeps it from the owner.
    env.as_(&human(), |tx, ctx| ops::work::cancel(tx, ctx, &shipped, "not needed"));
    let gate = ask(&mut env, "Release the renewal email", Some(GateFor::Release), Some(shipped.clone()));
    let open = ask(&mut env, "Pick the renewal day", None, None);
    env.advance(60 * 24);
    assert_eq!(env.db_decision(&gate).state, DecisionState::Open, "the gate stays open");

    let digest = ctx_read(&mut env, ops::digest::digest);
    let aging: Vec<&str> = digest.aging_decisions.iter().map(|l| l.id.as_str()).collect();
    assert_eq!(aging, [open.as_str()], "{digest:?}");
    assert_eq!(digest.aging_decisions[0].owner_note, "open 1 day");
    let needs = ctx_read(&mut env, ops::home::needs_me);
    assert!(needs.decisions.iter().all(|row| row.decision.id != gate), "Today leaves it out too");

    let release = |verified: bool| Release {
        id: "REL-41".into(),
        tags: Default::default(),
        recorded_at: env.now(),
        verified_at: verified.then(|| env.now()),
        work_ids: vec![shipped.clone()],
        merged_into: None,
        rollback: Default::default(),
    };
    let (note, owner) = ops::digest::prod_notes(Some(&release(false)));
    assert!(note.contains("`loom release verify REL-41`"), "{note}");
    assert_eq!(owner, "REL-41: prod checks not recorded yet");
    assert_eq!(ops::digest::prod_notes(Some(&release(true))).1, "REL-41 passed its prod checks");
    let lines = [&digest.reached_prod, &digest.blocked, &digest.aging_decisions, &digest.stale_owned];
    for line in lines.into_iter().flatten() {
        assert!(!line.owner_note.contains('`') && !line.owner_note.contains("loom "), "{line:?}");
    }
}
