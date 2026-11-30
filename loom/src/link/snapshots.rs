//! CER-638: what this laptop knows now and the hub can't rebuild from single events: each card's forecast, waits
//! and PRs, its live sessions and owed reviews, each repo's CI on the target branch, and each day's usage per model.
//! A snapshot is sent only when it changed since the hub last took it (meta `link.snap.<kind>|<key>` keeps its hash);
//! the hub keeps the newest per laptop. A merge whose CI went red after it is sent once, as a fact of its own. Only
//! counts, dates, names and masked short words: never a prompt, a transcript, a command or code.

use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::{Value, json};

use super::Linked;
use super::rules::{Private, export, outcome_of, short_repo};
use crate::clock::Ts;
use crate::domain::model::*;
use crate::domain::ops::{self, Ctx};
use crate::error::Result;
use crate::hub::cards::{RED_AFTER_MERGE, SNAP_CARD, SNAP_CI, SNAP_PERSON, SNAP_USAGE, THIN_SAMPLE};
use crate::hub::model::Fact;
use crate::store::{PrQuery, Reader, RunQuery, WorkQuery};

/// Meta `link.snap.<kind>|<key>`: the hash of the snapshot the hub last took.
pub const SNAP: &str = "link.snap.";
/// Meta: this laptop's own id, the key of its person snapshot (a person may link several laptops).
pub const LAPTOP: &str = "link.laptop";
const DAY: Duration = Duration::from_secs(86_400);
const USAGE_DAYS: u64 = 8;
const MERGED_DAYS: u64 = 14;
const HISTORY_WEEKS: u32 = 8;
const LIST_MAX: usize = 10;

/// Estimated US dollars for a model's tokens at list prices per million tokens (input, output); cache reads at a
/// tenth of input and cache writes at 1.25 times. A model loom doesn't know is priced as a mid-tier one.
pub fn estimate_usd(model: &str, tokens_in: i64, tokens_out: i64, cache_read: i64, cache_write: i64) -> f64 {
    const PRICES: [(&str, f64, f64); 16] = [
        ("opus-5-5", 4.0, 20.0),
        ("opus-5", 5.0, 25.0),
        ("opus-4-8", 5.0, 25.0),
        ("opus-4-7", 5.0, 25.0),
        ("opus-4-6", 5.0, 25.0),
        ("opus-4-5", 5.0, 25.0),
        ("opus-4", 15.0, 75.0),
        ("opus", 5.0, 25.0),
        ("sonnet-5", 2.0, 10.0),
        ("sonnet", 3.0, 15.0),
        ("haiku-5", 0.1, 0.5),
        ("haiku-4", 1.0, 5.0),
        ("haiku", 1.0, 5.0),
        ("fable-5-2", 8.0, 40.0),
        ("fable", 10.0, 50.0),
        ("mythos", 10.0, 50.0),
    ];
    let m = model.to_ascii_lowercase();
    let (_, inp, out) = PRICES.iter().find(|(k, _, _)| m.contains(k)).copied().unwrap_or(("", 3.0, 15.0));
    let usd = (tokens_in as f64 * inp
        + tokens_out as f64 * out
        + cache_read as f64 * inp * 0.1
        + cache_write as f64 * inp * 1.25)
        / 1_000_000.0;
    (usd * 10_000.0).round() / 10_000.0
}

/// One snapshot or once-only fact to send, with the meta key and hash that record it sent.
pub struct Snap {
    pub meta: String,
    pub hash: String,
    pub fact: Fact,
}

fn hash(v: &Value) -> String {
    crate::hub::http::sha256_hex(&v.to_string())[..16].to_string()
}

fn snap(kind: &str, key: &str, outcome: Option<String>, repo: Option<String>, mut data: Value, now: Ts) -> Snap {
    data["key"] = json!(key);
    // When a forecast was made changes every pass; only what it says counts as a change.
    let mut stable = data.clone();
    if let Some(f) = stable.get_mut("forecast").and_then(Value::as_object_mut) {
        f.remove("at");
    }
    let h = hash(&stable);
    let tag = &crate::hub::http::sha256_hex(&format!("{kind}|{key}"))[..12];
    Snap {
        meta: format!("{SNAP}{kind}|{key}"),
        fact: Fact {
            // What it says is in the id too: two snapshots of one thing in the same millisecond are two facts.
            id: format!("snap:{}:{tag}:{}", now.unix_ms(), &h[..8]),
            person_id: String::new(),
            kind: kind.into(),
            outcome_id: outcome,
            work_id: None,
            repo,
            at: now,
            data,
        },
        hash: h,
    }
}

fn date(t: Ts) -> String {
    t.to_string().chars().take(10).collect()
}

/// Every snapshot that differs from what the hub last took.
pub fn changed(r: &dyn Reader, ctx: &Ctx, link: &Linked, private: &Private, laptop: &str) -> Result<Vec<Snap>> {
    let mut all = cards(r, ctx, link, private)?;
    all.push(person(r, ctx, laptop)?);
    all.extend(ci(r, ctx, private)?);
    all.extend(usage(r, ctx, private)?);
    all.extend(red_after_merge(r, ctx, link, private)?);
    let mut out = Vec::new();
    for s in all {
        if r.meta(&s.meta)?.as_deref() != Some(s.hash.as_str()) {
            out.push(s);
        }
    }
    Ok(out)
}

fn cards(r: &dyn Reader, ctx: &Ctx, link: &Linked, private: &Private) -> Result<Vec<Snap>> {
    let all = r.works(&WorkQuery::default())?;
    let mut under: BTreeMap<String, Vec<&Work>> = BTreeMap::new();
    for w in &all {
        if let Some(o) = outcome_of(r, link, &w.id)?
            && (w.id == o || !private.work(r, &w.id)?)
        {
            under.entry(o).or_default().push(w);
        }
    }
    let facts = r.stage_facts(None)?;
    let since = ctx.now.minus(Duration::from_secs(u64::from(HISTORY_WEEKS) * 7 * 86_400));
    let finished = facts.iter().filter(|f| f.stage == "qa_verified" && f.first_at >= since).count() as u32;
    let daily = ops::forecast::daily_throughput(&facts, "qa_verified", ctx.now, HISTORY_WEEKS * 7);
    let deps = ops::team_deps::open(r)?;
    // In prod but not yet through its prod checks: a release carrying it is not verified.
    let unverified: std::collections::BTreeSet<String> = r
        .releases()?
        .into_iter()
        .filter(|x| x.verified_at.is_none() && x.merged_into.is_none())
        .flat_map(|x| x.work_ids)
        .collect();
    let mut out = Vec::new();
    for (id, keep) in under {
        let parts: Vec<&Work> = keep.iter().copied().filter(|w| w.id != id && w.stage != Stage::Cancelled).collect();
        let forecast = forecast(r, ctx, &id, &parts, finished, &daily)?;
        let mut waits = Vec::new();
        for w in keep.iter().filter(|w| !w.stage.is_terminal()) {
            let since = w.state_since.unwrap_or(w.created_at);
            for b in &w.blocked_reasons {
                if let BlockReason::Note { text } = b {
                    waits
                        .push(json!({"kind": "external", "who": "outside", "what": export(text, 120), "since": since}));
                }
            }
        }
        for d in deps.iter().filter(|d| d.met_at.is_none() && keep.iter().any(|w| w.id == d.work)) {
            let since = r.event(d.added)?.map(|e| e.ts).unwrap_or(ctx.now);
            let who = d.on.person.clone().unwrap_or_else(|| d.on.work.clone());
            let what = format!("{} {}", d.on.work, d.until.as_str());
            waits.push(json!({"kind": "person", "who": who, "what": what, "since": since}));
        }
        waits.truncate(LIST_MAX);
        let mut prs = Vec::new();
        for w in &keep {
            for p in r.prs(&PrQuery { work_id: Some(w.id.clone()), ..Default::default() })? {
                if private.repo(&p.repo) || prs.len() >= LIST_MAX {
                    continue;
                }
                let state = p.state.as_str();
                let ci = match (p.state, p.ci) {
                    (PrState::Open | PrState::Draft, CiState::Success) => json!("passing"),
                    (PrState::Open | PrState::Draft, CiState::Failure) => json!("failing"),
                    (PrState::Open | PrState::Draft, CiState::Pending) => json!("pending"),
                    _ => Value::Null,
                };
                prs.push(
                    json!({"url": p.url, "repo": short_repo(&p.repo), "number": p.number, "state": state, "ci": ci}),
                );
            }
        }
        let unchecked: Vec<&str> = parts
            .iter()
            .filter(|w| w.stage == Stage::InProd && unverified.contains(&w.id))
            .map(|w| w.id.as_str())
            .collect();
        let data = json!({"forecast": forecast, "waits": waits, "prs": prs, "unchecked": unchecked});
        out.push(snap(SNAP_CARD, &id, Some(id.clone()), None, data, ctx.now));
    }
    Ok(out)
}

/// The card's finish range: its approved plan's when it has one, else a Monte Carlo over this laptop's measured
/// throughput for the parts not yet verified. The sample is the items verified here in the last eight weeks.
fn forecast(r: &dyn Reader, ctx: &Ctx, id: &str, parts: &[&Work], finished: u32, daily: &[u32]) -> Result<Value> {
    let range = |p50: Ts, p85: Ts, basis: &str| {
        json!({"p50": date(p50), "p85": date(p85), "sample_size": finished, "thin": finished < THIN_SAMPLE,
            "basis": basis, "at": ctx.now})
    };
    if let Some(plan) = ops::proposal::live(r, ctx, id)? {
        let f = &plan.report.forecast;
        let at = |d: f64| ops::report::working_day(ctx.now, d);
        return Ok(range(at(f.p50), at(f.p85), "approved plan, measured pace"));
    }
    let left = parts.iter().filter(|w| w.stage < Stage::QaVerified).count() as u32;
    if parts.is_empty() {
        return Ok(Value::Null);
    }
    match ops::forecast::monte_carlo(daily, left, ops::forecast::RUNS, 0x5eed) {
        Some((p50, p85)) => {
            let at = |d: u64| ctx.now.plus(DAY * d as u32);
            Ok(range(at(p50), at(p85), "throughput of the last 8 weeks"))
        }
        None => Ok(Value::Null),
    }
}

fn person(r: &dyn Reader, ctx: &Ctx, laptop: &str) -> Result<Snap> {
    let fresh = ctx.now.minus(Duration::from_secs(30 * 60));
    let live = r.live_sessions()?.into_iter().filter(|s| !s.is_guest() && s.last_seen_at >= fresh).count();
    let me = ctx.cfg.me.id.as_str();
    let owed: Vec<Pr> = r
        .prs(&PrQuery { states: vec![PrState::Open], ..Default::default() })?
        .into_iter()
        .filter(|p| p.owes_owner_review(me))
        .collect();
    let oldest = owed.iter().filter_map(|p| p.opened_at).min();
    let data = json!({"live_sessions": live, "reviews": owed.len(), "oldest_review": oldest});
    Ok(snap(SNAP_PERSON, laptop, None, None, data, ctx.now))
}

fn merged_recently(r: &dyn Reader, ctx: &Ctx, private: &Private) -> Result<Vec<Pr>> {
    let since = ctx.now.minus(DAY * MERGED_DAYS as u32);
    Ok(r.prs(&PrQuery { states: vec![PrState::Merged], ..Default::default() })?
        .into_iter()
        .filter(|p| p.merged_at.is_some_and(|m| m >= since) && p.merge_sha.is_some() && !private.repo(&p.repo))
        .collect())
}

/// Workflows that failed on a commit and never passed after.
fn failing(runs: &[Deploy]) -> Vec<String> {
    let mut last: BTreeMap<&str, (Option<Ts>, bool)> = BTreeMap::new();
    for d in runs.iter().filter(|d| d.status == "completed") {
        let failed = d.conclusion.as_deref() == Some("failure");
        let at = d.updated_at.or(d.created_at);
        if last.get(d.workflow.as_str()).is_none_or(|(t, _)| at >= *t) {
            last.insert(&d.workflow, (at, failed));
        }
    }
    last.into_iter().filter(|(_, (_, f))| *f).map(|(w, _)| w.to_string()).collect()
}

/// Per repo: the newest merge's runs on its target branch (red when a workflow failed and never passed after), and
/// the oldest run still queued or running on a recent merge.
fn ci(r: &dyn Reader, ctx: &Ctx, private: &Private) -> Result<Vec<Snap>> {
    let mut by: BTreeMap<String, Vec<Pr>> = BTreeMap::new();
    for p in merged_recently(r, ctx, private)? {
        by.entry(p.repo.clone()).or_default().push(p);
    }
    let mut out = Vec::new();
    for (repo, mut prs) in by {
        prs.sort_by_key(|p| p.merged_at);
        let Some(head) = prs.last() else { continue };
        let sha = head.merge_sha.clone().unwrap_or_default();
        let fails = failing(&r.deploys(&repo, &sha)?);
        let mut oldest: Option<(Ts, String, String)> = None;
        for p in &prs {
            for d in r.deploys(&repo, p.merge_sha.as_deref().unwrap_or_default())? {
                let waiting =
                    matches!(d.status.as_str(), "queued" | "in_progress" | "waiting" | "pending" | "requested");
                if let (true, Some(at)) = (waiting, d.created_at)
                    && oldest.as_ref().is_none_or(|(t, _, _)| at < *t)
                {
                    let status = if d.status == "in_progress" { "in_progress" } else { "queued" };
                    oldest = Some((at, d.workflow.clone(), status.into()));
                }
            }
        }
        let running =
            oldest.map(|(since, workflow, status)| json!({"workflow": workflow, "status": status, "since": since}));
        let data = json!({"branch": head.base, "head_sha": sha, "red_on_head": !fails.is_empty(), "failing": fails,
            "oldest_running": running});
        let short = short_repo(&repo);
        out.push(snap(SNAP_CI, &short, None, Some(short.clone()), data, ctx.now));
    }
    Ok(out)
}

/// Tokens and estimated cost per day and model over the last eight days, from the runs here (a run counts on the
/// day it was last seen); runs on private work stay out.
fn usage(r: &dyn Reader, ctx: &Ctx, private: &Private) -> Result<Vec<Snap>> {
    let since = ctx.now.minus(DAY * USAGE_DAYS as u32);
    let runs = r.runs(&RunQuery {
        started_after: Some(since.minus(DAY * 2)),
        states: ExecState::ALL.to_vec(),
        ..Default::default()
    })?;
    let mut by: BTreeMap<(String, String), (i64, f64)> = BTreeMap::new();
    for run in runs.iter().filter(|x| x.last_seen_at >= since && x.tokens_total() > 0) {
        if let Some(w) = &run.work_id
            && private.work(r, w)?
        {
            continue;
        }
        let model = run.model.clone().unwrap_or_else(|| "unknown".into());
        let cost = estimate_usd(&model, run.tokens_in, run.tokens_out, run.cache_read, run.cache_write);
        let e = by.entry((date(run.last_seen_at), model)).or_default();
        e.0 += run.tokens_total();
        e.1 += cost;
    }
    Ok(by
        .into_iter()
        .map(|((day, model), (tokens, cost))| {
            let data =
                json!({"day": day, "model": model, "tokens": tokens, "cost_usd": (cost * 100.0).round() / 100.0});
            snap(SNAP_USAGE, &format!("{day}|{model}"), None, None, data, ctx.now)
        })
        .collect())
}

/// A merge whose runs on the target branch failed after it, once per PR.
fn red_after_merge(r: &dyn Reader, ctx: &Ctx, link: &Linked, private: &Private) -> Result<Vec<Snap>> {
    let mut out = Vec::new();
    for p in merged_recently(r, ctx, private)? {
        let runs = r.deploys(&p.repo, p.merge_sha.as_deref().unwrap_or_default())?;
        let Some(failed) = runs
            .iter()
            .filter(|d| d.conclusion.as_deref() == Some("failure"))
            .filter_map(|d| d.updated_at.or(d.created_at))
            .min()
        else {
            continue;
        };
        if let Some(w) = &p.work_id
            && private.work(r, w)?
        {
            continue;
        }
        let outcome = match &p.work_id {
            Some(w) => outcome_of(r, link, w)?,
            None => None,
        };
        let id = format!("red:{}", &crate::hub::http::sha256_hex(&p.url)[..24]);
        out.push(Snap {
            meta: format!("{SNAP}red|{}", p.url),
            hash: "sent".into(),
            fact: Fact {
                id,
                person_id: String::new(),
                kind: RED_AFTER_MERGE.into(),
                outcome_id: outcome,
                work_id: p.work_id.clone(),
                repo: Some(short_repo(&p.repo)),
                at: failed,
                data: json!({"pr": p.url}),
            },
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::estimate_usd;

    #[test]
    fn cost_is_estimated_from_list_prices() {
        assert_eq!(estimate_usd("claude-opus-5-5", 1_000_000, 1_000_000, 0, 0), 24.0);
        assert_eq!(estimate_usd("claude-sonnet-4-6", 1_000_000, 0, 1_000_000, 0), 3.3);
        assert_eq!(estimate_usd("claude-opus-4-1", 1_000_000, 0, 0, 0), 15.0);
        assert_eq!(estimate_usd("something-new", 0, 1_000_000, 0, 0), 15.0);
    }
}
