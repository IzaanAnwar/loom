mod common;

use common::*;
use loom::contract::{AgentItemLink, AgentPart, SharedId};
use loom::domain::input::{DecisionAsk, WorkCreate};
use loom::domain::model::{CiState, DecisionKind, Horizon, Pr, PrAwaiting, PrDetail, PrReview, PrState, Source, Stage, WorkState};
use loom::domain::ops::doing::{Doing, Place, State};
use loom::domain::ops::today_board::AgentFilter;
use loom::domain::ops::{self, today_board};
use loom::store::Store;

#[test]
fn today_obeys_the_local_schedule() {
    let mut env = Env::new("today-board");
    let me = env.cfg.me.id.clone();
    let add = |title: &str, horizon, state| WorkCreate {
        title: title.into(),
        horizon: Some(horizon),
        state: Some(state),
        accountable_id: Some(me.clone()),
        ..Default::default()
    };
    let item = env.work_with(add("Today’s item", Horizon::Now, WorkState::Todo));
    let hidden = env.work_with(add("Snoozed item", Horizon::Now, WorkState::Todo));
    env.work_with(add("Next item", Horizon::Next, WorkState::Todo));
    env.work_with(add("Backlog item", Horizon::Now, WorkState::Backlog));
    let original = env.now();
    let tomorrow = original.plus(std::time::Duration::from_secs(86_400)).to_string();
    env.try_as(&human(), Source::Ui, |tx, ctx| today_board::snooze(tx, ctx, &hidden, &tomorrow[..10])).unwrap();
    let read = |env: &mut Env| {
        let now = env.now();
        env.db.read(|r| {
            let ctx = human().resolve(r, &env.cfg, now, Source::Ui)?;
            today_board::read(r, &ctx)
        }).unwrap()
    };
    assert_eq!(read(&mut env).today.into_iter().map(|w| w.work.id).collect::<Vec<_>>(), [item.clone()]);
    env.advance(24 * 60);
    assert_eq!(read(&mut env).today.into_iter().map(|w| w.work.id).collect::<Vec<_>>(), [item, hidden]);
}

#[test]
fn the_least_advanced_part_holds_the_shared_stage() {
    let id: SharedId = "shared:01ARZ3NDEKTSV4RRFFQ69G5FAV".parse().unwrap();
    let part = |laptop: &str, stage| AgentPart {
        link: AgentItemLink { laptop: laptop.into(), local_id: "ENG-1".into(), label: None, shared_id: id },
        stage,
    };
    let (stage, counts) = today_board::rollup(&[part("left", Stage::InProd), part("right", Stage::InPr)]);
    assert_eq!(stage, Stage::InPr);
    assert_eq!(counts[&Stage::InProd], 1);
    assert_eq!(counts[&Stage::InPr], 1);
    assert_eq!(today_board::rollup(&[part("left", Stage::QaVerified), part("right", Stage::Planned)]).0, Stage::Building);
}

/// `loom today`, `/api/today` and the desktop read one model, and its load warning is the
/// builder limit `loom capacity` enforces.
#[test]
fn today_is_one_model_and_warns_at_the_builder_limit() {
    let mut env = Env::new("today-one-model");
    env.start_session("s1");
    let limit = env.cfg.capacity.builders.unwrap();
    for n in 0..limit {
        let id = env.work(&format!("Item {n}"));
        env.builder("s1", &id).unwrap();
    }
    let now = env.now();
    let today = env.db.read(|r| {
        let ctx = human().resolve(r, &env.cfg, now, Source::Ui)?;
        loom::domain::ops::today::today(r, &ctx)
    }).unwrap();
    assert!(today.board.warnings.contains(&format!("{limit} builders running, limit {limit}")), "{:?}", today.board.warnings);
    let json = serde_json::to_value(&today).unwrap();
    assert!(json["answers"].is_array() && json["in_progress"].is_array() && json["warnings"].is_array(), "{json}");
}

/// A Today row carries the item's PR, that PR's CI and who is on it; the
/// agent board lists work still going, and finished work only when asked for it.
#[test]
fn rows_carry_the_pr_its_ci_and_who_is_on_it() {
    let mut env = Env::new("today-rows");
    env.start_session("s1");
    let running = env.work("Build the export");
    env.builder("s1", &running).unwrap();
    let pr = open_pr(&env, 7, &running);
    env.as_(&human(), |tx, _| tx.upsert_pr(&pr));
    let finished = env.work("Old fix");
    env.as_(&human(), |tx, ctx| ops::work::move_to(tx, ctx, &finished, WorkState::Done));
    let now = env.now();
    let (board, active, done) = env.db.read(|r| {
        let ctx = human().resolve(r, &env.cfg, now, Source::Ui)?;
        let doing = Doing::read(r, &ctx, true)?;
        Ok((today_board::read(r, &ctx)?, today_board::agent_board(r, &ctx, &doing, AgentFilter::Open)?, today_board::agent_board(r, &ctx, &doing, AgentFilter::Done)?))
    }).unwrap();
    assert!(board.owner);
    let row = board.in_progress.iter().find(|row| row.work.id == running).expect("the running item is in progress");
    assert_eq!(row.pr.as_ref().map(|pr| (pr.number, pr.ci)), Some((7, CiState::Failure)));
    assert_eq!(row.on.as_deref(), Some("s1"));
    let json = serde_json::to_value(row).unwrap();
    assert_eq!((json["id"].as_str(), json["stage"].is_string(), json["pr"]["number"].as_i64()), (Some(running.as_str()), true, Some(7)));
    let ids = |rows: &[today_board::Row]| rows.iter().map(|row| row.work.id.clone()).collect::<Vec<_>>();
    assert!(ids(&active).contains(&running) && !ids(&active).contains(&finished), "{:?}", ids(&active));
    assert_eq!(ids(&done), [finished]);
}

fn open_pr(env: &Env, number: i64, work: &str) -> Pr {
    Pr {
        also_work: vec![],
        url: format!("https://github.com/acme/app/pull/{number}"),
        repo: "acme/app".into(),
        number,
        author_id: None,
        branch: Some(format!("{}-x", work.to_lowercase())),
        base: Some("main".into()),
        work_id: Some(work.into()),
        title: Some("Change".into()),
        state: PrState::Open,
        review: PrReview::None,
        awaiting: PrAwaiting::None,
        review_rounds: 0,
        ci: CiState::Failure,
        checks: serde_json::json!([]),
        head_sha: None,
        merge_sha: None,
        opened_at: Some(env.now()),
        merged_at: None,
        synced_at: env.now(),
        detail: PrDetail::default(),
    }
}

/// Where each item sits follows what happens to it: a live session works on it, then nobody does; its PR is in
/// review until nobody touches it for three days; an open ask puts it with the owner; a session says what it waits
/// for, and the owner's asks stay out of any other reader's rows.
#[test]
fn an_item_is_worked_on_only_while_a_session_is_on_it() {
    let mut env = Env::new("today-places");
    env.start_session("s1");
    let export = env.work("Export to CSV; every column the table shows");
    let planned = env.work("Dark mode");
    let idle = env.work("Import from CSV");
    env.start_session("s2");
    env.builder("s2", &idle).unwrap();
    env.advance(70);
    env.builder("s1", &export).unwrap();
    let place = |env: &mut Env, owner: bool, id: &str| {
        let now = env.now();
        env.db.read(|r| {
            let ctx = human().resolve(r, &env.cfg, now, Source::Ui)?;
            let doing = Doing::read(r, &ctx, owner)?;
            let row = today_board::agent_board(r, &ctx, &doing, AgentFilter::Open)?.into_iter().find(|row| row.work.id == id).unwrap();
            Ok((row.place, row.ask.map(|ask| ask.ask_name), doing.sessions().to_vec()))
        }).unwrap()
    };
    assert_eq!(place(&mut env, true, &export).0, Some(Place::WorkedOn));
    assert_eq!(place(&mut env, true, &planned).0, None);
    assert_eq!(place(&mut env, true, &idle).0, Some(Place::NotMoving), "its session has been silent for over an hour");
    let lines = |live: Vec<ops::doing::Live>| live.into_iter().map(|s| (s.name, s.state, s.line)).collect::<Vec<_>>();
    assert_eq!(
        lines(place(&mut env, true, &export).2),
        [("s1".to_owned(), State::Working, "Export to CSV".to_owned()), ("s2".to_owned(), State::Quiet, "Import from CSV".to_owned())]
    );

    let question = DecisionAsk {
        kind: DecisionKind::Decision,
        what: format!("From s1, {export} (export): keep hidden columns out? They are off by default."),
        ask: "Keep hidden columns out of the file?".into(),
        unblocks: "The export".into(),
        options: vec!["Yes".into(), "No".into()],
        gate_for: None,
        work_id: Some(export.clone()),
    };
    env.as_(&session("s1"), |tx, ctx| ops::decide::ask(tx, ctx, &question));
    let (here, ask, sessions) = place(&mut env, true, &export);
    assert_eq!((here, ask.as_deref()), (Some(Place::WorkedOn), Some("Keep hidden columns out?")), "the ask sits beside its place");
    assert_eq!(lines(sessions)[0], ("s1".to_owned(), State::Waits, "Keep hidden columns out?".to_owned()));
    let (here, ask, sessions) = place(&mut env, false, &export);
    assert_eq!((here, ask, sessions[0].state), (Some(Place::WorkedOn), None, State::Working), "an agent never sees the owner's asks");

    let pr = Pr { work_id: None, ..open_pr(&env, 9, &idle) };
    env.as_(&human(), |tx, _| tx.upsert_pr(&pr));
    env.as_(&human(), |tx, ctx| loom::gh::sync::link_pr(tx, ctx, &idle, &pr.url));
    assert_eq!(place(&mut env, true, &idle).0, Some(Place::InReview));
    env.advance(3 * 24 * 60 + 1);
    let (here, _, sessions) = place(&mut env, true, &idle);
    assert_eq!(here, Some(Place::NotMoving), "nobody touched its PR for three days");
    assert_eq!(sessions.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["s1"], "a session silent for a day is gone, one that waits is not");
    assert_eq!(sessions[0].ended_at, None);

    env.as_(&session("s1"), |tx, ctx| ops::session::end(tx, ctx, "s1", "other", None));
    let (_, _, sessions) = place(&mut env, true, &export);
    let s1 = sessions.iter().find(|s| s.name == "s1").expect("an ask keeps its asker listed after it stops");
    assert_eq!((s1.state, s1.ended_at.is_some()), (State::Waits, true));
}

/// A run is at work only while it is heard from: silent past `runs.lost_after`, the agents list calls it quiet, as the
/// sidebar and the room do.
#[test]
fn a_run_silent_past_the_lost_after_is_quiet() {
    let mut env = Env::new("agents-quiet");
    env.start_session("s1");
    let w = env.work("Export to CSV");
    let run = env.builder("s1", &w).unwrap();
    let quiet = |env: &mut Env| {
        let (cfg, now) = (env.cfg.clone(), env.now());
        env.db
            .read(|r| ops::home::agents(r, &human().resolve(r, &cfg, now, Source::Ui)?))
            .unwrap()
            .into_iter()
            .find(|a| a.run.id == run.id)
            .map(|a| a.quiet)
    };
    assert_eq!(quiet(&mut env), Some(false));
    env.advance(env.cfg.lost_after().unwrap().as_secs() / 60);
    assert_eq!(quiet(&mut env), Some(true));
}

/// A linked item under a private repo (here through its parent) never publishes its part.
#[test]
fn a_private_linked_item_never_leaves_the_laptop() {
    let mut env = Env::new("private-parts");
    env.cfg.link.private.repos = vec!["acme/app".into()];
    let open = env.work("Open item");
    let parent = env.work_with(WorkCreate { title: "Private parent".into(), repo: Some("acme/app".into()), ..Default::default() });
    let child = env.work_with(WorkCreate { title: "Child".into(), parent_id: Some(parent), ..Default::default() });
    let shared: SharedId = "shared:01ARZ3NDEKTSV4RRFFQ69G5FAV".parse().unwrap();
    env.link_hub("https://hub.example");
    for id in [&open, &child] {
        env.as_(&human(), |tx, ctx| today_board::link(tx, ctx, id, shared));
    }
    let now = env.now();
    let parts = env.db.read(|r| {
        let ctx = human().resolve(r, &env.cfg, now, Source::Ui)?;
        loom::link::desktop::outgoing_parts(r, &ctx)
    }).unwrap();
    assert_eq!(parts.into_iter().map(|part| part.link.local_id).collect::<Vec<_>>(), [open]);
}

/// `agent.order` moves an item between plan lanes and within one by its rank, numbering an unranked lane
/// first; the stage stays what the facts say.
#[test]
fn ordering_an_agent_item_changes_its_plan_and_place_only() {
    let mut env = Env::new("agent-order");
    let add = |title: &str| WorkCreate { title: title.into(), horizon: Some(Horizon::Next), ..Default::default() };
    let a = env.work_with(add("A"));
    let b = env.work_with(add("B"));
    let c = env.work_with(add("C"));
    let lane = |env: &mut Env, horizon: Horizon| {
        let mut works = env.db_read(|r| r.works(&loom::store::WorkQuery { horizons: vec![horizon], ..Default::default() }));
        works.sort_by(|x, y| x.plan_rank.unwrap_or(f64::INFINITY).total_cmp(&y.plan_rank.unwrap_or(f64::INFINITY)).then(x.created_at.cmp(&y.created_at)));
        works.into_iter().map(|w| w.id).collect::<Vec<_>>()
    };
    let stage = env.state(&c).stage;
    let moved = env.as_(&human(), |tx, ctx| today_board::order(tx, ctx, &c, Some(&a), Horizon::Next));
    assert_eq!(moved.stage, stage);
    assert_eq!(lane(&mut env, Horizon::Next), [c.clone(), a.clone(), b.clone()]);
    env.as_(&human(), |tx, ctx| today_board::order(tx, ctx, &c, Some(&b), Horizon::Next));
    assert_eq!(lane(&mut env, Horizon::Next), [a.clone(), c.clone(), b.clone()]);
    let later = env.as_(&human(), |tx, ctx| today_board::order(tx, ctx, &a, None, Horizon::Later));
    assert_eq!(later.horizon, Horizon::Later);
    assert_eq!(lane(&mut env, Horizon::Next), [c.clone(), b.clone()]);
    let refused = env.try_as(&human(), Source::Ui, |tx, ctx| today_board::order(tx, ctx, &b, Some(&a), Horizon::Next));
    assert!(refused.is_err(), "the item to drop before must be in that lane");
}

/// A shared item's panel lists the local items linked to it with their PRs, evidence and handoff note.
#[test]
fn a_shared_item_lists_its_linked_local_items() {
    let mut env = Env::new("shared-links");
    let shared: SharedId = "shared:01ARZ3NDEKTSV4RRFFQ69G5FAV".parse().unwrap();
    let linked = env.work("Linked item");
    let other = env.work("Other item");
    env.link_hub("https://hub.example");
    env.as_(&human(), |tx, ctx| today_board::link(tx, ctx, &linked, shared));
    env.as_(&human(), |tx, ctx| ops::handoff::write(tx, ctx, &linked, "Tests pass; docs left.", false));
    let links = env.db_read(|r| today_board::links(r, shared));
    assert_eq!(links.iter().map(|l| l.id.as_str()).collect::<Vec<_>>(), [linked.as_str()]);
    assert_eq!(links[0].handoff.as_ref().map(|h| h.body_md.as_str()), Some("Tests pass; docs left."));
    assert!(links[0].prs.is_empty() && links[0].evidence.is_empty());
    let unrelated: SharedId = "shared:01ARZ3NDEKTSV4RRFFQ69G5FAW".parse().unwrap();
    assert!(env.db_read(|r| today_board::links(r, unrelated)).is_empty());
    let _ = other;
}

/// An item is stale once it started, no session is on it and nothing moved for a week; snoozing it takes it off the
/// Stale list until the day, and the board says that day.
#[test]
fn a_started_item_nobody_touched_for_a_week_is_stale_until_snoozed() {
    let mut env = Env::new("today-stale");
    env.start_session("s1");
    let old = env.work("Retry failed webhooks");
    let snoozed = env.work("Audit log export");
    let planned = env.work("Dark mode");
    env.builder("s1", &old).unwrap();
    env.builder("s1", &snoozed).unwrap();
    env.as_(&session("s1"), |tx, ctx| ops::session::end(tx, ctx, "s1", "other", None));
    let rows = |env: &mut Env| {
        let now = env.now();
        env.db
            .read(|r| {
                let ctx = human().resolve(r, &env.cfg, now, Source::Ui)?;
                let doing = Doing::read(r, &ctx, true)?;
                today_board::agent_board(r, &ctx, &doing, AgentFilter::Open)
            })
            .unwrap()
    };
    let stale = |rows: &[today_board::Row]| {
        rows.iter().filter(|row| row.stale).map(|row| row.work.id.clone()).collect::<Vec<_>>()
    };
    assert!(stale(&rows(&mut env)).is_empty(), "nothing is stale on its first day");
    env.advance(8 * 24 * 60);
    let until = env.now().plus(std::time::Duration::from_secs(3 * 86_400)).to_string();
    env.cfg.today.utc_offset_minutes = Some(0);
    let today = env.now().to_string();
    let past = env.now().minus(std::time::Duration::from_secs(86_400)).to_string();
    for day in [&today[..10], &past[..10]] {
        let refused = env.try_as(&human(), Source::Ui, |tx, ctx| today_board::snooze(tx, ctx, &snoozed, day));
        assert!(refused.unwrap_err().message.contains("a day after today"), "{day} is not in the future");
    }
    env.try_as(&human(), Source::Ui, |tx, ctx| today_board::snooze(tx, ctx, &snoozed, &until[..10])).unwrap();
    let now = rows(&mut env);
    assert_eq!(stale(&now), [old.clone()], "the planned one never started and the snoozed one waits");
    let held = now.iter().find(|row| row.work.id == snoozed).unwrap();
    assert_eq!(held.snoozed_until.as_deref(), Some(&until[..10]));
    assert!(now.iter().any(|row| row.work.id == planned && !row.stale));
    env.advance(4 * 24 * 60);
    let mut after = stale(&rows(&mut env));
    after.sort();
    let mut both = vec![old, snoozed];
    both.sort();
    assert_eq!(after, both, "the snooze ran out");
}
