//! What may leave this laptop for the hub (CER-561): a small allow-list until the team room's outbound rules land
//! (`team::rules`), behind a trait so they swap in. Refuse by default: only facts about work under a team outcome,
//! of the kinds below, with the fields named here, ever leave. Never a title of a local task, a decision's words, a
//! message, a command, a file, a transcript or a secret.

use serde_json::{Value, json};

use super::Linked;
use crate::domain::event::ty;
use crate::domain::model::*;
use crate::error::Result;
use crate::hub::board::{DECISION_ANSWERED, DECISION_ASKED, ITEM_LEFT, ITEM_STAGE};
use crate::hub::insights::{MISTAKE, PR_MERGED, USAGE};
use crate::hub::model::Fact;
use crate::store::{PrQuery, Reader};

/// Turns a local event into the facts the hub may have (none for most). `sent` is the outcome each item was last
/// sent under: a move leaves that one, whatever the tree says by the time the link runs.
pub trait Outbound {
    fn fact(&self, r: &dyn Reader, link: &Linked, e: &Event, sent: &mut Sent) -> Result<Vec<Fact>>;
}

/// Meta `link.sent.<item>`: the outcome the hub last heard an item is under. Changes stay here until the hub took the
/// pass's facts (`changes`), so a failed push changes nothing.
pub const SENT: &str = "link.sent.";

#[derive(Default)]
pub struct Sent {
    changed: std::collections::BTreeMap<String, Option<String>>,
}

impl Sent {
    pub fn get(&self, r: &dyn Reader, work: &str) -> Result<Option<String>> {
        match self.changed.get(work) {
            Some(v) => Ok(v.clone()),
            None => r.meta(&format!("{SENT}{work}")),
        }
    }

    fn set(&mut self, work: &str, outcome: Option<String>) {
        self.changed.insert(work.to_string(), outcome);
    }

    /// What to write once the hub took the facts.
    pub fn changes(self) -> std::collections::BTreeMap<String, Option<String>> {
        self.changed
    }
}

/// The built-in allow-list.
pub struct AllowList;

fn is_team(link: &Linked, id: &str) -> bool {
    id.split_once('-').is_some_and(|(p, n)| p == link.prefix && !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
}

/// The team outcome a local item rolls up into: itself when it is one, else the nearest ancestor that is, up the
/// whole parent chain (round 3: one ancestry rule for joins and later facts; a cycle ends the walk).
pub fn outcome_of(r: &dyn Reader, link: &Linked, work: &str) -> Result<Option<String>> {
    let mut seen = std::collections::BTreeSet::new();
    let mut at = Some(work.to_string());
    while let Some(id) = at {
        if is_team(link, &id) {
            return Ok(Some(id));
        }
        if !seen.insert(id.clone()) {
            break;
        }
        at = r.work(&id)?.and_then(|w| w.parent_id);
    }
    Ok(None)
}

fn fact(e: &Event, kind: &str, outcome: String, work: Option<String>, repo: Option<String>, data: Value) -> Fact {
    Fact { id: e.id.clone(), person_id: String::new(), kind: kind.to_string(), outcome_id: Some(outcome), work_id: work, repo, at: e.ts, data }
}

fn short_repo(repo: &str) -> String {
    repo.rsplit('/').next().unwrap_or(repo).to_string()
}

/// An item and every item under it, the item first, by level: the whole subtree (round 3: no cut at a page size,
/// so no item is left behind in the outcome it moved from). An item that is itself a team outcome is its own root
/// and isn't entered; a cycle is walked once.
fn subtree(r: &dyn Reader, link: &Linked, root: &str) -> Result<Vec<Work>> {
    let Some(w) = r.work(root)? else { return Ok(vec![]) };
    let mut seen = std::collections::BTreeSet::from([root.to_string()]);
    let mut out = vec![w];
    let mut level = vec![root.to_string()];
    while !level.is_empty() {
        let mut next = Vec::new();
        for id in &level {
            let q = crate::store::WorkQuery { parent_id: Some(id.clone()), ..Default::default() };
            for c in r.works(&q)? {
                if is_team(link, &c.id) || !seen.insert(c.id.clone()) {
                    continue;
                }
                next.push(c.id.clone());
                out.push(c);
            }
        }
        level = next;
    }
    Ok(out)
}

/// A child item's stage as the hub keeps it: its stage, since when, and its PRs.
fn stage_fact(r: &dyn Reader, e: &Event, id: String, outcome: String, w: &Work, stage: String) -> Result<Fact> {
    let prs: Vec<String> =
        r.prs(&PrQuery { work_id: Some(w.id.clone()), ..Default::default() })?.into_iter().take(20).map(|p| p.url).collect();
    let mut f = fact(e, ITEM_STAGE, outcome, Some(w.id.clone()), w.repo.clone(), json!({"stage": stage, "since": e.ts, "prs": prs}));
    f.id = id;
    Ok(f)
}

impl Outbound for AllowList {
    fn fact(&self, r: &dyn Reader, link: &Linked, e: &Event, sent: &mut Sent) -> Result<Vec<Fact>> {
        let out = self.facts(r, link, e, sent)?;
        for f in &out {
            match (f.kind.as_str(), &f.work_id) {
                (ITEM_STAGE, Some(w)) => sent.set(w, f.outcome_id.clone()),
                (ITEM_LEFT, Some(w)) if sent.get(r, w)? == f.outcome_id => sent.set(w, None),
                _ => {}
            }
        }
        Ok(out)
    }
}

impl AllowList {
    fn facts(&self, r: &dyn Reader, link: &Linked, e: &Event, sent: &Sent) -> Result<Vec<Fact>> {
        let Some(work_id) = e.work_id.clone() else { return Ok(vec![]) };
        // F-73: an item joins its outcome when it is created under it or moved under it, planned or not, and
        // leaves the one it moved away from: a parent closes only when every child it has is in prod.
        if e.kind == ty::WORK_EDITED
            && e.data.get("fields").and_then(Value::as_array).is_some_and(|f| f.iter().any(|x| x.as_str() == Some("parent_id")))
        {
            let mut out = Vec::new();
            let now = outcome_of(r, link, &work_id)?.filter(|o| *o != work_id);
            // F-78: the item and every item under it move together. Each leaves the outcome the hub last heard it
            // is under (final review: two moves offline must not send the leave to the wrong outcome).
            for (n, w) in subtree(r, link, &work_id)?.iter().enumerate() {
                let tag = if n == 0 { String::new() } else { format!(":{}", w.id) };
                let old = sent.get(r, &w.id)?;
                if old == now {
                    continue;
                }
                if let Some(old) = old {
                    let mut left = fact(e, ITEM_LEFT, old, Some(w.id.clone()), None, json!({}));
                    left.id = format!("{}:left{tag}", e.id);
                    out.push(left);
                }
                if let Some(now) = &now {
                    let stage = w.stage.to_string();
                    out.push(stage_fact(r, e, format!("{}:joined{tag}", e.id), now.clone(), w, stage)?);
                }
            }
            return Ok(out);
        }
        let Some(outcome) = outcome_of(r, link, &work_id)? else { return Ok(vec![]) };
        // The outcome's own mirror item is the team board's; only its children's facts roll it up.
        let child = (work_id != outcome).then(|| work_id.clone());
        let work = r.work(&work_id)?;
        let repo = work.as_ref().and_then(|w| w.repo.clone());
        Ok(match e.kind.as_str() {
            ty::WORK_CREATED => {
                let (Some(_), Some(w)) = (child, work) else { return Ok(vec![]) };
                let stage = w.stage.to_string();
                Some(stage_fact(r, e, e.id.clone(), outcome, &w, stage)?)
            }
            ty::WORK_STAGE_CHANGED => {
                let (Some(child), Some(w)) = (child, work) else { return Ok(vec![]) };
                let prs: Vec<String> = r
                    .prs(&PrQuery { work_id: Some(w.id.clone()), ..Default::default() })?
                    .into_iter()
                    .take(20)
                    .map(|p| p.url)
                    .collect();
                let stage = e.data.get("to").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| w.stage.to_string());
                Some(fact(e, ITEM_STAGE, outcome, Some(child), repo, json!({"stage": stage, "since": e.ts, "prs": prs})))
            }
            ty::PR_OPENED | ty::PR_MERGED => {
                let Some(url) = e.subject.clone() else { return Ok(vec![]) };
                let pr = r.pr(&url)?;
                let pr_repo = pr.as_ref().map(|p| short_repo(&p.repo)).or(repo);
                let mut data = json!({"pr": url});
                if e.kind == ty::PR_MERGED {
                    let rounds = pr.as_ref().map(|p| p.review_rounds).unwrap_or(0);
                    let revert = pr.as_ref().and_then(|p| p.title.as_deref()).is_some_and(|t| t.starts_with("Revert"));
                    data = json!({"pr": url, "review_rounds": rounds, "revert": revert});
                }
                let kind = if e.kind == ty::PR_MERGED { PR_MERGED } else { "pr.opened" };
                Some(fact(e, kind, outcome, child, pr_repo, data))
            }
            ty::DECISION_ASKED | ty::DECISION_ANSWERED => {
                let Some(d) = e.decision_id.clone() else { return Ok(vec![]) };
                let kind = if e.kind == ty::DECISION_ASKED { DECISION_ASKED } else { DECISION_ANSWERED };
                Some(fact(e, kind, outcome, child, repo, json!({"decision": d})))
            }
            ty::MISTAKE_RECORDED => {
                let escaped = e.data.get("outcome").and_then(Value::as_str) == Some("escaped");
                Some(fact(e, MISTAKE, outcome, child, repo, json!({"outcome": if escaped { "escaped" } else { "caught" }})))
            }
            ty::RUN_USAGE => {
                let n = |k: &str| e.data.get(k).and_then(Value::as_i64).unwrap_or(0);
                let tokens = n("tokens_in") + n("tokens_out") + n("cache_write");
                Some(fact(e, USAGE, outcome, child, repo, json!({"tokens": tokens})))
            }
            _ => None,
        }
        .into_iter()
        .collect())
    }
}
