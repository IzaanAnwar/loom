//! What a board card says so it matches what happened (CER-645): how a finished item ended ("Done · in prod
//! (REL-3)", "Done · accepted by hand by the owner: …", "In prod · awaiting verification"), which PR carried it or what
//! it was done under, and its newest fact in words ("PR #117 opened") with when.

use serde::{Deserialize, Serialize};

use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::model::*;
use crate::error::Result;
use crate::store::Reader;

/// Who moved an item by hand, as the board names them (review N5): the owner, a session by its name, loom.
fn who(r: &dyn Reader, c: &StageCause) -> Result<String> {
    if c.actor.starts_with("service:") {
        return Ok("loom".to_string());
    }
    if c.actor.starts_with("agent:") {
        let session = c.session.as_deref().map(|s| r.session(s)).transpose()?.flatten();
        return Ok(session.map(|s| super::msg::session_label(&s)).unwrap_or_else(|| "an agent".to_string()));
    }
    Ok(if c.actor == "owner" { "the owner".to_string() } else { c.actor.clone() })
}

/// How a finished item ended, in words; None for one still in flight.
pub fn finish(r: &dyn Reader, w: &Work) -> Result<Option<String>> {
    let finished = w.state == WorkState::Done || matches!(w.stage, Stage::QaVerified | Stage::InProd);
    if !finished || w.stage == Stage::Cancelled {
        return Ok(None);
    }
    if let Some(c) = w.stage_cause.as_ref().filter(|c| c.accepted || (c.kind == ty::WORK_MOVED && c.overrides)) {
        let why = c.reason.as_deref().map(str::trim).filter(|r| !r.is_empty()).map(|r| format!(": {r}")).unwrap_or_default();
        return Ok(Some(format!("Done · accepted by hand by {}{why}", who(r, c)?)));
    }
    if w.stage == Stage::InProd {
        if w.state != WorkState::Done {
            return Ok(Some("In prod · awaiting verification".to_string()));
        }
        return Ok(Some(match &w.released_in {
            Some(rel) => format!("Done · in prod ({rel})"),
            None => "Done · installed (repo has no prod deploy)".to_string(),
        }));
    }
    let verified = r.evidence(&w.id)?.iter().any(|e| e.kind == EvidenceKind::QaVerified && e.ok);
    Ok(Some(if verified {
        "Done · QA verified, not in prod yet".to_string()
    } else if w.ext_source == Some(ExtSource::Github) {
        "Done · its GitHub issue was closed".to_string()
    } else {
        "Done · no proof recorded".to_string()
    }))
}

/// What carried a finished item: its merged PRs (review N5: the last merged in each repo, newest first; numbers of
/// two repos say nothing about which came last), else the parent it was done under, else its newest evidence.
pub fn carried_by(r: &dyn Reader, w: &Work, prs: &[Pr]) -> Result<Option<String>> {
    if finish(r, w)?.is_none() {
        return Ok(None);
    }
    let mut merged: Vec<&Pr> = prs.iter().filter(|p| p.state == PrState::Merged).collect();
    merged.sort_by(|a, b| b.merged_at.cmp(&a.merged_at).then(b.number.cmp(&a.number)));
    let mut labels: Vec<String> = Vec::new();
    let mut repos: Vec<&str> = Vec::new();
    for p in merged {
        if !repos.contains(&p.repo.as_str()) {
            repos.push(&p.repo);
            labels.push(format!("{}#{}", p.repo.rsplit('/').next().unwrap_or(&p.repo), p.number));
        }
    }
    if !labels.is_empty() {
        return Ok(Some(format!("by {}", labels.join(", "))));
    }
    if let Some(parent) = &w.parent_id {
        return Ok(Some(format!("no PR of its own: done under {parent}")));
    }
    let ev = r.evidence(&w.id)?;
    Ok(Some(match ev.iter().filter(|e| e.ok).max_by_key(|e| e.created_at) {
        Some(e) => format!("no PR: {} evidence", e.kind.as_str().replace('_', " ")),
        None => "no PR and no evidence".to_string(),
    }))
}

/// The newest fact on an item, in words, and when.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LastFact {
    pub text: String,
    pub at: Ts,
}

fn pr_number(subject: Option<&str>) -> Option<String> {
    let s = subject?;
    let n = s.trim_end_matches('/').rsplit('/').next()?;
    n.chars().all(|c| c.is_ascii_digit()).then(|| format!("#{n}"))
}

/// A fact as a few words: "PR #117 opened", "review evidence added", "D-12 answered".
pub fn describe(e: &Event) -> Option<String> {
    if !super::truth::is_fact(&e.kind) {
        return None;
    }
    let pr = || pr_number(e.subject.as_deref()).map(|n| format!("PR {n}")).unwrap_or_else(|| "a PR".into());
    let dec = || e.decision_id.clone().unwrap_or_else(|| "a question".into());
    Some(match e.kind.as_str() {
        ty::PR_OPENED => format!("{} opened", pr()),
        ty::PR_MERGED => format!("{} merged", pr()),
        ty::PR_CLOSED => format!("{} closed", pr()),
        ty::PR_LINKED => format!("{} linked", pr()),
        ty::PR_UPDATED | ty::PR_CI => format!("{} updated", pr()),
        ty::RUN_STARTED => "a run started".into(),
        ty::RUN_ENDED => "a run ended".into(),
        ty::GIT_COMMIT => "a commit".into(),
        ty::GIT_PUSH => "a push".into(),
        ty::EVIDENCE_ADDED => {
            let kind = e.data.get("kind").and_then(|v| v.as_str()).unwrap_or("evidence").replace('_', " ");
            format!("{kind} evidence added")
        }
        ty::RELEASE_RECORDED => "released to prod".into(),
        ty::RELEASE_VERIFIED => "prod checks recorded".into(),
        ty::DEPLOY_FINISHED => "a deploy finished".into(),
        ty::INSTALL_RECORDED => "installed".into(),
        ty::WORK_HANDOFF => "handoff updated".into(),
        ty::WORK_MOVED => "moved by hand".into(),
        ty::WORK_CREATED => "created".into(),
        ty::WORK_EDITED => "edited".into(),
        ty::WORK_COMMENTED => "a comment".into(),
        ty::DECISION_ASKED => format!("{} asked", dec()),
        ty::DECISION_ANSWERED | ty::DECISION_SUPERSEDED => format!("{} answered", dec()),
        k if k.starts_with("decision.") => format!("{} updated", dec()),
        k if k.starts_with("run.") || k.starts_with("worktree.") => "a run".into(),
        k if super::truth::is_fact(k) => k.replace(['.', '_'], " "),
        _ => return None,
    })
}

/// The item's newest fact in words (`truth::is_fact` facts only: no sync bookkeeping or loom's own marks), the same
/// fact `truth::last_fact` dates.
pub fn last_fact(r: &dyn Reader, id: &str) -> Result<Option<LastFact>> {
    Ok(super::truth::last_fact_event(r, id, super::truth::ECHOES)?.as_ref().and_then(fact_of))
}

/// That newest fact (`truth::last_fact_event` with `ECHOES` skipped) in words, when it reads as one.
pub fn fact_of(e: &Event) -> Option<LastFact> {
    describe(e).map(|text| LastFact { text, at: e.ts })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(kind: &str, subject: Option<&str>) -> Event {
        serde_json::from_value(serde_json::json!({
            "seq": 1, "id": "e1", "ts": "2026-11-30T10:00:00.000Z", "type": kind, "actor_id": "owner",
            "session_id": null, "run_id": null, "work_id": "CER-1", "decision_id": "D-4", "subject": subject,
            "outcome": null, "data": {"kind": "qa_verified"}, "source": "cli", "notify": false, "to_session": null,
            "delivered_at": null, "dedupe": null
        }))
        .unwrap()
    }

    #[test]
    fn a_fact_reads_as_a_few_words() {
        assert_eq!(describe(&ev(ty::PR_OPENED, Some("https://github.com/o/r/pull/117"))).unwrap(), "PR #117 opened");
        assert_eq!(describe(&ev(ty::EVIDENCE_ADDED, None)).unwrap(), "qa verified evidence added");
        assert_eq!(describe(&ev(ty::DECISION_ASKED, None)).unwrap(), "D-4 asked");
        assert!(describe(&ev(ty::RUN_USAGE, None)).is_none());
    }
}
