//! Plans good enough to assign big work across humans and agents (CER-489). Pure over a plan file and the facts
//! about the people and the repos: `report` proposes owners for unassigned items from measured history and load,
//! forecasts P50/P85 finish days with a resource-levelled Monte Carlo (each person does one thing at a time, agents
//! share the builder slots, outside waits use nobody's capacity), finds the critical path, and runs the checks. A
//! check that blocks keeps `work decompose --propose` from reaching the owner until the planner fixes the plan.
//! People are described by waits, load and measured cycle times, never by ability.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::domain::input::{PlanFile, PlanFileItem, Range3};

/// What the checks and the forecast know besides the plan.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Facts {
    /// Configured people (`[self]`, `[team]`); `agent` is always a valid executor.
    pub people: Vec<String>,
    /// The parent's existing children; each should appear as an item's `existing`.
    pub children: Vec<String>,
    /// Work already running outside the plan that the plan's items must not collide with.
    pub running: Vec<Running>,
    /// Per person, a speed multiplier on estimates (actual over estimated build time, partially pooled); 1.0 when
    /// unknown.
    pub pace: BTreeMap<String, f64>,
    /// Per person, the areas and repos they shipped in, with a weight that decays with age.
    pub history: BTreeMap<String, BTreeMap<String, f64>>,
    /// Per person, work open now (items in progress, open PRs, open Jira issues).
    pub load: BTreeMap<String, f64>,
    /// Waiting for a review, working days.
    pub review: Option<Range3>,
    /// Agent builders that run at once.
    pub builders: u32,
    /// Working days from the plan's start to its deadline, when it has one.
    pub days_to_deadline: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Running {
    /// The person or session it belongs to, and what it is (`app#617`, `ENG-153`).
    pub who: String,
    pub what: String,
    pub paths: Vec<String>,
    pub areas: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Block,
    Warn,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Finding {
    /// `check` or `check:item`, what an owner's acceptance names.
    pub id: String,
    pub check: String,
    pub severity: Severity,
    pub item: Option<String>,
    pub text: String,
    /// The owner accepted it (`[plan] accepted`); it stays visible.
    pub accepted: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Assignment {
    pub item: String,
    pub person: String,
    pub why: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ItemForecast {
    pub key: String,
    pub p50: f64,
    pub p85: f64,
    pub critical: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Forecast {
    /// Working days from the start.
    pub p50: f64,
    pub p85: f64,
    pub items: Vec<ItemForecast>,
    /// Phase key to (P50, P85) of its last item.
    pub phases: BTreeMap<String, (f64, f64)>,
    /// The longest chain through the levelled schedule, first to last.
    pub critical_path: Vec<String>,
    /// "cold start" when no measured pace was used.
    pub basis: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub assignments: Vec<Assignment>,
    pub forecast: Forecast,
    pub findings: Vec<Finding>,
    /// Block findings the owner hasn't accepted: `--propose` refuses while any remain.
    pub blocking: usize,
}

const CHECKS_NEVER_ACCEPTED: &[&str] = &["cycle", "owner", "unknown_person"];
/// Words that name something from outside the code: a login, an account, an approval, an outside party, or a time
/// window (a daily job, a lease). `*` ends a stem; the rest match as whole words or phrases.
const PREREQ_WORDS: &[&str] = &[
    "login*",
    "credential*",
    "account",
    "accounts",
    "approval",
    "approv*",
    "accredit*",
    "agreement*",
    "signed",
    "certificate*",
    "deposit*",
    "listed",
    "listing",
    "access to",
    "api key*",
    "secret*",
    "licen*",
    "vendor*",
    "counsel",
    "rights",
    "delegation",
    "daily",
    "cron",
    "lease",
    "purge*",
    "invoice*",
];
const UNKNOWN_WORDS: &[&str] = &["tbd", "figure out", "investigat*", "unclear", "unknown", "not sure", "find out"];

/// The first of `words` in `text` (lower case) as a whole word or phrase, or as a stem when it ends with `*`.
fn find_word(text: &str, words: &[&'static str]) -> Option<&'static str> {
    let bounded = |at: usize, len: usize, stem: bool| {
        let before = text[..at].chars().next_back();
        let after = text[at + len..].chars().next();
        before.is_none_or(|c| !c.is_alphanumeric()) && (stem || after.is_none_or(|c| !c.is_alphanumeric()))
    };
    words.iter().copied().find(|w| {
        let (needle, stem) = match w.strip_suffix('*') {
            Some(s) => (s, true),
            None => (*w, false),
        };
        text.match_indices(needle).any(|(at, m)| bounded(at, m.len(), stem))
    })
}
const TRIALS: usize = 1000;
/// Effort an item without an estimate is assumed to take, working days.
const DEFAULT_ESTIMATE: Range3 = Range3 { low: 1.0, likely: 2.0, high: 4.0 };
const DEFAULT_REVIEW: Range3 = Range3 { low: 0.2, likely: 0.5, high: 2.0 };
/// The busiest share of capacity a plan books before it warns (A5: queues explode near full utilisation).
const UTILISATION: f64 = 0.75;
/// A human item past this many likely working days is too big to integrate early.
const MAX_HUMAN_DAYS: f64 = 5.0;

fn kind(i: &PlanFileItem) -> &str {
    i.plan_kind.as_deref().unwrap_or("task")
}

fn is_person(f: &Facts, who: &str) -> bool {
    f.people.iter().any(|p| p.eq_ignore_ascii_case(who))
}

fn text_of(i: &PlanFileItem) -> String {
    format!("{} {}", i.title, i.body).to_lowercase()
}

/// The whole report: assignments first (the checks read owners), then the forecast (the checks read the critical
/// path), then the checks.
pub fn report(plan: &PlanFile, facts: &Facts) -> Report {
    let assignments = assign(plan, facts);
    let mut assigned = plan.clone();
    for a in &assignments {
        if let Some(i) = assigned.items.iter_mut().find(|i| i.key == a.item) {
            i.accountable = Some(a.person.clone());
        }
    }
    let forecast = forecast(&assigned, facts);
    let mut findings = check(&assigned, facts, &forecast);
    for f in &mut findings {
        f.accepted = !CHECKS_NEVER_ACCEPTED.contains(&f.check.as_str())
            && plan.plan.accepted.iter().any(|a| {
                a.split(':').take(2).collect::<Vec<_>>().join(":") == f.id
                    || a.split_once(':').is_some_and(|(id, _)| id.trim() == f.id)
            });
    }
    let blocking = findings.iter().filter(|f| f.severity == Severity::Block && !f.accepted).count();
    Report { assignments, forecast, findings, blocking }
}

/// Owners for items that have none, from who shipped in the item's repo and areas (decayed) and who carries
/// less now; each with its reasons. Items keep the owner the plan gave them.
pub fn assign(plan: &PlanFile, facts: &Facts) -> Vec<Assignment> {
    let mut load = facts.load.clone();
    let mut out = Vec::new();
    for i in &plan.items {
        if i.accountable.as_deref().is_some_and(|a| !a.is_empty() && a != "?") {
            *load.entry(i.accountable.clone().unwrap_or_default()).or_default() += 1.0;
        }
    }
    for i in plan.items.iter().filter(|i| i.accountable.as_deref().is_none_or(|a| a.is_empty() || a == "?")) {
        let keys: Vec<String> = i.repo.iter().chain(&i.areas).map(|s| s.to_lowercase()).collect();
        let fit = |p: &str| -> f64 {
            facts.history.get(p).map_or(0.0, |h| keys.iter().filter_map(|k| h.get(k)).sum::<f64>())
        };
        let best = facts.people.iter().max_by(|a, b| {
            let score = |p: &str| fit(p) - 0.5 * load.get(p).copied().unwrap_or(0.0);
            score(a).total_cmp(&score(b)).then_with(|| b.cmp(a))
        });
        let Some(p) = best else { continue };
        let shipped = fit(p);
        let open = load.get(p).copied().unwrap_or(0.0);
        let why = if shipped > 0.0 {
            format!("shipped in {} (weight {shipped:.1}, recent work counts more); {open:.0} open now", keys.join(", "))
        } else {
            format!("no one has history in {}: the lightest load ({open:.0} open now)", keys.join(", "))
        };
        *load.entry(p.clone()).or_default() += 1.0;
        out.push(Assignment { item: i.key.clone(), person: p.clone(), why });
    }
    out
}

/// A small deterministic generator: the same plan forecasts the same numbers.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }

    /// A triangular draw over (low, likely, high).
    fn tri(&mut self, r: Range3) -> f64 {
        let (a, c, b) = (r.low, r.likely.clamp(r.low, r.high.max(r.low)), r.high.max(r.low));
        if b <= a {
            return a;
        }
        let u = self.next();
        let f = (c - a) / (b - a);
        if u < f { a + ((b - a) * (c - a) * u).sqrt() } else { b - ((b - a) * (b - c) * (1.0 - u)).sqrt() }
    }
}

fn seed(plan: &PlanFile) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for i in &plan.items {
        for b in i.key.bytes() {
            h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
        }
    }
    h | 1
}

/// Keys in an order where every item comes after what it waits on; None on a cycle.
fn order(plan: &PlanFile) -> Option<Vec<usize>> {
    let idx: BTreeMap<&str, usize> = plan.items.iter().enumerate().map(|(n, i)| (i.key.as_str(), n)).collect();
    let mut state = vec![0u8; plan.items.len()];
    let mut out = Vec::new();
    fn visit(n: usize, plan: &PlanFile, idx: &BTreeMap<&str, usize>, state: &mut [u8], out: &mut Vec<usize>) -> bool {
        match state[n] {
            1 => return false,
            2 => return true,
            _ => {}
        }
        state[n] = 1;
        for d in &plan.items[n].blocked_by {
            if let Some(&m) = idx.get(d.as_str())
                && !visit(m, plan, idx, state, out)
            {
                return false;
            }
        }
        state[n] = 2;
        out.push(n);
        true
    }
    for n in 0..plan.items.len() {
        if !visit(n, plan, &idx, &mut state, &mut out) {
            return None;
        }
    }
    Some(out)
}

/// Who does an item's build: its executor, else its accountable person.
fn resource(i: &PlanFileItem) -> String {
    i.executor.clone().or_else(|| i.accountable.clone()).unwrap_or_else(|| "?".into())
}

/// One levelled schedule: (start, finish, the item whose finish set the start) per item.
fn schedule(
    plan: &PlanFile,
    ord: &[usize],
    dur: &[f64],
    uses_capacity: &[bool],
    builders: u32,
) -> Vec<(f64, f64, Option<usize>)> {
    let idx: BTreeMap<&str, usize> = plan.items.iter().enumerate().map(|(n, i)| (i.key.as_str(), n)).collect();
    let mut out = vec![(0.0, 0.0, None); plan.items.len()];
    let mut free: BTreeMap<String, (f64, Option<usize>)> = BTreeMap::new();
    let mut agents: Vec<(f64, Option<usize>)> = vec![(0.0, None); builders.max(1) as usize];
    for &n in ord {
        let i = &plan.items[n];
        let (mut start, mut by) = (0.0, None);
        for d in &i.blocked_by {
            if let Some(&m) = idx.get(d.as_str())
                && out[m].1 > start
            {
                (start, by) = (out[m].1, Some(m));
            }
        }
        if uses_capacity[n] {
            let who = resource(i);
            if who == "agent" {
                let slot = (0..agents.len()).min_by(|a, b| agents[*a].0.total_cmp(&agents[*b].0)).unwrap_or(0);
                if agents[slot].0 > start {
                    (start, by) = agents[slot];
                }
                agents[slot] = (start + dur[n], Some(n));
            } else {
                let f = free.get(&who).copied().unwrap_or((0.0, None));
                if f.0 > start {
                    (start, by) = f;
                }
                free.insert(who, (start + dur[n], Some(n)));
            }
        }
        out[n] = (start, start + dur[n], by);
    }
    out
}

fn durations(plan: &PlanFile, facts: &Facts, rng: Option<&mut Rng>) -> (Vec<f64>, Vec<bool>) {
    let review = facts.review.unwrap_or(DEFAULT_REVIEW);
    let draw = |r: Range3, rng: &mut Option<&mut Rng>| match rng {
        Some(g) => g.tri(r),
        None => r.likely,
    };
    let mut rng = rng;
    let mut out = Vec::new();
    let mut cap = Vec::new();
    for i in &plan.items {
        let k = kind(i);
        if k == "prereq" || k == "risk" {
            let wait = i.lead_time.or(i.estimate).unwrap_or(Range3 { low: 0.0, likely: 0.0, high: 0.0 });
            out.push(draw(wait, &mut rng));
            cap.push(false);
            continue;
        }
        let pace = facts.pace.get(&resource(i)).copied().unwrap_or(1.0);
        let build = draw(i.estimate.unwrap_or(DEFAULT_ESTIMATE), &mut rng) * pace;
        let rev = if matches!(k, "research" | "competitor" | "checkpoint") { 0.0 } else { draw(review, &mut rng) };
        out.push(build + rev + i.lead_time.map_or(0.0, |l| draw(l, &mut rng)));
        cap.push(true);
    }
    (out, cap)
}

fn pct(v: &mut [f64], p: f64) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(f64::total_cmp);
    let at = ((v.len() as f64 - 1.0) * p).round() as usize;
    (v[at] * 10.0).round() / 10.0
}

/// P50/P85 per item, phase and plan over levelled trials, and the critical path of the likely schedule.
pub fn forecast(plan: &PlanFile, facts: &Facts) -> Forecast {
    let Some(ord) = order(plan) else {
        return Forecast {
            p50: 0.0,
            p85: 0.0,
            items: Vec::new(),
            phases: BTreeMap::new(),
            critical_path: Vec::new(),
            basis: "no forecast: the plan has a cycle".into(),
        };
    };
    let builders = facts.builders.max(1);
    let (likely, cap) = durations(plan, facts, None);
    let base = schedule(plan, &ord, &likely, &cap, builders);
    let mut critical = Vec::new();
    let mut at = (0..base.len()).max_by(|a, b| base[*a].1.total_cmp(&base[*b].1));
    while let Some(n) = at {
        critical.push(n);
        at = base[n].2;
    }
    critical.reverse();
    let mut rng = Rng(seed(plan));
    let mut finishes: Vec<Vec<f64>> = vec![Vec::with_capacity(TRIALS); plan.items.len()];
    let mut totals = Vec::with_capacity(TRIALS);
    for _ in 0..TRIALS {
        let (d, cap) = durations(plan, facts, Some(&mut rng));
        let s = schedule(plan, &ord, &d, &cap, builders);
        for (n, x) in s.iter().enumerate() {
            finishes[n].push(x.1);
        }
        totals.push(s.iter().map(|x| x.1).fold(0.0, f64::max));
    }
    let crit: BTreeSet<usize> = critical.iter().copied().collect();
    let items: Vec<ItemForecast> = plan
        .items
        .iter()
        .enumerate()
        .map(|(n, i)| ItemForecast {
            key: i.key.clone(),
            p50: pct(&mut finishes[n], 0.5),
            p85: pct(&mut finishes[n], 0.85),
            critical: crit.contains(&n),
        })
        .collect();
    let mut phases: BTreeMap<String, (f64, f64)> = BTreeMap::new();
    for (i, f) in plan.items.iter().zip(&items) {
        if let Some(p) = &i.phase {
            let e = phases.entry(p.clone()).or_insert((0.0, 0.0));
            *e = (e.0.max(f.p50), e.1.max(f.p85));
        }
    }
    let basis =
        if facts.pace.is_empty() { "cold start: no measured pace, estimates as given" } else { "measured pace" };
    Forecast {
        p50: pct(&mut totals.clone(), 0.5),
        p85: pct(&mut totals, 0.85),
        items,
        phases,
        critical_path: critical.iter().map(|n| plan.items[*n].key.clone()).collect(),
        basis: basis.into(),
    }
}

/// Two path globs that can name the same file: equal, one a prefix of the other's literal part, or either a
/// pattern matching the other.
fn paths_meet(a: &str, b: &str) -> bool {
    let lit = |p: &str| p.split(['*', '?', '[']).next().unwrap_or(p).to_string();
    a == b
        || crate::gh::gate::glob_match(a, b)
        || crate::gh::gate::glob_match(b, a)
        || (!lit(a).is_empty() && !lit(b).is_empty() && (lit(a).starts_with(&lit(b)) || lit(b).starts_with(&lit(a))))
}

/// Pairs that can run at once: neither waits on the other, directly or through others.
fn parallel(plan: &PlanFile) -> Vec<(usize, usize)> {
    let idx: BTreeMap<&str, usize> = plan.items.iter().enumerate().map(|(n, i)| (i.key.as_str(), n)).collect();
    let n = plan.items.len();
    let mut reach = vec![vec![false; n]; n];
    for (a, i) in plan.items.iter().enumerate() {
        let mut stack: Vec<usize> = i.blocked_by.iter().filter_map(|d| idx.get(d.as_str()).copied()).collect();
        while let Some(b) = stack.pop() {
            if !reach[a][b] {
                reach[a][b] = true;
                stack.extend(plan.items[b].blocked_by.iter().filter_map(|d| idx.get(d.as_str()).copied()));
            }
        }
    }
    let mut out = Vec::new();
    for (a, row) in reach.iter().enumerate() {
        for (b, ab) in row.iter().enumerate().skip(a + 1) {
            if !ab && !reach[b][a] {
                out.push((a, b));
            }
        }
    }
    out
}

fn finding(check: &str, sev: Severity, item: Option<&str>, text: String) -> Finding {
    let id = match item {
        Some(i) => format!("{check}:{i}"),
        None => check.to_string(),
    };
    Finding { id, check: check.into(), severity: sev, item: item.map(str::to_string), text, accepted: false }
}

/// The mechanical checks. Wording names waits and load, never a person's ability.
pub fn check(plan: &PlanFile, facts: &Facts, fc: &Forecast) -> Vec<Finding> {
    use Severity::{Block, Warn};
    let mut out = Vec::new();
    let keys: BTreeSet<&str> = plan.items.iter().map(|i| i.key.as_str()).collect();
    if order(plan).is_none() {
        out.push(finding("cycle", Block, None, "blocked_by has a cycle: nothing in it can start".into()));
    }
    match plan.plan.integration_owner.as_deref() {
        Some(p) if is_person(facts, p) => {}
        Some(p) => {
            out.push(finding("owner", Block, None, format!("the integration owner {p:?} is not a configured person")))
        }
        None => out.push(finding("owner", Block, None, "the plan names no integration owner".into())),
    }
    if plan.plan.ask.trim().is_empty() {
        out.push(finding(
            "ask",
            Warn,
            None,
            "the owner's words that started it aren't recorded: drift can't show".into(),
        ));
    }
    for i in &plan.items {
        let k = i.key.as_str();
        match i.accountable.as_deref() {
            None | Some("") | Some("?") => out.push(finding("owner", Block, Some(k), format!("{k} has no owner"))),
            Some(p) if !is_person(facts, p) => out.push(finding(
                "unknown_person",
                Block,
                Some(k),
                format!("{k}'s owner {p:?} is not a configured person (a placeholder or a group can't own work)"),
            )),
            _ => {}
        }
        if let Some(s) = i.second.as_deref()
            && (Some(s) == i.accountable.as_deref() || !is_person(facts, s))
        {
            out.push(finding("second", Block, Some(k), format!("{k}'s second must be another configured person")));
        }
        let kd = kind(i);
        if i.proofs.is_empty() && !matches!(kd, "prereq" | "risk") {
            out.push(finding("proof", Block, Some(k), format!("{k} has no proof someone else can check")));
        }
        if matches!(kd, "research" | "competitor") && (i.question.is_none() || i.estimate.is_none()) {
            out.push(finding("research", Warn, Some(k), format!("{k} needs a yes/no question and a timebox")));
        }
        if kd == "competitor" && i.sources.is_empty() {
            out.push(finding("research", Warn, Some(k), format!("{k} names no sources to compare")));
        }
        if kd == "prereq" && i.lead_time.is_none() {
            out.push(finding(
                "prereq",
                Block,
                Some(k),
                format!("{k} is an outside wait with no lead time: slack can't be computed"),
            ));
        }
        let text = text_of(i);
        let words = |list: &'static [&'static str]| find_word(&text, list);
        if kd == "task"
            && let Some(w) = words(PREREQ_WORDS)
        {
            let has = i.blocked_by.iter().any(|d| plan.items.iter().any(|x| x.key == *d && kind(x) == "prereq"));
            if !has {
                out.push(finding(
                    "prereq",
                    Block,
                    Some(k),
                    format!("{k} needs \"{w}\" from outside the code: make it a prereq item with an owner and a lead time first"),
                ));
            }
        }
        if kd == "task"
            && let Some(w) = words(UNKNOWN_WORDS)
            && !i
                .blocked_by
                .iter()
                .any(|d| plan.items.iter().any(|x| x.key == *d && matches!(kind(x), "research" | "competitor")))
        {
            out.push(finding("unknowns", Warn, Some(k), format!("{k} says \"{w}\": a time-boxed research item first")));
        }
        if resource(i) == "agent" && i.reviewer.is_none() && kd == "task" {
            out.push(finding(
                "reviewer",
                Warn,
                Some(k),
                format!("{k} is built by an agent with no reviewer named: its review waits on whoever is free"),
            ));
        }
        let human = resource(i) != "agent";
        if let Some(e) = i.estimate
            && human
            && e.likely > MAX_HUMAN_DAYS
        {
            out.push(finding(
                "size",
                Warn,
                Some(k),
                format!("{k} is {} working days: too big to integrate early, split it", e.likely),
            ));
        }
        for d in &i.blocked_by {
            if !keys.contains(d.as_str()) && !facts.children.contains(d) && !d.contains('-') {
                out.push(finding(
                    "dangling",
                    Warn,
                    Some(k),
                    format!("{k} waits on {d}, which is in neither the plan nor loom"),
                ));
            }
        }
    }
    let covered: BTreeSet<&str> = plan.items.iter().filter_map(|i| i.existing.as_deref()).collect();
    for c in facts.children.iter().filter(|c| !covered.contains(c.as_str())) {
        out.push(finding("children", Warn, Some(c), format!("the parent's child {c} is not in the plan")));
    }
    if !plan.items.iter().any(|i| kind(i) == "checkpoint") {
        let why = if plan.phases.iter().any(|p| !p.exit.trim().is_empty()) {
            "phase exits but no checkpoint item: an exit with no owner, proof or date waits for the end"
        } else {
            "no checkpoint: integration waits for the end"
        };
        out.push(finding("integration", Block, None, why.into()));
    } else if let Some(first) = plan.items.iter().position(|i| kind(i) == "checkpoint") {
        let f = fc.items.get(first).map_or(0.0, |x| x.p50);
        let work = plan.items.iter().filter(|i| !matches!(kind(i), "checkpoint" | "prereq" | "risk")).count();
        if work > 4 && fc.p50 > 0.0 && f > fc.p50 * 2.0 / 3.0 {
            out.push(finding(
                "integration",
                Block,
                Some(&plan.items[first].key),
                format!("the first checkpoint lands at day {f} of {}: a thin end-to-end check comes first", fc.p50),
            ));
        }
    }
    for (a, b) in parallel(plan) {
        let (x, y) = (&plan.items[a], &plan.items[b]);
        if let Some((p, q)) =
            x.paths.iter().flat_map(|p| y.paths.iter().map(move |q| (p, q))).find(|(p, q)| paths_meet(p, q))
        {
            out.push(finding(
                "overlap",
                Block,
                Some(&x.key),
                format!(
                    "{} and {} can run at once and both change {p} / {q}: order them or put the shared part first",
                    x.key, y.key
                ),
            ));
        }
    }
    for i in &plan.items {
        for r in &facts.running {
            if let Some(p) = i.paths.iter().find(|p| r.paths.iter().any(|q| paths_meet(p, q))) {
                out.push(finding(
                    "overlap",
                    Block,
                    Some(&i.key),
                    format!(
                        "{} changes {p}, which {} ({}) is changing now: agree the order with them first",
                        i.key, r.what, r.who
                    ),
                ));
            } else if let Some(a) = i.areas.iter().find(|a| r.areas.iter().any(|b| b.eq_ignore_ascii_case(a))) {
                out.push(finding(
                    "overlap",
                    Warn,
                    Some(&i.key),
                    format!("{} works in {a}, where {} ({}) is open", i.key, r.what, r.who),
                ));
            }
        }
    }
    let crit: BTreeSet<&str> = fc.critical_path.iter().map(String::as_str).collect();
    let mut on_path: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for i in plan
        .items
        .iter()
        .filter(|i| crit.contains(i.key.as_str()) && !matches!(kind(i), "prereq" | "risk" | "checkpoint"))
    {
        on_path.entry(resource(i)).or_default().push(&i.key);
        if i.second.is_none() && resource(i) != "agent" {
            out.push(finding(
                "second",
                Warn,
                Some(&i.key),
                format!("{} is on the critical path with no second who can take it over", i.key),
            ));
        }
    }
    let total_crit: usize = on_path.values().map(Vec::len).sum();
    for (who, items) in &on_path {
        if who != "agent" && items.len() > 1 && items.len() * 2 > total_crit {
            out.push(finding(
                "concentration",
                Block,
                None,
                format!(
                    "{} of the {total_crit} critical-path items wait on {who} ({}): everything behind them waits too; spread them or add seconds",
                    items.len(),
                    items.join(", ")
                ),
            ));
        }
    }
    let span = fc.p50.max(1.0);
    let mut effort: BTreeMap<String, f64> = BTreeMap::new();
    let mut roles: BTreeMap<String, f64> = BTreeMap::new();
    for i in plan.items.iter().filter(|i| !matches!(kind(i), "prereq" | "risk")) {
        *effort.entry(resource(i)).or_default() += i.estimate.unwrap_or(DEFAULT_ESTIMATE).likely;
        if let Some(r) = &i.reviewer {
            *roles.entry(r.clone()).or_default() += 0.5;
        }
    }
    for i in plan.items.iter().filter(|i| kind(i) == "prereq") {
        if let Some(a) = &i.accountable {
            *roles.entry(a.clone()).or_default() += 0.5;
        }
    }
    for (who, e) in &effort {
        let load = e + roles.get(who).copied().unwrap_or(0.0) + facts.load.get(who).copied().unwrap_or(0.0);
        if who != "agent" && load > span * UTILISATION {
            out.push(finding(
                "overload",
                Warn,
                None,
                format!("{who} is booked {load:.1} days of work in a {span:.1}-day plan (over {:.0}%): their queue sets the pace", UTILISATION * 100.0),
            ));
        }
    }
    let agents = plan.items.iter().filter(|i| resource(i) == "agent").count();
    if agents > 0 && facts.builders == 0 {
        out.push(finding("capacity", Warn, None, "agent items but no builder slots configured".into()));
    }
    if let Some(days) = facts.days_to_deadline {
        let hard = plan.plan.deadline_type.as_deref() == Some("hard");
        if fc.p50 > days {
            out.push(finding(
                "deadline",
                if hard { Block } else { Warn },
                None,
                format!("P50 is {} working days against {days} to the deadline: cut scope or re-sequence", fc.p50),
            ));
        } else if fc.p85 > days {
            out.push(finding(
                "deadline",
                Warn,
                None,
                format!("P85 is {} working days against {days} to the deadline", fc.p85),
            ));
        }
    }
    if let Some(app) = plan.plan.appetite_days
        && fc.p50 > app
    {
        out.push(finding(
            "deadline",
            Block,
            None,
            format!(
                "P50 {} working days is over the appetite of {app}: propose a scope cut or re-sequence first",
                fc.p50
            ),
        ));
    }
    out
}

/// Phrases with which an owner states new work worth planning; a prompt that names an existing item is about it.
const OUTCOME_WORDS: &[&str] = &[
    "we need to build",
    "i want to build",
    "plan this",
    "plan the",
    "new project",
    "phases",
    "phase 1",
    "programme",
    "roadmap for",
];

/// CER-489: whether an owner prompt states a new outcome to plan (a keyword trigger, never a plan by itself).
pub fn states_outcome(prompt: &str, prefix: &str) -> bool {
    let p = prompt.to_lowercase();
    let names_item = p.contains(&format!("{}-", prefix.to_lowercase()));
    let just_build = find_word(&p, &["just build", "just do it", "no plan", "don't plan", "skip the plan"]).is_some();
    !names_item && !just_build && p.split_whitespace().count() >= 8 && find_word(&p, OUTCOME_WORDS).is_some()
}

/// An eval case (`fixtures/plans/*.toml`): a plan as it was proposed, the facts as of its date, and the findings a
/// good planner must raise (`check` or `check:item`); a `good = true` case is a fixed twin that must raise no block.
#[derive(Clone, Debug, Deserialize)]
pub struct EvalCase {
    pub name: String,
    #[serde(default)]
    pub good: bool,
    #[serde(default)]
    pub expect: Vec<String>,
    #[serde(default)]
    pub facts: Facts,
    #[serde(flatten)]
    pub plan: PlanFile,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EvalScore {
    pub name: String,
    pub expected: usize,
    pub found: usize,
    pub missed: Vec<String>,
    /// Blocks raised on a good twin.
    pub false_blocks: Vec<String>,
}

pub fn score(case: &EvalCase) -> EvalScore {
    let r = report(&case.plan, &case.facts);
    // An item with no owner is flagged by the planner filling one in from history (an assignment with its why).
    let assigned = |e: &str| e.strip_prefix("owner:").is_some_and(|k| r.assignments.iter().any(|a| a.item == k));
    let hit = |e: &str| r.findings.iter().any(|f| f.id == e || f.check == e) || assigned(e);
    let missed: Vec<String> = case.expect.iter().filter(|e| !hit(e)).cloned().collect();
    let false_blocks = if case.good {
        r.findings.iter().filter(|f| f.severity == Severity::Block).map(|f| f.id.clone()).collect()
    } else {
        Vec::new()
    };
    EvalScore {
        name: case.name.clone(),
        expected: case.expect.len(),
        found: case.expect.len() - missed.len(),
        missed,
        false_blocks,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(key: &str, owner: &str, deps: &[&str], days: f64) -> PlanFileItem {
        toml::from_str::<PlanFileItem>(&format!(
            "key = \"{key}\"\ntitle = \"{key}\"\naccountable = \"{owner}\"\nproofs = [\"a test\"]\nblocked_by = {deps:?}\nestimate = {{ low = {days}, likely = {days}, high = {days} }}"
        ))
        .unwrap()
    }

    fn plan(items: Vec<PlanFileItem>) -> PlanFile {
        let mut p = PlanFile { plan: Default::default(), phases: Vec::new(), items };
        p.plan.integration_owner = Some("ana".into());
        p.plan.ask = "the outcome".into();
        p
    }

    fn facts() -> Facts {
        Facts { people: vec!["ana".into(), "bo".into(), "cy".into()], builders: 2, ..Default::default() }
    }

    fn ids(r: &Report) -> Vec<String> {
        r.findings.iter().map(|f| f.id.clone()).collect()
    }

    #[test]
    fn a_cycle_and_a_missing_or_placeholder_owner_block() {
        let mut p = plan(vec![item("a", "ana", &["b"], 1.0), item("b", "Team", &["a"], 1.0)]);
        p.items.push(item("c", "", &[], 1.0));
        let r = report(&p, &facts());
        for want in ["cycle", "unknown_person:b"] {
            assert!(ids(&r).contains(&want.to_string()), "{want} in {:?}", ids(&r));
        }
        assert!(r.assignments.iter().any(|a| a.item == "c"), "an item with no owner gets one proposed");
    }

    #[test]
    fn missing_proof_parallel_overlap_and_a_running_collision_are_found() {
        let mut a = item("a", "ana", &[], 1.0);
        a.paths = vec!["web/src/lib/attention/**".into()];
        let mut b = item("b", "bo", &[], 1.0);
        b.paths = vec!["web/src/lib/attention/list.ts".into()];
        b.proofs.clear();
        let mut c = item("c", "cy", &["a"], 1.0);
        c.paths = vec!["web/src/lib/attention/**".into()];
        let mut f = facts();
        f.running.push(Running {
            who: "bo".into(),
            what: "app#617".into(),
            paths: vec!["internal/mail/**".into()],
            areas: vec![],
        });
        let mut d = item("d", "ana", &["a"], 1.0);
        d.paths = vec!["internal/mail/inbox.go".into()];
        let r = report(&plan(vec![a, b, c, d, cp("e", &["c", "d", "b"])]), &f);
        let got = ids(&r);
        assert!(got.contains(&"proof:b".into()), "{got:?}");
        assert!(got.iter().any(|x| x == "overlap:a"), "a and b run at once on the same module: {got:?}");
        assert!(
            !r.findings.iter().any(|x| x.text.contains("a and c") || x.text.starts_with("a and c")),
            "c waits on a"
        );
        assert!(got.contains(&"overlap:d".into()), "a teammate's open PR on the same files: {got:?}");
    }

    fn cp(key: &str, deps: &[&str]) -> PlanFileItem {
        let mut c = item(key, "ana", deps, 0.5);
        c.plan_kind = Some("checkpoint".into());
        c
    }

    #[test]
    fn prereq_words_need_a_prereq_item_with_a_lead_time() {
        let mut a = item("a", "ana", &[], 2.0);
        a.body = "needs the qa super admin login".into();
        let r = report(&plan(vec![a.clone(), cp("e", &["a"])]), &facts());
        assert!(ids(&r).contains(&"prereq:a".into()));
        let mut login: PlanFileItem = item("login", "bo", &[], 0.0);
        login.plan_kind = Some("prereq".into());
        a.blocked_by = vec!["login".into()];
        let r = report(&plan(vec![login.clone(), a.clone(), cp("e", &["a"])]), &facts());
        assert!(ids(&r).contains(&"prereq:login".into()), "a prereq needs its lead time");
        login.lead_time = Some(Range3 { low: 1.0, likely: 2.0, high: 5.0 });
        let r = report(&plan(vec![login, a, cp("e", &["a"])]), &facts());
        assert!(!ids(&r).iter().any(|x| x.starts_with("prereq")), "{:?}", ids(&r));
        assert!(
            r.forecast.critical_path.first().is_some_and(|k| k == "login"),
            "the outside wait leads: {:?}",
            r.forecast.critical_path
        );
    }

    #[test]
    fn one_person_carrying_the_critical_path_blocks_and_the_forecast_is_levelled() {
        let items = vec![
            item("a", "ana", &[], 3.0),
            item("b", "ana", &[], 3.0),
            item("c", "ana", &["a"], 3.0),
            cp("e", &["b", "c"]),
        ];
        let r = report(&plan(items), &facts());
        assert!(ids(&r).contains(&"concentration".into()), "{:?}", ids(&r));
        assert!(r.forecast.p50 >= 9.0, "one person does one thing at a time: {}", r.forecast.p50);
        let spread = vec![
            item("a", "ana", &[], 3.0),
            item("b", "bo", &[], 3.0),
            item("c", "cy", &["a"], 3.0),
            cp("e", &["b", "c"]),
        ];
        let s = report(&plan(spread), &facts());
        assert!(s.forecast.p50 < r.forecast.p50, "{} vs {}", s.forecast.p50, r.forecast.p50);
        assert!(!ids(&s).contains(&"concentration".into()));
    }

    #[test]
    fn a_deadline_before_p50_blocks_when_hard_and_findings_can_be_accepted_except_structural_ones() {
        let mut p = plan(vec![item("a", "ana", &[], 10.0), cp("e", &["a"])]);
        p.plan.deadline_type = Some("hard".into());
        let mut f = facts();
        f.days_to_deadline = Some(3.0);
        let r = report(&p, &f);
        assert!(r.findings.iter().any(|x| x.check == "deadline" && x.severity == Severity::Block));
        p.plan.accepted = vec!["deadline: the date moves with the vendor".into()];
        let r = report(&p, &f);
        assert!(r.findings.iter().any(|x| x.check == "deadline" && x.accepted), "accepted stays visible");
        p.items.push(item("z", "Team", &[], 1.0));
        p.plan.accepted.push("unknown_person:z: fine".into());
        let r = report(&p, &f);
        assert!(r.findings.iter().any(|x| x.id == "unknown_person:z" && !x.accepted), "structural findings stand");
    }

    #[test]
    fn assignment_follows_history_and_load_and_says_why() {
        let mut f = facts();
        f.history.insert("bo".into(), [("domains".to_string(), 6.0)].into());
        f.history.insert("cy".into(), [("domains".to_string(), 7.0)].into());
        f.load.insert("cy".into(), 4.0);
        let mut a = item("a", "?", &[], 1.0);
        a.repo = Some("domains".into());
        let r = report(&plan(vec![a, cp("e", &["a"])]), &f);
        let got = &r.assignments[0];
        assert_eq!(got.person, "bo", "cy shipped a bit more but carries 4 open");
        assert!(got.why.contains("shipped in domains"), "{}", got.why);
    }

    #[test]
    fn an_owner_outcome_is_spotted_and_talk_about_an_item_is_not() {
        assert!(states_outcome("we need to build a registrar in three phases with the team and agents", "ENG"));
        assert!(!states_outcome("plan the ENG-12 fix and ship it to qa today please", "ENG"));
        assert!(!states_outcome("plan this", "ENG"), "too short to be an outcome");
    }

    /// Precision and recall of the planning nudge on labelled owner prompts (generic wording): it must not fire on
    /// fixes, status asks or "just build it", and should fire on stated programmes.
    #[test]
    fn the_planning_nudge_is_precise_on_labelled_prompts() {
        let cases: &[(&str, bool)] = &[
            ("we need to build a partner portal for resellers with billing and support, in phases", true),
            ("i want to build a mobile app for customers so they can manage everything on the go", true),
            ("plan the move of all customers from the old provider to the new one over three phases", true),
            ("new project: a status page for every customer, with incidents, history and email alerts", true),
            ("roadmap for the security product next quarter, research first then build", true),
            ("fix the login button on the settings page, it does nothing when clicked", false),
            ("what is the status of the payments work and when does it ship to prod", false),
            ("just build the export page now, no plan needed, it is a small change", false),
            ("ENG-12 needs a plan for phase 1 before we start building it this week", false),
            ("please continue where you stopped, usage is back now", false),
            ("deploy the hotfix to qa and run the smoke tests, then tell me", false),
            ("the phases of the moon page shows the wrong icon on mobile screens", false),
        ];
        let (mut tp, mut fp, mut fneg) = (0, 0, 0);
        for (p, want) in cases {
            match (states_outcome(p, "ENG"), want) {
                (true, true) => tp += 1,
                (true, false) => fp += 1,
                (false, true) => fneg += 1,
                _ => {}
            }
        }
        let precision = tp as f64 / (tp + fp).max(1) as f64;
        let recall = tp as f64 / (tp + fneg).max(1) as f64;
        assert!(
            precision >= 0.8 && recall >= 0.8,
            "precision {precision}, recall {recall} ({tp} tp, {fp} fp, {fneg} fn)"
        );
    }

    #[test]
    fn prereq_words_match_whole_words_and_stems() {
        assert_eq!(find_word("cut a release", PREREQ_WORDS), None, "release is not lease");
        assert_eq!(find_word("the nightly purge", PREREQ_WORDS), Some("purge*"));
        assert_eq!(find_word("after accreditation", PREREQ_WORDS), Some("accredit*"));
    }

    /// The eval set (fixtures/plans): recall of each real case's must-flags, and no block on the plans that went well.
    #[test]
    fn the_eval_set_scores() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/plans");
        let mut cases = 0;
        for e in
            std::fs::read_dir(&dir).unwrap().flatten().filter(|e| e.path().extension().is_some_and(|x| x == "toml"))
        {
            let case: EvalCase = toml::from_str(&std::fs::read_to_string(e.path()).unwrap()).unwrap();
            let s = score(&case);
            assert!(s.missed.is_empty(), "{}: missed {:?}", case.name, s.missed);
            assert!(s.false_blocks.is_empty(), "{}: blocks a good plan with {:?}", case.name, s.false_blocks);
            cases += 1;
        }
        assert!(cases >= 7, "{cases} cases");
    }

    #[test]
    fn the_same_plan_forecasts_the_same_numbers() {
        let p = plan(vec![item("a", "ana", &[], 2.0), item("b", "bo", &["a"], 3.0), cp("e", &["b"])]);
        assert_eq!(forecast(&p, &facts()), forecast(&p, &facts()));
    }
}
