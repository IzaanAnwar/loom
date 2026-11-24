//! loom improves itself (CER-492). `review` reads loom's own data for what keeps going wrong and proposes concrete
//! changes, each with its evidence, the metric it should move and that metric's value now; `apply` turns each new
//! proposal into an item (on next, area loom) once, never a change applied silently; `measure` re-reads the metric
//! of each proposal whose item shipped and records whether it helped, proposing a revert when it got worse.

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{Ctx, emit};
use crate::domain::event::ty;
use crate::domain::input::WorkCreate;
use crate::domain::model::*;
use crate::error::Result;
use crate::store::{EventQuery, Reader, Tx};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Proposal {
    /// Stable per signal, so a proposal becomes one item.
    pub key: String,
    pub title: String,
    /// What to change: a skill, a hook, a guard's supported path, or code.
    pub target: String,
    pub evidence: String,
    pub metric: String,
    pub value: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Measured {
    pub work_id: String,
    pub metric: String,
    pub before: f64,
    pub after: f64,
    /// helped, no_change or worse.
    pub verdict: String,
}

const WEEK: std::time::Duration = std::time::Duration::from_secs(7 * 86_400);

/// The current value of a metric `review` proposed against.
pub fn metric(r: &dyn Reader, ctx: &Ctx, id: &str) -> Result<f64> {
    if let Some(class) = id.strip_prefix("class:") {
        let since = ctx.now.minus(WEEK * 2);
        return Ok(r.class_members(class)?.iter().filter(|m| m.at >= since).count() as f64);
    }
    if let Some(key) = id.strip_prefix("guard:") {
        let g = super::mistake::guards(r, ctx.cfg, &super::mistake::Filter::default(), ctx.now)?;
        return Ok(g.iter().find(|g| g.key == key).map_or(0.0, |g| g.recent as f64));
    }
    let q = EventQuery { kinds: vec![ty::MSG_SENT.into()], since: Some(ctx.now.minus(WEEK)), ..Default::default() };
    match id {
        "lost_messages" => Ok(r
            .events(&q)?
            .iter()
            .filter(|e| {
                e.data.get("recipients").and_then(|v| v.as_array()).is_some_and(|a| a.is_empty())
                    && e.data.get("to_owner").is_none()
            })
            .count() as f64),
        _ => Ok(0.0),
    }
}

pub fn review(r: &dyn Reader, ctx: &Ctx) -> Result<Vec<Proposal>> {
    let mut out = Vec::new();
    for c in super::mistake::classes(r, None, false)? {
        if c.class.status != ClassStatus::Open {
            continue;
        }
        let key = format!("class:{}", c.class.id);
        let value = metric(r, ctx, &key)?;
        if value >= 2.0 {
            out.push(Proposal {
                title: format!("Make \"{}\" impossible at a stronger layer than {}", c.class.title, c.class.min_level),
                target: format!("the check for {} (test, lint, hook or type)", c.class.id),
                evidence: format!("{} mistakes in {} in 14 days, {} escaped", value, c.class.id, c.escaped),
                metric: key.clone(),
                key,
                value,
            });
        }
    }
    for g in super::mistake::guards(r, ctx.cfg, &super::mistake::Filter::default(), ctx.now)? {
        if g.missing_lever {
            let key = format!("guard:{}", g.key);
            out.push(Proposal {
                title: format!("Give the guard that stopped {} calls a supported path", g.recent),
                target: "the hook guard's refusal and the command it should name".into(),
                evidence: format!(
                    "{} hits in 7 days; newest: {}",
                    g.recent,
                    g.example.chars().take(120).collect::<String>()
                ),
                metric: key.clone(),
                value: g.recent as f64,
                key,
            });
        }
    }
    let lost = metric(r, ctx, "lost_messages")?;
    if lost > 0.0 {
        out.push(Proposal {
            key: "lost_messages".into(),
            title: "Messages that reach nobody tell the sender why at once".into(),
            target: "loom room delivery (ops::msg::post)".into(),
            evidence: format!("{lost} messages in 7 days had no recipient"),
            metric: "lost_messages".into(),
            value: lost,
        });
    }
    out.sort_by(|a, b| b.value.total_cmp(&a.value).then(a.key.cmp(&b.key)));
    Ok(out)
}

/// Each proposal not proposed before becomes an item on next in `repo`, with its evidence and metric.
pub fn apply(tx: &mut dyn Tx, ctx: &Ctx, repo: &str, proposals: &[Proposal]) -> Result<Vec<String>> {
    let ctx = &ctx.as_owner("`loom improve review --apply` files items: the owner's call")?;
    let mut made = Vec::new();
    for p in proposals {
        let dedupe = format!("{}:{}", ty::IMPROVE_PROPOSED, p.key);
        if tx.has_dedupe(&dedupe)? {
            continue;
        }
        let body = format!(
            "Proposed by `loom improve review` from loom's own data.\n\n**Change:** {}\n\n**Evidence:** {}\n\n**Metric:** \
             `{}` is {} now; after this ships, `loom improve review` measures it again.",
            p.target, p.evidence, p.metric, p.value
        );
        let input = WorkCreate {
            title: p.title.clone(),
            body_md: body,
            kind: Some(WorkType::Chore),
            repo: Some(repo.to_string()),
            areas: vec!["loom".into()],
            horizon: Some(Horizon::Next),
            ..Default::default()
        };
        let w = super::work::create(tx, ctx, &input)?.work;
        let data = json!({"key": p.key, "metric": p.metric, "before": p.value});
        emit(tx, ctx, ctx.event(ty::IMPROVE_PROPOSED).work(Some(&w.id)).data(data).dedupe(dedupe))?;
        made.push(w.id);
    }
    Ok(made)
}

/// Days a metric looks back: it is measured again only once that whole window lies after the change shipped, so
/// the after value never overlaps the before (review S8).
fn window_days(metric: &str) -> i64 {
    if metric.starts_with("class:") { 14 } else { 7 }
}

/// Proposals whose item shipped a full metric window ago: helped when the metric fell, worse when it rose. With
/// `record` (`--apply`) each is recorded once and a worse one gets a revert item in `repo`; without it, nothing is
/// written, so a look never uses up the measurement or blocks the revert.
pub fn measure(tx: &mut dyn Tx, ctx: &Ctx, record: bool, repo: Option<&str>) -> Result<Vec<Measured>> {
    let proposed = tx.events(&EventQuery { kinds: vec![ty::IMPROVE_PROPOSED.into()], ..Default::default() })?;
    let mut out = Vec::new();
    for e in proposed {
        let Some(w) = e.work_id.as_deref().map(|id| tx.work(id)).transpose()?.flatten() else { continue };
        if !w.stage.is_shipped() {
            continue;
        }
        let dedupe = format!("{}:{}", ty::IMPROVE_MEASURED, w.id);
        if tx.has_dedupe(&dedupe)? {
            continue;
        }
        let metric_id = e.data.get("metric").and_then(|m| m.as_str()).unwrap_or_default().to_string();
        let shipped = w.stage_since.unwrap_or(ctx.now);
        if ctx.now.secs_since(shipped) < window_days(&metric_id) * 86_400 {
            continue;
        }
        let before = e.data.get("before").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let after = metric(&*tx, ctx, &metric_id)?;
        let verdict = if after < before {
            "helped"
        } else if after > before {
            "worse"
        } else {
            "no_change"
        };
        if record {
            let data = json!({"metric": metric_id, "before": before, "after": after, "verdict": verdict});
            emit(tx, ctx, ctx.event(ty::IMPROVE_MEASURED).work(Some(&w.id)).data(data).dedupe(dedupe))?;
        }
        if record
            && verdict == "worse"
            && let Some(repo) = repo
        {
            let revert = Proposal {
                key: format!("revert:{}", w.id),
                title: format!("Revert {} ({}): it made {metric_id} worse", w.id, w.title),
                target: format!("the change {} shipped", w.id),
                evidence: format!("{metric_id} went from {before} to {after} after it shipped"),
                metric: metric_id.clone(),
                value: after,
            };
            apply(tx, ctx, repo, &[revert])?;
        }
        out.push(Measured { work_id: w.id.clone(), metric: metric_id, before, after, verdict: verdict.into() });
    }
    Ok(out)
}
