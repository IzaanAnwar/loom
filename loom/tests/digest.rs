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
    // An item outside the epic reaches prod by its stage alone, with no release recorded.
    let bare = env.work("Renewal faq");
    for id in [child.clone(), bare.clone()] {
        env.emit(&human(), Source::Sync, move |ctx| {
            NewEvent::new(ty::WORK_STAGE_CHANGED, &ctx.actor.id, Source::Sync)
                .work(Some(&id))
                .data(serde_json::json!({"from": "building", "to": "in_prod"}))
        });
    }
    release(&mut env, &child, "app.v1.0.1");
    let digest = ctx_read(&mut env, ops::digest::digest);
    assert!(digest.reached_prod.iter().any(|l| l.id == child), "{digest:?}");
    assert!(digest.reached_prod.iter().all(|l| l.id != bare), "no release recorded, so it isn't news: {digest:?}");
    assert!(digest.aging_decisions.iter().any(|l| l.id == d.id && l.note == "open 8 days"), "{digest:?}");
    assert!(digest.stale_owned.iter().any(|l| l.id == stale && l.note.contains("keep, re-plan or drop")), "{digest:?}");
    let burn = ctx_read(&mut env, |r, ctx| ops::digest::burn_up(r, ctx, &parent));
    assert_eq!(burn.scope.last(), Some(&2));
    assert_eq!(burn.done.last(), Some(&1));
    assert_eq!(burn.done.first(), Some(&0), "nothing had shipped on the first day");

    // An epic is blocked through its children: only the child's own line shows.
    let late = env.work_with(WorkCreate {
        title: "Renewal sms".into(),
        parent_id: Some(parent.clone()),
        ..Default::default()
    });
    for id in [parent.clone(), late.clone()] {
        env.as_(&human(), |tx, ctx| ops::work::block(tx, ctx, &id, "waits on the sms vendor"));
    }
    let digest = ctx_read(&mut env, ops::digest::digest);
    let blocked: Vec<&str> = digest.blocked.iter().map(|l| l.id.as_str()).collect();
    assert!(blocked.contains(&late.as_str()) && !blocked.contains(&parent.as_str()), "{blocked:?}");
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
    let gated = env.work("Renewal page");
    ask(&mut env, "Release the renewal page", Some(GateFor::Release), Some(gated.clone()));
    let coded = env.work("Renewal banner");
    let note = "waits on `loom release verify REL-41`";
    env.as_(&session("s1"), |tx, ctx| ops::work::block(tx, ctx, &coded, note));
    let commanded = env.work("Renewal copy");
    env.as_(&session("s1"), |tx, ctx| ops::work::block(tx, ctx, &commanded, "run loom release verify first"));
    let plain = env.work("Renewal survey");
    env.as_(&session("s1"), |tx, ctx| ops::work::block(tx, ctx, &plain, "the vendor has not answered"));

    let digest = ctx_read(&mut env, ops::digest::digest);
    let aging: Vec<&str> = digest.aging_decisions.iter().map(|l| l.id.as_str()).collect();
    assert_eq!(aging, [open.as_str()], "{digest:?}");
    assert_eq!(digest.aging_decisions[0].owner_note, "waits for your answer", "the age is shown beside it");
    let blocked = |id: &str| digest.blocked.iter().find(|l| l.id == id).unwrap_or_else(|| panic!("{id}: {digest:?}"));
    assert_eq!(blocked(&gated).note, "waits on the owner's release sign-off");
    assert_eq!(blocked(&gated).owner_note, "waits on your release sign-off");
    assert!(blocked(&coded).note.contains("loom release verify"), "{:?}", blocked(&coded));
    assert_eq!(blocked(&coded).owner_note, ops::standing::NOTE_FOR_OWNER);
    assert_eq!(blocked(&commanded).owner_note, ops::standing::NOTE_FOR_OWNER);
    assert_eq!(blocked(&plain).owner_note, "blocked: the vendor has not answered");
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

/// A prod release of `work` at `tag`, as `loom release record` writes it.
fn release(env: &mut Env, work: &str, tag: &str) {
    let shipped = loom::gh::release::Shipped {
        key: "app".into(),
        repo: "acme-app".into(),
        tag: tag.into(),
        prev: "app.v1.0.0".into(),
        commits: 1,
        prs: vec![],
        work_ids: vec![work.into()],
    };
    // The release names its item by the branch it merged from, as a real range does.
    let branch = format!("{}-fix", work.to_lowercase());
    let range = loom::gh::release::Range { commits: 1, branches: vec![branch], ..Default::default() };
    env.as_(&human(), |tx, ctx| loom::gh::release::record(tx, ctx, vec![shipped], &[range]));
}

/// The Mac app's pictures read the rail's words from this file, which loom writes; it fails when they drift.
const RAIL_WORDS: &str = "fixtures/contract/digest-words.json";

/// The digest's words for one line of each section, as the app's screenshots show them.
#[test]
fn the_rails_words_come_from_loom() {
    let mut env = Env::new("digest-words");
    env.start_session("s1");
    env.as_(&human(), |tx, ctx| ops::claim::name_session(tx, ctx, Some("s1"), "Kaze"));
    let me = env.cfg.me.id.clone();
    env.work_with(WorkCreate { title: "Dark mode for emails".into(), accountable_id: Some(me), ..Default::default() });
    let layout = DecisionAsk {
        kind: DecisionKind::Decision,
        what: "Which plan page layout?".into(),
        ask: "One column or two?".into(),
        unblocks: "the plan page".into(),
        options: vec![],
        gate_for: None,
        work_id: None,
    };
    env.as_(&session("s1"), |tx, ctx| ops::decide::ask(tx, ctx, &layout));
    env.advance(60 * 24 * 9);

    let shipped = env.work("Password reset link");
    let id = shipped.clone();
    env.emit(&human(), Source::Sync, move |ctx| {
        NewEvent::new(ty::WORK_STAGE_CHANGED, &ctx.actor.id, Source::Sync)
            .work(Some(&id))
            .data(serde_json::json!({"from": "building", "to": "in_prod"}))
    });
    release(&mut env, &shipped, "app.v1.0.2");
    let sso = env.work("SSO for teams");
    let gate = DecisionAsk {
        kind: DecisionKind::Approval,
        what: "Release SSO for teams".into(),
        ask: "Release it?".into(),
        unblocks: "the release".into(),
        options: vec!["Approve".into(), "Hold".into()],
        gate_for: Some(GateFor::Release),
        work_id: Some(sso),
    };
    env.as_(&session("s1"), |tx, ctx| ops::decide::ask(tx, ctx, &gate));
    let export = env.work("Invoice export to CSV");
    let columns = DecisionAsk {
        kind: DecisionKind::Decision,
        what: "Keep the old export columns?".into(),
        ask: "Keep the old export columns in the CSV, or leave them out?".into(),
        unblocks: "the export".into(),
        options: vec!["Keep them".into(), "Leave them out".into()],
        gate_for: None,
        work_id: Some(export),
    };
    let routine = ops::decide::AskContext {
        situation: Some("The export is half built and both ways pass the tests".into()),
        does: vec!["keeps the columns".into(), "leaves the columns out".into()],
        routine: Some("design".into()),
        ..Default::default()
    };
    let on = ops::decide::CRITICAL_ONLY;
    env.as_(&human(), |tx, ctx| ops::settings::set(tx, ctx, on, Some("on"), None));
    env.as_(&session("s1"), |tx, ctx| ops::decide::ask_owner(tx, ctx, &columns, &routine));

    let digest = ctx_read(&mut env, ops::digest::digest);
    let release = Release {
        id: "REL-41".into(),
        tags: Default::default(),
        recorded_at: env.now(),
        verified_at: None,
        work_ids: vec![shipped],
        merged_into: None,
        rollback: Default::default(),
    };
    let (prod_note, prod_owner) = ops::digest::prod_notes(Some(&release));
    let reached = ops::digest::Line { note: prod_note, owner_note: prod_owner, ..digest.reached_prod[0].clone() };
    let verified = ops::digest::Line {
        id: "ITEM-131".into(),
        title: "Expiry email 14 days ahead".into(),
        at: None,
        note: ops::digest::VERIFIED_WAITING.into(),
        owner_note: ops::digest::VERIFIED_WAITING.into(),
    };
    let sections = [
        ("reached_prod", vec![reached]),
        ("verified_waiting", vec![verified]),
        ("blocked", digest.blocked.clone()),
        ("aging_decisions", digest.aging_decisions.clone()),
        ("stale_owned", digest.stale_owned.clone()),
        ("decided_for_you", digest.decided_for_you.clone()),
    ];
    let mut words = serde_json::Map::new();
    for (key, lines) in sections {
        assert_eq!(lines.len(), 1, "{key}: {lines:?}");
        let l = &lines[0];
        words.insert(key.into(), serde_json::json!({"title": l.title, "note": l.note, "owner_note": l.owner_note}));
    }
    let want = serde_json::to_string_pretty(&words).unwrap() + "\n";
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(RAIL_WORDS);
    if std::env::var_os("LOOM_WRITE_SWIFT").is_some() {
        std::fs::write(&path, &want).unwrap();
    }
    let have = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(have == want, "{RAIL_WORDS} is stale: run LOOM_WRITE_SWIFT=1 cargo test --test digest\n{want}");
}
