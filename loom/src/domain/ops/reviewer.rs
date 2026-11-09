//! Measuring the reviewer (CER-222). loom never runs a reviewer: it hands out the eval sets (escaped code defects
//! with the PR that caused them and their fix; merged PRs with no defect for 30 days), stores a reported run's
//! scores as `review_eval` evidence, and shows review quality on the progress page from its own facts: review
//! evidence per PR, findings, escaped defects, reverts and the owner's decisions.

use std::collections::BTreeMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::council::named_prs;
use super::{Ctx, need_work, proof};
use crate::clock::Ts;
use crate::config::Config;
use crate::domain::input::EvidenceAdd;
use crate::domain::model::*;
use crate::error::{Error, Result};
use crate::kpi::insights::is_promotion;
use crate::store::{DecisionQuery, MistakeQuery, PrQuery, Reader, Tx};

/// A merged PR with no code defect traced to it for this long is a clean case.
pub const CLEAN_AFTER: Duration = Duration::from_secs(30 * 86_400);
/// The newest this many cases of each set.
pub const SET_MAX: usize = 200;
/// Items shown by owner time.
const OWNER_ITEMS: usize = 8;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EscapedCase {
    pub mistake_id: String,
    pub pr: String,
    pub label: String,
    /// The head the PR merged at: the diff a reviewer should have flagged.
    pub head: Option<String>,
    pub base: Option<String>,
    pub fix: String,
    pub files: Vec<String>,
    pub class_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CleanCase {
    pub pr: String,
    pub label: String,
    pub head: Option<String>,
    pub base: Option<String>,
    pub merged_at: Ts,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EvalSets {
    pub at: Ts,
    /// Escaped code defects with the PR that caused them and a fix: the reviewer should flag each.
    pub escaped: Vec<EscapedCase>,
    /// Merged PRs with no defect traced to them for 30 days: a blocker here is a false alarm.
    pub clean: Vec<CleanCase>,
}

pub fn eval_sets(r: &dyn Reader, cfg: &Config, now: Ts) -> Result<EvalSets> {
    let defects = r.mistakes(&MistakeQuery { kinds: vec![MistakeKind::CodeDefect], ..Default::default() })?;
    let caused: Vec<String> =
        defects.iter().filter_map(|m| m.caused_by.as_deref()).filter_map(|c| proof::pr_url(cfg, c)).collect();
    let mut escaped = Vec::new();
    for m in defects.iter().filter(|m| m.outcome == Outcome::Escaped) {
        let (Some(url), Some(fix)) = (m.caused_by.as_deref().and_then(|c| proof::pr_url(cfg, c)), m.fix_ref.clone())
        else {
            continue;
        };
        let pr = r.pr(&url)?;
        escaped.push(EscapedCase {
            mistake_id: m.id.clone(),
            label: pr.as_ref().map(|p| proof::label(cfg, p)).unwrap_or_else(|| url.clone()),
            head: pr.as_ref().and_then(|p| p.head_sha.clone()),
            base: pr.as_ref().and_then(|p| p.base.clone()),
            pr: url,
            fix,
            files: m.files.clone(),
            class_id: m.class_id.clone(),
        });
        if escaped.len() == SET_MAX {
            break;
        }
    }
    let cutoff = now.minus(CLEAN_AFTER);
    let mut clean: Vec<CleanCase> = r
        .prs(&PrQuery { states: vec![PrState::Merged], ..Default::default() })?
        .into_iter()
        .filter(|p| !is_promotion(p) && !is_revert(p) && !caused.contains(&p.url))
        .filter_map(|p| {
            let merged_at = p.merged_at.filter(|m| *m <= cutoff)?;
            Some(CleanCase {
                label: proof::label(cfg, &p),
                head: p.head_sha.clone(),
                base: p.base.clone(),
                pr: p.url,
                merged_at,
            })
        })
        .collect();
    clean.sort_by_key(|c| std::cmp::Reverse(c.merged_at));
    clean.truncate(SET_MAX);
    Ok(EvalSets { at: now, escaped, clean })
}

/// GitHub's revert button titles the PR `Revert "…"`.
pub fn is_revert(p: &Pr) -> bool {
    p.title.as_deref().is_some_and(|t| t.starts_with("Revert "))
}

/// One reported reviewer run over the eval sets.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Score {
    /// The reviewer: model, skill version, or both.
    pub reviewer: String,
    pub escaped_caught: u32,
    pub escaped: u32,
    pub clean_flagged: u32,
    pub clean: u32,
    pub tokens: Option<u64>,
}

impl Score {
    fn body(&self) -> String {
        let mut b = format!(
            "Reviewer: {}\nEscaped caught: {} of {}\nClean flagged: {} of {}\n",
            self.reviewer, self.escaped_caught, self.escaped, self.clean_flagged, self.clean
        );
        if let Some(t) = self.tokens {
            b.push_str(&format!("Tokens: {t}\n"));
        }
        b
    }

    pub fn parse(body: &str) -> Option<Score> {
        let field = |name: &str| body.lines().find_map(|l| l.strip_prefix(name)).map(str::trim);
        let pair = |name: &str| -> Option<(u32, u32)> {
            let (a, b) = field(name)?.split_once(" of ")?;
            Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
        };
        let (escaped_caught, escaped) = pair("Escaped caught:")?;
        let (clean_flagged, clean) = pair("Clean flagged:")?;
        Some(Score {
            reviewer: field("Reviewer:")?.to_string(),
            escaped_caught,
            escaped,
            clean_flagged,
            clean,
            tokens: field("Tokens:").and_then(|t| t.parse().ok()),
        })
    }
}

/// Records a reported run's scores as `review_eval` evidence on `work_id` (the item for the skill, REVIEW.md or
/// model change that was scored).
pub fn record(tx: &mut dyn Tx, ctx: &Ctx, work_id: &str, s: &Score, reference: Option<&str>) -> Result<Evidence> {
    need_work(tx, work_id)?;
    if s.reviewer.trim().is_empty() || s.reviewer.contains('\n') || s.reviewer.len() > 120 {
        return Err(Error::usage("--reviewer names the model or skill version, on one line"));
    }
    if s.escaped_caught > s.escaped || s.clean_flagged > s.clean || s.escaped + s.clean == 0 {
        return Err(Error::usage("scores are N of M with N <= M, over a set that isn't empty"));
    }
    let input = EvidenceAdd {
        work_id: work_id.to_string(),
        kind: EvidenceKind::ReviewEval,
        proof_n: None,
        revision: None,
        reference: reference.map(str::to_string),
        body_md: s.body(),
        ok: true,
        flags: vec![],
    };
    super::evidence::add(tx, ctx, &input)
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReviewWeek {
    pub start: Ts,
    /// Merged PRs with loom review evidence, and those of them that passed their first review.
    pub reviewed: u32,
    pub first_pass: u32,
    /// The median review rounds of those PRs.
    pub rounds_median: Option<f64>,
    /// Merged PRs with no review evidence at all.
    pub unreviewed: u32,
    /// Escaped code defects found that week, and reverts merged.
    pub escaped: u32,
    pub reverts: u32,
    /// Decisions asked of the owner, and the median hours they waited for an answer.
    pub decisions: u32,
    pub wait_median_h: Option<f64>,
    /// The median review tokens per merged PR, over PRs whose findings report them.
    pub tokens_median: Option<f64>,
    pub tokens_prs: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OwnerItem {
    pub id: String,
    pub title: String,
    pub decisions: u32,
    /// Hours its decisions waited on the owner: answered ones until the answer, open ones until now.
    pub wait_h: f64,
    pub open: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EvalRow {
    pub evidence_id: String,
    pub work_id: String,
    pub at: Ts,
    #[serde(flatten)]
    pub score: Score,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReviewFlow {
    pub weeks: Vec<ReviewWeek>,
    /// The items that took the most owner time in the window.
    pub owner: Vec<OwnerItem>,
    /// Reported reviewer runs, newest first.
    pub evals: Vec<EvalRow>,
}

fn median(mut v: Vec<f64>) -> Option<f64> {
    if v.is_empty() {
        return None;
    }
    v.sort_by(|a, b| a.total_cmp(b));
    let m = v.len() / 2;
    let x = if v.len() % 2 == 1 { v[m] } else { (v[m - 1] + v[m]) / 2.0 };
    Some((x * 10.0).round() / 10.0)
}

fn hours(from: Ts, to: Ts) -> f64 {
    to.secs_since(from).max(0) as f64 / 3600.0
}

/// The review evidence about `pr` among its items' evidence: a ref naming it, or no PR named and a revision at its
/// head. Oldest first.
fn reviews_of<'a>(cfg: &Config, pr: &Pr, evidence: &'a [Evidence]) -> Vec<&'a Evidence> {
    evidence
        .iter()
        .filter(|e| e.kind == EvidenceKind::Review)
        .filter(|e| {
            let named = named_prs(cfg, e);
            if named.is_empty() {
                pr.head_sha.as_deref().zip(e.revision.as_deref()).is_some_and(|(h, r)| super::gate::same_sha(h, r))
            } else {
                named.contains(&pr.url)
            }
        })
        .collect()
}

/// The progress page's review section over the week `starts` (Monday 00:00 UTC each).
pub fn flow(r: &dyn Reader, cfg: &Config, now: Ts, starts: &[Ts], merged: &[Pr]) -> Result<ReviewFlow> {
    let slot = |t: Ts| starts.iter().rposition(|s| *s <= t);
    let mut weeks: Vec<ReviewWeek> = starts
        .iter()
        .map(|s| ReviewWeek {
            start: *s,
            reviewed: 0,
            first_pass: 0,
            rounds_median: None,
            unreviewed: 0,
            escaped: 0,
            reverts: 0,
            decisions: 0,
            wait_median_h: None,
            tokens_median: None,
            tokens_prs: 0,
        })
        .collect();
    let mut evidence: BTreeMap<String, Vec<Evidence>> = BTreeMap::new();
    let mut rounds: Vec<Vec<f64>> = vec![Vec::new(); starts.len()];
    let mut tokens_by_pr: BTreeMap<String, u64> = BTreeMap::new();
    let mut seen: BTreeMap<(String, String, String), i64> = BTreeMap::new();
    for f in r.findings(None)? {
        let Some(t) = f.tokens.filter(|t| *t > 0) else { continue };
        let key = (f.pr_url.clone(), f.head.clone().unwrap_or_default(), f.reviewer.clone().unwrap_or_default());
        let e = seen.entry(key).or_insert(0);
        *e = (*e).max(t);
    }
    for ((pr, _, _), t) in seen {
        *tokens_by_pr.entry(pr).or_default() += t as u64;
    }
    let mut tokens: Vec<Vec<f64>> = vec![Vec::new(); starts.len()];
    for p in merged {
        let Some(i) = p.merged_at.and_then(slot) else { continue };
        if is_revert(p) {
            weeks[i].reverts += 1;
        }
        let mut mine: Vec<Evidence> = Vec::new();
        for w in p.work_id.iter().chain(&p.also_work) {
            if !evidence.contains_key(w) {
                evidence.insert(w.clone(), r.evidence(w)?);
            }
            mine.extend(evidence[w].iter().cloned());
        }
        mine.sort_by_key(|e| e.created_at);
        let reviews = reviews_of(cfg, p, &mine);
        match reviews.first() {
            None => weeks[i].unreviewed += 1,
            Some(first) => {
                weeks[i].reviewed += 1;
                weeks[i].first_pass += u32::from(first.ok && reviews.len() == 1);
                rounds[i].push(reviews.len() as f64);
            }
        }
        if let Some(t) = tokens_by_pr.get(&p.url) {
            tokens[i].push(*t as f64);
        }
    }
    let since = starts.first().copied().unwrap_or(now);
    let q = MistakeQuery { kinds: vec![MistakeKind::CodeDefect], since: Some(since), ..Default::default() };
    for m in r.mistakes(&q)?.into_iter().filter(|m| m.outcome == Outcome::Escaped) {
        if let Some(i) = slot(m.at) {
            weeks[i].escaped += 1;
        }
    }
    let mut waits: Vec<Vec<f64>> = vec![Vec::new(); starts.len()];
    let mut owner: BTreeMap<String, OwnerItem> = BTreeMap::new();
    for d in r.decisions(&DecisionQuery::default())?.into_iter().filter(|d| d.opened_at >= since) {
        let Some(i) = slot(d.opened_at) else { continue };
        weeks[i].decisions += 1;
        let done = d.answered_at.or(d.closed_at);
        let wait = hours(d.opened_at, done.unwrap_or(now));
        if done.is_some() {
            waits[i].push(wait);
        }
        if let Some(w) = d.work_id.as_deref() {
            let row = owner.entry(w.to_string()).or_insert_with(|| OwnerItem {
                id: w.to_string(),
                title: String::new(),
                decisions: 0,
                wait_h: 0.0,
                open: 0,
            });
            row.decisions += 1;
            row.wait_h += wait;
            row.open += u32::from(done.is_none());
        }
    }
    for (i, w) in weeks.iter_mut().enumerate() {
        w.rounds_median = median(std::mem::take(&mut rounds[i]));
        w.wait_median_h = median(std::mem::take(&mut waits[i]));
        w.tokens_prs = tokens[i].len() as u32;
        w.tokens_median = median(std::mem::take(&mut tokens[i]));
    }
    let mut owner: Vec<OwnerItem> = owner.into_values().collect();
    owner.sort_by(|a, b| b.wait_h.total_cmp(&a.wait_h).then(a.id.cmp(&b.id)));
    owner.truncate(OWNER_ITEMS);
    for o in &mut owner {
        o.wait_h = (o.wait_h * 10.0).round() / 10.0;
        o.title = r.work(&o.id)?.map(|w| w.title).unwrap_or_default();
    }
    Ok(ReviewFlow { weeks, owner, evals: evals(r)? })
}

/// Every reported reviewer run, newest first.
pub fn evals(r: &dyn Reader) -> Result<Vec<EvalRow>> {
    let mut out: Vec<EvalRow> = r
        .evidence_of_kind(EvidenceKind::ReviewEval)?
        .into_iter()
        .filter_map(|e| {
            Some(EvalRow { score: Score::parse(&e.body_md)?, evidence_id: e.id, work_id: e.work_id, at: e.created_at })
        })
        .collect();
    out.sort_by_key(|e| std::cmp::Reverse(e.at));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_score_reads_back_from_its_body() {
        let s = Score {
            reviewer: "sol-2 · review-work 0.14".into(),
            escaped_caught: 3,
            escaped: 5,
            clean_flagged: 1,
            clean: 20,
            tokens: Some(412_000),
        };
        assert_eq!(Score::parse(&s.body()), Some(s.clone()));
        assert_eq!(Score::parse(&Score { tokens: None, ..s.clone() }.body()).unwrap().tokens, None);
        assert_eq!(Score::parse("Reviewer: x\nEscaped caught: 3\n"), None);
    }

    #[test]
    fn medians() {
        assert_eq!(median(vec![]), None);
        assert_eq!(median(vec![3.0, 1.0, 2.0]), Some(2.0));
        assert_eq!(median(vec![1.0, 2.0]), Some(1.5));
    }
}
