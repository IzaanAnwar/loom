//! WI-4: KPIs for the system, never for people. Grouping is by repo, area, agent type or week only.

mod compute;
pub mod insights;
pub mod metrics;
pub mod v3;

pub use compute::compute;

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::clock::{Ts, parse_duration};
use crate::config::Config;
use crate::domain::model::*;
use crate::error::{Error, Result};
use crate::store::{DecisionQuery, EventQuery, PrQuery, Reader, RunQuery, WorkQuery};

/// `[kpi]` in loom.toml.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct KpiConfig {
    /// Check names (case-insensitive substrings) counted as E2E.
    #[serde(default)]
    pub e2e_checks: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KpiBy {
    Repo,
    Area,
    AgentType,
    Week,
}

pub const BY_PERSON: &str = "KPIs are never grouped by person: they measure the system (flow, quality, load), \
     not the people in it. Group by repo, area, agent_type or week.";

impl KpiBy {
    /// The CLI's `--by` and the API's `by=`; anything else, a person grouping above all, is a usage error (HTTP 400).
    pub fn parse(s: &str) -> Result<KpiBy> {
        match s {
            "repo" => Ok(KpiBy::Repo),
            "area" => Ok(KpiBy::Area),
            "agent_type" => Ok(KpiBy::AgentType),
            "week" => Ok(KpiBy::Week),
            _ => Err(Error::usage(BY_PERSON).with_details(serde_json::json!({ "by": s }))),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KpiClass {
    Delivery,
    Quality,
    Agent,
    HumanLoad,
    Economics,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unit {
    Seconds,
    Count,
    Ratio,
    PerItem,
    Tokens,
    PerWeek,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stat {
    /// `value` is the median, `p90` the 90th percentile.
    Median,
    Mean,
    Count,
    Max,
    /// Samples per week over the window (or per group week).
    PerWeek,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KpiValue {
    pub key: String,
    pub value: Option<f64>,
    pub p90: Option<f64>,
    pub n: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Kpi {
    pub id: String,
    pub class: KpiClass,
    pub label: String,
    pub unit: Unit,
    pub stat: Stat,
    /// False for a "capture now, show later" KPI until enough releases exist; it then carries no values.
    pub shown: bool,
    pub reason: Option<String>,
    pub total: KpiValue,
    /// One per group key when `by` is set, in key order.
    pub groups: Vec<KpiValue>,
}

/// `kpi --json` and `GET /api/kpi`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct KpiReport {
    pub at: Ts,
    pub window: String,
    pub since: Ts,
    pub by: Option<KpiBy>,
    /// Releases recorded so far (all time): what the hidden KPIs wait for.
    pub releases: u32,
    pub kpis: Vec<Kpi>,
}

/// Everything the KPIs read, loaded once.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Dataset {
    pub works: Vec<Work>,
    pub runs: Vec<Run>,
    pub prs: Vec<Pr>,
    pub decisions: Vec<Decision>,
    pub releases: Vec<Release>,
    /// Only the event types the KPIs read.
    pub events: Vec<Event>,
    /// CER-490: revert commits on the clones' shared branches, as (repo name, commit time): a revert merged by a PR
    /// the sync never stored still counts against the release it followed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reverts: Vec<(String, Ts)>,
}

pub const EVENT_TYPES: &[&str] = &[
    crate::domain::event::ty::WORK_STATE_CHANGED,
    crate::domain::event::ty::WORK_STAGE_CHANGED,
    crate::gh::sync::PR_REVIEWED,
    crate::gh::sync::PR_READY,
    crate::gh::sync::PR_CHECK_FAILED,
];

/// A `work.state_changed` to done from in progress or in review: delivered work. A move straight from backlog or
/// todo to done is a board clean-up (an imported item closed long after it was done elsewhere), not throughput.
pub fn delivered_done(e: &Event) -> bool {
    let field = |k: &str| e.data.get(k).and_then(serde_json::Value::as_str);
    field("to") == Some("done") && matches!(field("from"), Some("in_progress" | "in_review"))
}

pub fn load(r: &dyn Reader) -> Result<Dataset> {
    Ok(Dataset {
        works: r.works(&WorkQuery { states: WorkState::ALL.to_vec(), with_body: false, ..Default::default() })?,
        runs: r.runs(&RunQuery { states: ExecState::ALL.to_vec(), ..Default::default() })?,
        prs: r.prs(&PrQuery::default())?,
        decisions: r.decisions(&DecisionQuery { states: DecisionState::ALL.to_vec(), ..Default::default() })?,
        releases: r.releases()?,
        events: r
            .events(&EventQuery { kinds: EVENT_TYPES.iter().map(|s| s.to_string()).collect(), ..Default::default() })?,
        reverts: Vec::new(),
    })
}

/// How long the board keeps the clones' revert commits before reading them again (CER-561: two git calls per clone
/// on every KPI request made the page take most of a second).
const REVERTS_FOR: std::time::Duration = std::time::Duration::from_secs(300);

/// Revert commits (`Revert "…"` subjects) on `origin/release` and `origin/main` of each configured clone, newest
/// 200 per clone. A repo without a clone adds nothing. Read once per five minutes per set of clones in a process.
pub fn reverts_from_clones(cfg: &Config) -> Vec<(String, Ts)> {
    type Cached = Option<(std::time::Instant, String, Vec<(String, Ts)>)>;
    static CACHE: std::sync::Mutex<Cached> = std::sync::Mutex::new(None);
    let key = format!("{:?}|{:?}|{:?}", cfg.gh.clones, cfg.gh.full_repos().ok(), cfg.gh.host);
    if let Ok(c) = CACHE.lock()
        && let Some((at, k, v)) = c.as_ref()
        && *k == key
        && at.elapsed() < REVERTS_FOR
    {
        return v.clone();
    }
    let out = read_reverts(cfg);
    if let Ok(mut c) = CACHE.lock() {
        *c = Some((std::time::Instant::now(), key, out.clone()));
    }
    out
}

fn read_reverts(cfg: &Config) -> Vec<(String, Ts)> {
    let mut out = Vec::new();
    for name in cfg.gh.repo_names() {
        let Ok(dir) = cfg.gh.clone_dir(name) else { continue };
        if !dir.join(".git").exists() {
            continue;
        }
        // CER-784: a clone of another owner's same-named repo says nothing about the configured one.
        let Some(full) = cfg.gh.full_for_name(name) else { continue };
        if crate::gh::release::check_origin(&cfg.gh, &dir, &full).is_err() {
            continue;
        }
        let mut args = vec!["log", "--max-count=200", "--format=%cI%x09%s", "--grep=^Revert \""];
        let refs: Vec<&str> = ["origin/release", "origin/main"]
            .into_iter()
            .filter(|r| crate::gh::release::git(&dir, &["rev-parse", "--verify", "--quiet", r]).is_ok())
            .collect();
        if refs.is_empty() {
            continue;
        }
        args.extend(refs);
        let Ok(text) = crate::gh::release::git(&dir, &args) else { continue };
        for line in text.lines() {
            let Some((at, subject)) = line.split_once('\t') else { continue };
            if subject.starts_with("Revert \"")
                && let Ok(t) = at.parse::<Ts>()
            {
                out.push((name.to_string(), t));
            }
        }
    }
    out
}

/// `GET /api/kpi?window=&by=`: a bad `by` or window is a usage error, which the API answers with 400.
pub fn query(r: &dyn Reader, cfg: &Config, now: Ts, window: Option<&str>, by: Option<&str>) -> Result<KpiReport> {
    let by = by.filter(|b| !b.is_empty()).map(KpiBy::parse).transpose()?;
    report(r, cfg, now, window.unwrap_or("30d"), by)
}

pub fn report(r: &dyn Reader, cfg: &Config, now: Ts, window: &str, by: Option<KpiBy>) -> Result<KpiReport> {
    let span: Duration = parse_duration(window)?;
    if span.is_zero() {
        return Err(Error::usage("the KPI window must be longer than zero"));
    }
    let mut d = load(r)?;
    d.reverts = reverts_from_clones(cfg);
    Ok(compute(&d, cfg, now, window, span, by))
}

#[cfg(test)]
mod tests {

    /// CER-490: landing#151 was reverted by #153, which the sync never stored, and the KPI read 0%. A clone's revert
    /// commits count.
    #[test]
    fn a_revert_commit_in_a_clone_is_found_without_its_pr() {
        let dir = std::env::temp_dir().join(format!("loom-kpi-reverts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let clone = dir.join("acme-landing");
        std::fs::create_dir_all(&clone).unwrap();
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(&clone)
                .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
                .args(args)
                .env("GIT_COMMITTER_DATE", "2026-11-18T08:13:22+00:00")
                .output()
                .unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["commit", "-q", "--allow-empty", "-m", "feat(legal): show the accreditation"]);
        git(&["commit", "-q", "--allow-empty", "-m", "Revert \"feat(legal): show the accreditation\" (#151)"]);
        git(&["commit", "-q", "--allow-empty", "-m", "fix: Revert wording in the footer"]);
        git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
        let mut cfg = Config::parse(crate::config::TEST_CONFIG, "test").unwrap();
        cfg.gh.clones = Some(dir.display().to_string());
        let found = reverts_from_clones(&cfg);
        assert_eq!(found, vec![("acme-landing".to_string(), "2026-11-18T08:13:22Z".parse().unwrap())]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    use super::*;

    #[test]
    fn person_groupings_are_refused() {
        for b in ["actor", "author", "person", "engineer", "actor_id", "repo "] {
            let e = KpiBy::parse(b).unwrap_err();
            assert_eq!(e.exit, 2, "{b}");
            assert!(e.message.contains("never grouped by person"));
        }
        assert_eq!(KpiBy::parse("agent_type").unwrap(), KpiBy::AgentType);
    }
}
