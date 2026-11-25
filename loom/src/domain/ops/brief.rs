//! `loom work show <id> --brief`: one small context packet an agent reads instead of the whole item. Every
//! field is clipped so the packet stays near 1 KB; `--thread` has the detail.

use serde::{Deserialize, Serialize};

use super::next_step::NextStep;
use super::{need_work, thread};
use crate::clock::Ts;
use crate::config::Config;
use crate::domain::model::*;
use crate::error::Result;
use crate::store::{DecisionQuery, PrQuery, Reader};

const OUTCOME_CHARS: usize = 280;
const LINE_CHARS: usize = 140;
const RECENT: usize = 5;
const HANDOFF_CHARS: usize = 600;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Brief {
    pub id: String,
    pub title: String,
    pub state: WorkState,
    /// Where it stands (`ops::standing`): read this, not `state`.
    #[serde(default)]
    pub standing: super::standing::Standing,
    /// The worst state of its runs (`exec_summary.worst`).
    pub exec: Option<ExecState>,
    pub priority: Priority,
    pub repo: Option<String>,
    /// The body's first paragraph, else the title.
    pub outcome: String,
    pub proofs: Vec<BriefProof>,
    pub blockers: Vec<String>,
    pub decisions: Vec<BriefDecision>,
    pub prs: Vec<BriefPr>,
    /// The newest thread entries, oldest first, one line each.
    pub recent: Vec<String>,
    /// What moves the item forward now (`next_step.line()`).
    pub next: String,
    pub next_step: NextStep,
    /// The item's handoff note, cut to `HANDOFF_CHARS` with a pointer to the rest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff: Option<String>,
    /// CER-201: the repo's open mistake classes and leaks, and its areas' last 30 days, to quote in a brief.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lessons: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BriefProof {
    pub n: u32,
    pub text: String,
    pub met: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BriefDecision {
    pub id: String,
    pub what: String,
    pub gate: Option<GateFor>,
    /// A gate the owner doesn't see yet: its PR needs a passing review on its head and green checks.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub waits_on_review: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BriefPr {
    pub url: String,
    pub state: PrState,
    pub ci: CiState,
    pub review: PrReview,
}

fn clip(s: &str, n: usize) -> String {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() <= n {
        return s;
    }
    let mut out: String = s.chars().take(n.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// The body's first paragraph that isn't a heading.
fn outcome(work: &Work) -> String {
    let para = work
        .body_md
        .split("\n\n")
        .map(str::trim)
        .map(|p| p.lines().filter(|l| !l.trim_start().starts_with('#')).collect::<Vec<_>>().join(" "))
        .find(|p| !p.trim().is_empty());
    clip(para.as_deref().unwrap_or(&work.title), OUTCOME_CHARS)
}

pub fn packet(r: &dyn Reader, cfg: &Config, id: &str, now: Ts) -> Result<Brief> {
    let work = need_work(r, id)?;
    let proofs: Vec<BriefProof> = r
        .proofs(id)?
        .into_iter()
        .map(|p| BriefProof { n: p.n, text: clip(&p.text, LINE_CHARS), met: p.evidence_id.is_some() })
        .collect();
    let blockers: Vec<String> = work.blocked_reasons.iter().map(|b| clip(&b.text(), LINE_CHARS)).collect();
    let decisions: Vec<BriefDecision> = r
        .decisions(&DecisionQuery {
            work_id: Some(id.to_string()),
            states: vec![DecisionState::Open],
            ..Default::default()
        })?
        .into_iter()
        .map(|d| BriefDecision {
            waits_on_review: d.waits_on_review(),
            id: d.id,
            what: clip(&d.what, LINE_CHARS),
            gate: d.gate_for,
        })
        .collect();
    let mut prs = r.prs(&PrQuery { work_id: Some(id.to_string()), ..Default::default() })?;
    prs.sort_by_key(|p| std::cmp::Reverse(p.opened_at));
    let thread = thread::for_work(r, id)?;
    let recent = thread
        .iter()
        .rev()
        .take(RECENT)
        .rev()
        .map(|e| {
            let at = e.at.to_string();
            let who = e.actor.as_deref().unwrap_or(e.source.as_str());
            let body = e.body_md.as_deref().map(|b| format!(": {b}")).unwrap_or_default();
            clip(&format!("{} {who} {}{body}", &at[..16], e.title), LINE_CHARS)
        })
        .collect();
    let mut standing = super::standing::of(r, cfg, now, &work)?;
    let matrix = super::proof::matrix(r, cfg, &super::proof::Facts::read(r, cfg)?, &work)?;
    standing.with_matrix(&matrix, super::proof::ci_red(r, &work.id)?);
    let next_step = super::next_step::derive(r, cfg, now, &work, &standing, &matrix)?;
    let handoff = super::handoff::get(r, id)?.map(|h| match super::handoff::lead(&h, HANDOFF_CHARS) {
        (text, true) => format!("{text} … (the whole note: loom work handoff {id})"),
        (text, false) => text,
    });
    let mut lessons = Vec::new();
    if let Some(repo) = &work.repo {
        lessons = super::learning::lessons(r, cfg, std::slice::from_ref(repo), now)?;
        let areas = super::learning::areas(r, Some(repo), now)?;
        lessons.extend(
            areas.into_iter().filter(|a| work.areas.contains(&a.area) || a.area == "-").take(2).map(|a| a.line),
        );
    }
    Ok(Brief {
        id: work.id.clone(),
        title: work.title.clone(),
        state: work.state,
        standing,
        exec: work.exec_summary.worst,
        priority: work.priority,
        repo: work.repo.clone(),
        outcome: outcome(&work),
        proofs,
        blockers,
        decisions,
        prs: prs
            .iter()
            .take(5)
            .map(|p| BriefPr { url: p.url.clone(), state: p.state, ci: p.ci, review: p.review })
            .collect(),
        recent,
        next: next_step.line(),
        next_step,
        handoff,
        lessons,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_keeps_short_text_and_marks_cuts() {
        assert_eq!(clip("a  b\nc", 10), "a b c");
        assert_eq!(clip("abcdefghij", 5), "abcd…");
    }
}
