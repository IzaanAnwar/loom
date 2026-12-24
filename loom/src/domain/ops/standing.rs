//! Where an item stands, the one reading every surface prints: its derived stage (never the coarse state, which
//! keeps an unverified prod item in review), paused when nobody builds it and its newest note says so, for a
//! parent its parts: how many are live in prod (the one progress measure of an epic), what it and its
//! parts wait on, and the proof matrix's ✗ that the stage claims past (any ✗ wins the headline).

use serde::{Deserialize, Serialize};

use super::proof::{CellKey, Mark, Matrix};
use crate::clock::Ts;
use crate::config::Config;
use crate::domain::mask::for_export;
use crate::domain::model::*;
use crate::error::Result;
use crate::store::{PrQuery, Reader, RunQuery, WorkQuery};

/// An epic's progress, the one measure the board, `today`, the report, `work show`, the progress rows and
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

    /// Where the work stands for a shared board: all live is in prod; a part under way is in progress; otherwise
    /// nothing is being worked on, so a tested part waits to ship and the rest is planned, however much is live
    /// already ("In Progress" only while someone works on it).
    pub fn board_stage(&self, stage: Stage) -> Stage {
        if self.total == 0 || stage == Stage::Cancelled {
            return stage;
        }
        if self.live == self.total {
            Stage::InProd
        } else if self.started > 0 {
            Stage::Building
        } else if self.tested > 0 {
            Stage::QaVerified
        } else {
            Stage::Planned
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
    /// What it and its open parts wait on (`waits`); empty is nothing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waits: Vec<String>,
    /// The proof matrix's ✗ rows its stage claims past (`with_matrix`), by label; read only where the matrix is.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failing: Vec<String>,
}

impl Standing {
    /// Nothing is left on it: shipped and verified, or cancelled.
    pub fn finished(&self) -> bool {
        self.stage.is_terminal() && !self.unverified
    }

    /// The headline without the parts: "in prod, QA unverified · ✗ CI green on head", "building, paused".
    pub fn verdict(&self) -> String {
        let mut s = self.stage.words();
        if self.paused {
            s.push_str(", paused");
        }
        if self.unverified {
            s.push_str(", QA unverified");
        }
        if !self.failing.is_empty() {
            s.push_str(&format!(" · ✗ {}", self.failing.join(", ✗ ")));
        }
        s
    }

    /// "in prod, QA unverified · 50% · 1 of 2 parts live", "building, paused".
    pub fn label(&self) -> String {
        let mut s = self.verdict();
        if let Some(p) = &self.parts {
            s.push_str(&format!(" · {}", p.words()));
        }
        s
    }

    /// Takes the matrix's ✗ rows the stage claims past: review and CI on the head from merged on, the QA deploy from
    /// on QA, QA verified, the deploy audit and the rollout order from QA verified. Before the merge only a red CI
    /// (`ci_red`) is a ✗: checks still running or a review not yet recorded is the next step, not a contradiction.
    pub fn with_matrix(&mut self, m: &Matrix, ci_red: bool) {
        let claimed = |k: CellKey| match k {
            CellKey::Review => self.stage >= Stage::Merged,
            CellKey::Ci => self.stage >= Stage::Merged || ci_red,
            CellKey::QaDeploy => self.stage >= Stage::OnQa,
            CellKey::QaVerified | CellKey::DeployAudit | CellKey::Rollout => self.stage >= Stage::QaVerified,
        };
        self.failing =
            m.cells.iter().filter(|c| c.mark == Mark::No && claimed(c.key)).map(|c| c.label.clone()).collect();
    }
}

/// A text that says the item is QA verified while the matrix has no QA verification (D-617 said "QA
/// verified" above "✗ QA verified"): the note every surface puts beside it.
pub fn contradicts(m: &Matrix, text: &str) -> Option<&'static str> {
    let unverified = m.cells.iter().any(|c| c.key == CellKey::QaVerified && c.mark == Mark::No);
    (unverified && claims_qa_verified(text)).then_some("says QA verified; the proof matrix has no QA verification")
}

/// The text states "QA verified" as a fact: not "not QA verified", "once QA verified", "until QA verified".
fn claims_qa_verified(text: &str) -> bool {
    const NOT_A_CLAIM: [&str; 12] =
        ["not", "once", "until", "before", "after", "when", "if", "no", "be", "needs", "awaiting", "unless"];
    let lower = text.to_lowercase();
    lower.match_indices("qa verified").any(|(at, _)| {
        let before = lower[..at].split(|c: char| !c.is_alphanumeric()).rfind(|w| !w.is_empty()).unwrap_or("");
        !NOT_A_CLAIM.contains(&before)
    })
}

/// Who a blocked line is written for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Audience {
    /// The CLI and agents: the owner in the third person, notes as written.
    Agents,
    /// The owner in the apps: his sign-off is his, and no code marks or loom commands.
    Owner,
}

/// What blocks an item that hasn't shipped, the words every surface prints: `waits on "<title>" (ITEM-n), held by
/// <who>`, "waits on the owner's merge sign-off", "blocked: <note>".
pub fn blocked_why(r: &dyn Reader, cfg: &Config, now: Ts, w: &Work) -> Result<Option<String>> {
    blocked_words(r, cfg, now, w, Audience::Agents)
}

/// `blocked_why`, written for `to`.
pub fn blocked_words(r: &dyn Reader, cfg: &Config, now: Ts, w: &Work, to: Audience) -> Result<Option<String>> {
    if !w.blocked || w.stage.is_shipped() || w.stage == Stage::Cancelled {
        return Ok(None);
    }
    let mut out: Vec<String> = Vec::new();
    for b in &w.blocked_reasons {
        let line = match b {
            BlockReason::Dep { work_id, .. } | BlockReason::After { work_id, .. } => {
                let title = r.work(work_id)?.map_or_else(|| work_id.clone(), |o| for_export(&o.title));
                let title = if to == Audience::Owner { title.replace('`', "") } else { title };
                let who =
                    super::load::holder(r, cfg, now, work_id)?.map(|n| format!(", held by {n}")).unwrap_or_default();
                format!("waits on \"{}\" ({work_id}){who}", super::epic_rows::short_title(&title, 40))
            }
            BlockReason::Gate { gate_for, .. } => match to {
                Audience::Agents => format!("waits on the owner's {} sign-off", gate_for.as_str()),
                Audience::Owner => format!("waits on your {} sign-off", gate_for.as_str()),
            },
            BlockReason::Note { text } => {
                let text = for_export(text);
                if to == Audience::Owner && names_code(&text) {
                    NOTE_FOR_OWNER.to_string()
                } else {
                    format!("blocked: {text}")
                }
            }
        };
        // Two gates of one PR are one wait, said once.
        if !out.contains(&line) {
            out.push(line);
        }
    }
    Ok(Some(if out.is_empty() { "blocked by something not recorded".into() } else { out.join("; ") }))
}

/// What the owner reads for a block note written for agents.
pub const NOTE_FOR_OWNER: &str = "blocked by a note on the item";

/// Text with a code mark or a loom command in it (`loom release …`), which the owner's words leave out.
fn names_code(text: &str) -> bool {
    let command = text.match_indices("loom ").any(|(i, m)| {
        let starts_word = text[..i].chars().next_back().is_none_or(|c| !c.is_alphanumeric());
        starts_word && text[i + m.len()..].starts_with(|c: char| c.is_ascii_lowercase())
    });
    text.contains('`') || command
}

/// What the item waits on, its own blocker first, then each open part's: `sub-item "X" blocked: …`, and
/// `GROUPED` or more parts with the same blocker as one line where the first of them stands (`grouped_waits`). The
/// item page's Facts, the progress row and `work show` read it, so none says "waits on nothing" beside a blocked part.
pub fn waits(r: &dyn Reader, cfg: &Config, now: Ts, w: &Work) -> Result<Vec<String>> {
    let mut out: Vec<String> = blocked_why(r, cfg, now, w)?.into_iter().collect();
    let mut parts = Vec::new();
    for k in r.works(&WorkQuery { parent_id: Some(w.id.clone()), ..Default::default() })? {
        if let Some(why) = blocked_why(r, cfg, now, &k)? {
            parts.push((k, why));
        }
    }
    out.extend(grouped_waits(&parts));
    Ok(out)
}

/// Parts that wait on the same thing this often are said once.
const GROUPED: usize = 3;
/// The ids a grouped line names before "and N more".
const GROUP_IDS: usize = 5;

/// One line per blocked part, in order, except that `GROUPED` or more with the same blocker are one line where the
/// first of them stands: `17 sub-items (… and 12 more) waits on "X", held by Kaze`.
pub fn grouped_waits(parts: &[(Work, String)]) -> Vec<String> {
    let mut out = Vec::new();
    let mut said: Vec<&str> = Vec::new();
    for (k, why) in parts {
        let same: Vec<&Work> = parts.iter().filter(|(_, w)| w == why).map(|(p, _)| p).collect();
        if same.len() < GROUPED {
            out.push(part_waits(k, why));
        } else if !said.contains(&why.as_str()) {
            said.push(why);
            let ids: Vec<&str> = same.iter().take(GROUP_IDS).map(|p| p.id.as_str()).collect();
            let mut list = ids.join(", ");
            let more = same.len().saturating_sub(GROUP_IDS);
            if more > 0 {
                list.push_str(&format!(" and {more} more"));
            }
            out.push(format!("{} sub-items ({list}) {why}", same.len()));
        }
    }
    out
}

/// A part's blocker as the parent says it: `sub-item "Expose the counter" blocked: …`.
pub fn part_waits(part: &Work, why: &str) -> String {
    format!("sub-item \"{}\" ({}) {why}", super::epic_rows::short_title(&for_export(&part.title), 40), part.id)
}

/// Where the work is in a manager's words, the same on every surface: an epic by its parts ("Partly live", "Tested,
/// waiting to go live", "Being built"), anything else by its stage (`plain_words`).
pub fn headline(stage: Stage, since: Option<Ts>, parts: Option<&Parts>) -> String {
    match parts.filter(|p| p.total > 0) {
        Some(p) if p.live > 0 && p.live < p.total => "Partly live".into(),
        Some(p) => plain_words(p.board_stage(stage), since.filter(|_| p.live == p.total)),
        None => plain_words(stage, since),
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

/// The text says paused within its first few words ("PAUSED 2026-11-07", "ITEM-9 paused: …").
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
    let mut kids = Vec::new();
    for c in children {
        // A paused part is not under way: it counts as planned.
        let s = if paused(r, &c)? { Stage::Planned } else { c.stage };
        if s != Stage::Cancelled && !(w.stage.is_shipped() && s == Stage::Planned) {
            kids.push(s);
        }
    }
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

/// The stage a shared board (Jira) shows: an epic by its parts (`board_stage`), a paused item as planned, anything
/// else by its stage. "In Progress" there means someone is working on it.
pub fn shown_stage(r: &dyn Reader, cfg: &Config, now: Ts, w: &Work) -> Result<Stage> {
    let own_run = w.exec_summary.counts.keys().any(|s| s.is_live());
    Ok(match parts(r, cfg, now, w)? {
        Some(p) if own_run && matches!(p.board_stage(w.stage), Stage::Planned | Stage::QaVerified) => Stage::Building,
        Some(p) => p.board_stage(w.stage),
        None if paused(r, w)? => Stage::Planned,
        None => w.stage,
    })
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
    let mut s = Standing { parts: parts(r, cfg, now, w)?, waits: waits(r, cfg, now, w)?, ..plain(r, w)? };
    s.paused = s.paused || quiet_building(r, now, w)?;
    Ok(s)
}

/// No fake "Building". An item building with no live run and no fact for this long reads as paused.
pub const QUIET_BUILDING_SECS: i64 = 48 * 3600;

/// Building, nothing running on it, and no fact on it for `QUIET_BUILDING_SECS` (ITEM-361 read "building" for 246h).
pub fn quiet_building(r: &dyn Reader, now: Ts, w: &Work) -> Result<bool> {
    if !building_idle(w) {
        return Ok(false);
    }
    Ok(quiet_since(now, w, super::truth::last_fact(r, &w.id)?))
}

/// `quiet_building` with the item's last fact already read (`truth::last_fact`): the board reads it once per card.
pub fn quiet_since(now: Ts, w: &Work, last_fact: Option<Ts>) -> bool {
    building_idle(w) && last_fact.is_some_and(|t| now.secs_since(t) >= QUIET_BUILDING_SECS)
}

/// Building with nothing running or queued on it.
fn building_idle(w: &Work) -> bool {
    w.stage == Stage::Building && !w.exec_summary.counts.keys().any(|s| s.is_live() || *s == ExecState::Queued)
}

/// The standing without its parts and waits, for a reader without the config; `of` is the whole of it.
pub fn plain(r: &dyn Reader, w: &Work) -> Result<Standing> {
    Ok(Standing { stage: w.stage, paused: paused(r, w)?, unverified: unverified(r, w)?, ..Default::default() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paused_is_read_from_the_first_words() {
        assert!(says_paused("PAUSED 2026-11-07 on owner instruction"));
        assert!(says_paused("ITEM-201 paused 2026-11-07 (coordinator)"));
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

    fn matrix(cells: &[(CellKey, Mark)]) -> Matrix {
        let cells = cells
            .iter()
            .map(|(key, mark)| super::super::proof::Cell {
                key: *key,
                label: format!("{key:?}"),
                mark: *mark,
                text: String::new(),
                links: Vec::new(),
            })
            .collect();
        Matrix { work_id: "ENG-1".into(), cells, deps: Vec::new(), council: Vec::new(), ready: false }
    }

    /// Any ✗ the stage claims past wins the headline; a row the stage hasn't reached is its next step.
    #[test]
    fn a_cross_the_stage_claims_past_leads_the_verdict() {
        let m = matrix(&[(CellKey::Ci, Mark::No), (CellKey::QaVerified, Mark::No), (CellKey::Review, Mark::Yes)]);
        let mut verified = Standing { stage: Stage::QaVerified, ..Default::default() };
        verified.with_matrix(&m, false);
        assert_eq!(verified.verdict(), "qa verified · ✗ Ci, ✗ QaVerified");
        let pending = matrix(&[(CellKey::Ci, Mark::No), (CellKey::Review, Mark::No), (CellKey::QaVerified, Mark::No)]);
        let mut in_pr = Standing { stage: Stage::InPr, ..Default::default() };
        in_pr.with_matrix(&pending, false);
        assert!(in_pr.failing.is_empty(), "checks running and no review yet are next steps: {:?}", in_pr.failing);
        in_pr.with_matrix(&pending, true);
        assert_eq!(in_pr.failing, vec!["Ci".to_string()], "a red CI is a ✗ before the merge too");
        assert!(contradicts(&m, "#610 is on QA and QA verified").is_some());
        assert!(contradicts(&m, "#610 is on QA").is_none());
        assert!(contradicts(&m, "#611 is not QA verified yet").is_none());
        assert!(contradicts(&m, "ship it once QA verified").is_none());
        assert!(contradicts(&m, "#610 is QA verified; #611 is not QA verified").is_some());
        assert!(contradicts(&matrix(&[(CellKey::QaVerified, Mark::Yes)]), "QA verified").is_none());
    }

    /// The manager's words come from the parts and the stage together, never one without the other.
    #[test]
    fn the_headline_reads_the_parts_with_the_stage() {
        use Stage::*;
        assert_eq!(headline(QaVerified, None, None), "Tested, waiting to go live");
        assert_eq!(
            headline(QaVerified, None, Some(&Parts::count([QaVerified, Planned]))),
            "Tested, waiting to go live"
        );
        assert_eq!(headline(InProd, None, Some(&Parts::count([InProd, Planned]))), "Partly live");
        assert_eq!(headline(Planned, None, Some(&Parts::count([OnQa, Planned]))), "Being built", "a started part");
        assert_eq!(headline(Planned, None, Some(&Parts::count([Planned]))), "Not started");
    }

    /// One measure, said three ways from the same counts, and the board column it puts a card in.
    #[test]
    fn parts_are_live_tested_started_or_planned() {
        use Stage::*;
        let p = Parts::count([InProd, QaVerified, OnQa, Planned, Cancelled]);
        assert_eq!(p, Parts { live: 1, tested: 1, started: 1, total: 4 });
        assert_eq!(p.words(), "25% · 1 of 4 parts live");
        assert_eq!(Parts::count([InProd, InProd, Planned]).pct(), 66, "rounded down, never ahead of the facts");
        assert_eq!(p.headline(), "Partly live: 1 of 4 parts, 1 more tested and waiting to go live");
        assert_eq!(p.board_stage(Building), Building, "a part under way is in progress");
        assert_eq!(
            Parts::count([InProd, Planned]).board_stage(Building),
            Planned,
            "nothing under way is not in progress"
        );
        assert_eq!(Parts::count([InProd, QaVerified, Planned]).board_stage(Building), QaVerified);
        let all = Parts::count([InProd, InProd]);
        assert_eq!((all.headline().as_str(), all.board_stage(QaVerified)), ("Live: all 2 parts", InProd));
        let tested = Parts::count([QaVerified, QaVerified]);
        assert_eq!(
            (tested.headline().as_str(), tested.board_stage(QaVerified)),
            ("Tested, waiting to go live", QaVerified)
        );
        let follow_up = Parts::count([QaVerified, Planned]);
        assert_eq!(
            follow_up.board_stage(QaVerified),
            QaVerified,
            "the tested part waits to ship; nobody builds the rest"
        );
        assert_eq!(Parts::count([Planned, Planned]).board_stage(Planned), Planned);
        assert_eq!(Parts::count([Planned]).headline(), "Not started");
        assert_eq!(Parts::count([OnQa, Planned]).headline(), "Being built: 1 of 2 parts under way, none live yet");
        assert_eq!(Parts::default().pct(), 0);
    }
}
