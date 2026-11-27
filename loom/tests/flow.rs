//! CER-589: flow from the stage facts: cycle times, aging work flagged past the 85th percentile, a forecast.

mod common;

use common::*;
use loom::domain::event::{NewEvent, ty};
use loom::domain::model::*;
use loom::domain::ops;
use loom::store::Store;

fn stage(env: &mut Env, id: &str, from: &str, to: &str) {
    let (id, from, to) = (id.to_string(), from.to_string(), to.to_string());
    env.emit(&human(), Source::Sync, move |ctx| {
        NewEvent::new(ty::WORK_STAGE_CHANGED, &ctx.actor.id, Source::Sync)
            .work(Some(&id))
            .data(serde_json::json!({"from": from, "to": to, "cause_seq": 0}))
    });
}

#[test]
fn an_item_older_than_the_p85_cycle_time_is_aging_and_the_forecast_uses_measured_throughput() {
    let mut env = Env::new("flow-aging");
    // Six finished items, each one day from first build to prod, one finished per day.
    for i in 0..6 {
        let w = env.work(&format!("Finished {i}"));
        stage(&mut env, &w, "planned", "building");
        env.advance(60 * 24);
        stage(&mut env, &w, "building", "in_prod");
    }
    let old = env.work("Stuck export");
    stage(&mut env, &old, "planned", "building");
    let fresh = env.work("New export");
    env.advance(60 * 24 * 3);
    stage(&mut env, &fresh, "planned", "building");
    let (cfg, now) = (env.cfg.clone(), env.now());
    let flow = env
        .db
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
            ops::forecast::flow(r, &ctx, 4)
        })
        .unwrap();
    assert_eq!(flow.cycle.len(), 6, "{:?}", flow.cycle);
    assert_eq!(flow.cycle_p85_hours, Some(24.0));
    let stuck = flow.aging.iter().find(|a| a.id == old).expect("the stuck item is in flight");
    assert!(stuck.old && stuck.hours > 24.0, "older than the 85th percentile: {stuck:?}");
    let new = flow.aging.iter().find(|a| a.id == fresh).unwrap();
    assert!(!new.old, "{new:?}");
    assert!(flow.forecast.p50_days.is_some() && flow.forecast.remaining >= 2, "{:?}", flow.forecast);
    assert_eq!(flow.weeks.iter().map(|w| w.prod.len()).sum::<usize>(), 6);
}
