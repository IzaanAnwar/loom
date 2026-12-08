mod common;

use common::*;
use loom::contract::{AgentItemLink, AgentPart, SharedId};
use loom::domain::input::WorkCreate;
use loom::domain::model::{Horizon, Source, Stage, WorkState};
use loom::domain::ops::today_board;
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
    assert_eq!(read(&mut env).today.into_iter().map(|w| w.id).collect::<Vec<_>>(), [item.clone()]);
    env.advance(24 * 60);
    assert_eq!(read(&mut env).today.into_iter().map(|w| w.id).collect::<Vec<_>>(), [item, hidden]);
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

/// Review round 1 (S12): `loom today`, `/api/today` and the desktop read one model, and its load warning is the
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
