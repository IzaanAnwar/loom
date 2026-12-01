//! What may leave this laptop for the hub (CER-561): a small allow-list until the team room's outbound rules land
//! (`team::rules`), behind a trait so they swap in. Refuse by default: only the kinds below with the fields named
//! here ever leave. Items under a team card send their stage (never their title); items under no card send their
//! title and stage as the person's other work; owner questions send their words (masked), never an answer's value;
//! never a message, a command, a file, a transcript or a secret. Anything in a repo or area under `[link] private`
//! never leaves (`Private`), whatever kind it is.

use serde_json::{Value, json};

use super::Linked;
use crate::domain::event::ty;
use crate::domain::model::*;
use crate::error::Result;
use crate::hub::board::{DECISION_ANSWERED, DECISION_ASKED, ITEM_LEFT, ITEM_STAGE};
use crate::hub::cards::{PR_CI, PR_CLOSED, PR_OPENED, PR_REVIEWED, RELEASE_PROD};
use crate::hub::insights::{FLAKE, MISTAKE, PR_MERGED, USAGE};
use crate::hub::model::Fact;
use crate::store::{DecisionQuery, PrQuery, Reader};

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

/// CER-638: items the hub last heard are under a card and that are private now (moved under a private item, into a
/// private repo or area, or the config changed): each leaves that card, ids only, so none stays there for good. An
/// outcome only this pass's own hidden facts named is forgotten without a fact: the hub never heard it.
pub fn leave_private(r: &dyn Reader, private: &Private, sent: &mut Sent, now: crate::clock::Ts) -> Result<Vec<Fact>> {
    if private.0.repos.is_empty() && private.0.areas.is_empty() {
        return Ok(vec![]);
    }
    let mut works: std::collections::BTreeSet<String> =
        r.meta_prefix(SENT)?.into_iter().filter_map(|(k, _)| k.strip_prefix(SENT).map(str::to_string)).collect();
    works.extend(sent.changed.keys().cloned());
    let mut out = Vec::new();
    for w in works {
        let Some(outcome) = sent.get(r, &w)? else { continue };
        if !private.work(r, &w)? {
            continue;
        }
        if r.meta(&format!("{SENT}{w}"))?.as_deref() == Some(outcome.as_str()) {
            let tag = &crate::hub::http::sha256_hex(&format!("{w}|{outcome}"))[..16];
            out.push(Fact {
                id: format!("left:{}:{tag}", now.unix_ms()),
                person_id: String::new(),
                kind: ITEM_LEFT.into(),
                outcome_id: Some(outcome),
                work_id: Some(w.clone()),
                repo: None,
                at: now,
                data: json!({}),
            });
        }
        sent.set(&w, None);
    }
    Ok(out)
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
    loose(e, kind, Some(outcome), work, repo, data)
}

/// A fact that may be under no card.
fn loose(e: &Event, kind: &str, outcome: Option<String>, work: Option<String>, repo: Option<String>, data: Value) -> Fact {
    Fact { id: e.id.clone(), person_id: String::new(), kind: kind.to_string(), outcome_id: outcome, work_id: work, repo, at: e.ts, data }
}

pub fn short_repo(repo: &str) -> String {
    repo.rsplit('/').next().unwrap_or(repo).to_string()
}

/// Text that leaves for the hub: credentials masked, cut to `max` characters.
pub fn export(text: &str, max: usize) -> String {
    let flat = crate::domain::mask::for_export(text).split_whitespace().collect::<Vec<_>>().join(" ");
    match flat.char_indices().nth(max) {
        Some((i, _)) => format!("{}…", &flat[..i]),
        None => flat,
    }
}

/// CER-638: `[link] private`: repos and areas whose work never leaves this laptop. An item is private when it or any
/// item above it is in a private repo or area (an area matches itself and everything under it).
pub struct Private<'a>(pub &'a crate::config::LinkPrivate);

impl Private<'_> {
    pub fn repo(&self, repo: &str) -> bool {
        let short = short_repo(repo);
        self.0.repos.iter().any(|p| p.eq_ignore_ascii_case(repo) || short_repo(p).eq_ignore_ascii_case(&short))
    }

    fn area(&self, area: &str) -> bool {
        let area = area.trim_matches('/');
        self.0.areas.iter().map(|a| a.trim_matches('/')).any(|a| area == a || area.starts_with(&format!("{a}/")))
    }

    pub fn work(&self, r: &dyn Reader, id: &str) -> Result<bool> {
        if self.0.repos.is_empty() && self.0.areas.is_empty() {
            return Ok(false);
        }
        let mut seen = std::collections::BTreeSet::new();
        let mut at = Some(id.to_string());
        while let Some(id) = at {
            if !seen.insert(id.clone()) {
                break;
            }
            let Some(w) = r.work(&id)? else { break };
            if w.repo.as_deref().is_some_and(|x| self.repo(x)) || w.areas.iter().any(|a| self.area(a)) {
                return Ok(true);
            }
            at = w.parent_id;
        }
        Ok(false)
    }

    /// Whether a fact touches private work: its repo, or its item (a card itself is the team's, never private).
    pub fn hides(&self, r: &dyn Reader, f: &Fact) -> Result<bool> {
        if f.repo.as_deref().is_some_and(|x| self.repo(x)) {
            return Ok(true);
        }
        match f.work_id.as_deref() {
            Some(w) if f.outcome_id.as_deref() != Some(w) => self.work(r, w),
            _ => Ok(false),
        }
    }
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

/// An item's PR links the hub takes: https:// only (the hub refuses a fact carrying any other), at most 20.
fn pr_urls(r: &dyn Reader, work: &str) -> Result<Vec<String>> {
    Ok(r.prs(&PrQuery { work_id: Some(work.to_string()), ..Default::default() })?
        .into_iter()
        .map(|p| p.url)
        .filter(|u| u.starts_with("https://"))
        .take(20)
        .collect())
}

/// A child item's stage as the hub keeps it: its stage, since when, and its PRs.
fn stage_fact(r: &dyn Reader, e: &Event, id: String, outcome: String, w: &Work, stage: String) -> Result<Fact> {
    let prs = pr_urls(r, &w.id)?;
    let mut f = fact(e, ITEM_STAGE, outcome, Some(w.id.clone()), w.repo.clone(), json!({"stage": stage, "since": e.ts, "prs": prs}));
    f.id = id;
    Ok(f)
}

/// CER-638: an item under no card, as its person's other work: its title and stage. Only a top item (no parent) is
/// other work; a moved one says it no longer is (`root` false).
fn other_fact(e: &Event, id: String, w: &Work, stage: String) -> Fact {
    let data = json!({"stage": stage, "since": e.ts, "title": export(&w.title, 200), "root": w.parent_id.is_none()});
    let mut f = loose(e, ITEM_STAGE, None, Some(w.id.clone()), w.repo.clone(), data);
    f.id = id;
    f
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
        let Some(work_id) = e.work_id.clone() else { return self.unattached(r, e) };
        // F-73: an item joins its outcome when it is created under it or moved under it, planned or not, and
        // leaves the one it moved away from: a parent closes only when every child it has is in prod.
        let edited = |field: &str| {
            e.kind == ty::WORK_EDITED
                && e.data.get("fields").and_then(Value::as_array).is_some_and(|f| f.iter().any(|x| x.as_str() == Some(field)))
        };
        if edited("parent_id") {
            let mut out = Vec::new();
            let now = outcome_of(r, link, &work_id)?.filter(|o| *o != work_id);
            // Under no card now: the person's other work if it is a top item, else no longer.
            if now.is_none()
                && !is_team(link, &work_id)
                && let Some(w) = r.work(&work_id)?
            {
                out.push(other_fact(e, format!("{}:other", e.id), &w, w.stage.to_string()));
            }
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
        let Some(outcome) = outcome_of(r, link, &work_id)? else { return self.loose_facts(r, e, &work_id) };
        // The outcome's own mirror item is the team board's; only its children's facts roll it up.
        let child = (work_id != outcome).then(|| work_id.clone());
        let work = r.work(&work_id)?;
        let repo = work.as_ref().and_then(|w| w.repo.clone());
        if e.kind == ty::PR_UPDATED {
            return held_again(r, e, Some(outcome), child, repo);
        }
        Ok(match e.kind.as_str() {
            ty::WORK_CREATED => {
                let (Some(_), Some(w)) = (child, work) else { return Ok(vec![]) };
                let stage = w.stage.to_string();
                Some(stage_fact(r, e, e.id.clone(), outcome, &w, stage)?)
            }
            ty::WORK_STAGE_CHANGED => {
                let (Some(child), Some(w)) = (child, work) else { return Ok(vec![]) };
                let prs = pr_urls(r, &w.id)?;
                let stage = e.data.get("to").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| w.stage.to_string());
                Some(fact(e, ITEM_STAGE, outcome, Some(child), repo, json!({"stage": stage, "since": e.ts, "prs": prs})))
            }
            ty::PR_OPENED | ty::PR_MERGED => {
                let Some(url) = e.subject.clone().filter(|u| u.starts_with("https://")) else { return Ok(vec![]) };
                let pr = r.pr(&url)?;
                let pr_repo = pr.as_ref().map(|p| short_repo(&p.repo)).or(repo);
                let mut data = json!({"pr": url});
                if e.kind == ty::PR_MERGED {
                    let rounds = pr.as_ref().map(|p| p.review_rounds).unwrap_or(0);
                    let revert = pr.as_ref().and_then(|p| p.title.as_deref()).is_some_and(|t| t.starts_with("Revert"));
                    data = json!({"pr": url, "review_rounds": rounds, "revert": revert});
                }
                let kind = if e.kind == ty::PR_MERGED { PR_MERGED } else { PR_OPENED };
                Some(fact(e, kind, outcome, child, pr_repo, data))
            }
            // CER-646: for the card's history, a PR closed unmerged, a review's state and CI on a PR head (its sha and
            // whether it passed), never a review's words or a check's output.
            ty::PR_CLOSED | crate::gh::sync::PR_REVIEWED | ty::PR_CI => {
                let Some(url) = e.subject.clone().filter(|u| u.starts_with("https://")) else { return Ok(vec![]) };
                let pr_repo = r.pr(&url)?.map(|p| short_repo(&p.repo)).or(repo);
                pr_activity(e, &url).map(|(kind, data)| fact(e, kind, outcome, child, pr_repo, data))
            }
            k if DECISION_KINDS.contains(&k) => decision_fact(r, e, Some(outcome), child, repo)?,
            ty::FLAKE_SEEN => Some(fact(e, FLAKE, outcome, child, flake_repo(e).or(repo), json!({}))),
            ty::MISTAKE_RECORDED => {
                let escaped = e.data.get("outcome").and_then(Value::as_str) == Some("escaped");
                Some(fact(e, MISTAKE, outcome, child, repo, json!({"outcome": if escaped { "escaped" } else { "caught" }})))
            }
            ty::RUN_USAGE => {
                let n = |k: &str| e.data.get(k).and_then(Value::as_i64).unwrap_or(0);
                let tokens = n("tokens_in") + n("tokens_out") + n("cache_write");
                let model = match e.data.get("model").and_then(Value::as_str) {
                    Some(m) => Some(m.to_string()),
                    None => e.run_id.as_deref().map(|id| r.run(id)).transpose()?.flatten().and_then(|run| run.model),
                };
                let cost = super::snapshots::estimate_usd(
                    model.as_deref().unwrap_or(""),
                    n("tokens_in"),
                    n("tokens_out"),
                    n("cache_read"),
                    n("cache_write"),
                );
                let exact = e.data.get("exact").and_then(Value::as_bool).unwrap_or(false);
                // An exact count replaces the run's running total: only the turns' own counts add up per card.
                (!exact).then(|| fact(e, USAGE, outcome, child, repo, json!({"tokens": tokens, "cost_usd": cost, "model": model})))
            }
            _ => None,
        }
        .into_iter()
        .collect())
    }
}

/// CER-646: a PR's close, review or CI result as the hub keeps it: the PR link and a state from a fixed set.
fn pr_activity(e: &Event, url: &str) -> Option<(&'static str, Value)> {
    match e.kind.as_str() {
        ty::PR_CLOSED => Some((PR_CLOSED, json!({"pr": url}))),
        // loom's own review rounds, written in the PR's body: their number, no state.
        crate::gh::sync::PR_REVIEWED if e.data.get("via").and_then(Value::as_str) == Some("body") => {
            let round = e.data.get("round").and_then(Value::as_u64).filter(|n| *n < 1_000)?;
            Some((PR_REVIEWED, json!({"pr": url, "state": "round", "round": round})))
        }
        crate::gh::sync::PR_REVIEWED => {
            let state = match e.data.get("state").and_then(Value::as_str).map(str::to_ascii_lowercase).as_deref() {
                Some("approved") => "approved",
                Some("changes_requested") => "changes_requested",
                _ => "commented",
            };
            Some((PR_REVIEWED, json!({"pr": url, "state": state})))
        }
        ty::PR_CI => {
            let state = if e.outcome.as_deref() == Some("ok") { "passing" } else { "failing" };
            let head: String = e
                .data
                .get("head_sha")
                .and_then(Value::as_str)
                .filter(|h| h.chars().all(|c| c.is_ascii_hexdigit()))
                .unwrap_or("")
                .chars()
                .take(40)
                .collect();
            Some((PR_CI, json!({"pr": url, "state": state, "head_sha": head})))
        }
        _ => None,
    }
}

/// The repo a flaky test was seen in.
fn flake_repo(e: &Event) -> Option<String> {
    e.data.get("repo").and_then(Value::as_str).map(short_repo)
}

/// The local decision events the hub hears of: asked, answered, and the ways a question closes without an answer.
const DECISION_KINDS: [&str; 5] =
    [ty::DECISION_ASKED, ty::DECISION_ANSWERED, ty::DECISION_DONE, ty::DECISION_DROPPED, ty::DECISION_SUPERSEDED];

/// CER-654: a merge gate that waits on the owner again, as the hub hears it: asked (its words), at the event's time.
fn asked_again(e: &Event, fact_id: String, d: &Decision, outcome: Option<String>, child: Option<String>, repo: Option<String>) -> Fact {
    let mut f = loose(e, DECISION_ASKED, outcome, child, repo.clone(), json!({"decision": d.id, "text": export(&d.what, 300), "product": repo}));
    f.id = fact_id;
    f
}

/// CER-654: a PR reopened: each of its merge gates that holds again (one loom dropped when the PR closed) waits on
/// the owner on the hub too.
fn held_again(r: &dyn Reader, e: &Event, outcome: Option<String>, child: Option<String>, repo: Option<String>) -> Result<Vec<Fact>> {
    let state_changed =
        e.data.get("changed").and_then(Value::as_array).is_some_and(|c| c.iter().any(|x| x.as_str() == Some("state")));
    let Some(url) = e.subject.clone().filter(|u| state_changed && u.starts_with("https://")) else { return Ok(vec![]) };
    if !r.pr(&url)?.is_some_and(|p| matches!(p.state, PrState::Open | PrState::Draft)) {
        return Ok(vec![]);
    }
    let q = DecisionQuery {
        gate_for: Some(GateFor::Merge),
        states: vec![DecisionState::Dropped, DecisionState::Answered, DecisionState::Done],
        unblocks_pr: Some(url.clone()),
        ..Default::default()
    };
    let mut out = Vec::new();
    for d in r.decisions(&q)? {
        if crate::domain::ops::gate::pr_of(&d.unblocks) == Some(url.as_str())
            && crate::domain::ops::gate::merge_gate_holds(r, &d)?
        {
            out.push(asked_again(e, format!("{}:{}", e.id, d.id), &d, outcome.clone(), child.clone(), repo.clone()));
        }
    }
    Ok(out)
}

/// CER-638: an owner question with its words (masked, cut short) and the repo it is about; an answer says only
/// whether it was a no on a gate or approval, with the owner's reason, never the answer's value. A question closed
/// without an answer (done, dropped, superseded) closes on the hub too: an answer fact with only how it closed.
fn decision_fact(r: &dyn Reader, e: &Event, outcome: Option<String>, child: Option<String>, repo: Option<String>) -> Result<Option<Fact>> {
    let Some(id) = e.decision_id.clone() else { return Ok(None) };
    let closed = match e.kind.as_str() {
        ty::DECISION_DONE => Some("done"),
        ty::DECISION_DROPPED => Some("dropped"),
        ty::DECISION_SUPERSEDED => Some("superseded"),
        _ => None,
    };
    let d = r.decision(&id)?;
    if let Some(how) = closed {
        if let Some(d) = &d
            && crate::domain::ops::gate::merge_gate_holds(r, d)?
        {
            return Ok(Some(asked_again(e, e.id.clone(), d, outcome, child, repo)));
        }
        return Ok(Some(loose(e, DECISION_ANSWERED, outcome, child, repo, json!({"decision": id, "closed": how}))));
    }
    if e.kind == ty::DECISION_ASKED {
        let text = d.as_ref().map(|d| export(&d.what, 300)).unwrap_or_default();
        return Ok(Some(loose(e, DECISION_ASKED, outcome, child, repo.clone(), json!({"decision": id, "text": text, "product": repo}))));
    }
    // CER-654 (D-1023): a merge gate answered by anyone but the owner, answered Hold, or dropped while it still holds
    // waits on the owner: the hub hears it asked again, never answered.
    if let Some(d) = &d
        && crate::domain::ops::gate::merge_gate_holds(r, d)?
    {
        return Ok(Some(asked_again(e, e.id.clone(), d, outcome, child, repo)));
    }
    let mut data = json!({"decision": id});
    if let Some(d) = &d
        && let Some(a) = &d.answer
        && (d.gate_for.is_some() || matches!(d.kind, DecisionKind::Approval | DecisionKind::Review))
        && crate::domain::ops::decide::polarity(a) == Some(false)
    {
        data["rejected"] = json!(true);
        data["reason"] = json!(export(a, 200));
    }
    Ok(Some(loose(e, DECISION_ANSWERED, outcome, child, repo, data)))
}

impl AllowList {
    /// CER-638: what an item under no card shares: a top item's title and stage as other work, its PRs, owner
    /// questions, mistakes and flaky tests (insights count them for the team), never its usage turn by turn.
    fn loose_facts(&self, r: &dyn Reader, e: &Event, work_id: &str) -> Result<Vec<Fact>> {
        let Some(w) = r.work(work_id)? else { return Ok(vec![]) };
        let repo = w.repo.clone();
        if e.kind == ty::PR_UPDATED {
            return held_again(r, e, None, Some(w.id.clone()), repo);
        }
        let titled = e.kind == ty::WORK_EDITED
            && e.data.get("fields").and_then(Value::as_array).is_some_and(|f| f.iter().any(|x| x.as_str() == Some("title")));
        Ok(match e.kind.as_str() {
            ty::WORK_CREATED | ty::WORK_STAGE_CHANGED if w.parent_id.is_none() => {
                let stage = e.data.get("to").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| w.stage.to_string());
                Some(other_fact(e, e.id.clone(), &w, stage))
            }
            _ if titled && w.parent_id.is_none() => Some(other_fact(e, e.id.clone(), &w, w.stage.to_string())),
            ty::PR_OPENED | ty::PR_MERGED => {
                let Some(url) = e.subject.clone().filter(|u| u.starts_with("https://")) else { return Ok(vec![]) };
                let pr = r.pr(&url)?;
                let pr_repo = pr.as_ref().map(|p| short_repo(&p.repo)).or(repo);
                let data = match (&pr, e.kind == ty::PR_MERGED) {
                    (Some(p), true) => json!({"pr": url, "review_rounds": p.review_rounds,
                        "revert": p.title.as_deref().is_some_and(|t| t.starts_with("Revert"))}),
                    _ => json!({"pr": url}),
                };
                let kind = if e.kind == ty::PR_MERGED { PR_MERGED } else { PR_OPENED };
                Some(loose(e, kind, None, Some(w.id.clone()), pr_repo, data))
            }
            k if DECISION_KINDS.contains(&k) => decision_fact(r, e, None, Some(w.id.clone()), repo)?,
            ty::MISTAKE_RECORDED => {
                let escaped = e.data.get("outcome").and_then(Value::as_str) == Some("escaped");
                Some(loose(e, MISTAKE, None, Some(w.id.clone()), repo, json!({"outcome": if escaped { "escaped" } else { "caught" }})))
            }
            ty::FLAKE_SEEN => Some(loose(e, FLAKE, None, Some(w.id.clone()), flake_repo(e).or(repo), json!({}))),
            _ => None,
        }
        .into_iter()
        .collect())
    }

    /// CER-638: facts of events about no item: owner questions asked of the person, flaky tests, prod releases.
    pub fn unattached(&self, r: &dyn Reader, e: &Event) -> Result<Vec<Fact>> {
        Ok(match e.kind.as_str() {
            k if DECISION_KINDS.contains(&k) => decision_fact(r, e, None, None, None)?.into_iter().collect(),
            ty::FLAKE_SEEN => vec![loose(e, FLAKE, None, None, flake_repo(e), json!({}))],
            ty::RELEASE_RECORDED => e
                .data
                .get("tags")
                .and_then(Value::as_object)
                .into_iter()
                .flatten()
                .map(|(repo, tag)| {
                    let short = short_repo(repo);
                    let mut f = loose(e, RELEASE_PROD, None, None, Some(short.clone()), json!({"tag": tag}));
                    f.id = release_id(&e.id, &short);
                    f
                })
                .collect(),
            _ => vec![],
        })
    }
}

/// A release fact's id: the event's and a hash of the repo, within the hub's 64 characters whatever the repo's name.
fn release_id(event: &str, repo: &str) -> String {
    format!("{event}:{}", &crate::hub::http::sha256_hex(repo)[..12])
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_release_fact_id_fits_the_hub_whatever_the_repo() {
        let long = "a-repository-with-a-very-long-name-that-goes-on-and-on-and-on-for-a-while";
        let id = super::release_id("01JD8Z4Q6V3N2M1K0P9R8S7T6W", long);
        assert!(id.len() <= 64, "{id}");
        assert_ne!(id, super::release_id("01JD8Z4Q6V3N2M1K0P9R8S7T6W", "acme-app"), "one id per repo");
    }
}
