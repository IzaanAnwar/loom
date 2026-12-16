mod common;

use common::*;
use loom::contract::{AgentItemLink, AgentPart, SharedId};
use loom::domain::input::WorkCreate;
use loom::domain::model::{CiState, Horizon, Pr, PrAwaiting, PrDetail, PrReview, PrState, Source, Stage, WorkState};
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
        link: AgentItemLink { laptop: laptop.into(), local_id: "ENG-1".into(), shared_id: id },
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
    let limit = env.cfg.capacity.builders;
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

/// CER-769: a Today row carries the item's PR, that PR's CI and who is on it; the
/// agent board lists work still going, and finished work only when asked for it.
#[test]
fn rows_carry_the_pr_its_ci_and_who_is_on_it() {
    let mut env = Env::new("today-rows");
    env.start_session("s1");
    let running = env.work("Build the export");
    env.builder("s1", &running).unwrap();
    let pr = Pr {
        also_work: vec![],
        url: "https://github.com/acme/app/pull/7".into(),
        repo: "acme/app".into(),
        number: 7,
        author_id: None,
        branch: Some("eng-1-export".into()),
        base: Some("main".into()),
        work_id: Some(running.clone()),
        title: Some("Export".into()),
        state: PrState::Open,
        review: PrReview::None,
        awaiting: PrAwaiting::None,
        review_rounds: 0,
        ci: CiState::Failure,
        checks: serde_json::json!([]),
        head_sha: None,
        merge_sha: None,
        opened_at: None,
        merged_at: None,
        synced_at: env.now(),
        detail: PrDetail::default(),
    };
    env.as_(&human(), |tx, _| tx.upsert_pr(&pr));
    let finished = env.work("Old fix");
    env.as_(&human(), |tx, ctx| ops::work::move_to(tx, ctx, &finished, WorkState::Done));
    let now = env.now();
    let (board, active, done) = env.db.read(|r| {
        let ctx = human().resolve(r, &env.cfg, now, Source::Ui)?;
        Ok((today_board::read(r, &ctx)?, today_board::agent_board(r, false)?, today_board::agent_board(r, true)?))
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

/// CER-789: `agent.order` moves an item between plan lanes and within one by its rank, numbering an unranked lane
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

/// CER-789: a shared item's panel lists the local items linked to it with their PRs, evidence and handoff note.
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
