//! CER-583: `loom work why` and `loom where`. An item's stage is derived from facts; `why` names the fact that set
//! it and every fact behind it, and says when one is not the item's own: a PR that is another item's (this one only
//! linked to it), or a deploy or release that carries none of this item's own merged commits. An agent following
//! "next" can then tell a real QA deploy from a linked one. `where` answers merged / QA image / prod tag per own PR
//! from commit containment.

use serde::Serialize;
use serde_json::Value;

use super::{Ctx, lineage, need_work};
use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::model::*;
use crate::error::Result;
use crate::store::{PrQuery, Reader};

/// One fact behind an item's stage.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct WhyFact {
    /// pr, evidence, release, deploy or move.
    pub kind: String,
    /// What a click opens: a PR URL, an evidence id, `REL-n`, a run URL.
    pub reference: String,
    pub what: String,
    pub at: Option<Ts>,
    /// The item's own fact (its PR, its evidence, a release of its own commits).
    pub own: bool,
    /// Why it is not the item's own, when it isn't.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Why {
    pub id: String,
    pub title: String,
    pub stage: Stage,
    pub stage_since: Option<Ts>,
    /// The event that put the item in its stage, in words.
    pub cause: Option<String>,
    /// Whether that event is about one of the item's own facts.
    pub cause_own: bool,
    pub facts: Vec<WhyFact>,
    /// What does not add up: a stage held up only by facts that are not the item's own.
    pub warnings: Vec<String>,
}

fn rank(s: Stage) -> u8 {
    match s {
        Stage::Planned => 0,
        Stage::Building => 1,
        Stage::InPr => 2,
        Stage::Merged => 3,
        Stage::OnQa => 4,
        Stage::QaVerified => 5,
        Stage::InProd => 6,
        Stage::Cancelled => 0,
    }
}

fn str_of<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(Value::as_str)
}

pub fn why(r: &dyn Reader, ctx: &Ctx, id: &str) -> Result<Why> {
    let w = need_work(r, id)?;
    let prs = r.prs(&PrQuery { work_id: Some(w.id.clone()), ..Default::default() })?;
    let own_merge_shas: Vec<(String, String)> = prs
        .iter()
        .filter(|p| p.work_id.as_deref() == Some(w.id.as_str()))
        .filter_map(|p| p.merge_sha.clone().map(|s| (p.repo.clone(), s)))
        .collect();
    let mut facts = Vec::new();
    for p in &prs {
        let own = p.work_id.as_deref() == Some(w.id.as_str());
        facts.push(WhyFact {
            kind: "pr".into(),
            reference: p.url.clone(),
            what: format!("{}#{} {} ({})", p.repo, p.number, p.title.as_deref().unwrap_or(""), p.state.as_str()),
            at: p.merged_at.or(p.opened_at),
            own,
            note: (!own).then(|| match &p.work_id {
                Some(other) => format!("{other}'s PR; {} is only linked to it", w.id),
                None => format!("a PR with no item of its own; {} is only linked to it", w.id),
            }),
        });
    }
    for e in r.evidence(&w.id)? {
        facts.push(WhyFact {
            kind: "evidence".into(),
            reference: e.id.clone(),
            what: format!(
                "{} {}{}",
                e.kind.as_str(),
                if e.ok { "passed" } else { "failed" },
                e.revision.as_deref().map(|r| format!(" on {r}")).unwrap_or_default()
            ),
            at: Some(e.created_at),
            own: true,
            note: None,
        });
    }
    if let Some(rel) = w.released_in.as_deref().map(|id| r.release(id)).transpose()?.flatten() {
        let carries = rel_carries_own(r, &rel, &own_merge_shas)?;
        facts.push(WhyFact {
            kind: "release".into(),
            reference: rel.id.clone(),
            what: format!(
                "{} {}",
                rel.id,
                rel.tags.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(" ")
            ),
            at: Some(rel.recorded_at),
            own: carries,
            note: (!carries)
                .then(|| "claims this item, but no tag of it contains one of its own merged PRs".to_string()),
        });
    }
    let cause = w.stage_cause.as_ref().map(|c| r.event(c.seq)).transpose()?.flatten();
    let (cause_text, cause_own) = match (&w.stage_cause, &cause) {
        (Some(c), Some(e)) => {
            let own = event_is_own(e, &w, &prs, &own_merge_shas);
            let subject = e.subject.as_deref().map(|s| format!(" {s}")).unwrap_or_default();
            let mut text = format!("{} by {} at {} (event {}){subject}", e.kind, c.actor, e.ts, e.seq);
            if c.overrides {
                text.push_str(", a move that overrides the facts");
            }
            if let Some(via) = &c.via {
                text.push_str(&format!(", rolled up from {via}"));
            }
            (Some(text), own || c.overrides || c.via.is_some() || c.accepted)
        }
        _ => (None, true),
    };
    let mut warnings = Vec::new();
    if !cause_own && let Some(e) = &cause {
        warnings.push(format!(
            "{} is {} because of {} (event {}), which is not one of its own facts: check before acting on its next step",
            w.id,
            w.stage.as_str(),
            e.kind,
            e.seq
        ));
    }
    let own_merged = prs.iter().any(|p| p.work_id.as_deref() == Some(w.id.as_str()) && p.state == PrState::Merged);
    if rank(w.stage) >= rank(Stage::Merged) && !own_merged && w.stage_cause.as_ref().is_none_or(|c| !c.overrides) {
        let linked: Vec<&str> =
            facts.iter().filter(|f| f.kind == "pr" && !f.own).map(|f| f.reference.as_str()).collect();
        if !linked.is_empty() {
            warnings.push(format!(
                "{} has no merged PR of its own; its stage rests on {} linked from other items",
                w.id,
                linked.join(", ")
            ));
        }
    }
    // CER-583: a parent reads shipped only when every child it counts is: say which child holds it.
    if rank(w.stage) >= rank(Stage::QaVerified) {
        for c in r.works(&crate::store::WorkQuery { parent_id: Some(w.id.clone()), ..Default::default() })? {
            if c.stage != Stage::Cancelled && c.stage != Stage::Planned && rank(c.stage) < rank(w.stage) {
                warnings.push(format!(
                    "child {} is only {} while {} reads {}",
                    c.id,
                    c.stage.as_str(),
                    w.id,
                    w.stage.as_str()
                ));
            }
        }
    }
    let _ = ctx;
    Ok(Why {
        id: w.id.clone(),
        title: w.title.clone(),
        stage: w.stage,
        stage_since: w.stage_since,
        cause: cause_text,
        cause_own,
        facts,
        warnings,
    })
}

/// A release carries the item's own work when one of its tags contains one of the item's own merge commits (the
/// tags read for that commit), or when the item has commits whose tags are not read yet.
fn rel_carries_own(r: &dyn Reader, rel: &Release, own: &[(String, String)]) -> Result<bool> {
    let mut unknown = false;
    for (repo, sha) in own {
        match r.commit_tags(repo, sha)? {
            Some(t) if rel.tags.values().any(|tag| t.tags.contains(tag)) => return Ok(true),
            Some(_) => {}
            None => unknown = true,
        }
    }
    Ok(unknown)
}

/// Whether the event that set the stage is about the item's own facts: its own PR, its own evidence or move, or a
/// deploy of one of its own merge commits.
fn event_is_own(e: &Event, w: &Work, prs: &[Pr], own_shas: &[(String, String)]) -> bool {
    let own_pr = |url: &str| prs.iter().any(|p| p.url == url && p.work_id.as_deref() == Some(w.id.as_str()));
    match e.kind.as_str() {
        ty::PR_OPENED | ty::PR_UPDATED | ty::PR_MERGED | ty::PR_CLOSED | ty::PR_LINKED | "pr.ci" => {
            e.subject.as_deref().is_some_and(own_pr)
        }
        ty::DEPLOY_FINISHED => {
            let sha = str_of(&e.data, "sha").or(e.subject.as_deref()).unwrap_or_default();
            !sha.is_empty() && own_shas.iter().any(|(_, s)| s.starts_with(sha) || sha.starts_with(s.as_str()))
        }
        _ => e.work_id.as_deref() == Some(w.id.as_str()) && !e.kind.starts_with("deploy."),
    }
}

/// Where one of the item's own PRs is: merged, built into a QA image, shipped in a prod tag.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Place {
    pub pr: String,
    pub merged: Option<String>,
    /// A passed deploy of the merge commit on a branch push (the QA image).
    pub qa: Option<String>,
    /// The prod tag that contains the merge commit.
    pub prod: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Where {
    pub id: String,
    pub places: Vec<Place>,
    /// PRs linked from other items, left out of the answer.
    pub linked: Vec<String>,
}

pub fn where_(r: &dyn Reader, ctx: &Ctx, id: &str) -> Result<Where> {
    let w = need_work(r, id)?;
    let line = lineage::for_work(r, ctx.cfg, ctx.now, &w)?;
    let mut places = Vec::new();
    let mut linked = Vec::new();
    for p in &line.prs {
        if p.pr.work_id.as_deref() != Some(w.id.as_str()) {
            linked.push(p.pr.url.clone());
            continue;
        }
        let qa = p.deploys.iter().find(|d| d.passed() && d.branch.is_some()).map(|d| {
            format!(
                "{} on {}{}",
                d.workflow,
                d.branch.as_deref().unwrap_or_default(),
                d.url.as_deref().map(|u| format!(" ({u})")).unwrap_or_default()
            )
        });
        let prod =
            p.prod.as_ref().filter(|x| x.in_prod).and_then(|x| x.tag.clone().map(|t| format!("{}={t}", x.service)));
        places.push(Place {
            pr: p.pr.url.clone(),
            merged: p
                .pr
                .merge_sha
                .as_ref()
                .filter(|_| p.pr.state == PrState::Merged)
                .map(|s| s.chars().take(12).collect()),
            qa,
            prod,
        });
    }
    Ok(Where { id: w.id, places, linked })
}
