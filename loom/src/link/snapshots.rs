//! What this laptop knows now and the hub can't rebuild from single events: each card's forecast, waits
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
use crate::domain::item_key::Labels;
use crate::domain::model::*;
use crate::domain::ops::{self, Ctx};
use crate::error::Result;
use crate::hub::cards::{RED_AFTER_MERGE, SNAP_CARD, SNAP_CI, SNAP_PERSON, SNAP_USAGE, THIN_SAMPLE};
use crate::hub::model::Fact;
use crate::store::{PrQuery, Reader, WorkQuery};

/// Meta `link.snap.<kind>|<key>`: the hash of the snapshot the hub last took.
pub const SNAP: &str = "link.snap.";
/// Meta: this laptop's own id, the key of its person snapshot (a person may link several laptops).
pub const LAPTOP: &str = "link.laptop";
const DAY: Duration = Duration::from_secs(86_400);
const USAGE_DAYS: u64 = 8;
const MERGED_DAYS: u64 = 14;
const HISTORY_WEEKS: u32 = 8;
const LIST_MAX: usize = 10;
/// Moved items under no card whose labels the person snapshot carries.
const LABELS_MAX: usize = 100;

/// Estimated US dollars for a model's tokens at list prices per million tokens (input, output, cache read); cache
/// writes at 1.25 times input. A model loom doesn't know is priced as a mid-tier one. The first row whose name the
/// model id contains wins, so a version comes before its family.
pub fn estimate_usd(model: &str, tokens_in: i64, tokens_out: i64, cache_read: i64, cache_write: i64) -> f64 {
    const PRICES: [(&str, f64, f64, f64); 18] = [
        ("opus-5-5", 4.0, 20.0, 0.2),
        ("opus-5", 5.0, 25.0, 0.5),
        ("opus-4-8", 5.0, 25.0, 0.5),
        ("opus-4-7", 5.0, 25.0, 0.5),
        ("opus-4-6", 5.0, 25.0, 0.5),
        ("opus-4-5", 5.0, 25.0, 0.5),
        ("opus-4", 15.0, 75.0, 1.5),
        ("opus", 5.0, 25.0, 0.5),
        ("sonnet-5-5", 2.0, 10.0, 0.1),
        ("sonnet-5", 2.0, 10.0, 0.2),
        ("sonnet", 3.0, 15.0, 0.3),
        ("haiku-5", 0.1, 0.5, 0.01),
        ("haiku-4", 1.0, 5.0, 0.1),
        ("haiku", 1.0, 5.0, 0.1),
        ("fable-5-2", 8.0, 40.0, 0.2),
        ("fable", 10.0, 50.0, 1.0),
        ("mythos-5-2", 8.0, 40.0, 0.2),
        ("mythos", 10.0, 50.0, 1.0),
    ];
    let m = model.to_ascii_lowercase();
    let (_, inp, out, read) = PRICES.iter().find(|(k, ..)| m.contains(k)).copied().unwrap_or(("", 3.0, 15.0, 0.3));
    let usd = (tokens_in as f64 * inp
        + tokens_out as f64 * out
        + cache_read as f64 * read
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
    let labels = Labels::load(r)?;
    let mut all = cards(r, ctx, link, private, &labels)?;
    all.push(person(r, ctx, link, private, &labels, laptop)?);
    all.extend(ci(r, ctx, private)?);
    all.extend(usage(r, ctx, private, laptop)?);
    all.extend(red_after_merge(r, ctx, link, private)?);
    let mut out = Vec::new();
    for s in all {
        if r.meta(&s.meta)?.as_deref() != Some(s.hash.as_str()) {
            out.push(s);
        }
    }
    Ok(out)
}

fn cards(r: &dyn Reader, ctx: &Ctx, link: &Linked, private: &Private, labels: &Labels) -> Result<Vec<Snap>> {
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
                if private.repo(&p.repo) || !p.url.starts_with("https://") || prs.len() >= LIST_MAX {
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
        let mut data = json!({"key": id, "forecast": forecast, "waits": waits, "prs": prs, "unchecked": unchecked});
        with_labels(&mut data, labels, keep.iter().map(|w| w.id.as_str()));
        let data = fit(data);
        let mut s = snap(SNAP_CARD, &id, Some(id.clone()), None, data, ctx.now);
        // Sent again once a week even unchanged: the hub sets aside a card's snapshot older than two weeks (a laptop
        // unlinked since must not hold a card), so a live laptop's stays fresh.
        s.hash = format!("{}.{}", s.hash, ctx.now.unix_ms() / (7 * 86_400_000));
        out.push(s);
    }
    Ok(out)
}

/// A snapshot cut to what the hub takes (`FACT_DATA_MAX`): the labels of moved items go first (without one the hub
/// shows the part's first id), then a card's PRs, then its waits, then the parts not yet through their prod checks,
/// each from the end, so it is never set aside whole.
fn fit(mut data: Value) -> Value {
    for list in ["labels", "prs", "waits", "unchecked"] {
        while data.to_string().len() > crate::hub::api::FACT_DATA_MAX {
            let cut = match data.get_mut(list) {
                Some(Value::Array(items)) => items.pop().is_some(),
                Some(Value::Object(labels)) => {
                    labels.keys().next_back().cloned().and_then(|k| labels.remove(&k)).is_some()
                }
                _ => false,
            };
            if !cut {
                break;
            }
        }
    }
    data
}

/// Adds `labels`, {first id: label}, for the items among `ids` that `loom work rekey` moved: what the hub shows them
/// as (`cards::ItemLabels`). Left out when none moved, so a board that never rekeyed sends what it always did.
fn with_labels<'a>(data: &mut Value, labels: &Labels, ids: impl Iterator<Item = &'a str>) {
    let shown: serde_json::Map<String, Value> =
        ids.filter(|id| labels.show(id) != *id).map(|id| (id.to_string(), json!(labels.show(id)))).collect();
    if !shown.is_empty() {
        data["labels"] = Value::Object(shown);
    }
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

/// This laptop's own snapshot: its live sessions, the reviews its owner owes, and the labels of its moved items
/// under no card (the person's other work on the hub): the `LABELS_MAX` most recently changed.
fn person(r: &dyn Reader, ctx: &Ctx, link: &Linked, private: &Private, labels: &Labels, laptop: &str) -> Result<Snap> {
    let fresh = ctx.now.minus(Duration::from_secs(30 * 60));
    let live = r.live_sessions()?.into_iter().filter(|s| !s.is_guest() && s.last_seen_at >= fresh).count();
    let me = ctx.cfg.me.id.as_str();
    let owed: Vec<Pr> = r
        .prs(&PrQuery { states: vec![PrState::Open], ..Default::default() })?
        .into_iter()
        .filter(|p| p.owes_owner_review(me))
        .collect();
    let oldest = owed.iter().filter_map(|p| p.opened_at).min();
    let mut other = Vec::new();
    for (id, _) in labels.moved() {
        let Some(w) = r.work(id)? else { continue };
        if w.parent_id.is_none() && outcome_of(r, link, id)?.is_none() && !private.work(r, id)? {
            other.push((w.state_since.unwrap_or(w.created_at), w.id));
        }
    }
    other.sort_by(|a, b| b.cmp(a));
    other.truncate(LABELS_MAX);
    let mut data = json!({"live_sessions": live, "reviews": owed.len(), "oldest_review": oldest});
    with_labels(&mut data, labels, other.iter().map(|(_, id)| id.as_str()));
    let data = fit(data);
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
        // When the head merged: the hub shows the newest head any laptop saw, not the newest report.
        let data = json!({"branch": head.base, "head_sha": sha, "merged_at": head.merged_at,
            "red_on_head": !fails.is_empty(), "failing": fails, "oldest_running": running});
        let short = short_repo(&repo);
        out.push(snap(SNAP_CI, &short, None, Some(short.clone()), data, ctx.now));
    }
    Ok(out)
}

/// Tokens and estimated cost per day and model over the last eight whole days, from the runs' usage events here:
/// each event adds what it changed on the day it happened (an exact count replaces the run's total so far, so it adds
/// the difference), so a run across midnight counts each day's own share once. Keyed by this laptop as well, so a
/// person's two laptops add up; a day sent before and empty now is sent again as zero. Runs on private work stay out.
fn usage(r: &dyn Reader, ctx: &Ctx, private: &Private, laptop: &str) -> Result<Vec<Snap>> {
    let first = date(ctx.now.minus(DAY * USAGE_DAYS as u32));
    let since: Ts = format!("{first}T00:00:00Z").parse().unwrap_or(ctx.now);
    let kinds = vec![crate::domain::event::ty::RUN_USAGE.to_string()];
    let recent = r.events(&crate::store::EventQuery { kinds: kinds.clone(), since: Some(since), ..Default::default() })?;
    let runs: std::collections::BTreeSet<String> = recent.iter().filter_map(|e| e.run_id.clone()).collect();
    // (day, model) -> tokens in, out, cache read, cache write.
    let mut by: BTreeMap<(String, String), [i64; 4]> = BTreeMap::new();
    for id in runs {
        let Some(run) = r.run(&id)? else { continue };
        if let Some(w) = &run.work_id
            && private.work(r, w)?
        {
            continue;
        }
        let model = run.model.clone().unwrap_or_else(|| "unknown".into());
        let model: String = model.chars().take(100).collect();
        let events = r.events(&crate::store::EventQuery { kinds: kinds.clone(), run_id: Some(id), ..Default::default() })?;
        let (mut total, mut exact) = ([0i64; 4], false);
        for e in events {
            let n = |k: &str| e.data.get(k).and_then(Value::as_i64).unwrap_or(0);
            let counts = [n("tokens_in"), n("tokens_out"), n("cache_read"), n("cache_write")];
            let before = total;
            // As the run's own totals are kept (`project`): exact replaces, a turn adds until an exact count came.
            if e.data.get("exact").and_then(Value::as_bool) == Some(true) {
                (total, exact) = (counts, true);
            } else if !exact {
                for (t, c) in total.iter_mut().zip(counts) {
                    *t += c;
                }
            }
            if e.ts < since {
                continue;
            }
            let day = by.entry((date(e.ts), model.clone())).or_default();
            for (i, d) in day.iter_mut().enumerate() {
                *d += total[i] - before[i];
            }
        }
    }
    let mut rows: BTreeMap<String, Value> = BTreeMap::new();
    for ((day, model), [tin, tout, read, write]) in by {
        if [tin, tout, read, write] == [0; 4] {
            continue;
        }
        let cost = estimate_usd(&model, tin, tout, read, write);
        let data = json!({"day": day, "model": model, "tokens": tin + tout + read + write,
            "cost_usd": (cost * 100.0).round() / 100.0});
        rows.insert(format!("{laptop}|{day}|{model}"), data);
    }
    // Keys sent before for a day still in the window and with nothing now: zero, so the hub never keeps an old count.
    let sent = format!("{SNAP}{SNAP_USAGE}|");
    for (k, _) in r.meta_prefix(&sent)? {
        let key = &k[sent.len()..];
        let mut parts = key.splitn(3, '|');
        let (Some(l), Some(day), Some(model)) = (parts.next(), parts.next(), parts.next()) else { continue };
        if l == laptop && day >= first.as_str() && !rows.contains_key(key) {
            rows.insert(key.to_string(), json!({"day": day, "model": model, "tokens": 0, "cost_usd": 0.0}));
        }
    }
    Ok(rows.into_iter().map(|(key, data)| snap(SNAP_USAGE, &key, None, None, data, ctx.now)).collect())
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
        if !p.url.starts_with("https://") {
            continue;
        }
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
    use super::{estimate_usd, fit};
    use serde_json::json;

    #[test]
    fn a_card_snapshot_is_cut_to_what_the_hub_takes_keeping_its_unchecked_parts() {
        let prs: Vec<_> = (0..60)
            .map(|n| json!({"url": format!("https://github.com/acme/acme-app/pull/{n}{}", "9".repeat(40)),
                "repo": "acme-app", "number": n, "state": "open", "ci": "passing"}))
            .collect();
        let waits: Vec<_> = (0..20)
            .map(|n| json!({"kind": "external", "who": "outside", "what": "w".repeat(120), "since": format!("{n}")}))
            .collect();
        let data = fit(json!({"key": "TEAM-1", "forecast": null, "waits": waits, "prs": prs, "unchecked": ["ENG-1"]}));
        assert!(data.to_string().len() <= crate::hub::api::FACT_DATA_MAX);
        assert_eq!(data["unchecked"], json!(["ENG-1"]), "the prod-check list goes last");
        assert!(data["prs"].as_array().unwrap().len() < 60, "PRs are cut first");
        assert_eq!(data["waits"].as_array().unwrap().len(), 20, "waits stay while cutting PRs is enough");
    }

    /// S25: a label is what the hub can best do without (the part shows its first id), so a card with many moved
    /// parts loses labels before any PR or wait.
    #[test]
    fn a_card_snapshot_cuts_its_labels_before_its_prs_and_waits() {
        let prs: Vec<_> = (0..10)
            .map(|n| json!({"url": format!("https://github.com/acme/acme-app/pull/{n}"), "repo": "acme-app",
                "number": n, "state": "open", "ci": "passing"}))
            .collect();
        let waits: Vec<_> = (0..5)
            .map(|n| json!({"kind": "external", "who": "outside", "what": "w".repeat(120), "since": format!("{n}")}))
            .collect();
        let labels: serde_json::Map<String, serde_json::Value> =
            (1..=200).map(|n| (format!("ITEM-{n}"), json!(format!("OPS-{n}")))).collect();
        let data = fit(json!({"key": "TEAM-1", "forecast": null, "waits": waits, "prs": prs, "unchecked": ["ENG-1"],
            "labels": labels}));
        assert!(data.to_string().len() <= crate::hub::api::FACT_DATA_MAX);
        assert_eq!(data["prs"].as_array().unwrap().len(), 10, "every PR stays");
        assert_eq!(data["waits"].as_array().unwrap().len(), 5, "every wait stays");
        assert_eq!(data["unchecked"], json!(["ENG-1"]));
        let kept = data["labels"].as_object().unwrap().len();
        assert!(kept > 0 && kept < 200, "only labels are cut, and only as many as needed: {kept}");
    }

    #[test]
    fn cost_is_estimated_from_list_prices() {
        assert_eq!(estimate_usd("claude-opus-5-5", 1_000_000, 1_000_000, 0, 0), 24.0);
        assert_eq!(estimate_usd("claude-sonnet-4-6", 1_000_000, 0, 1_000_000, 0), 3.3);
        assert_eq!(estimate_usd("claude-opus-4-1", 1_000_000, 0, 0, 0), 15.0);
        assert_eq!(estimate_usd("something-new", 0, 1_000_000, 0, 0), 15.0);
        assert_eq!(estimate_usd("claude-haiku-5-5", 1_000_000, 1_000_000, 0, 0), 0.6, "Haiku 5.5 lists at 0.10/0.50");
        assert_eq!(estimate_usd("claude-mythos-5-2", 1_000_000, 0, 0, 0), 8.0);
        assert_eq!(estimate_usd("claude-opus-5-5", 0, 0, 1_000_000, 0), 0.2, "cache reads at their own price");
        assert_eq!(estimate_usd("claude-sonnet-5-5", 0, 0, 1_000_000, 0), 0.1);
    }
}
