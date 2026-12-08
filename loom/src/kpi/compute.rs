//! Each KPI turns the dataset into samples (a value, when it happened, and the repo/area/agent-type dims),
//! then one aggregation per group. Pure, so the golden test runs on a fixture.

use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

use serde_json::Value;

use super::*;
use crate::config::Config;
use crate::domain::event::ty;
use crate::gh::sync::{PR_CHECK_FAILED, PR_READY, PR_REVIEWED};

const NONE: &str = "none";

#[derive(Clone, Debug)]
struct Dims {
    repos: Vec<String>,
    areas: Vec<String>,
    agents: Vec<String>,
}

struct Sample {
    value: f64,
    at: Ts,
    dims: Dims,
}

struct Spec {
    id: &'static str,
    class: KpiClass,
    label: &'static str,
    unit: Unit,
    stat: Stat,
    /// Hidden until this many releases are recorded.
    min_releases: usize,
}

const fn spec(id: &'static str, class: KpiClass, label: &'static str, unit: Unit, stat: Stat) -> Spec {
    Spec { id, class, label, unit, stat, min_releases: 0 }
}

struct Index<'a> {
    d: &'a Dataset,
    works: HashMap<&'a str, &'a Work>,
    /// CER-566: runs by id and decisions per run, looked up per decision and per run (a scan each was 22M steps at
    /// 870k events).
    runs: HashMap<&'a str, &'a Run>,
    decisions_by_run: HashMap<&'a str, usize>,
    runs_by_work: HashMap<&'a str, Vec<&'a Run>>,
    prs_by_work: HashMap<&'a str, Vec<&'a Pr>>,
    changes_by_work: HashMap<&'a str, Vec<&'a Event>>,
    reviews_by_pr: HashMap<&'a str, Vec<(Ts, String)>>,
    ready_by_pr: HashMap<&'a str, Ts>,
    failed_by_pr: HashMap<&'a str, Vec<String>>,
}

impl<'a> Index<'a> {
    fn new(d: &'a Dataset) -> Index<'a> {
        let mut ix = Index {
            d,
            works: d.works.iter().map(|w| (w.id.as_str(), w)).collect(),
            runs: d.runs.iter().map(|r| (r.id.as_str(), r)).collect(),
            decisions_by_run: HashMap::new(),
            runs_by_work: HashMap::new(),
            prs_by_work: HashMap::new(),
            changes_by_work: HashMap::new(),
            reviews_by_pr: HashMap::new(),
            ready_by_pr: HashMap::new(),
            failed_by_pr: HashMap::new(),
        };
        for r in &d.runs {
            if let Some(w) = &r.work_id {
                ix.runs_by_work.entry(w).or_default().push(r);
            }
        }
        for dec in &d.decisions {
            if let Some(r) = &dec.run_id {
                *ix.decisions_by_run.entry(r).or_default() += 1;
            }
        }
        for p in &d.prs {
            if let Some(w) = &p.work_id {
                ix.prs_by_work.entry(w).or_default().push(p);
            }
        }
        let mut events: Vec<&Event> = d.events.iter().collect();
        events.sort_by_key(|e| e.seq);
        for e in events {
            let subject = e.subject.as_deref().unwrap_or_default();
            match e.kind.as_str() {
                ty::WORK_STATE_CHANGED => {
                    if let Some(w) = &e.work_id {
                        ix.changes_by_work.entry(w).or_default().push(e);
                    }
                }
                PR_REVIEWED => {
                    let at = ts_field(&e.data, "at").unwrap_or(e.ts);
                    let state = e.data.get("state").and_then(Value::as_str).unwrap_or_default().to_string();
                    ix.reviews_by_pr.entry(subject).or_default().push((at, state));
                }
                PR_READY => {
                    ix.ready_by_pr.entry(subject).or_insert(e.ts);
                }
                PR_CHECK_FAILED => {
                    let name = e.data.get("name").and_then(Value::as_str).unwrap_or_default().to_string();
                    ix.failed_by_pr.entry(subject).or_default().push(name);
                }
                _ => {}
            }
        }
        ix
    }

    fn work_dims(&self, w: &Work) -> Dims {
        let mut agents: Vec<String> = self
            .runs_by_work
            .get(w.id.as_str())
            .into_iter()
            .flatten()
            .filter(|r| r.kind != RunKind::Session)
            .map(|r| agent_type(r))
            .collect();
        agents.sort();
        agents.dedup();
        Dims {
            repos: vec![w.repo.clone().unwrap_or_else(|| NONE.into())],
            areas: if w.areas.is_empty() { vec![NONE.into()] } else { w.areas.clone() },
            agents: or_none(agents),
        }
    }

    fn work_id_dims(&self, id: Option<&str>) -> Dims {
        match id.and_then(|id| self.works.get(id)) {
            Some(w) => self.work_dims(w),
            None => Dims { repos: vec![NONE.into()], areas: vec![NONE.into()], agents: vec![NONE.into()] },
        }
    }

    fn pr_dims(&self, p: &Pr) -> Dims {
        let mut d = self.work_id_dims(p.work_id.as_deref());
        if p.work_id.is_none() {
            d.repos = vec![p.repo.rsplit('/').next().unwrap_or(&p.repo).to_string()];
        }
        d
    }

    fn run_dims(&self, r: &Run) -> Dims {
        Dims { agents: vec![agent_type(r)], ..self.work_id_dims(r.work_id.as_deref()) }
    }

    fn decision_dims(&self, dec: &Decision) -> Dims {
        let mut d = self.work_id_dims(dec.work_id.as_deref());
        if let Some(r) = dec.run_id.as_deref().and_then(|id| self.runs.get(id)) {
            d.agents = vec![agent_type(r)];
        }
        d
    }

    fn first_merge(&self, w: &Work) -> Option<Ts> {
        self.prs_by_work
            .get(w.id.as_str())?
            .iter()
            .filter(|p| p.state == PrState::Merged)
            .filter_map(|p| p.merged_at)
            .min()
    }

    fn merged_prs(&self) -> impl Iterator<Item = (&'a Pr, Ts)> {
        self.d.prs.iter().filter(|p| p.state == PrState::Merged).filter_map(|p| Some((p, p.merged_at?)))
    }
}

fn or_none(v: Vec<String>) -> Vec<String> {
    if v.is_empty() { vec![NONE.into()] } else { v }
}

fn agent_type(r: &Run) -> String {
    r.actor_id.strip_prefix("agent:").unwrap_or("other").to_string()
}

fn ts_field(v: &Value, key: &str) -> Option<Ts> {
    v.get(key)?.as_str()?.parse().ok()
}

fn secs(to: Ts, from: Ts) -> f64 {
    to.secs_since(from) as f64
}

fn state_field(e: &Event, key: &str) -> String {
    e.data.get(key).and_then(Value::as_str).unwrap_or_default().to_string()
}

pub fn compute(d: &Dataset, cfg: &Config, now: Ts, window: &str, span: Duration, by: Option<KpiBy>) -> KpiReport {
    let since = now.minus(span);
    let ix = Index::new(d);
    let s = |value: f64, at: Ts, dims: Dims| Sample { value, at, dims };
    let mut kpis = Vec::new();
    let mut add = |spec: Spec, samples: Vec<Sample>| {
        let samples: Vec<Sample> = samples.into_iter().filter(|x| x.at >= since && x.at <= now).collect();
        kpis.push(build(spec, &samples, d.releases.len(), span, by));
    };
    use KpiClass::*;

    let lead_merged = d
        .works
        .iter()
        .filter_map(|w| Some(s(secs(ix.first_merge(w)?, w.created_at), ix.first_merge(w)?, ix.work_dims(w))));
    add(
        spec("lead_time_merged", Delivery, "Lead time, created to merged", Unit::Seconds, Stat::Median),
        lead_merged.collect(),
    );

    let first_done = |w: &Work| ix.changes_by_work.get(w.id.as_str())?.iter().find(|e| delivered_done(e)).map(|e| e.ts);
    let lead_done =
        d.works.iter().filter_map(|w| Some(s(secs(first_done(w)?, w.created_at), first_done(w)?, ix.work_dims(w))));
    add(
        spec("lead_time_done", Delivery, "Lead time, created to QA done", Unit::Seconds, Stat::Median),
        lead_done.collect(),
    );

    let mut cycles: BTreeMap<String, Vec<Sample>> = BTreeMap::new();
    for w in &d.works {
        let Some(changes) = ix.changes_by_work.get(w.id.as_str()) else { continue };
        let mut state = state_field(changes[0], "from");
        let mut since_ts = w.created_at;
        for e in changes {
            cycles.entry(state.clone()).or_default().push(s(secs(e.ts, since_ts), e.ts, ix.work_dims(w)));
            state = state_field(e, "to");
            since_ts = e.ts;
        }
    }
    for (id, label, state) in [
        ("cycle_todo", "Time in todo", "todo"),
        ("cycle_in_progress", "Time in progress", "in_progress"),
        ("cycle_in_review", "Time in review", "in_review"),
    ] {
        add(spec(id, Delivery, label, Unit::Seconds, Stat::Median), cycles.remove(state).unwrap_or_default());
    }

    let review_wait = d.prs.iter().filter_map(|p| {
        let first = ix.reviews_by_pr.get(p.url.as_str())?.iter().map(|(at, _)| *at).min()?;
        let ready = ix.ready_by_pr.get(p.url.as_str()).copied().or(p.opened_at)?;
        Some(s(secs(first, ready), first, ix.pr_dims(p)))
    });
    add(
        spec("review_wait", Delivery, "Review wait, ready to first review", Unit::Seconds, Stat::Median),
        review_wait.collect(),
    );

    let ci = ix.merged_prs().filter_map(|(p, at)| {
        let checks = p.checks.as_array()?;
        let start = checks.iter().filter_map(|c| ts_field(c, "started_at")).min()?;
        let end = checks.iter().filter_map(|c| ts_field(c, "completed_at")).max()?;
        Some(s(secs(end, start), at, ix.pr_dims(p)))
    });
    add(spec("ci_duration", Delivery, "CI duration on the merged head", Unit::Seconds, Stat::Median), ci.collect());

    let reopened = d.works.iter().flat_map(|w| {
        ix.changes_by_work
            .get(w.id.as_str())
            .into_iter()
            .flatten()
            .filter(|e| state_field(e, "from") == "done" && state_field(e, "to") == "in_progress")
            .map(|e| s(1.0, e.ts, ix.work_dims(w)))
    });
    add(spec("reopened", Quality, "Done items reopened", Unit::Count, Stat::Count), reopened.collect());

    let e2e: Vec<String> = cfg.kpi.e2e_checks.iter().map(|c| c.to_ascii_lowercase()).collect();
    let e2e_fail = ix.merged_prs().map(|(p, at)| {
        let failed = ix.failed_by_pr.get(p.url.as_str()).into_iter().flatten();
        let n = failed.filter(|name| e2e.iter().any(|c| name.to_ascii_lowercase().contains(c.as_str()))).count();
        s(n as f64, at, ix.pr_dims(p))
    });
    add(
        spec("e2e_failures", Quality, "E2E check failures per merged PR", Unit::PerItem, Stat::Mean),
        e2e_fail.collect(),
    );

    let agent_runs: Vec<&Run> = d.runs.iter().filter(|r| r.kind != RunKind::Session).collect();
    let unfinished =
        |st: ExecState| matches!(st, ExecState::Failed | ExecState::Lost | ExecState::Killed | ExecState::Interrupted);
    let retries = agent_runs.iter().map(|r| {
        let previous = r
            .work_id
            .as_deref()
            .and_then(|w| ix.runs_by_work.get(w))
            .into_iter()
            .flatten()
            .filter(|o| o.kind == r.kind && o.started_at < r.started_at)
            .max_by_key(|o| o.started_at);
        let retry = r.resumes_run_id.is_some() || previous.is_some_and(|o| unfinished(o.exec_state));
        s(f64::from(u8::from(retry)), r.started_at, ix.run_dims(r))
    });
    add(
        spec("retry_rate", Agent, "Runs retrying a failed, lost, killed or interrupted run", Unit::Ratio, Stat::Mean),
        retries.collect(),
    );

    // CER-490: sessions ask most decisions (builders ask through the room), so every run counts here, sessions too.
    let escalations = d.runs.iter().map(|r| {
        let n = ix.decisions_by_run.get(r.id.as_str()).copied().unwrap_or(0);
        s(n as f64, r.started_at, ix.run_dims(r))
    });
    add(
        spec("escalations_per_run", Agent, "Decisions asked per run", Unit::PerItem, Stat::Mean),
        escalations.collect(),
    );

    for (id, label, st) in [
        ("runs_lost", "Runs lost", ExecState::Lost),
        ("runs_killed", "Runs killed", ExecState::Killed),
        ("runs_interrupted", "Runs interrupted", ExecState::Interrupted),
    ] {
        let v = agent_runs
            .iter()
            .filter(|r| r.exec_state == st)
            .map(|r| s(1.0, r.ended_at.unwrap_or(r.last_seen_at), ix.run_dims(r)));
        add(spec(id, Agent, label, Unit::Count, Stat::Count), v.collect());
    }

    let open: Vec<&Decision> = d.decisions.iter().filter(|x| x.state == DecisionState::Open).collect();
    add(
        spec("decisions_open", HumanLoad, "Decisions open", Unit::Count, Stat::Count),
        open.iter().map(|x| s(1.0, now, ix.decision_dims(x))).collect(),
    );
    let answered = d
        .decisions
        .iter()
        .filter_map(|x| Some(s(secs(x.answered_at?, x.opened_at), x.answered_at?, ix.decision_dims(x))));
    add(
        spec("decision_answer_time", HumanLoad, "Time to answer a decision", Unit::Seconds, Stat::Median),
        answered.collect(),
    );
    add(
        spec("decision_oldest_wait", HumanLoad, "Oldest open decision", Unit::Seconds, Stat::Max),
        open.iter().map(|x| s(secs(now, x.opened_at), now, ix.decision_dims(x))).collect(),
    );
    add(
        spec("gates_waiting", HumanLoad, "Gates waiting", Unit::Count, Stat::Count),
        open.iter().filter(|x| x.gate_for.is_some()).map(|x| s(1.0, now, ix.decision_dims(x))).collect(),
    );
    let queue_prs = d.prs.iter().filter(|p| p.owes_owner_review(&cfg.me.id)).map(|p| s(1.0, now, ix.pr_dims(p)));
    let queue_decisions = open
        .iter()
        .filter(|x| matches!(x.kind, DecisionKind::Approval | DecisionKind::Review))
        .map(|x| s(1.0, now, ix.decision_dims(x)));
    add(
        spec("owner_review_queue", HumanLoad, "Owner review queue", Unit::Count, Stat::Count),
        queue_prs.chain(queue_decisions).collect(),
    );

    let tokens = |r: &Run| r.tokens_total() as f64;
    let per_run =
        d.runs.iter().filter(|r| tokens(r) > 0.0).filter_map(|r| Some(s(tokens(r), r.ended_at?, ix.run_dims(r))));
    add(spec("tokens_per_run", Economics, "Tokens per run", Unit::Tokens, Stat::Median), per_run.collect());
    let per_item = d.works.iter().filter_map(|w| {
        let total: f64 = ix.runs_by_work.get(w.id.as_str()).into_iter().flatten().map(|r| tokens(r)).sum();
        Some(s(total, ix.first_merge(w)?, ix.work_dims(w)))
    });
    add(
        spec("tokens_per_merged_item", Economics, "Tokens per merged item", Unit::Tokens, Stat::Mean),
        per_item.collect(),
    );

    let to_prod = d.releases.iter().flat_map(|rel| {
        rel.work_ids
            .iter()
            .filter_map(|id| ix.works.get(id.as_str()))
            .map(|w| s(secs(rel.recorded_at, w.created_at), rel.recorded_at, ix.work_dims(w)))
    });
    add(
        Spec {
            min_releases: 3,
            ..spec("lead_time_prod", Delivery, "Lead time, created to prod", Unit::Seconds, Stat::Median)
        },
        to_prod.collect(),
    );
    let release_repos = |rel: &Release| -> Vec<String> {
        rel.tags
            .keys()
            .map(|k| {
                cfg.gh
                    .repos
                    .get(k)
                    .map(|entry| crate::gh::GhConfig::repo_name(entry).to_string())
                    .unwrap_or_else(|| k.clone())
            })
            .collect()
    };
    let release_dims =
        |rel: &Release| Dims { repos: release_repos(rel), areas: vec![NONE.into()], agents: vec![NONE.into()] };
    add(
        Spec {
            min_releases: 3,
            ..spec("releases_per_week", Delivery, "Releases per week", Unit::PerWeek, Stat::PerWeek)
        },
        d.releases.iter().map(|rel| s(1.0, rel.recorded_at, release_dims(rel))).collect(),
    );
    let failed_release = |rel: &Release| {
        let repos = release_repos(rel);
        let full: Vec<String> =
            rel.tags.keys().filter_map(|k| cfg.gh.repos.get(k)).filter_map(|e| cfg.gh.repo_full(e).ok()).collect();
        let next = d
            .releases
            .iter()
            .filter(|o| o.recorded_at > rel.recorded_at && o.tags.keys().any(|k| rel.tags.contains_key(k)))
            .map(|o| o.recorded_at)
            .min()
            .unwrap_or(now);
        ix.merged_prs().any(|(p, at)| {
            at > rel.recorded_at
                && at <= next
                && p.title.as_deref().is_some_and(|t| t.starts_with("Revert \""))
                && full.iter().any(|r| p.repo.eq_ignore_ascii_case(r))
        }) || d.reverts.iter().any(|(repo, at)| *at > rel.recorded_at && *at <= next && repos.contains(repo))
    };
    add(
        Spec {
            min_releases: 5,
            ..spec("change_failure_rate", Quality, "Releases followed by a revert", Unit::Ratio, Stat::Mean)
        },
        d.releases
            .iter()
            .map(|rel| s(f64::from(u8::from(failed_release(rel))), rel.recorded_at, release_dims(rel)))
            .collect(),
    );

    KpiReport { at: now, window: window.to_string(), since, by, releases: d.releases.len() as u32, kpis }
}

fn build(spec: Spec, samples: &[Sample], releases: usize, span: Duration, by: Option<KpiBy>) -> Kpi {
    let mut kpi = Kpi {
        id: spec.id.to_string(),
        class: spec.class,
        label: spec.label.to_string(),
        unit: spec.unit,
        stat: spec.stat,
        shown: releases >= spec.min_releases,
        reason: None,
        total: KpiValue { key: "all".into(), value: None, p90: None, n: 0 },
        groups: Vec::new(),
    };
    if !kpi.shown {
        kpi.reason = Some(format!("Shows once {} releases exist ({releases} so far).", spec.min_releases));
        return kpi;
    }
    let all: Vec<f64> = samples.iter().map(|x| x.value).collect();
    kpi.total = value("all", spec.stat, &all, span, false);
    if let Some(by) = by {
        let mut groups: BTreeMap<String, Vec<f64>> = BTreeMap::new();
        for x in samples {
            let keys = match by {
                KpiBy::Repo => x.dims.repos.clone(),
                KpiBy::Area => x.dims.areas.clone(),
                KpiBy::AgentType => x.dims.agents.clone(),
                KpiBy::Week => vec![iso_week(x.at)],
            };
            for k in keys {
                groups.entry(k).or_default().push(x.value);
            }
        }
        kpi.groups = groups.iter().map(|(k, v)| value(k, spec.stat, v, span, by == KpiBy::Week)).collect();
    }
    kpi
}

fn value(key: &str, stat: Stat, v: &[f64], span: Duration, weekly_group: bool) -> KpiValue {
    let mut sorted = v.to_vec();
    sorted.sort_by(f64::total_cmp);
    let n = sorted.len();
    let (value, p90) = match stat {
        _ if n == 0 && !matches!(stat, Stat::Count | Stat::PerWeek) => (None, None),
        Stat::Median => {
            let mid = if n % 2 == 1 { sorted[n / 2] } else { (sorted[n / 2 - 1] + sorted[n / 2]) / 2.0 };
            (Some(mid), Some(sorted[(n * 9).div_ceil(10) - 1]))
        }
        Stat::Mean => (Some(sorted.iter().sum::<f64>() / n as f64), None),
        Stat::Count => (Some(sorted.iter().sum()), None),
        Stat::Max => (sorted.last().copied(), None),
        Stat::PerWeek if weekly_group => (Some(n as f64), None),
        Stat::PerWeek => (Some(n as f64 * 7.0 * 86_400.0 / span.as_secs_f64()), None),
    };
    KpiValue { key: key.to_string(), value: value.map(round), p90: p90.map(round), n: n as u32 }
}

/// To three decimals, and never -0 (a count of nothing is 0).
fn round(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0 + 0.0
}

/// `2026-W45`.
fn iso_week(t: Ts) -> String {
    let dt = time::OffsetDateTime::from_unix_timestamp(t.unix_ms().div_euclid(1000)).expect("timestamp in range");
    let (year, week, _) = dt.to_iso_week_date();
    format!("{year}-W{week:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn medians_and_p90() {
        let v = value("x", Stat::Median, &[5.0, 1.0, 3.0, 2.0], Duration::from_secs(1), false);
        assert_eq!((v.value, v.p90, v.n), (Some(2.5), Some(5.0), 4));
        let ten: Vec<f64> = (1..=10).map(f64::from).collect();
        assert_eq!(value("x", Stat::Median, &ten, Duration::from_secs(1), false).p90, Some(9.0));
        assert_eq!(value("x", Stat::Count, &[], Duration::from_secs(1), false).value, Some(0.0));
        assert_eq!(value("x", Stat::Mean, &[], Duration::from_secs(1), false).value, None);
        let two_a_fortnight = value("x", Stat::PerWeek, &[1.0, 1.0], Duration::from_secs(14 * 86_400), false);
        assert_eq!(two_a_fortnight.value, Some(1.0));
    }

    #[test]
    fn weeks_are_iso() {
        assert_eq!(iso_week("2026-11-03T12:00:00Z".parse().unwrap()), "2026-W45");
        assert_eq!(iso_week("2027-01-01T00:00:00Z".parse().unwrap()), "2026-W53");
    }
}
