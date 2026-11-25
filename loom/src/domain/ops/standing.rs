//! Where an item stands, the one reading every surface prints: its derived stage (never the coarse state, which
//! keeps an unverified prod item in review), paused when nobody builds it and its newest note says so, and for a
//! parent its parts: how many are live in prod (CER-503, the one progress measure of an epic).

use serde::{Deserialize, Serialize};

use crate::clock::Ts;
use crate::config::Config;
use crate::domain::model::*;
use crate::error::Result;
use crate::store::{PrQuery, Reader, RunQuery, WorkQuery};

/// An epic's progress (CER-503), the one measure the board, `today`, the report, `work show`, the progress rows and
/// the Jira card print: its parts (every child not cancelled nor, for a shipped item, unstarted, and its own work once
/// it has a PR of its own), how many are live in prod, how many are tested and wait to go live, and how many are being
/// built. Live, not "done": a part only QA verified isn't in customers' hands yet.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(into = "PartsOut", from = "PartsOut")]
pub struct Parts {
    pub live: u32,
    pub tested: u32,
    /// Started and not yet tested: building, in a PR, merged or on QA.
    pub started: u32,
    pub total: u32,
}

/// Parts as the board reads them: the counts and their words, so no page words them a second way.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct PartsOut {
    live: u32,
    tested: u32,
    started: u32,
    total: u32,
    #[serde(default)]
    pct: u32,
    #[serde(default)]
    words: String,
    #[serde(default)]
    headline: String,
}

impl From<Parts> for PartsOut {
    fn from(p: Parts) -> PartsOut {
        PartsOut {
            live: p.live,
            tested: p.tested,
            started: p.started,
            total: p.total,
            pct: p.pct(),
            words: p.words(),
            headline: p.headline(),
        }
    }
}

impl From<PartsOut> for Parts {
    fn from(p: PartsOut) -> Parts {
        Parts { live: p.live, tested: p.tested, started: p.started, total: p.total }
    }
}

impl Parts {
    pub fn count(stages: impl IntoIterator<Item = Stage>) -> Parts {
        let mut p = Parts::default();
        for s in stages.into_iter().filter(|s| *s != Stage::Cancelled) {
            p.total += 1;
            match s {
                Stage::InProd => p.live += 1,
                Stage::QaVerified => p.tested += 1,
                Stage::Planned => {}
                _ => p.started += 1,
            }
        }
        p
    }

    /// The share of parts live, rounded down: the one progress percent.
    pub fn pct(&self) -> u32 {
        (self.live * 100).checked_div(self.total).unwrap_or(0)
    }

    /// The number: "38% · 8 of 21 parts live".
    pub fn words(&self) -> String {
        format!("{}% · {} of {} part{} live", self.pct(), self.live, self.total, if self.total == 1 { "" } else { "s" })
    }

    /// The same counts for a manager: "Live", "Partly live: 3 of 5 parts", "Tested, waiting to go live".
    pub fn headline(&self) -> String {
        if self.total > 0 && self.live == self.total {
            return format!("Live: all {} part{}", self.total, if self.total == 1 { "" } else { "s" });
        }
        if self.live > 0 {
            let mut s = format!("Partly live: {} of {} parts", self.live, self.total);
            if self.tested > 0 {
                s.push_str(&format!(", {} more tested and waiting to go live", self.tested));
            }
            return s;
        }
        if self.total > 0 && self.tested == self.total {
            return "Tested, waiting to go live".into();
        }
        match (self.tested, self.started) {
            (0, 0) => "Not started".into(),
            (0, n) => format!("Being built: {n} of {} parts under way, none live yet", self.total),
            (t, n) => format!("Being built: {t} of {} parts tested, {n} more under way, none live yet", self.total),
        }
    }

    /// Where the work stands for a shared board: all live is in prod, partly live is still in progress, all tested
    /// (none live) waits to ship; otherwise the item's own stage (an epic built on its own before any PR is in
    /// progress, never back to planned), and a shipped stage with parts left is in progress.
    pub fn board_stage(&self, stage: Stage) -> Stage {
        if self.total == 0 || stage == Stage::Cancelled {
            return stage;
        }
        if self.live == self.total {
            Stage::InProd
        } else if self.live > 0 {
            Stage::Building
        } else if self.tested == self.total {
            Stage::QaVerified
        } else if stage.is_shipped() {
            Stage::Building
        } else {
            stage
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Standing {
    pub stage: Stage,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub paused: bool,
    /// In prod on a QA repo with no passing QA verification after its last merge.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unverified: bool,
    /// Its parts, for an item with children; None for one with none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parts: Option<Parts>,
}

impl Standing {
    /// Nothing is left on it: shipped and verified, or cancelled.
    pub fn finished(&self) -> bool {
        self.stage.is_terminal() && !self.unverified
    }

    /// "in prod, QA unverified · 50% · 1 of 2 parts live", "building, paused".
    pub fn label(&self) -> String {
        let mut s = self.stage.words();
        if self.paused {
            s.push_str(", paused");
        }
        if self.unverified {
            s.push_str(", QA unverified");
        }
        if let Some(p) = &self.parts {
            s.push_str(&format!(" · {}", p.words()));
        }
        s
    }
}

/// A stage in words a manager reads, the same on the Jira card and in the report: "Not started", "Being built",
/// "Tested, waiting to go live", "Live since Tue 24 Nov", "Dropped".
pub fn plain_words(stage: Stage, since: Option<Ts>) -> String {
    match stage {
        Stage::Planned => "Not started".into(),
        Stage::QaVerified => "Tested, waiting to go live".into(),
        Stage::InProd => match since {
            Some(t) => format!("Live since {}", super::report::working_date(t, 0.0)),
            None => "Live".into(),
        },
        Stage::Cancelled => "Dropped".into(),
        _ => "Being built".into(),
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

/// An item's parts: its children not cancelled, and its own work as one more part once it has a PR of its own (an
/// epic that shipped its core and planned follow-ups is partly live, never "0%"). A shipped item's children nobody
/// started are later work, not parts of it, as in `stage::rollup`. None for an item with no parts.
pub fn parts(r: &dyn Reader, cfg: &Config, now: Ts, w: &Work) -> Result<Option<Parts>> {
    let children = r.works(&WorkQuery { parent_id: Some(w.id.clone()), ..Default::default() })?;
    if children.iter().all(|c| c.stage == Stage::Cancelled) {
        return Ok(None);
    }
    let kids: Vec<Stage> = children
        .into_iter()
        .map(|c| c.stage)
        .filter(|s| *s != Stage::Cancelled && !(w.stage.is_shipped() && *s == Stage::Planned))
        .collect();
    let own = r.prs(&PrQuery { work_id: Some(w.id.clone()), ..Default::default() })?;
    let own = if own.iter().any(|p| p.state != PrState::Closed) {
        Some(crate::domain::project::own_stage(r, cfg, &w.id, now)?)
    } else {
        None
    };
    if kids.is_empty() && own.is_none() {
        return Ok(None);
    }
    Ok(Some(Parts::count(kids.into_iter().chain(own))))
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

pub fn of(r: &dyn Reader, cfg: &Config, now: Ts, w: &Work) -> Result<Standing> {
    Ok(Standing { parts: parts(r, cfg, now, w)?, ..plain(r, w)? })
}

/// The standing without its parts, for a reader without the config; `of` is the whole of it.
pub fn plain(r: &dyn Reader, w: &Work) -> Result<Standing> {
    Ok(Standing { stage: w.stage, paused: paused(r, w)?, unverified: unverified(r, w)?, parts: None })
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
    fn the_label_says_stage_pause_and_parts() {
        let parts = Some(Parts::count([Stage::InProd, Stage::Planned]));
        let s = Standing { stage: Stage::InProd, unverified: true, parts, ..Default::default() };
        assert_eq!(s.label(), "in prod, QA unverified · 50% · 1 of 2 parts live");
        let p = Standing { stage: Stage::Building, paused: true, ..Default::default() };
        assert_eq!(p.label(), "building, paused");
    }

    /// CER-503: one measure, said three ways from the same counts, and the board column it puts a card in.
    #[test]
    fn parts_are_live_tested_started_or_planned() {
        use Stage::*;
        let p = Parts::count([InProd, QaVerified, OnQa, Planned, Cancelled]);
        assert_eq!(p, Parts { live: 1, tested: 1, started: 1, total: 4 });
        assert_eq!(p.words(), "25% · 1 of 4 parts live");
        assert_eq!(Parts::count([InProd, InProd, Planned]).pct(), 66, "rounded down, never ahead of the facts");
        assert_eq!(p.headline(), "Partly live: 1 of 4 parts, 1 more tested and waiting to go live");
        assert_eq!(p.board_stage(Building), Building, "partly live is in progress");
        assert_eq!(Parts::count([Planned, Planned]).board_stage(Building), Building, "an epic built before its PR");
        let all = Parts::count([InProd, InProd]);
        assert_eq!((all.headline().as_str(), all.board_stage(QaVerified)), ("Live: all 2 parts", InProd));
        let tested = Parts::count([QaVerified, QaVerified]);
        assert_eq!((tested.headline().as_str(), tested.board_stage(QaVerified)), ("Tested, waiting to go live", QaVerified));
        let follow_up = Parts::count([QaVerified, Planned]);
        assert_eq!(follow_up.board_stage(QaVerified), Building, "a planned part isn't ready to ship");
        assert_eq!(Parts::count([Planned, Planned]).board_stage(Planned), Planned);
        assert_eq!(Parts::count([Planned]).headline(), "Not started");
        assert_eq!(Parts::count([OnQa, Planned]).headline(), "Being built: 1 of 2 parts under way, none live yet");
        assert_eq!(Parts::default().pct(), 0);
    }
}
