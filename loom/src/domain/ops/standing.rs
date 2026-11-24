//! Where an item stands, the one reading every surface prints: its derived stage (never the coarse state, which
//! keeps an unverified prod item in review), paused when nobody builds it and its newest note says so, and for a
//! parent how many of its children shipped.

use serde::{Deserialize, Serialize};

use crate::domain::model::*;
use crate::error::Result;
use crate::store::{Reader, RunQuery, WorkQuery};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Standing {
    pub stage: Stage,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub paused: bool,
    /// In prod on a QA repo with no passing QA verification after its last merge.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unverified: bool,
    /// Of its children (cancelled left out): (shipped, all). None for an item with none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub children: Option<(u32, u32)>,
}

impl Standing {
    /// Nothing is left on it: shipped and verified, or cancelled.
    pub fn finished(&self) -> bool {
        self.stage.is_terminal() && !self.unverified
    }

    /// "in prod, QA unverified · 1 of 2 children shipped", "building, paused".
    pub fn label(&self) -> String {
        let mut s = self.stage.words();
        if self.paused {
            s.push_str(", paused");
        }
        if self.unverified {
            s.push_str(", QA unverified");
        }
        if let Some((shipped, all)) = self.children {
            s.push_str(&format!(" · {shipped} of {all} children shipped"));
        }
        s
    }
}

/// The text says paused within its first few words ("PAUSED 2026-11-07", "CER-9 paused: …").
fn says_paused(text: &str) -> bool {
    text.split_whitespace()
        .take(3)
        .any(|w| w.trim_matches(|c: char| !c.is_alphanumeric()).eq_ignore_ascii_case("paused"))
}

/// Building with no live run, and the newest of its handoff and its last ended run says paused.
pub fn paused(r: &dyn Reader, w: &Work) -> Result<bool> {
    if w.stage != Stage::Building || w.exec_summary.counts.keys().any(|s| s.is_live() || *s == ExecState::Queued) {
        return Ok(false);
    }
    let handoff = super::handoff::get(r, &w.id)?.map(|h| (h.updated_at, h.body_md));
    let runs = r.runs(&RunQuery { work_id: Some(w.id.clone()), ..Default::default() })?;
    let run = runs
        .into_iter()
        .filter(|r| r.kind != RunKind::Session)
        .filter_map(|r| Some((r.ended_at?, r.summary.or(r.end_reason).unwrap_or_default())))
        .max_by_key(|(at, _)| *at);
    let newest = match (handoff, run) {
        (Some(h), Some(r)) => Some(if r.0 > h.0 { r } else { h }),
        (h, r) => h.or(r),
    };
    Ok(newest.is_some_and(|(_, text)| says_paused(&text)))
}

pub fn children(r: &dyn Reader, id: &str) -> Result<Option<(u32, u32)>> {
    let kids: Vec<Work> = r
        .works(&WorkQuery { parent_id: Some(id.to_string()), ..Default::default() })?
        .into_iter()
        .filter(|c| c.stage != Stage::Cancelled)
        .collect();
    if kids.is_empty() {
        return Ok(None);
    }
    Ok(Some((kids.iter().filter(|c| c.stage.is_shipped()).count() as u32, kids.len() as u32)))
}

/// In prod and not done: still waiting on QA verification or its release's prod checks.
pub fn waits_on_qa(w: &Work) -> bool {
    w.stage == Stage::InProd && w.state != WorkState::Done
}

/// Unverified: in prod with no QA proof, still waiting on QA verification or done by its release's prod checks
/// (D-642) without a passing QA verification on record.
pub fn unverified(r: &dyn Reader, w: &Work) -> Result<bool> {
    if w.stage != Stage::InProd {
        return Ok(false);
    }
    if w.state != WorkState::Done {
        return Ok(true);
    }
    let verified = r.evidence(&w.id)?.iter().any(|e| e.kind == EvidenceKind::QaVerified && e.ok);
    Ok(w.released_in.is_some() && !verified)
}

pub fn of(r: &dyn Reader, w: &Work) -> Result<Standing> {
    Ok(Standing { stage: w.stage, paused: paused(r, w)?, unverified: unverified(r, w)?, children: children(r, &w.id)? })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paused_is_read_from_the_first_words() {
        assert!(says_paused("PAUSED 2026-11-07 on owner instruction"));
        assert!(says_paused("CER-201 paused 2026-11-07 (coordinator)"));
        assert!(says_paused("paused: owner prioritises prod-blocking work"));
        assert!(!says_paused("Built the page; the rollout is not paused anywhere"));
    }

    #[test]
    fn the_label_says_stage_pause_and_children() {
        let s = Standing { stage: Stage::InProd, unverified: true, children: Some((1, 2)), ..Default::default() };
        assert_eq!(s.label(), "in prod, QA unverified · 1 of 2 children shipped");
        let p = Standing { stage: Stage::Building, paused: true, ..Default::default() };
        assert_eq!(p.label(), "building, paused");
    }
}
