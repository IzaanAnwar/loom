//! What loom learns from its data (CER-201): the lines a session's brief and SessionStart show for its repos (open
//! classes, leaks, a guard missing its lever), per-area counts briefs quote, the review metrics, and the board's
//! Learning page. Reads only; the rules that write are in `mistake`, `finding` and `flake`.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::mistake::{self, ClassRow, Filter, Guard};
use crate::clock::Ts;
use crate::config::Config;
use crate::domain::model::*;
use crate::error::Result;
use crate::store::{MistakeQuery, Reader};

/// Lines a brief shows at most.
const LESSONS: usize = 4;
const TITLE: usize = 70;
/// The window per-area counts cover.
pub const AREA_WINDOW: std::time::Duration = std::time::Duration::from_secs(30 * 86_400);

fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        return s.to_string();
    }
    let mut out: String = s.chars().take(n.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn class_line(c: &ClassRow) -> String {
    let level = match c.class.level {
        EnforceLevel::None => "unenforced".to_string(),
        l => format!("{l} only"),
    };
    let item = c.class.work_id.as_deref().map(|w| format!(": {w} open")).unwrap_or_default();
    format!("{} {}, {} escaped, {} caught, {level}{item}", c.class.id, clip(&c.class.title, TITLE), c.escaped, c.caught)
}

/// The brief's lessons for `repos`: each leak first, then the open classes with mistakes, most escapes first, then
/// one guard missing its lever. At most `LESSONS` lines.
pub fn lessons(r: &dyn Reader, cfg: &Config, repos: &[String], now: Ts) -> Result<Vec<String>> {
    lines(r, cfg, repos, now, true)
}

/// `lessons` for a subagent: the leaks and classes, without the guard missing its lever, which only a session that
/// can build one and class it acts on.
pub fn subagent_lessons(r: &dyn Reader, cfg: &Config, repos: &[String], now: Ts) -> Result<Vec<String>> {
    lines(r, cfg, repos, now, false)
}

fn lines(r: &dyn Reader, cfg: &Config, repos: &[String], now: Ts, lever: bool) -> Result<Vec<String>> {
    let mine = |c: &ClassRow| c.class.repo.as_ref().is_none_or(|x| repos.contains(x));
    let rows: Vec<ClassRow> = mistake::classes(r, None, false)?.into_iter().filter(mine).collect();
    let mut out = Vec::new();
    for c in rows.iter().filter(|c| !c.leaks.is_empty() && c.class.status == ClassStatus::Open) {
        out.push(format!(
            "{} leaked ({}): {}; the next enforcement must be {} or stronger",
            c.class.id,
            c.leaks.join(", "),
            clip(&c.class.title, TITLE),
            c.class.min_level
        ));
    }
    for c in rows.iter().filter(|c| c.leaks.is_empty() && c.class.status == ClassStatus::Open && c.count > 0) {
        out.push(class_line(c));
    }
    if lever && let Some(g) = mistake::guards(r, cfg, &Filter::default(), now)?.into_iter().find(|g| g.missing_lever) {
        out.push(lever_line(&g));
    }
    out.truncate(LESSONS);
    Ok(out)
}

pub fn lever_line(g: &Guard) -> String {
    format!(
        "guard \"{}\" stopped {} calls in 7 days and no supported path is recorded: build the lever, then `loom mistake \
         class` its class",
        clip(&g.key, 80),
        g.recent
    )
}

/// One repo and area's last 30 days: what got through, what was caught, its open classes and flakes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AreaStat {
    pub repo: String,
    /// From the mistakes' work items (`-` for none).
    pub area: String,
    pub escaped: usize,
    pub caught: usize,
    pub open_classes: Vec<String>,
    pub leaks: usize,
    /// Open flakes in the repo.
    pub flakes: usize,
    /// The sentence a brief quotes.
    pub line: String,
}

/// Per repo and area, the repos with most escapes first. `repo` narrows to one repo.
pub fn areas(r: &dyn Reader, repo: Option<&str>, now: Ts) -> Result<Vec<AreaStat>> {
    let since = now.minus(AREA_WINDOW);
    let q = MistakeQuery {
        provenances: vec![Provenance::Observed, Provenance::Human],
        repo: repo.map(str::to_string),
        since: Some(since),
        ..Default::default()
    };
    let mut by: BTreeMap<(String, String), AreaStat> = BTreeMap::new();
    let mut work_areas: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let new = |repo: &str, area: &str| AreaStat {
        repo: repo.to_string(),
        area: area.to_string(),
        escaped: 0,
        caught: 0,
        open_classes: Vec::new(),
        leaks: 0,
        flakes: 0,
        line: String::new(),
    };
    for m in r.mistakes(&q)?.into_iter().filter(|m| m.outcome != Outcome::Prevented) {
        let Some(repo) = m.repo.clone() else { continue };
        let areas = match &m.work_id {
            Some(w) => {
                if !work_areas.contains_key(w) {
                    let a = r.work(w)?.map(|w| w.areas).unwrap_or_default();
                    work_areas.insert(w.clone(), a);
                }
                work_areas[w].clone()
            }
            None => Vec::new(),
        };
        let areas = if areas.is_empty() { vec!["-".to_string()] } else { areas };
        for area in areas {
            let s = by.entry((repo.clone(), area.clone())).or_insert_with(|| new(&repo, &area));
            match m.outcome {
                Outcome::Escaped => s.escaped += 1,
                _ => s.caught += 1,
            }
            s.leaks += usize::from(m.leak);
            if let Some(c) = &m.class_id
                && !s.open_classes.contains(c)
                && r.mistake_class(c)?.is_some_and(|c| c.status == ClassStatus::Open)
            {
                s.open_classes.push(c.clone());
            }
        }
    }
    let open_flakes: Vec<Flake> = r.flakes()?.into_iter().filter(|f| f.status != FlakeStatus::Fixed).collect();
    let repos: BTreeSet<String> = by.keys().map(|(r, _)| r.clone()).collect();
    for f in open_flakes.iter().filter(|f| repo.is_none_or(|x| x == f.repo)) {
        if !repos.contains(&f.repo) {
            by.entry((f.repo.clone(), "-".into())).or_insert_with(|| new(&f.repo, "-"));
        }
    }
    let mut out: Vec<AreaStat> = by.into_values().collect();
    for s in &mut out {
        s.flakes = open_flakes.iter().filter(|f| f.repo == s.repo).count();
        let place = if s.area == "-" { s.repo.clone() } else { format!("{}/{}", s.repo, s.area) };
        let mut parts = vec![format!("{} escaped, {} caught in 30 days", s.escaped, s.caught)];
        if !s.open_classes.is_empty() {
            parts.push(format!("open classes {}", s.open_classes.join(", ")));
        }
        if s.leaks > 0 {
            parts.push(format!("{} leaked", s.leaks));
        }
        if s.flakes > 0 {
            parts.push(format!("{} open flaky test(s) in the repo", s.flakes));
        }
        s.line = format!("{place}: {}", parts.join("; "));
    }
    out.sort_by(|a, b| b.escaped.cmp(&a.escaped).then(b.caught.cmp(&a.caught)).then(a.repo.cmp(&b.repo)));
    Ok(out)
}

/// Blockers per reviewer model and how many a rerun didn't reproduce.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReviewerRate {
    pub reviewer: String,
    /// Blockers settled by a rerun (fixed or unproven).
    pub blockers: usize,
    pub unproven: usize,
    /// unproven ÷ blockers; None before the first settled blocker.
    pub false_blocker_rate: Option<f64>,
}

/// An escaped code defect whose PR had a passing review on the head it merged at.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Missed {
    pub mistake_id: String,
    pub pr_url: String,
    pub head: Option<String>,
    pub review: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Reviews {
    pub findings: usize,
    /// Findings by severity, then by outcome (declined, intentional and didnt_matter are the noise).
    pub by_severity: Vec<mistake::Count>,
    pub by_outcome: Vec<mistake::Count>,
    /// Blockers and shoulds asked without a repro, stored as nits.
    pub downgraded: usize,
    pub by_reviewer: Vec<ReviewerRate>,
    /// Escaped code defects whose PR had a passing review on its head.
    pub missed: Vec<Missed>,
    /// Escaped code defects with a known PR, for the share `missed` is of.
    pub escaped_with_pr: usize,
}

pub fn reviews(r: &dyn Reader, cfg: &Config) -> Result<Reviews> {
    let findings = r.findings(None)?;
    let mut by: BTreeMap<String, ReviewerRate> = BTreeMap::new();
    for f in findings.iter().filter(|f| f.severity == FindingSeverity::Blocker) {
        if !matches!(f.outcome, FindingOutcome::Fixed | FindingOutcome::Unproven) {
            continue;
        }
        let who = f.reviewer.clone().unwrap_or_else(|| "unknown".into());
        let e = by.entry(who.clone()).or_insert(ReviewerRate {
            reviewer: who,
            blockers: 0,
            unproven: 0,
            false_blocker_rate: None,
        });
        e.blockers += 1;
        e.unproven += usize::from(f.outcome == FindingOutcome::Unproven);
    }
    let mut by_reviewer: Vec<ReviewerRate> = by.into_values().collect();
    for e in &mut by_reviewer {
        e.false_blocker_rate = Some(((e.unproven as f64 / e.blockers as f64) * 100.0).round() / 100.0);
    }
    let q = MistakeQuery { kinds: vec![MistakeKind::CodeDefect], ..Default::default() };
    let mut missed = Vec::new();
    let mut escaped_with_pr = 0;
    for m in r.mistakes(&q)?.into_iter().filter(|m| m.outcome == Outcome::Escaped) {
        let Some(url) = m.caused_by.as_deref().and_then(|c| super::proof::pr_url(cfg, c)) else { continue };
        let Some(pr) = r.pr(&url)? else { continue };
        escaped_with_pr += 1;
        let mut evidence = Vec::new();
        for w in pr.work_id.iter().chain(&pr.also_work) {
            evidence.extend(r.evidence(w)?);
        }
        let (passed, _, review) = super::council::review_on(r, cfg, &evidence, &pr, pr.head_sha.as_deref())?;
        if passed {
            missed.push(Missed { mistake_id: m.id, pr_url: url, head: pr.head_sha.clone(), review });
        }
    }
    let count = |keys: Vec<&str>| {
        let mut m: BTreeMap<&str, usize> = BTreeMap::new();
        keys.into_iter().for_each(|k| *m.entry(k).or_default() += 1);
        let mut v: Vec<mistake::Count> = m.into_iter().map(|(key, n)| mistake::Count { key: key.into(), n }).collect();
        v.sort_by(|a, b| b.n.cmp(&a.n).then(a.key.cmp(&b.key)));
        v
    };
    Ok(Reviews {
        by_severity: count(findings.iter().map(|f| f.severity.as_str()).collect()),
        by_outcome: count(findings.iter().map(|f| f.outcome.as_str()).collect()),
        findings: findings.len(),
        downgraded: findings.iter().filter(|f| f.asked != f.severity).count(),
        by_reviewer,
        missed,
        escaped_with_pr,
    })
}

/// One week of mistakes that weren't guard hits.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Week {
    /// Monday 00:00 UTC.
    pub start: Ts,
    pub escaped: usize,
    pub caught: usize,
}

/// One layer of the funnel: what it caught each week and its leaks. A layer no record was ever placed at shows as
/// missing, never as a clean zero.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LayerRow {
    pub id: String,
    pub name: String,
    /// Per week, as `Learning::weeks`.
    pub caught: Vec<usize>,
    /// Ever, not only in these weeks.
    pub total: usize,
    /// Records that should have been caught here (`should_catch_at`) and were caught later or not at all.
    pub leaks: Vec<String>,
    /// No record was ever placed at this layer: its results are missing.
    pub missing: bool,
}

/// Records no layer describes, per week (the owner noticed, say).
pub const UNPLACED: &str = "unplaced";

/// The funnel over every observed or human record that isn't a guard hit.
pub fn layers(r: &dyn Reader, cfg: &Config, starts: &[Ts]) -> Result<Vec<LayerRow>> {
    let defs = cfg.layers();
    let filter = Filter { limit: None, ..Default::default() };
    let ms = mistake::list(r, cfg, &filter)?;
    let index = |id: Option<&str>| id.and_then(|id| defs.iter().position(|l| l.id == id));
    let mut rows: Vec<LayerRow> = defs
        .iter()
        .map(|l| LayerRow {
            id: l.id.clone(),
            name: l.name.clone(),
            caught: vec![0; starts.len()],
            total: 0,
            leaks: Vec::new(),
            missing: true,
        })
        .collect();
    rows.push(LayerRow {
        id: UNPLACED.into(),
        name: "no layer".into(),
        caught: vec![0; starts.len()],
        total: 0,
        leaks: Vec::new(),
        missing: false,
    });
    let unplaced = rows.len() - 1;
    for m in &ms {
        let at = index(m.caught_at.as_deref());
        let row = &mut rows[at.unwrap_or(unplaced)];
        row.total += 1;
        row.missing = false;
        if let Some(w) = starts.iter().rposition(|s| *s <= m.at) {
            row.caught[w] += 1;
        }
        if let Some(should) = index(m.should_catch_at.as_deref())
            && at.is_none_or(|a| a > should)
        {
            rows[should].leaks.push(m.id.clone());
        }
    }
    Ok(rows)
}

/// The board's Learning page.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Learning {
    pub weeks: Vec<Week>,
    /// The layer funnel: per `[[layer]]`, earliest first.
    pub layers: Vec<LayerRow>,
    pub classes: Vec<ClassRow>,
    pub guards: Vec<Guard>,
    pub flakes: Vec<Flake>,
    pub reviews: Reviews,
    pub areas: Vec<AreaStat>,
}

pub fn page(r: &dyn Reader, cfg: &Config, now: Ts) -> Result<Learning> {
    let starts = super::progress::week_starts(now, super::progress::WEEKS);
    let q = MistakeQuery {
        provenances: vec![Provenance::Observed, Provenance::Human],
        since: starts.first().copied(),
        ..Default::default()
    };
    let mut weeks: Vec<Week> = starts.iter().map(|s| Week { start: *s, escaped: 0, caught: 0 }).collect();
    for m in r.mistakes(&q)? {
        let Some(w) = weeks.iter_mut().rev().find(|w| w.start <= m.at) else { continue };
        match m.outcome {
            Outcome::Escaped => w.escaped += 1,
            Outcome::CaughtBeforeMerge => w.caught += 1,
            Outcome::Prevented => {}
        }
    }
    let layers = layers(r, cfg, &starts)?;
    let mut flakes = r.flakes()?;
    flakes.sort_by(|a, b| a.status.cmp(&b.status).then(b.hits.len().cmp(&a.hits.len())));
    Ok(Learning {
        weeks,
        classes: mistake::classes(r, None, false)?,
        guards: mistake::guards(r, cfg, &Filter::default(), now)?,
        layers,
        flakes,
        reviews: reviews(r, cfg)?,
        areas: areas(r, None, now)?,
    })
}
