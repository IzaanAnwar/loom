//! The planner against a held-out set it was never tuned on (`fixtures/plans-heldout`, written by an
//! independent author from the planning history; imported unchanged). This harness maps the set's plain-TOML fields
//! onto the planner's plan file and facts, maps the set's problem classes onto the planner's check ids, and scores
//! recall, false flags, blocks on good plans, and the "when to plan" nudge. `PLAN_EVAL_PRINT=1` prints every case.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use loom::domain::input::{PlanFile, PlanFileItem, PlanMeta, PlanPhase, Range3};
use loom::domain::planning::{self, Facts, Severity};
use toml::Value;

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures/plans-heldout");

/// The set's problem classes, by the planner's check ids that report them.
fn class_of(check: &str) -> &'static [&'static str] {
    match check {
        "owner" | "unknown_person" => &["unassigned"],
        "concentration" => &["owner_concentration"],
        "overload" => &["overloaded_on_critical_path"],
        "prereq" => &["external_prereq_unowned"],
        "deadline" => &["deadline_before_forecast"],
        "unknowns" | "research" => &["hidden_research"],
        "overlap" => &["parallel_file_overlap"],
        "integration" => &["late_integration"],
        "size" => &["item_too_big"],
        "proof" => &["missing_proof"],
        "layers" => &["layer_split"],
        "review" => &["review_bottleneck"],
        "cycle" => &["dependency_cycle"],
        _ => &[],
    }
}

/// Days since 1970-01-01 of a `YYYY-MM-DD` date.
fn day(s: &str) -> i64 {
    let mut p = s.split('-').map(|x| x.parse::<i64>().unwrap());
    let (y, m, d) = (p.next().unwrap(), p.next().unwrap(), p.next().unwrap());
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Working days (Monday to Friday) from `a` up to `b`; negative when `b` is earlier.
fn working_days(a: &str, b: &str) -> f64 {
    let (x, y) = (day(a), day(b));
    let (lo, hi, sign) = if x <= y { (x, y, 1.0) } else { (y, x, -1.0) };
    let n = (lo..hi).filter(|d| (d + 3).rem_euclid(7) < 5).count();
    sign * n as f64
}

fn s(v: &Value, k: &str) -> Option<String> {
    v.get(k).and_then(Value::as_str).map(str::to_string)
}

fn f(v: &Value, k: &str) -> Option<f64> {
    v.get(k).and_then(|x| x.as_float().or_else(|| x.as_integer().map(|i| i as f64)))
}

fn list(v: &Value, k: &str) -> Vec<String> {
    v.get(k).and_then(Value::as_array).map_or_else(Vec::new, |a| {
        a.iter().filter_map(Value::as_str).map(str::to_string).collect()
    })
}

fn range(v: &Value) -> Option<Range3> {
    let (low, high) = (f(v, "low")?, f(v, "high")?);
    Some(Range3 { low, likely: f(v, "likely").unwrap_or((low + high) / 2.0), high })
}

/// The set's plan file as the planner's plan and facts.
fn load(case: &Value) -> (PlanFile, Facts) {
    let meta = case.get("plan").unwrap();
    let start = s(meta, "start").unwrap_or_else(|| "2026-11-25".into());
    let mut facts = Facts { builders: 2, ..Default::default() };
    for p in case.get("person").and_then(Value::as_array).into_iter().flatten() {
        let name = s(p, "name").unwrap();
        if s(p, "kind").as_deref() == Some("agent") {
            facts.agents.push(name.clone());
        } else {
            facts.people.push(name.clone());
        }
        let areas: BTreeMap<String, f64> = list(p, "areas").into_iter().map(|a| (a, 1.0)).collect();
        facts.history.insert(name.clone(), areas);
        facts.load.insert(name.clone(), f(p, "open_items").unwrap_or(0.0));
        facts.capacity.insert(name.clone(), f(p, "capacity_days_per_week").unwrap_or(5.0));
        facts.reviews_waiting.insert(name.clone(), f(p, "reviews_waiting").unwrap_or(0.0));
        if let Some(h) = f(p, "median_review_wait_hours") {
            facts.review_wait.insert(name.clone(), h / 8.0);
        }
        if let Some(c) = f(p, "median_cycle_days") {
            facts.cycle_days.insert(name.clone(), c);
        }
    }
    let plan_meta = PlanMeta {
        outcome: s(meta, "outcome").unwrap_or_default(),
        ask: s(meta, "ask").unwrap_or_default(),
        deadline: s(meta, "deadline"),
        deadline_type: s(meta, "deadline_type"),
        integration_owner: s(meta, "integration_owner"),
        ..Default::default()
    };
    if let Some(d) = &plan_meta.deadline {
        facts.days_to_deadline = Some(working_days(&start, d));
    }
    let phases = case
        .get("phase")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|p| PlanPhase {
            key: s(p, "key").unwrap(),
            title: s(p, "title").unwrap_or_default(),
            exit: s(p, "exit").unwrap_or_default(),
            evidence: s(p, "evidence"),
        })
        .collect();
    let raw: Vec<&Value> = case.get("item").and_then(Value::as_array).unwrap().iter().collect();
    let mut feeds: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut items = Vec::new();
    for i in &raw {
        let key = s(i, "key").unwrap();
        let mut item: PlanFileItem = toml::from_str(&format!("key = {key:?}\ntitle = \"\"")).unwrap();
        item.title = s(i, "title").unwrap_or_default();
        item.body = s(i, "body").unwrap_or_default();
        let repos = list(i, "repos");
        item.repo = s(i, "repo").or_else(|| repos.first().cloned());
        item.accountable = s(i, "accountable");
        item.executor = s(i, "executor");
        item.reviewer = s(i, "reviewer");
        item.second = s(i, "second");
        item.phase = s(i, "phase");
        item.areas = list(i, "areas");
        item.blocked_by = list(i, "blocked_by");
        item.proofs = list(i, "proofs");
        item.paths = list(i, "paths");
        item.estimate = i.get("estimate").and_then(range);
        let kind = s(i, "plan_kind").unwrap_or_else(|| "slice".into());
        item.plan_kind = Some(
            match kind.as_str() {
                "slice" | "contract" => "task",
                "spike" => "research",
                "external" | "decision" => "prereq",
                other => other,
            }
            .to_string(),
        );
        match kind.as_str() {
            "spike" => {
                let t = f(i, "timebox").unwrap_or(1.0);
                item.estimate = Some(Range3 { low: t, likely: t, high: t });
                item.question = Some(item.title.clone());
                for fed in list(i, "feeds") {
                    feeds.entry(fed).or_default().push(key.clone());
                }
            }
            "external" => {
                // Lead time runs from `started` (or the plan's start): what is left of it from the plan's start.
                let since = s(i, "started").map_or(0.0, |d| working_days(&d, &start).max(0.0));
                item.lead_time = i.get("lead_time").and_then(range).map(|r| Range3 {
                    low: (r.low - since).max(0.0),
                    likely: (r.likely - since).max(0.0),
                    high: (r.high - since).max(0.0),
                });
            }
            "decision" => {
                let d = s(i, "due_by").map_or(0.0, |d| working_days(&start, &d).max(0.0));
                item.lead_time = Some(Range3 { low: 0.0, likely: d, high: d });
            }
            _ => {}
        }
        items.push(item);
    }
    for i in &mut items {
        if let Some(from) = feeds.get(&i.key) {
            for k in from {
                if !i.blocked_by.contains(k) {
                    i.blocked_by.push(k.clone());
                }
            }
        }
    }
    (PlanFile { plan: plan_meta, phases, items }, facts)
}

#[derive(Default)]
struct Totals {
    problems: usize,
    hits: usize,
    soft: usize,
    false_flags: usize,
    good_blocks: usize,
    lines: Vec<String>,
}

fn score_plans() -> Totals {
    let mut t = Totals::default();
    let dir = Path::new(DIR).join("plans");
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|n| n.ends_with(".toml") && !n.ends_with(".expect.toml"))
        .collect();
    names.sort();
    for name in names {
        let case: Value = toml::from_str(&std::fs::read_to_string(dir.join(&name)).unwrap()).unwrap();
        let expect: Value =
            toml::from_str(&std::fs::read_to_string(dir.join(name.replace(".toml", ".expect.toml"))).unwrap()).unwrap();
        let (plan, facts) = load(&case);
        let r = planning::report(&plan, &facts);
        let found: Vec<(&'static [&'static str], &planning::Finding)> =
            r.findings.iter().map(|f| (class_of(&f.check), f)).collect();
        let mut line = format!(
            "{name} (likely {}, at the latest {}, {} days to the date):",
            r.forecast.p50,
            r.forecast.p85,
            facts.days_to_deadline.map_or("no".into(), |d| d.to_string())
        );
        for p in expect.get("problem").and_then(Value::as_array).into_iter().flatten() {
            t.problems += 1;
            let mut classes = vec![s(p, "class").unwrap()];
            classes.extend(list(p, "also_accept"));
            let items: BTreeSet<String> = list(p, "items").into_iter().collect();
            let plan_level = items.contains("plan");
            let block = s(p, "min_severity").as_deref() == Some("block");
            let hit = found.iter().filter(|(c, f)| {
                c.iter().any(|c| classes.iter().any(|x| x == c))
                    && (plan_level || f.items.iter().chain(&f.item).any(|k| items.contains(k)))
            });
            let sev: Vec<bool> = hit.map(|(_, f)| f.severity == Severity::Block).collect();
            if sev.is_empty() {
                line.push_str(&format!(" MISS {}", classes[0]));
            } else if block && !sev.iter().any(|b| *b) {
                t.soft += 1;
                line.push_str(&format!(" soft {}", classes[0]));
            } else {
                t.hits += 1;
                line.push_str(&format!(" hit {}", classes[0]));
            }
        }
        let banned: BTreeSet<String> = list(&expect, "must_not_flag").into_iter().collect();
        for (c, f) in &found {
            if c.iter().any(|c| banned.contains(*c)) {
                t.false_flags += 1;
                line.push_str(&format!(" FALSE {}({})", c[0], f.id));
            }
        }
        if expect.get("must_not_block").and_then(Value::as_bool) == Some(true) {
            for f in r.findings.iter().filter(|f| f.severity == Severity::Block) {
                t.good_blocks += 1;
                line.push_str(&format!(" BLOCK {}", f.id));
            }
        }
        t.lines.push(line);
    }
    t
}

fn score_nudge() -> (usize, usize, usize, usize, Vec<String>) {
    let (mut tp, mut fp, mut fneg, mut tn) = (0, 0, 0, 0);
    let mut misses = Vec::new();
    let mut hist: BTreeMap<(i32, bool), u32> = BTreeMap::new();
    for l in std::fs::read_to_string(Path::new(DIR).join("nudge/prompts.jsonl")).unwrap().lines() {
        let v: serde_json::Value = serde_json::from_str(l).unwrap();
        let text = v["text"].as_str().unwrap();
        let want = v["plan_worthy"].as_bool().unwrap();
        let keys = loom::domain::item_key::ItemKeys::new(["ITEM"]);
        let got = planning::states_outcome(text, &keys);
        *hist.entry((planning::nudge_score(text, &keys), want)).or_insert(0) += 1;
        match (want, got) {
            (true, true) => tp += 1,
            (false, true) => {
                fp += 1;
                let n = planning::nudge_score(text, &keys);
                misses.push(format!("false nudge ({}, {n}): {}", v["origin"], &text[..text.len().min(90)]));
            }
            (true, false) => {
                fneg += 1;
                let n = planning::nudge_score(text, &keys);
                misses.push(format!("missed ({}, {n}): {}", v["origin"], &text[..text.len().min(90)]));
            }
            (false, false) => tn += 1,
        }
    }
    misses.push(format!("scores (score, plan-worthy) → prompts: {hist:?}"));
    (tp, fp, fneg, tn, misses)
}

/// The held-out numbers; the thresholds are what the planner reached on the set, so a change that loses ground
/// fails here.
#[test]
fn the_planner_on_the_held_out_set() {
    let t = score_plans();
    let (tp, fp, fneg, tn, misses) = score_nudge();
    let precision = tp as f64 / (tp + fp).max(1) as f64;
    let recall = tp as f64 / (tp + fneg).max(1) as f64;
    let report = format!(
        "plans: {}/{} planted problems hit ({} more found below the expected severity), {} false flags, {} blocks on \
         good plans\nnudge: precision {precision:.2}, recall {recall:.2} ({tp} tp, {fp} fp, {fneg} fn, {tn} tn)",
        t.hits, t.problems, t.soft, t.false_flags, t.good_blocks
    );
    eprintln!("{report}");
    if std::env::var_os("PLAN_EVAL_PRINT").is_some() {
        for l in t.lines.iter().chain(&misses) {
            eprintln!("  {l}");
        }
    }
    // What the planner reached on 2026-11-24 (before: 9/17 hits, 10 false flags, 13 blocks on good plans; nudge
    // precision 1.00, recall 0.03). A change that loses ground fails here; the cases themselves are never edited.
    assert!(t.hits >= 17 && t.false_flags <= 1 && t.good_blocks == 0, "{report}");
    assert!(precision >= 0.85 && recall >= 0.85, "{report}");
}
