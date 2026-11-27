use std::collections::BTreeSet;

use crate::domain::event::NewEvent;
use crate::domain::event::ty;
use crate::domain::model::*;
use crate::domain::{feed, project};
use crate::error::Result;
use crate::store::{EventQuery, Tx, WorkQuery};

use super::{Ctx, new_id};

const PAGE: usize = 1000;

/// Resets every projection column and replays the log through `project::apply`; `changed` counts
/// rows whose projection differed from the replay.
pub fn rebuild(tx: &mut dyn Tx, ctx: &Ctx) -> Result<RebuildReport> {
    // A rebuild replays the whole log, whoever runs it: never what one session may read (CER-316 review r6 S1).
    let was = tx.set_filtered(false);
    let report = rebuild_all(tx, ctx);
    tx.set_filtered(was);
    report
}

fn rebuild_all(tx: &mut dyn Tx, ctx: &Ctx) -> Result<RebuildReport> {
    let before: BTreeSet<String> = tx.projection_dump()?.into_iter().collect();
    let history_until = live_stages_from(tx)?;
    tx.reset_projections()?;
    let mut after_seq = 0;
    let mut events = 0;
    loop {
        let page = tx.events(&EventQuery { after_seq: Some(after_seq), limit: Some(PAGE), ..Default::default() })?;
        let Some(last) = page.last() else { break };
        after_seq = last.seq;
        for e in &page {
            events += 1;
            if e.kind == ty::WORK_STAGE_CHANGED {
                feed::project(tx, ctx.cfg, e)?;
            } else if e.kind != ty::WORK_STATE_CHANGED {
                let applied = project::apply(tx, ctx.cfg, e)?;
                if e.seq < history_until {
                    record_history(tx, e, &applied.stages)?;
                }
            }
        }
    }
    let works = tx.works(&WorkQuery::default())?;
    for w in &works {
        project::refresh_work(tx, &w.id)?;
    }
    tx.rebuild_rollups()?;
    tx.set_meta(crate::store::REPLAY_KEY, "")?;
    let after = tx.projection_dump()?;
    let changed = after.iter().filter(|row| !before.contains(*row)).count() as u32;
    let count = |prefix: &str| after.iter().filter(|r| r.starts_with(prefix)).count() as u32;
    Ok(RebuildReport {
        events,
        works: works.len() as u32,
        runs: count("[\"run\""),
        decisions: count("[\"decision\""),
        sessions: count("[\"session\""),
        changed,
    })
}

/// The first fact whose stage changes were recorded as they happened (`work.stage_changed` came with v10's
/// install); a log from before has none, so everything before it is history to replay into stage events.
fn live_stages_from(tx: &dyn Tx) -> Result<i64> {
    let q = EventQuery { kinds: vec![ty::WORK_STAGE_CHANGED.into()], ..Default::default() };
    Ok(tx
        .events(&q)?
        .iter()
        .filter(|e| e.data.get("replayed").is_none())
        .filter_map(|e| e.data.get("cause_seq").and_then(serde_json::Value::as_i64))
        .min()
        .unwrap_or(i64::MAX))
}

/// The stage changes a fact from before live stage events made, as `work.stage_changed` at the fact's time, so
/// time per stage and the feed reach back over the whole log. Once each: a later replay finds them by dedupe.
fn record_history(tx: &mut dyn Tx, cause: &Event, stages: &[project::StageChange]) -> Result<()> {
    for c in stages {
        let ev = NewEvent::new(ty::WORK_STAGE_CHANGED, &cause.actor_id, cause.source)
            .session(cause.session_id.as_deref())
            .run(cause.run_id.as_deref())
            .work(Some(&c.work_id))
            .data(serde_json::json!({"from": c.from, "to": c.to, "cause_seq": cause.seq, "replayed": true}))
            .dedupe(format!("{}:replay:{}:{}", ty::WORK_STAGE_CHANGED, c.work_id, cause.seq));
        tx.insert_event(&ev, &new_id(cause.ts), cause.ts)?;
    }
    Ok(())
}
