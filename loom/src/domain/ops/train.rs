//! The release train per service: what merged since its last prod tag, each item with its proof matrix, the order
//! services must be tagged in (from dependencies and PRs' `Needs:` lines), and a "ready to tag" verdict. What the
//! owner reads before saying "prod".

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::council::Mark as CouncilMark;
use super::proof::{self, CellKey, Facts, Mark, Matrix};
use crate::clock::Ts;
use crate::config::Config;
use crate::domain::event::ty;
use crate::domain::model::*;
use crate::error::{Error, Result};
use crate::gh::release::ServiceStatus;
use crate::store::Reader;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrainState {
    /// Every item's proof is in and nothing waits on another service.
    Ready,
    /// Ready once the services in `after` are tagged.
    ReadyAfter,
    Blocked,
    /// Nothing merged since the last prod tag.
    Empty,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TrainPr {
    pub url: String,
    pub label: String,
    pub title: Option<String>,
    /// `train ack`: the owner said it ships without an item, and why; it no longer blocks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acked: Option<String>,
    pub base: Option<String>,
    pub merged_at: Option<Ts>,
    pub author: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TrainItem {
    pub id: String,
    pub title: String,
    pub stage: Stage,
    pub prs: Vec<TrainPr>,
    pub matrix: Matrix,
    /// Its next step and who owns it (`ops::next_step`).
    pub next: super::next_step::NextStep,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ServiceTrain {
    pub key: String,
    pub repo: Option<String>,
    /// The latest prod tag and when it was recorded; the train is the merges the tag does not contain.
    pub tag: Option<String>,
    pub tagged_at: Option<Ts>,
    pub items: Vec<TrainItem>,
    /// Merged PRs that name no item: nothing proves them.
    pub untracked: Vec<TrainPr>,
    /// Services to tag first: an item here needs something that ships from there.
    pub after: Vec<String>,
    pub state: TrainState,
    pub reasons: Vec<String>,
    pub rollback: TrainRollback,
}

/// CER-224: how to undo this service's next tag. `steps` are its `[rollback]` steps back to the tag in prod (empty:
/// none configured); `notes` the items a plain revert can't undo (a `rollback_note` council check applies to a PR),
/// each with whether its note is on file.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TrainRollback {
    pub to: Option<String>,
    pub steps: Vec<String>,
    pub notes: Vec<RollbackNote>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RollbackNote {
    pub work_id: String,
    pub pr: String,
    pub noted: bool,
}

/// The evidence flag of the council check that asks for a rollback note.
pub const ROLLBACK_FLAG: &str = "rollback_note";

/// Whether a plain revert can't undo `pr` (a `rollback_note` check applies to it), and if so whether a passing note
/// is on file for it.
fn rollback_note(r: &dyn Reader, cfg: &Config, pr: &Pr, w: &Work) -> Result<Option<bool>> {
    let checks: Vec<&super::council::CheckConfig> = cfg
        .council
        .check
        .iter()
        .filter(|c| c.kind == super::council::CheckKind::EvidenceFlag && c.flag.as_deref() == Some(ROLLBACK_FLAG))
        .filter(|c| super::council::applies(cfg, c, pr, w))
        .collect();
    let Some(c) = checks.first() else { return Ok(None) };
    let evidence = r.evidence(&w.id)?;
    Ok(Some(super::council::flagged(cfg, &evidence, c, pr, pr.head_sha.as_deref()).0))
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Train {
    pub at: Ts,
    /// Services with something to ship, in the order to tag them.
    pub order: Vec<String>,
    /// Services whose dependencies go round in a circle: no order exists until one is cut.
    pub cycle: Vec<String>,
    pub services: Vec<ServiceTrain>,
}

fn train_pr(cfg: &Config, p: &Pr) -> TrainPr {
    TrainPr {
        acked: None,
        url: p.url.clone(),
        label: proof::label(cfg, p),
        title: p.title.clone(),
        base: p.base.clone(),
        merged_at: p.merged_at,
        author: p.detail.author_login.clone(),
    }
}

/// Services that ship by a prod tag: those that deploy to QA or have a recorded release. A repo that ships by
/// install (loom) has no train.
fn shipping(cfg: &Config, s: &ServiceStatus) -> bool {
    cfg.deploy.repos.contains_key(&s.key) || s.tag.is_some()
}

pub fn train(r: &dyn Reader, cfg: &Config, now: Ts, only: Option<&str>) -> Result<Train> {
    let only = match only {
        Some(s) => {
            Some(cfg.gh.resolve_service(s).map(|(k, _)| k).ok_or_else(|| Error::usage(format!("no service {s:?}")))?)
        }
        None => None,
    };
    let facts = Facts::read(r, cfg)?;
    let acks = acks(r)?;
    let mut services: Vec<ServiceTrain> = Vec::new();
    for s in facts.services.iter().filter(|s| shipping(cfg, s)) {
        let mut prs: Vec<&Pr> = Vec::new();
        for p in s.merged_since.values().flatten() {
            if !proof::carrier(r, cfg, p)? {
                prs.push(p);
            }
        }
        prs.sort_by_key(|p| std::cmp::Reverse(p.merged_at));
        let mut items: Vec<TrainItem> = Vec::new();
        let mut untracked = Vec::new();
        let mut notes: Vec<RollbackNote> = Vec::new();
        for p in prs {
            let ids: Vec<&String> = p.work_id.iter().chain(&p.also_work).collect();
            if ids.is_empty() {
                untracked.push(TrainPr { acked: acks.get(&p.url).cloned(), ..train_pr(cfg, p) });
                continue;
            }
            for id in ids {
                let Some(w) = r.work(id)? else { continue };
                if let Some(noted) = rollback_note(r, cfg, p, &w)? {
                    notes.push(RollbackNote { work_id: w.id.clone(), pr: proof::label(cfg, p), noted });
                }
                if let Some(item) = items.iter_mut().find(|i| &i.id == id) {
                    item.prs.push(train_pr(cfg, p));
                    continue;
                }
                let m = proof::for_service(r, cfg, &facts, &w, s)?;
                let next = super::next_step::derive(r, cfg, now, &w, &super::standing::of(r, cfg, now, &w)?, &m)?;
                items.push(TrainItem {
                    id: w.id,
                    title: w.title,
                    stage: w.stage,
                    prs: vec![train_pr(cfg, p)],
                    matrix: m,
                    next,
                });
            }
        }
        services.push(ServiceTrain {
            key: s.key.clone(),
            repo: s.repo.clone(),
            tag: s.tag.clone(),
            tagged_at: s.recorded_at,
            items,
            untracked,
            after: Vec::new(),
            state: TrainState::Empty,
            reasons: Vec::new(),
            rollback: TrainRollback {
                to: s.tag.clone(),
                steps: cfg
                    .rollback_steps(&s.key, s.tag.as_deref().unwrap_or("<the tag in prod>"), "<the new tag>")
                    .unwrap_or_default(),
                notes,
            },
        });
    }
    let shipping_from = |key: &str, services: &[ServiceTrain], dep: &proof::Dep| -> bool {
        services.iter().any(|t| {
            t.key == key
                && (t.items.iter().any(|i| i.id == dep.label)
                    || t.untracked.iter().chain(t.items.iter().flat_map(|i| &i.prs)).any(|p| p.url == dep.url))
        })
    };
    let snapshot = services.clone();
    for t in services.iter_mut() {
        let mut reasons = Vec::new();
        let mut after = BTreeSet::new();
        for i in &t.items {
            for c in i.matrix.cells.iter().filter(|c| c.mark == Mark::No && c.key != CellKey::Rollout) {
                reasons.push(format!("{} · {}: {}", i.id, c.label, c.text));
            }
            for d in i.matrix.deps.iter().filter(|d| !d.in_prod) {
                let upstream = d.service.as_deref().filter(|k| *k != t.key && shipping_from(k, &snapshot, d));
                match upstream {
                    Some(k) => {
                        after.insert(k.to_string());
                    }
                    None => reasons.push(format!("{} · needs {} in prod first ({})", i.id, d.label, d.state)),
                }
            }
            for v in i.matrix.council.iter().filter(|v| v.when == super::council::When::Release) {
                let shown_as_cell = |c: &&super::council::CheckResult| c.kind == super::council::CheckKind::DeployAudit;
                for c in v.checks.iter().filter(|c| c.mark == CouncilMark::Fail).filter(|c| !shown_as_cell(c)) {
                    reasons.push(format!("{} · {} on {}: {}", i.id, c.name, v.label, c.why));
                }
            }
        }
        for p in t.untracked.iter().filter(|p| p.acked.is_none()) {
            reasons.push(format!(
                "{} names no item: nothing proves it (`loom train ack {}` when it ships as is)",
                p.label, p.label
            ));
        }
        t.state = if t.items.is_empty() && t.untracked.is_empty() {
            TrainState::Empty
        } else if !reasons.is_empty() {
            TrainState::Blocked
        } else if !after.is_empty() {
            TrainState::ReadyAfter
        } else {
            TrainState::Ready
        };
        t.after = after.into_iter().collect();
        t.reasons = reasons;
    }
    let (order, cycle) = order(&services);
    let services = match &only {
        Some(k) => services.into_iter().filter(|s| &s.key == k).collect(),
        None => services,
    };
    Ok(Train { at: now, order, cycle, services })
}

/// The services with something to ship, each after the ones it waits on (by key among equals); those left in a
/// circle come back apart.
pub fn order(services: &[ServiceTrain]) -> (Vec<String>, Vec<String>) {
    let live: BTreeSet<&str> =
        services.iter().filter(|s| s.state != TrainState::Empty).map(|s| s.key.as_str()).collect();
    let mut waits: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for s in services.iter().filter(|s| live.contains(s.key.as_str())) {
        waits.insert(&s.key, s.after.iter().map(String::as_str).filter(|a| live.contains(a)).collect());
    }
    let mut out: Vec<String> = Vec::new();
    loop {
        let next = waits.iter().find(|(_, w)| w.is_empty()).map(|(k, _)| *k);
        let Some(k) = next else { break };
        waits.remove(k);
        for w in waits.values_mut() {
            w.remove(k);
        }
        out.push(k.to_string());
    }
    (out, waits.keys().map(|k| k.to_string()).collect())
}

/// Each acknowledged PR's reason (`train.acked`, the latest per PR).
fn acks(r: &dyn Reader) -> Result<BTreeMap<String, String>> {
    let q = crate::store::EventQuery { kinds: vec![ty::TRAIN_ACKED.to_string()], ..Default::default() };
    Ok(r.events(&q)?
        .into_iter()
        .filter_map(|e| Some((e.subject?, e.data.get("reason")?.as_str()?.to_string())))
        .collect())
}

/// The owner says a merged PR that names no item ships as it is: it stops blocking its service's train.
pub fn ack(tx: &mut dyn crate::store::Tx, ctx: &super::Ctx, spec: &str, reason: &str) -> Result<String> {
    let ctx = ctx.as_owner("acknowledging a PR nothing proves is the owner's call")?;
    let url = proof::pr_url(ctx.cfg, spec).ok_or_else(|| Error::usage(format!("not a PR: {spec:?}")))?;
    let pr = tx.pr(&url)?.ok_or_else(|| Error::usage(format!("{url} is not synced")))?;
    if pr.state != PrState::Merged || pr.work_id.is_some() || !pr.also_work.is_empty() {
        return Err(Error::refused(format!("{} is not a merged PR that names no item", proof::label(ctx.cfg, &pr))));
    }
    let reason = reason.trim();
    if reason.is_empty() || reason.len() > 300 {
        return Err(Error::usage("--reason says in one line why it ships without an item"));
    }
    super::emit(tx, &ctx, ctx.event(ty::TRAIN_ACKED).subject(url.clone()).data(serde_json::json!({"reason": reason})))?;
    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn svc(key: &str, after: &[&str], state: TrainState) -> ServiceTrain {
        ServiceTrain {
            key: key.into(),
            repo: None,
            tag: None,
            tagged_at: None,
            items: vec![],
            untracked: vec![],
            after: after.iter().map(|s| s.to_string()).collect(),
            state,
            reasons: vec![],
            rollback: TrainRollback::default(),
        }
    }

    #[test]
    fn order_follows_what_each_waits_on() {
        let s = [
            svc("app", &["cm", "domains"], TrainState::ReadyAfter),
            svc("cm", &["domains"], TrainState::ReadyAfter),
            svc("domains", &[], TrainState::Ready),
            svc("docs", &[], TrainState::Empty),
            svc("agent", &[], TrainState::Blocked),
        ];
        let (order, cycle) = order(&s);
        assert_eq!(order, vec!["agent", "domains", "cm", "app"]);
        assert!(cycle.is_empty());
    }

    #[test]
    fn a_circle_has_no_order() {
        let s = [
            svc("a", &["b"], TrainState::ReadyAfter),
            svc("b", &["a"], TrainState::ReadyAfter),
            svc("c", &[], TrainState::Ready),
        ];
        let (order, cycle) = order(&s);
        assert_eq!(order, vec!["c"]);
        assert_eq!(cycle, vec!["a", "b"]);
    }
}
