//! The Insights page (`GET /api/insights`): throughput per week, lead times, agent outcomes and token use.
//! Grouped by week, model and item, never by person. Tokens are every run's, session runs too, kept as the API
//! reports them: uncached input, output, cache reads and cache writes.

use std::collections::BTreeMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Dataset, KpiReport};
use crate::clock::{Ts, parse_duration};
use crate::config::Config;
use crate::domain::event::ty;
use crate::domain::model::*;
use crate::domain::ops::claim::SHARED_BRANCHES;
use crate::error::{Error, Result};
use crate::store::{EventQuery, Reader};

const WEEK_MS: i64 = 7 * 86_400_000;
/// 1970-01-05, a Monday.
const MONDAY_MS: i64 = 4 * 86_400_000;
const TOP_ITEMS: usize = 10;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Insights {
    pub at: Ts,
    pub window: String,
    pub weeks: Vec<Week>,
    pub lead: Lead,
    pub agents: Agents,
    pub models: Vec<ModelUse>,
    pub items: Vec<ItemUse>,
    pub releases: Vec<ReleaseRow>,
    /// Time loom itself held work back, per day of the window (`loom.blocked`); the target is near zero.
    #[serde(default)]
    pub blocked: Blocked,
}

/// Time loom held work back over the window: in all, and per UTC day that had any, by cause.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Blocked {
    #[serde(flatten)]
    pub total: BlockedTime,
    pub days: Vec<BlockedDay>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BlockedDay {
    /// 00:00 UTC.
    pub day: Ts,
    #[serde(flatten)]
    pub time: BlockedTime,
}

/// Seconds held back by each cause: waiting for the machine (`gate_s`), for a heavy slot (`queue_s`), and retrying a
/// busy database (`busy_s`); and the runs loom turned away, sent to CI or refused (`turned_away`). A wait stopped by a
/// signal counts; builder starts loom queued and a loom killed outright (SIGKILL) are not counted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BlockedTime {
    pub gate_s: f64,
    pub queue_s: f64,
    pub busy_s: f64,
    #[serde(default)]
    pub turned_away: u32,
}

impl BlockedTime {
    fn add(&mut self, cause: &str, secs: f64) {
        match cause {
            "gate" => self.gate_s += secs,
            "queue" => self.queue_s += secs,
            "busy" => self.busy_s += secs,
            // Its wait is in `gate` and `queue` already.
            "turned_away" => self.turned_away += 1,
            _ => {}
        }
    }
}

const DAY_MS: i64 = 86_400_000;

/// The window's `loom.blocked` events summed per UTC day and in all.
pub fn blocked(events: &[Event], since: Ts, now: Ts) -> Blocked {
    let mut days: BTreeMap<i64, BlockedTime> = BTreeMap::new();
    let mut total = BlockedTime::default();
    for e in events.iter().filter(|e| e.kind == ty::LOOM_BLOCKED && e.ts >= since && e.ts <= now) {
        let (Some(cause), Some(ms)) = (e.subject.as_deref(), e.data.get("ms").and_then(Value::as_f64)) else {
            continue;
        };
        let day = e.ts.unix_ms() - e.ts.unix_ms().rem_euclid(DAY_MS);
        days.entry(day).or_default().add(cause, ms / 1000.0);
        total.add(cause, ms / 1000.0);
    }
    let days = days.into_iter().map(|(ms, time)| BlockedDay { day: Ts::from_unix_ms(ms), time }).collect();
    Blocked { total, days }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Week {
    /// Monday 00:00 UTC.
    pub start: Ts,
    pub done: u32,
    pub released: u32,
    pub merged_prs: u32,
    pub runs: u32,
    pub runs_failed: u32,
    #[serde(flatten)]
    pub tokens: Tokens,
}

/// Token counts summed over runs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Tokens {
    pub tokens_in: i64,
    pub tokens_out: i64,
    pub cache_read: i64,
    pub cache_write: i64,
}

impl Tokens {
    fn add(&mut self, r: &Run) {
        self.tokens_in += r.tokens_in;
        self.tokens_out += r.tokens_out;
        self.cache_read += r.cache_read;
        self.cache_write += r.cache_write;
    }

    fn total(&self) -> i64 {
        self.tokens_in + self.tokens_out + self.cache_read + self.cache_write
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Stat {
    pub median_s: Option<f64>,
    pub p90_s: Option<f64>,
    pub n: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Lead {
    pub idea_to_merged: Stat,
    pub idea_to_done: Stat,
    pub idea_to_prod: Stat,
    pub review_wait: Stat,
    pub qa_to_prod: Stat,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Agents {
    /// Runs by how they ended (or `running`), builders and reviewers only.
    pub outcomes: Vec<Outcome>,
    /// Why runs failed, stopped or were lost.
    pub failures: Vec<Failure>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Outcome {
    pub outcome: String,
    pub n: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Failure {
    pub reason: String,
    pub n: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModelUse {
    pub model: String,
    pub runs: u32,
    #[serde(flatten)]
    pub tokens: Tokens,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ItemUse {
    pub work_id: String,
    pub title: String,
    pub runs: u32,
    #[serde(flatten)]
    pub tokens: Tokens,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReleaseRow {
    pub id: String,
    pub recorded_at: Ts,
    pub tags: BTreeMap<String, String>,
    pub work: u32,
}

pub fn week_of(t: Ts) -> Ts {
    let ms = t.unix_ms();
    Ts::from_unix_ms(ms - (ms - MONDAY_MS).rem_euclid(WEEK_MS))
}

pub fn stat(mut v: Vec<f64>) -> Stat {
    if v.is_empty() {
        return Stat::default();
    }
    v.sort_by(f64::total_cmp);
    let n = v.len();
    let median = if n % 2 == 1 { v[n / 2] } else { (v[n / 2 - 1] + v[n / 2]) / 2.0 };
    let p90 = v[((n as f64 * 0.9).ceil() as usize).saturating_sub(1).min(n - 1)];
    Stat { median_s: Some(median), p90_s: Some(p90), n: n as u32 }
}

fn from_kpi(report: &KpiReport, id: &str) -> Stat {
    report
        .kpis
        .iter()
        .find(|k| k.id == id && k.shown)
        .map(|k| Stat { median_s: k.total.value, p90_s: k.total.p90, n: k.total.n })
        .unwrap_or_default()
}

fn secs(to: Ts, from: Ts) -> f64 {
    to.secs_since(from) as f64
}

pub fn query(r: &dyn Reader, cfg: &Config, now: Ts, window: Option<&str>) -> Result<Insights> {
    let window = window.unwrap_or("90d");
    let span: Duration = parse_duration(window)?;
    if span.is_zero() {
        return Err(Error::usage("the insights window must be longer than zero"));
    }
    let d = super::load(r)?;
    let kpi = super::compute::compute(&d, cfg, now, window, span, None);
    let errors = r.events(&EventQuery { kinds: vec![ty::RUN_ERROR.to_string()], ..Default::default() })?;
    let mut insights = build(&d, &kpi, &errors, now, window, span);
    let since = now.minus(span);
    let held = EventQuery { kinds: vec![ty::LOOM_BLOCKED.to_string()], since: Some(since), ..Default::default() };
    insights.blocked = blocked(&r.events(&held)?, since, now);
    Ok(insights)
}

fn build(d: &Dataset, kpi: &KpiReport, run_errors: &[Event], now: Ts, window: &str, span: Duration) -> Insights {
    let since = now.minus(span);
    let in_window = |t: Ts| t >= since && t <= now;

    let mut weeks: BTreeMap<Ts, Week> = BTreeMap::new();
    let mut start = week_of(since);
    while start <= now {
        weeks.insert(
            start,
            Week { start, done: 0, released: 0, merged_prs: 0, runs: 0, runs_failed: 0, tokens: Tokens::default() },
        );
        start = Ts::from_unix_ms(start.unix_ms() + WEEK_MS);
    }
    let mut bump = |t: Ts, f: &dyn Fn(&mut Week)| {
        if in_window(t)
            && let Some(w) = weeks.get_mut(&week_of(t))
        {
            f(w);
        }
    };

    let mut done_at: BTreeMap<&str, Ts> = BTreeMap::new();
    for e in &d.events {
        if e.kind == ty::WORK_STATE_CHANGED
            && e.data.get("to").and_then(Value::as_str) == Some("done")
            && let Some(w) = e.work_id.as_deref()
        {
            done_at.insert(w, e.ts);
        }
    }
    let changes = super::metrics::stage_changes(&d.events);
    for t in super::metrics::done(&changes).values() {
        bump(*t, &|w| w.done += 1);
    }
    let release_at: BTreeMap<&str, Ts> = d.releases.iter().map(|r| (r.id.as_str(), r.recorded_at)).collect();
    for t in super::metrics::shipped(&changes).values() {
        bump(*t, &|w| w.released += 1);
    }
    for (_, m) in super::metrics::merged(&d.prs) {
        bump(m, &|w| w.merged_prs += 1);
    }
    for r in &d.runs {
        let is_agent = r.kind != RunKind::Session;
        let failed = is_agent && matches!(r.exec_state, ExecState::Failed | ExecState::Lost | ExecState::Killed);
        bump(r.started_at, &|w| {
            w.runs += u32::from(is_agent);
            w.runs_failed += u32::from(failed);
            w.tokens.add(r);
        });
    }
    let agent_runs: Vec<&Run> = d.runs.iter().filter(|r| r.kind != RunKind::Session).collect();

    let mut to_prod = Vec::new();
    let mut qa_to_prod = Vec::new();
    for w in &d.works {
        let Some(at) = w.released_in.as_deref().and_then(|id| release_at.get(id).copied()) else { continue };
        if !in_window(at) {
            continue;
        }
        to_prod.push(secs(at, w.created_at));
        if let Some(done) = done_at.get(w.id.as_str()).filter(|t| **t <= at) {
            qa_to_prod.push(secs(at, *done));
        }
    }
    let lead = Lead {
        idea_to_merged: from_kpi(kpi, "lead_time_merged"),
        idea_to_done: from_kpi(kpi, "lead_time_done"),
        idea_to_prod: stat(to_prod),
        review_wait: from_kpi(kpi, "review_wait"),
        qa_to_prod: stat(qa_to_prod),
    };

    let windowed: Vec<&&Run> = agent_runs.iter().filter(|r| in_window(r.started_at)).collect();
    let mut outcomes: BTreeMap<String, u32> = BTreeMap::new();
    let mut failures: BTreeMap<String, u32> = BTreeMap::new();
    let mut last_error: BTreeMap<&str, &str> = BTreeMap::new();
    for e in run_errors {
        if let (Some(run), Some(kind)) = (e.run_id.as_deref(), e.data.get("kind").and_then(Value::as_str)) {
            last_error.insert(run, kind);
        }
    }
    for r in &windowed {
        let outcome = match r.exec_state {
            ExecState::Completed => "completed",
            ExecState::Failed => "failed",
            ExecState::Killed => "killed",
            ExecState::Interrupted => "interrupted",
            ExecState::Lost => "lost",
            ExecState::Queued => "queued",
            _ => "running",
        };
        *outcomes.entry(outcome.into()).or_default() += 1;
        let reason = match (r.exec_state, last_error.get(r.id.as_str())) {
            (ExecState::Completed | ExecState::Queued | ExecState::Running | ExecState::Validating, _) => None,
            (ExecState::AwaitingOwner, _) => None,
            (_, Some(kind)) => Some(kind.to_string()),
            (ExecState::Stalled, None) => Some("stalled".into()),
            (ExecState::Lost, None) => Some("no_heartbeat".into()),
            (ExecState::Interrupted, None) => Some("session_ended".into()),
            (ExecState::Killed, None) => Some("killed".into()),
            (_, None) => Some(r.end_reason.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| "failed".into())),
        };
        if let Some(reason) = reason {
            *failures.entry(reason).or_default() += 1;
        }
    }
    let mut outcomes: Vec<Outcome> = outcomes.into_iter().map(|(outcome, n)| Outcome { outcome, n }).collect();
    outcomes.sort_by(|a, b| b.n.cmp(&a.n).then(a.outcome.cmp(&b.outcome)));
    let mut failures: Vec<Failure> = failures.into_iter().map(|(reason, n)| Failure { reason, n }).collect();
    failures.sort_by(|a, b| b.n.cmp(&a.n).then(a.reason.cmp(&b.reason)));

    let mut models: BTreeMap<String, ModelUse> = BTreeMap::new();
    let mut items: BTreeMap<&str, ItemUse> = BTreeMap::new();
    let titles: BTreeMap<&str, &str> = d.works.iter().map(|w| (w.id.as_str(), w.title.as_str())).collect();
    for r in d.runs.iter().filter(|r| in_window(r.started_at) && r.tokens_total() > 0) {
        let model = r.model.clone().filter(|m| !m.is_empty()).unwrap_or_else(|| "unknown".into());
        let m = models.entry(model.clone()).or_insert(ModelUse { model, runs: 0, tokens: Tokens::default() });
        m.runs += 1;
        m.tokens.add(r);
        if let Some(w) = r.work_id.as_deref() {
            let it = items.entry(w).or_insert(ItemUse {
                work_id: w.to_string(),
                title: titles.get(w).map(|t| t.to_string()).unwrap_or_default(),
                runs: 0,
                tokens: Tokens::default(),
            });
            it.runs += 1;
            it.tokens.add(r);
        }
    }
    let mut models: Vec<ModelUse> = models.into_values().collect();
    models.sort_by(|a, b| b.tokens.total().cmp(&a.tokens.total()).then(a.model.cmp(&b.model)));
    let mut items: Vec<ItemUse> = items.into_values().collect();
    items.sort_by(|a, b| b.tokens.total().cmp(&a.tokens.total()).then(a.work_id.cmp(&b.work_id)));
    items.truncate(TOP_ITEMS);

    let mut releases: Vec<ReleaseRow> = d
        .releases
        .iter()
        .filter(|r| in_window(r.recorded_at))
        .map(|r| ReleaseRow {
            id: r.id.clone(),
            recorded_at: r.recorded_at,
            tags: r.tags.clone(),
            work: r.work_ids.len() as u32,
        })
        .collect();
    releases.sort_by_key(|r| std::cmp::Reverse(r.recorded_at));

    Insights {
        at: now,
        window: window.to_string(),
        weeks: weeks.into_values().collect(),
        lead,
        agents: Agents { outcomes, failures },
        models,
        items,
        releases,
        blocked: Blocked::default(),
    }
}

/// A PR from one shared branch into another (release into patch-release): a promotion, not delivered work. Every
/// "merged" count (Insights, the Overview) leaves it out.
pub fn is_promotion(p: &Pr) -> bool {
    p.branch.as_deref().is_some_and(|b| SHARED_BRANCHES.contains(&b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weeks_start_on_monday_utc() {
        let t: Ts = "2026-11-04T15:30:00Z".parse().unwrap();
        assert_eq!(week_of(t).to_string(), "2026-11-02T00:00:00.000Z");
        let mon: Ts = "2026-11-02T00:00:00Z".parse().unwrap();
        assert_eq!(week_of(mon), mon);
    }

    fn dataset() -> Dataset {
        let work = |id: &str| {
            serde_json::json!({"id": id, "title": id, "type": "feature", "repo": null, "areas": [], "priority": "none",
                "risk": "medium", "parent_id": null, "accountable_id": null, "created_by": "owner",
                "created_at": "2026-09-01T00:00:00.000Z", "ext_source": null, "ext_ref": null, "state": "done",
                "state_since": null, "overridden": false, "block_note": null, "blocked": false, "blocked_reasons": [],
                "exec_summary": {"worst": null, "counts": {}}, "released_in": null})
        };
        let run = |id: &str, kind: &str, model: &str, t: [i64; 4]| {
            serde_json::json!({"id": id, "work_id": "ITEM-1", "parent_run_id": null, "resumes_run_id": null,
                "session_id": "s1", "agent_id": null, "actor_id": "agent:builder", "kind": kind, "model": model,
                "cc_version": null, "cwd": null, "branch": null, "transcript_path": null,
                "started_at": "2026-11-04T10:00:00.000Z", "last_seen_at": "2026-11-04T11:00:00.000Z",
                "exec_state": "completed", "ended_at": "2026-11-04T11:00:00.000Z", "end_reason": null, "summary": null,
                "resumed_by": null, "tokens_in": t[0], "tokens_out": t[1], "cache_read": t[2], "cache_write": t[3],
                "tokens_exact": true, "domains": []})
        };
        let pr = |n: i64, branch: &str| {
            serde_json::json!({"url": format!("https://github.com/o/app/pull/{n}"), "repo": "o/app", "number": n,
                "author_id": "owner", "branch": branch, "base": "release", "work_id": null, "title": null,
                "state": "merged", "review": "none", "awaiting": "none", "review_rounds": 0, "ci": "none",
                "checks": [], "head_sha": null, "merge_sha": null, "opened_at": "2026-11-03T09:00:00.000Z",
                "merged_at": "2026-11-03T10:00:00.000Z", "synced_at": "2026-11-03T10:00:00.000Z"})
        };
        let moved = |seq: i64, work: &str, from: &str, at: &str| {
            serde_json::json!({"seq": seq, "id": format!("E{seq}"), "ts": at, "type": "work.state_changed",
                "actor_id": "owner", "session_id": null, "run_id": null, "work_id": work, "decision_id": null,
                "subject": null, "outcome": null, "data": {"from": from, "to": "done"}, "source": "cli",
                "notify": false, "to_session": null, "delivered_at": null, "dedupe": null})
        };
        let staged = |seq: i64, work: &str, from: &str, to: &str, at: &str| {
            serde_json::json!({"seq": seq, "id": format!("E{seq}"), "ts": at, "type": "work.stage_changed",
                "actor_id": "service:gh", "session_id": null, "run_id": null, "work_id": work, "decision_id": null,
                "subject": null, "outcome": null, "data": {"from": from, "to": to}, "source": "sync",
                "notify": false, "to_session": null, "delivered_at": null, "dedupe": null})
        };
        let release = |id: &str, at: &str, works: &[&str]| {
            serde_json::json!({"id": id, "tags": {"domains": "v27"}, "recorded_at": at, "verified_at": null,
                "work_ids": works})
        };
        serde_json::from_value(serde_json::json!({
            "works": [work("ITEM-1"), work("ITEM-2"), work("ITEM-3")],
            "runs": [
                run("R1", "builder", "claude-sonnet-5-5", [10, 200, 40_000, 1_000]),
                run("R2", "session", "claude-opus-5-5", [5, 100, 90_000, 2_000]),
            ],
            "prs": [pr(1, "item-1-x"), pr(2, "release"), pr(3, "item-2-y")],
            "decisions": [],
            "releases": [
                release("REL-6", "2026-11-04T12:00:00.000Z", &["ITEM-1", "ITEM-2"]),
                release("REL-8", "2026-11-05T12:00:00.000Z", &["ITEM-2", "ITEM-3"]),
            ],
            "events": [
                moved(1, "ITEM-1", "in_review", "2026-11-03T12:00:00.000Z"),
                moved(2, "ITEM-2", "backlog", "2026-11-03T12:00:00.000Z"),
                moved(3, "ITEM-1", "in_progress", "2026-11-04T12:00:00.000Z"),
                staged(4, "ITEM-1", "on_qa", "qa_verified", "2026-11-03T12:00:00.000Z"),
                staged(5, "ITEM-2", "planned", "qa_verified", "2026-11-03T12:00:00.000Z"),
                staged(6, "ITEM-1", "on_qa", "qa_verified", "2026-11-04T12:00:00.000Z"),
                staged(7, "ITEM-1", "qa_verified", "in_prod", "2026-11-04T12:00:00.000Z"),
                staged(8, "ITEM-2", "qa_verified", "in_prod", "2026-11-04T12:00:00.000Z"),
                staged(9, "ITEM-3", "merged", "in_prod", "2026-11-05T12:00:00.000Z"),
                staged(10, "ITEM-2", "merged", "in_prod", "2026-11-05T12:00:00.000Z"),
            ],
        }))
        .unwrap()
    }

    #[test]
    fn each_item_counts_once_and_promotions_and_clean_ups_do_not_count() {
        let now: Ts = "2026-11-06T12:00:00Z".parse().unwrap();
        let (d, span) = (dataset(), Duration::from_secs(30 * 86_400));
        let cfg = Config::parse(crate::config::TEST_CONFIG, "test").unwrap();
        let kpi = super::super::compute::compute(&d, &cfg, now, "30d", span, None);
        let ins = build(&d, &kpi, &[], now, "30d", span);
        let week = ins.weeks.last().unwrap();
        assert_eq!(week.released, 3, "ITEM-2 shipped in two releases counts once");
        assert_eq!(
            week.done, 2,
            "ITEM-1 twice verified is one item, ITEM-3 shipped; ITEM-2 left planned straight for done: a clean-up"
        );
        assert_eq!(week.merged_prs, 2, "the release promotion is left out");
        assert_eq!(week.runs, 1, "agent runs only");
        assert_eq!(week.tokens, Tokens { tokens_in: 15, tokens_out: 300, cache_read: 130_000, cache_write: 3_000 });
        let models: Vec<(&str, i64)> = ins.models.iter().map(|m| (m.model.as_str(), m.tokens.total())).collect();
        assert_eq!(models, vec![("claude-opus-5-5", 92_105), ("claude-sonnet-5-5", 41_210)]);
        assert_eq!(ins.items[0].tokens.total(), 133_315);
    }

    #[test]
    fn medians_and_p90() {
        let s = stat(vec![10.0, 30.0, 20.0, 40.0]);
        assert_eq!((s.median_s, s.p90_s, s.n), (Some(25.0), Some(40.0), 4));
        assert_eq!(stat(vec![]), Stat::default());
    }

    /// Time loom held work back is summed per UTC day and cause; outside the window it doesn't count.
    #[test]
    fn blocked_time_is_summed_per_day_and_cause() {
        let held = |seq: i64, cause: &str, ms: u64, at: &str| -> Event {
            serde_json::from_value(serde_json::json!({"seq": seq, "id": format!("E{seq}"), "ts": at,
                "type": "loom.blocked", "actor_id": "owner", "session_id": null, "run_id": null, "work_id": null,
                "decision_id": null, "subject": cause, "outcome": null, "data": {"ms": ms, "command": "cargo test"},
                "source": "cli", "notify": false, "to_session": null, "delivered_at": null, "dedupe": null}))
            .unwrap()
        };
        let events = [
            held(1, "gate", 90_000, "2026-12-24T23:00:00.000Z"),
            held(2, "gate", 30_000, "2026-12-25T01:00:00.000Z"),
            held(3, "queue", 600_000, "2026-12-25T02:00:00.000Z"),
            held(4, "busy", 2_500, "2026-12-25T03:00:00.000Z"),
            held(5, "gate", 50_000, "2026-12-10T03:00:00.000Z"),
            held(6, "turned_away", 400, "2026-12-25T04:00:00.000Z"),
        ];
        let now: Ts = "2026-12-25T12:00:00Z".parse().unwrap();
        let b = blocked(&events, now.minus(Duration::from_secs(7 * 86_400)), now);
        assert_eq!(b.total, BlockedTime { gate_s: 120.0, queue_s: 600.0, busy_s: 2.5, turned_away: 1 });
        let days: Vec<(String, BlockedTime)> = b.days.iter().map(|d| (d.day.to_string(), d.time)).collect();
        assert_eq!(
            days,
            [
                ("2026-12-24T00:00:00.000Z".to_string(), BlockedTime { gate_s: 90.0, ..Default::default() }),
                (
                    "2026-12-25T00:00:00.000Z".to_string(),
                    BlockedTime { gate_s: 30.0, queue_s: 600.0, busy_s: 2.5, turned_away: 1 }
                ),
            ]
        );
    }
}
