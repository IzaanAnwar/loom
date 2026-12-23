//! Plans good enough to assign big work across humans and agents. Pure over a plan file and the facts
//! about the people and the repos: `report` proposes owners for unassigned items from measured history and load,
//! forecasts P50/P85 finish days with a resource-levelled Monte Carlo (each person does one thing at a time, agents
//! share the builder slots, outside waits use nobody's capacity), finds the critical path, and runs the checks. A
//! check that blocks keeps `work decompose --propose` from reaching the owner until the planner fixes the plan.
//! People are described by waits, load and measured cycle times, never by ability.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::domain::input::{PlanFile, PlanFileItem, Range3};
use crate::domain::item_key::ItemKeys;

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
    /// Executors that are agents besides `agent` (each runs one item at a time, needs a reviewer, owns nothing).
    pub agents: Vec<String>,
    /// Per person, working days a week they have for this plan; 5 when unknown.
    pub capacity: BTreeMap<String, f64>,
    /// Per person, reviews waiting on them now.
    pub reviews_waiting: BTreeMap<String, f64>,
    /// Per person, their measured wait for a review they give, working days.
    pub review_wait: BTreeMap<String, f64>,
    /// Per person, their measured median cycle (first commit to merged) on comparable items, working days.
    pub cycle_days: BTreeMap<String, f64>,
    /// Plan keys already done (a live plan): no duration, no part in the checks.
    pub done: Vec<String>,
    /// `principles.first_principles` is on: the plan says what it inherited and why that is right.
    pub first_principles: bool,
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
    /// Every item the finding is about (`item` is the first).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<String>,
    pub text: String,
    /// The owner accepted it (`[plan] accepted`); it stays visible.
    pub accepted: bool,
    /// An overloaded person alone on the path that sets the finish date: who, and their queue in weeks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queued: Option<Queued>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Queued {
    pub who: String,
    pub weeks: f64,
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

const CHECKS_NEVER_ACCEPTED: &[&str] = &["cycle", "owner", "unknown_person", "first_principles"];
const TRIALS: usize = 1000;
/// Effort an item without an estimate is assumed to take, working days.
const DEFAULT_ESTIMATE: Range3 = Range3 { low: 1.0, likely: 2.0, high: 4.0 };
const DEFAULT_REVIEW: Range3 = Range3 { low: 0.2, likely: 0.5, high: 2.0 };
/// The busiest share of capacity a plan books before it warns (A5: queues explode near full utilisation).
const UTILISATION: f64 = 0.75;
/// An item past this many likely working days is too big to integrate early.
const MAX_ITEM_DAYS: f64 = 5.0;
/// Working days a week a person has when nobody said otherwise.
const FULL_WEEK: f64 = 5.0;
/// A person whose queue (open items and reviews waiting, per day a week they have) is longer than this many weeks
/// is overloaded: anything waiting on them waits that long first (about two weeks, the owner's line).
const QUEUE_WEEKS: f64 = 2.0;
/// Reviews a person gives per working day of their time, for turning a review queue into days.
const REVIEWS_PER_DAY: f64 = 2.0;
/// Weight of the team's pace against one person's measured pace (partial pooling: few measurements lean on the team).
const POOL_WEIGHT: f64 = 3.0;

fn kind(i: &PlanFileItem) -> &str {
    i.plan_kind.as_deref().unwrap_or("task")
}

/// An outside wait: uses nobody's capacity.
fn is_wait(i: &PlanFileItem) -> bool {
    matches!(kind(i), "prereq" | "risk")
}

fn is_person(f: &Facts, who: &str) -> bool {
    f.people.iter().any(|p| p.eq_ignore_ascii_case(who))
}

fn is_agent(f: &Facts, who: &str) -> bool {
    who == "agent" || f.agents.iter().any(|a| a.eq_ignore_ascii_case(who))
}

fn capacity(f: &Facts, who: &str) -> f64 {
    if is_agent(f, who) { FULL_WEEK } else { f.capacity.get(who).copied().unwrap_or(FULL_WEEK).clamp(0.5, FULL_WEEK) }
}

/// A person's speed multiplier: measured pace when loom has it, else their cycle time against the team's median,
/// pooled toward 1.0 (a single measurement never swings a forecast on its own).
fn pace_of(f: &Facts, who: &str) -> f64 {
    if let Some(p) = f.pace.get(who) {
        return p.clamp(0.5, 3.0);
    }
    let Some(mine) = f.cycle_days.get(who) else { return 1.0 };
    let mut all: Vec<f64> = f.cycle_days.values().copied().collect();
    all.sort_by(f64::total_cmp);
    let median = all[all.len() / 2].max(0.1);
    ((mine / median + POOL_WEIGHT) / (1.0 + POOL_WEIGHT)).clamp(0.5, 3.0)
}

/// Working days a person's existing queue holds them before they reach something new.
fn queue_days(f: &Facts, who: &str) -> f64 {
    let waiting = f.load.get(who).copied().unwrap_or(0.0) + f.reviews_waiting.get(who).copied().unwrap_or(0.0);
    waiting / (capacity(f, who) / FULL_WEEK)
}

/// The wait for one review by `who`, working days: measured, else their review queue over their review rate.
fn review_days(f: &Facts, who: &str) -> Option<f64> {
    f.review_wait.get(who).copied().or_else(|| {
        let q = f.reviews_waiting.get(who).copied()?;
        (q > 0.0).then(|| q / (REVIEWS_PER_DAY * capacity(f, who) / FULL_WEEK))
    })
}

/// A range with finite numbers in order (a hand-written NaN or a swapped pair can't break the maths).
fn sane(r: Range3) -> Range3 {
    let ok = |x: f64| if x.is_finite() { x.max(0.0) } else { 0.0 };
    let (low, likely, high) = (ok(r.low), ok(r.likely), ok(r.high));
    if !(r.low.is_finite() && r.likely.is_finite() && r.high.is_finite()) {
        return DEFAULT_ESTIMATE;
    }
    let high = high.max(low);
    Range3 { low, likely: likely.clamp(low, high), high }
}

fn text_of(i: &PlanFileItem) -> String {
    format!("{} {}", i.title, i.body).to_lowercase()
}

fn sentences(text: &str) -> impl Iterator<Item = &str> {
    text.split(['.', ';', '\n', '!', '?']).map(str::trim).filter(|s| !s.is_empty())
}

fn words(s: &str) -> Vec<&str> {
    s.split(|c: char| !(c.is_alphanumeric() || c == '\'' || c == '-')).filter(|w| !w.is_empty()).collect()
}

/// A step only someone outside the team can take, as the item's own words describe it: the third party is the one
/// acting (`the supplier issues`, `they hand it out once`), the team has to clear someone else's process (`has to pass
/// the processor's review`), or the item needs something `from` a party that is not one of the team, a repo or an
/// item. Read from the grammar of the sentence, not from a list of nouns. Returns the sentence it saw.
fn outside_wait(i: &PlanFileItem, plan: &PlanFile, f: &Facts) -> Option<String> {
    const ACTS: &[&str] = &[
        "issues",
        "issued",
        "issue",
        "hands",
        "hand",
        "grants",
        "grant",
        "approves",
        "approve",
        "signs",
        "sign",
        "verifies",
        "verify",
        "confirms",
        "confirm",
        "certifies",
        "certify",
        "enables",
        "enable",
        "releases",
    ];
    const MUST: &[&str] = &["has to", "have to", "must first", "needs to pass", "before they can", "until they"];
    let ours = |w: &str| {
        let w = w.trim_end_matches("'s");
        is_person(f, w)
            || is_agent(f, w)
            || plan.items.iter().any(|x| x.key == w)
            || ["we", "our", "us", "team", "you", "i", "it", "this", "that"].contains(&w)
    };
    let text = i.body.to_lowercase();
    for s in sentences(&text) {
        let w = words(s);
        for (n, word) in w.iter().enumerate() {
            let next = w.get(n + 1).copied().unwrap_or("");
            let prev = if n > 0 { w[n - 1] } else { "" };
            // `the <party> issues …`, `they hand it out …`
            let party_acts = ACTS.contains(&next) && (prev == "the" || *word == "they") && !ours(word);
            // `… from the <party>` in a sentence that needs it
            let from_party = *word == "from"
                && next == "the"
                && w.get(n + 2).is_some_and(|x| !ours(x))
                && (s.contains("need") || s.contains("require") || s.contains("only"));
            // `has to pass the <party>'s …`
            let their_process = word.ends_with("'s") && !ours(word) && MUST.iter().any(|m| s.contains(m));
            if party_acts || from_party || their_process {
                return Some(s.to_string());
            }
        }
        if s.contains(" only ") && s.contains(" once ") && s.contains("they") {
            return Some(s.to_string());
        }
    }
    None
}

/// How many open questions a build item's own text admits to: hedges and unanswered `whether`s.
fn open_questions(i: &PlanFileItem) -> usize {
    const HEDGES: &[&str] = &[
        "whether",
        "not looked",
        "not sure",
        "unclear",
        "unknown",
        "may have to",
        "might",
        "if not",
        "somewhere",
        "thinks",
        "we think",
        "tbd",
        "figure out",
        "find out",
        "no idea",
        "depends on what",
    ];
    let text = text_of(i);
    HEDGES.iter().map(|h| text.matches(h).count()).sum::<usize>() + text.matches('?').count()
}

/// A proof someone can check only once the parts work together where users are: in QA, in production, through a
/// journey or end to end, or as a customer or user sees it. Unit tests, screenshots, mocks and a status code prove a
/// layer.
fn integrated(proof: &str) -> bool {
    let p = proof.to_lowercase();
    let layer_only =
        ["unit test", "screenshot", "the mock", "return 200", "returns 200", "migration applies", "golden"]
            .iter()
            .any(|x| p.contains(x));
    let together = [
        "in qa",
        "qa ",
        "end-to-end",
        "end to end",
        "production",
        "journey",
        "customer",
        "user",
        "inbox",
        "deployed",
        "a support login",
        "support sees",
    ]
    .iter()
    .any(|x| p.contains(x));
    together && !layer_only
}

/// The layer an item's files sit in when they all sit in one: data, endpoints or screens; None for a slice
/// through several, or for files that name no layer.
fn layer(i: &PlanFileItem) -> Option<&'static str> {
    let of = |p: &str| {
        let p = p.to_lowercase();
        if ["migration", "schema", "/db/", "models/", ".sql"].iter().any(|x| p.contains(x)) {
            Some("data")
        } else if ["controller", "handler", "/http/", "routes", "service", "endpoint", "openapi"]
            .iter()
            .any(|x| p.contains(x))
        {
            Some("endpoints")
        } else if ["web/", "/app/", "components", "pages", "screens", ".tsx", ".svelte", ".vue"]
            .iter()
            .any(|x| p.contains(x))
        {
            Some("screens")
        } else {
            None
        }
    };
    let layers: BTreeSet<&str> = i.paths.iter().filter_map(|p| of(p)).collect();
    (layers.len() == 1).then(|| *layers.iter().next().expect("one"))
}

/// The whole report: assignments first (the checks read owners), then the forecast (the checks read the critical
/// path), then the checks. An item the plan left without an owner is a finding even with an owner proposed: the
/// planner writes the owner into the plan, so the owner approves a plan that says who.
pub fn report(plan: &PlanFile, facts: &Facts) -> Report {
    report_with(plan, facts, true)
}

/// `report`, with the plan's `accepted` findings honoured only when `accepting` (the owner's own call: an agent
/// writing `accepted` into a plan doesn't accept anything).
pub fn report_with(plan: &PlanFile, facts: &Facts, accepting: bool) -> Report {
    let assignments = assign(plan, facts);
    let mut assigned = plan.clone();
    for a in &assignments {
        if let Some(i) = assigned.items.iter_mut().find(|i| i.key == a.item) {
            i.accountable = Some(a.person.clone());
        }
    }
    let forecast = forecast(&assigned, facts);
    let mut findings = check(&assigned, facts, &forecast);
    for a in &assignments {
        findings.push(finding(
            "owner",
            Severity::Block,
            Some(&a.item),
            format!("{} has no owner in the plan; loom proposes {} ({}): write the owner in", a.item, a.person, a.why),
        ));
    }
    for f in &mut findings {
        f.accepted = accepting
            && !CHECKS_NEVER_ACCEPTED.contains(&f.check.as_str())
            && plan.plan.accepted.iter().any(|a| {
                let id = a.split_once(": ").map_or(a.as_str(), |(id, _)| id).trim();
                id == f.id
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
    let unowned = |i: &PlanFileItem| i.accountable.as_deref().is_none_or(|a| a.is_empty() || a == "?");
    for i in plan.items.iter().filter(|i| !unowned(i)) {
        *load.entry(i.accountable.clone().unwrap_or_default()).or_default() += 1.0;
    }
    for i in plan.items.iter().filter(|i| unowned(i) && !facts.done.contains(&i.key)) {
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
        let r = sane(r);
        let (a, c, b) = (r.low, r.likely, r.high);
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

/// For each pair (a, b): whether a waits on b, directly or through others.
fn reach(plan: &PlanFile) -> Vec<Vec<bool>> {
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
    reach
}

/// Who does an item's build: its executor, else its accountable person.
fn resource(i: &PlanFileItem) -> String {
    i.executor.clone().or_else(|| i.accountable.clone()).unwrap_or_else(|| "?".into())
}

/// One levelled schedule: (start, finish, the item whose finish set the start) per item.
fn schedule(
    plan: &PlanFile,
    facts: &Facts,
    ord: &[usize],
    dur: &[f64],
    uses_capacity: &[bool],
) -> Vec<(f64, f64, Option<usize>)> {
    let idx: BTreeMap<&str, usize> = plan.items.iter().enumerate().map(|(n, i)| (i.key.as_str(), n)).collect();
    let mut out = vec![(0.0, 0.0, None); plan.items.len()];
    let mut free: BTreeMap<String, (f64, Option<usize>)> = BTreeMap::new();
    let mut agents: Vec<(f64, Option<usize>)> = vec![(0.0, None); facts.builders.max(1) as usize];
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

/// Per-trial factors shared across items, so the draws move together as real plans do: one speed per person (a
/// slow week slows all of that person's items) and one per kind of item (every integration runs long together).
struct Shared {
    person: BTreeMap<String, f64>,
    kind: BTreeMap<String, f64>,
}

const PERSON_SPREAD: Range3 = Range3 { low: 0.85, likely: 1.0, high: 1.4 };
const KIND_SPREAD: Range3 = Range3 { low: 0.9, likely: 1.0, high: 1.3 };

fn durations(plan: &PlanFile, facts: &Facts, rng: Option<&mut Rng>) -> (Vec<f64>, Vec<bool>) {
    let mut rng = rng;
    let shared = rng.as_deref_mut().map(|g| {
        let mut person = BTreeMap::new();
        let mut kinds = BTreeMap::new();
        for i in &plan.items {
            person.entry(resource(i)).or_insert_with(|| g.tri(PERSON_SPREAD));
            kinds.entry(kind(i).to_string()).or_insert_with(|| g.tri(KIND_SPREAD));
        }
        Shared { person, kind: kinds }
    });
    let mut draw = |r: Range3| match rng.as_deref_mut() {
        Some(g) => g.tri(r),
        None => sane(r).likely,
    };
    let mut out = Vec::new();
    let mut cap = Vec::new();
    for i in &plan.items {
        let k = kind(i);
        if facts.done.contains(&i.key) {
            out.push(0.0);
            cap.push(false);
            continue;
        }
        if is_wait(i) {
            let wait = i.lead_time.or(i.estimate).unwrap_or(Range3 { low: 0.0, likely: 0.0, high: 0.0 });
            out.push(draw(wait));
            cap.push(false);
            continue;
        }
        let who = resource(i);
        let factor = shared
            .as_ref()
            .map_or(1.0, |s| s.person.get(&who).copied().unwrap_or(1.0) * s.kind.get(k).copied().unwrap_or(1.0));
        // Days a week someone has stretch an item over calendar days.
        let stretch = FULL_WEEK / capacity(facts, &who);
        let build = draw(i.estimate.unwrap_or(DEFAULT_ESTIMATE)) * pace_of(facts, &who) * factor * stretch;
        let review = match i.reviewer.as_deref().and_then(|r| facts.review_wait.get(r)) {
            Some(w) => Range3 { low: w * 0.5, likely: *w, high: w * 2.0 },
            None => facts.review.unwrap_or(DEFAULT_REVIEW),
        };
        let rev = if matches!(k, "research" | "competitor" | "checkpoint") { 0.0 } else { draw(review) };
        let lead = i.lead_time.map_or(0.0, &mut draw);
        out.push(build + rev + lead);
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

/// P50/P85 per item, phase and plan over levelled, correlated trials, and the critical path of the likely schedule.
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
    let (likely, cap) = durations(plan, facts, None);
    let base = schedule(plan, facts, &ord, &likely, &cap);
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
        let s = schedule(plan, facts, &ord, &d, &cap);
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
    let measured = !facts.pace.is_empty() || !facts.cycle_days.is_empty();
    let basis = if measured {
        "measured pace, pooled with the team's"
    } else {
        "cold start: no measured pace, estimates as given"
    };
    Forecast {
        p50: pct(&mut totals.clone(), 0.5),
        p85: pct(&mut totals, 0.85),
        items,
        phases,
        critical_path: critical.iter().map(|n| plan.items[*n].key.clone()).collect(),
        basis: basis.into(),
    }
}

/// A plan path qualified by its repo (`repo:path`), so the same relative path in two repos is two files.
fn qualified(i: &PlanFileItem, p: &str) -> String {
    match (p.split_once(':'), &i.repo) {
        (Some(_), _) => p.to_string(),
        (None, Some(r)) => format!("{r}:{p}"),
        (None, None) => p.to_string(),
    }
}

/// `*` within a segment, `**` across segments; `[x]` and other characters are literal (route folders).
fn glob(pattern: &str, path: &str) -> bool {
    fn go(p: &[u8], s: &[u8]) -> bool {
        match p.first() {
            None => s.is_empty(),
            Some(b'*') if p.get(1) == Some(&b'*') => (0..=s.len()).any(|k| go(&p[2..], &s[k..])),
            Some(b'*') => (0..=s.len()).take_while(|k| *k == 0 || s[k - 1] != b'/').any(|k| go(&p[1..], &s[k..])),
            Some(c) => s.first() == Some(c) && go(&p[1..], &s[1..]),
        }
    }
    go(pattern.as_bytes(), path.as_bytes())
}

/// Two plan paths that can name the same file. A path ending in `/` is the whole folder.
fn paths_meet(a: &str, b: &str) -> bool {
    let norm = |p: &str| if p.ends_with('/') { format!("{p}**") } else { p.to_string() };
    let (a, b) = (norm(a), norm(b));
    let lit = |p: &str| p.split('*').next().unwrap_or(p).to_string();
    let is_glob = |p: &str| p.contains('*');
    match (is_glob(&a), is_glob(&b)) {
        (false, false) => a == b,
        (true, false) => glob(&a, &b),
        (false, true) => glob(&b, &a),
        (true, true) => {
            let (x, y) = (lit(&a), lit(&b));
            let folder = |l: &str| l.rsplit_once('/').map_or("", |(d, _)| d).to_string() + "/";
            let (x, y) = (folder(&x), folder(&y));
            x.starts_with(&y) || y.starts_with(&x)
        }
    }
}

/// Pairs that can run at once: neither waits on the other, directly or through others.
fn parallel(plan: &PlanFile) -> Vec<(usize, usize)> {
    let reach = reach(plan);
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
    let items = item.map(|i| vec![i.to_string()]).unwrap_or_default();
    Finding {
        id,
        check: check.into(),
        severity: sev,
        item: item.map(str::to_string),
        items,
        text,
        accepted: false,
        queued: None,
    }
}

fn finding_on(check: &str, sev: Severity, items: &[&str], text: String) -> Finding {
    let mut f = finding(check, sev, items.first().copied(), text);
    f.items = items.iter().map(|s| s.to_string()).collect();
    f
}

/// A loom item id (`ENG-12`) a plan item may wait on besides the plan's own keys.
fn loom_id(d: &str) -> bool {
    d.split_once('-').is_some_and(|(p, n)| {
        !p.is_empty()
            && p.chars().all(|c| c.is_ascii_uppercase())
            && !n.is_empty()
            && n.chars().all(|c| c.is_ascii_digit())
    })
}

/// The mechanical checks. Wording names waits and load, never a person's ability. Items already done (`facts.done`)
/// take no part: a plan in progress is judged on what is left.
pub fn check(plan: &PlanFile, facts: &Facts, fc: &Forecast) -> Vec<Finding> {
    use Severity::{Block, Warn};
    let mut out = Vec::new();
    if facts.first_principles && crate::domain::ops::principles::is_token(&plan.plan.inherited, 15) {
        out.push(finding(
            "first_principles",
            Block,
            None,
            format!(
                "[plan] inherited is missing or too thin: {} For each practice the plan keeps as it is, say why it \
                 is right here, and what the design would be from scratch",
                crate::domain::ops::principles::QUESTION
            ),
        ));
    }
    let keys: BTreeSet<&str> = plan.items.iter().map(|i| i.key.as_str()).collect();
    let open = |i: &&PlanFileItem| !facts.done.contains(&i.key);
    let reach = reach(plan);
    let cyclic: Vec<&str> =
        plan.items.iter().enumerate().filter(|(n, _)| reach[*n][*n]).map(|(_, i)| i.key.as_str()).collect();
    if !cyclic.is_empty() {
        out.push(finding_on(
            "cycle",
            Block,
            &cyclic,
            format!("{} wait on each other in a circle: none of them can start", cyclic.join(", ")),
        ));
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
    for i in plan.items.iter().filter(open) {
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
        if i.proofs.is_empty() && !is_wait(i) {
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
        let waits_outside = |n: usize| (0..plan.items.len()).any(|m| reach[n][m] && is_wait(&plan.items[m]));
        let n = plan.items.iter().position(|x| x.key == i.key).expect("in the plan");
        if matches!(kd, "task" | "checkpoint")
            && !waits_outside(n)
            && let Some(said) = outside_wait(i, plan, facts)
        {
            out.push(finding(
                "prereq",
                Block,
                Some(k),
                format!(
                    "{k} waits on someone outside the team (\"{said}\"): make that a prereq item with an owner and a \
                     lead time that starts now"
                ),
            ));
        }
        let asks = open_questions(i);
        let researched = i
            .blocked_by
            .iter()
            .any(|d| plan.items.iter().any(|x| x.key == *d && matches!(kind(x), "research" | "competitor")));
        if kd == "task" && asks >= 2 && !researched {
            out.push(finding(
                "unknowns",
                Warn,
                Some(k),
                format!("{k} leaves {asks} questions open inside a build: a time-boxed look first, then the build"),
            ));
        }
        let builder = resource(i);
        if is_agent(facts, &builder) && i.reviewer.is_none() && kd == "task" {
            out.push(finding(
                "reviewer",
                Warn,
                Some(k),
                format!("{k} is built by an agent with no reviewer named: its review waits on whoever is free"),
            ));
        }
        if let Some(e) = i.estimate.map(sane)
            && kd == "task"
            && e.likely > MAX_ITEM_DAYS
        {
            out.push(finding(
                "size",
                Warn,
                Some(k),
                format!("{k} is {} working days: too big to integrate early, split it", e.likely),
            ));
        }
        for d in &i.blocked_by {
            if !keys.contains(d.as_str()) && !facts.children.contains(d) && !loom_id(d) {
                out.push(finding(
                    "dangling",
                    Warn,
                    Some(k),
                    format!("{k} waits on {d}, which is in neither the plan nor loom: its wait is not counted"),
                ));
            }
        }
    }
    let covered: BTreeSet<&str> = plan.items.iter().filter_map(|i| i.existing.as_deref()).collect();
    for c in facts.children.iter().filter(|c| !covered.contains(c.as_str())) {
        out.push(finding("children", Warn, Some(c), format!("the parent's child {c} is not in the plan")));
    }
    late_integration(plan, facts, fc, &mut out);
    for (a, b) in parallel(plan) {
        let (x, y) = (&plan.items[a], &plan.items[b]);
        if facts.done.contains(&x.key) || facts.done.contains(&y.key) {
            continue;
        }
        let shared: Vec<String> = x
            .paths
            .iter()
            .flat_map(|p| y.paths.iter().map(move |q| (qualified(x, p), qualified(y, q))))
            .filter(|(p, q)| paths_meet(p, q))
            .map(|(p, _)| p)
            .collect();
        if let Some(p) = shared.first() {
            out.push(finding_on(
                "overlap",
                Block,
                &[&x.key, &y.key],
                format!(
                    "{} and {} can run at once and both change {p}: order them or put the shared part first",
                    x.key, y.key
                ),
            ));
        }
    }
    for i in plan.items.iter().filter(open) {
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
    people_on_the_path(plan, facts, fc, &mut out);
    layers(plan, facts, &reach, &mut out);
    review_queues(plan, facts, &reach, &mut out);
    let agents = plan.items.iter().filter(|i| resource(i) == "agent").count();
    if agents > 0 && facts.builders == 0 {
        out.push(finding("capacity", Warn, None, "agent items but no builder slots configured".into()));
    }
    if let Some(days) = facts.days_to_deadline {
        // A date told to others (committed) or outside (hard) blocks; an internal target (soft) only warns.
        let promised = matches!(plan.plan.deadline_type.as_deref(), Some("hard" | "committed"));
        if fc.p50 > days {
            out.push(finding(
                "deadline",
                if promised { Block } else { Warn },
                None,
                format!("likely {} working days against {days} to the date: cut scope or re-sequence", fc.p50),
            ));
        } else if promised && fc.p85 > days {
            out.push(finding(
                "deadline",
                Warn,
                None,
                format!("at the latest {} working days against {days} to the date", fc.p85),
            ));
        }
    }
    if let Some(app) = plan.plan.appetite_days
        && fc.p50 > app
    {
        out.push(Finding {
            id: "appetite".into(),
            ..finding(
                "deadline",
                Block,
                None,
                format!(
                    "likely {} working days is over the appetite of {app}: propose a scope cut or re-sequence first",
                    fc.p50
                ),
            )
        });
    }
    out
}

/// Late integration: the first point where the parts are proven together (a checkpoint, or an item whose proof is
/// checked where users are) comes after most of the work, so the surfaces first meet at the end.
fn late_integration(plan: &PlanFile, facts: &Facts, fc: &Forecast, out: &mut Vec<Finding>) {
    use Severity::Warn;
    let p50 = |key: &str| fc.items.iter().find(|x| x.key == key).map_or(0.0, |x| x.p50);
    let work: Vec<&PlanFileItem> =
        plan.items.iter().filter(|i| kind(i) == "task" && !facts.done.contains(&i.key)).collect();
    let together = plan
        .items
        .iter()
        .filter(|i| !facts.done.contains(&i.key))
        .filter(|i| kind(i) == "checkpoint" || (kind(i) == "task" && i.proofs.iter().any(|p| integrated(p))))
        .min_by(|a, b| p50(&a.key).total_cmp(&p50(&b.key)));
    let Some(first) = together else { return };
    let at = p50(&first.key);
    let before = work.iter().filter(|w| w.key != first.key && p50(&w.key) < at).count();
    if before >= 3 && fc.p50 > 0.0 && at > fc.p50 * 2.0 / 3.0 {
        out.push(finding(
            "integration",
            Warn,
            Some(&first.key),
            format!(
                "the first time the parts are proven together is {} at day {at} of {}, after {before} items: put a thin \
                 end-to-end proof first",
                first.key, fc.p50
            ),
        ));
    }
}

/// The critical path by the people on it: one owner holding most of it with no second (concentration), and a
/// person whose queue is weeks long sitting on it alone (overload); plus booked effort past utilisation.
fn people_on_the_path(plan: &PlanFile, facts: &Facts, fc: &Forecast, out: &mut Vec<Finding>) {
    use Severity::Warn;
    let crit: BTreeSet<&str> = fc.critical_path.iter().map(String::as_str).collect();
    let on_path: Vec<&PlanFileItem> = plan
        .items
        .iter()
        .filter(|i| {
            crit.contains(i.key.as_str()) && !is_wait(i) && kind(i) != "research" && !facts.done.contains(&i.key)
        })
        .collect();
    let mut owners: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for i in on_path.iter().filter(|i| kind(i) != "checkpoint") {
        if let Some(a) = &i.accountable {
            owners.entry(a.clone()).or_default().push(&i.key);
        }
        if i.second.is_none() && !is_agent(facts, &resource(i)) {
            out.push(finding(
                "second",
                Warn,
                Some(&i.key),
                format!("{} is on the path that sets the finish date with no backup person", i.key),
            ));
        }
    }
    let total: usize = owners.values().map(Vec::len).sum();
    for (who, items) in &owners {
        let alone: Vec<&str> =
            items.iter().copied().filter(|k| plan.items.iter().any(|i| i.key == *k && i.second.is_none())).collect();
        if alone.len() > 1 && alone.len() * 2 > total {
            out.push(finding_on(
                "concentration",
                Warn,
                &alone,
                format!(
                    "{} of the {total} items that set the finish date are {who}'s with no backup ({}): everything \
                     behind them waits on one person; spread them or name seconds",
                    alone.len(),
                    alone.join(", ")
                ),
            ));
        }
    }
    for i in &on_path {
        let who = resource(i);
        if is_agent(facts, &who) || i.second.is_some() {
            continue;
        }
        let weeks = queue_days(facts, &who) / FULL_WEEK;
        if weeks > QUEUE_WEEKS {
            let mut f = finding(
                "overload",
                Warn,
                Some(&i.key),
                format!(
                    "{} waits on {who}, who has about {weeks:.0} weeks of work queued at {} days a week, alone on the \
                     path that sets the finish date: give it to someone free or add a backup",
                    i.key,
                    capacity(facts, &who)
                ),
            );
            f.queued = Some(Queued { who: who.clone(), weeks });
            out.push(f);
        }
    }
    if fc.p50 <= 0.0 {
        return;
    }
    let span = fc.p50;
    let mut effort: BTreeMap<String, f64> = BTreeMap::new();
    for i in plan.items.iter().filter(|i| !is_wait(i) && !facts.done.contains(&i.key)) {
        *effort.entry(resource(i)).or_default() += i.estimate.map(sane).unwrap_or(DEFAULT_ESTIMATE).likely;
    }
    for (who, e) in &effort {
        if is_agent(facts, who) || who == "?" {
            continue;
        }
        let room = span * capacity(facts, who) / FULL_WEEK;
        if *e > room * UTILISATION {
            out.push(finding(
                "overload",
                Warn,
                None,
                format!(
                    "{who} is booked {e:.1} days of work in a {span:.1}-day plan at {} days a week: their queue sets \
                     the pace",
                    capacity(facts, who)
                ),
            ));
        }
    }
}

/// A chain cut by layer: three or more items in one line of waits, each all in one different layer (data,
/// endpoints, screens) and each proven only at its layer, so nothing a user can use exists until the last one.
fn layers(plan: &PlanFile, facts: &Facts, reach: &[Vec<bool>], out: &mut Vec<Finding>) {
    use Severity::Warn;
    let layered: Vec<usize> = (0..plan.items.len())
        .filter(|n| {
            let i = &plan.items[*n];
            kind(i) == "task"
                && !facts.done.contains(&i.key)
                && layer(i).is_some()
                && !i.proofs.is_empty()
                && !i.proofs.iter().any(|p| integrated(p))
        })
        .collect();
    let mut best: Vec<usize> = Vec::new();
    for &end in &layered {
        let chain: Vec<usize> = layered.iter().copied().filter(|m| *m == end || reach[end][*m]).collect();
        let distinct: BTreeSet<&str> = chain.iter().filter_map(|m| layer(&plan.items[*m])).collect();
        if distinct.len() >= 3 && chain.len() > best.len() {
            best = chain;
        }
    }
    if !best.is_empty() {
        let keys: Vec<&str> = best.iter().map(|m| plan.items[*m].key.as_str()).collect();
        out.push(finding_on(
            "layers",
            Warn,
            &keys,
            format!(
                "{} are cut by layer, each proven only at its layer: nothing usable exists until the last; cut thin \
                 slices that each work end to end",
                keys.join(", ")
            ),
        ));
    }
}

/// One reviewer on three or more items of one line of waits while their reviews already queue a day or more each:
/// every link waits on that queue before the next can start.
fn review_queues(plan: &PlanFile, facts: &Facts, reach: &[Vec<bool>], out: &mut Vec<Finding>) {
    use Severity::Warn;
    let mut by: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (n, i) in plan.items.iter().enumerate() {
        if let Some(r) = i.reviewer.as_deref()
            && !facts.done.contains(&i.key)
        {
            by.entry(r).or_default().push(n);
        }
    }
    for (who, items) in by {
        let Some(wait) = review_days(facts, who) else { continue };
        let chain: Vec<usize> = items
            .iter()
            .copied()
            .filter(|a| items.iter().any(|b| a != b && (reach[*a][*b] || reach[*b][*a])))
            .collect();
        // Behind already: a measured day or more a review, or more reviews waiting than this chain adds.
        let behind = facts.reviews_waiting.get(who).copied().unwrap_or(0.0);
        let queued_long = facts.review_wait.get(who).is_some_and(|w| *w >= 1.0) || behind >= chain.len() as f64;
        if chain.len() >= 3 && queued_long {
            let keys: Vec<&str> = chain.iter().map(|n| plan.items[*n].key.as_str()).collect();
            out.push(finding_on(
                "review",
                Warn,
                &keys,
                format!(
                    "{who} reviews {} items that wait on each other, at about {wait:.1} days a review: name a second \
                     reviewer or group the reviews",
                    keys.len()
                ),
            ));
        }
    }
}

/// Whether an owner prompt asks for work worth planning first (a nudge, never a plan by itself). It weighs
/// what the prompt says, not keywords alone: several outcomes asked at once (a numbered or comma list of things to
/// make), a squeeze on time or people, work spanning teammates or systems, taking over partial work, or a plain ask
/// for a plan or breakdown; and it stays quiet for questions, status asks, operations, single fixes and an owner who
/// says not to plan.
pub fn states_outcome(prompt: &str, keys: &ItemKeys) -> bool {
    nudge_score(prompt, keys) >= NUDGE_AT
}

/// The score at which the nudge fires. A false nudge costs one dismissed line; a big ask built without a plan cost
/// the owner weeks, so the nudge leans toward asking.
const NUDGE_AT: i32 = 2;

pub fn nudge_score(prompt: &str, keys: &ItemKeys) -> i32 {
    if !keys.find(prompt).is_empty() {
        return 0;
    }
    let p = prompt.to_lowercase();
    let has = |xs: &[&str]| xs.iter().any(|x| p.contains(x));
    let mut score = 0;
    // A plain ask for a plan, a breakdown, owners or a timeline.
    if has(&[
        "plan this",
        "plan it",
        "plan these",
        "plan properly",
        "plan out",
        "break it down",
        "breaking it into",
        "into parts",
        "work items",
        "what tasks",
        "assign owners",
        "assign an owner",
        "owners and dates",
        "timeline",
        "how do we do this",
        "divide the",
    ]) {
        score += 3;
    }
    // Several outcomes at once: numbered items, or a list of things to make.
    let numbered = (1..=12).filter(|n| p.contains(&format!("{n}. ")) || p.contains(&format!("{n}) "))).count();
    let listed = p.split([',', ':', ';']).count() - 1 + p.matches(" and ").count() + p.matches(" also ").count();
    let making = [
        "add ",
        "build",
        "make ",
        "create",
        "implement",
        "support",
        "integrate",
        "migrate",
        "move ",
        "rebuild",
        "redo",
        "rewrite",
        "switch",
        "wire",
        "hook up",
        "retry",
        "need ",
        "needs ",
        "want ",
        "get ",
        "parity",
    ]
    .iter()
    .filter(|v| p.contains(*v))
    .count();
    if numbered >= 2 {
        score += 3;
    } else if listed >= 3 && making >= 1 {
        score += 2;
    } else if listed >= 2 && making >= 2 {
        score += 1;
    }
    // A squeeze on time or people, other people in it, or more than one system.
    let dated = has(&[
        "by the ",
        "by spring",
        "by mid",
        "this month",
        "next month",
        "launch",
        "deadline",
        "promised",
        "before the",
    ]);
    let staffed = has(&[
        "builders",
        "part-time",
        "part time",
        "is out",
        "nobody has",
        "coordinate",
        "with him",
        "with her",
        "my team",
        "the team",
        "teammate",
    ]);
    let named = prompt
        .split_whitespace()
        .skip(1)
        .filter(|w| {
            let w = w.trim_matches(|c: char| !c.is_alphanumeric());
            w.len() > 2 && w.chars().next().is_some_and(char::is_uppercase) && w.chars().skip(1).all(char::is_lowercase)
        })
        .count();
    let systems =
        has(&["repo and", "repos", "in qa and prod", "qa and prod", "across the", "every ", "all the", "whole"]);
    let careful = has(&[
        "without losing",
        "without breaking",
        "without anyone",
        "a way back",
        "end to end",
        "left off",
        "in flight",
        "inflight",
    ]);
    score += i32::from(dated) + i32::from(staffed || named >= 1) + i32::from(systems) + i32::from(careful);
    // Not work to plan: a question, an operation, a single small fix, or an owner saying not to plan.
    let question = p.trim_end().ends_with('?')
        || ["what ", "who ", "why ", "how does", "is ", "any idea", "can you explain", "tell me", "does "]
            .iter()
            .any(|q| p.starts_with(q));
    if question && numbered < 2 && making < 2 {
        score -= 3;
    }
    if has(&[
        "no need for a plan",
        "just build",
        "just add",
        "don't build",
        "do not build",
        "not want it in phases",
        "not in phases",
        "one big pr",
        "single pr",
        "one builder to build",
        "it's tiny",
        "small one",
    ]) {
        score -= 4;
    }
    if has(&[
        "restart",
        "merge it",
        "push to prod",
        "bump ",
        "clean up",
        "free up",
        "draft a reply",
        "write up",
        "tag all",
        "status update",
        "the status",
        "progress of",
    ]) {
        score -= 2;
    }
    score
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
    let hit = |e: &str| r.findings.iter().any(|f| f.id == e || f.check == e);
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

    fn eng() -> ItemKeys {
        ItemKeys::new(["ENG"])
    }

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
        assert!(r.findings.iter().any(|f| f.check == "cycle" && f.items == ["a", "b"]), "{:?}", ids(&r));
        assert!(ids(&r).contains(&"unknown_person:b".to_string()), "{:?}", ids(&r));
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
        a.body = "We need the admin login from the vendor before this works.".into();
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
        assert!(r.findings.iter().any(|f| f.check == "concentration"), "{:?}", ids(&r));
        assert!(r.forecast.p50 >= 9.0, "one person does one thing at a time: {}", r.forecast.p50);
        let spread = vec![
            item("a", "ana", &[], 3.0),
            item("b", "bo", &[], 3.0),
            item("c", "cy", &["a"], 3.0),
            cp("e", &["b", "c"]),
        ];
        let s = report(&plan(spread), &facts());
        assert!(s.forecast.p50 < r.forecast.p50, "{} vs {}", s.forecast.p50, r.forecast.p50);
        assert!(!s.findings.iter().any(|f| f.check == "concentration"));
    }

    /// A person alone on the finish path with more than about two weeks queued is named with their queue.
    #[test]
    fn a_person_queued_past_two_weeks_alone_on_the_path_is_overloaded() {
        let mut f = facts();
        f.load.insert("ana".into(), 12.0);
        let r = report(&plan(vec![item("a", "ana", &[], 2.0), cp("e", &["a"])]), &f);
        let over = r.findings.iter().find(|x| x.check == "overload" && x.item.as_deref() == Some("a"));
        assert_eq!(
            over.and_then(|x| x.queued.clone()),
            Some(Queued { who: "ana".into(), weeks: 2.4 }),
            "{:?}",
            ids(&r)
        );
        f.load.insert("ana".into(), 8.0);
        let r = report(&plan(vec![item("a", "ana", &[], 2.0), cp("e", &["a"])]), &f);
        assert!(!r.findings.iter().any(|x| x.queued.is_some()), "under two weeks: {:?}", ids(&r));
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

    /// The nudge's own cases; how it does on prompts it was never shaped on is `tests/plan_heldout.rs`.
    #[test]
    fn the_nudge_weighs_what_a_prompt_asks() {
        assert!(states_outcome("plan this out before anyone starts: teams, shared billing, roles and invites", &eng()));
        assert!(states_outcome("we need 1. a partner portal 2. reseller billing 3. support tools, by january", &eng()));
        assert!(!states_outcome("plan the ENG-12 fix and ship it to qa today please", &eng()), "an item's own talk");
        assert!(!states_outcome("what is the status of the payments work?", &eng()));
        assert!(!states_outcome(
            "just build it, it's tiny: a copy button next to each record, no need for a plan",
            &eng()
        ));
    }

    #[test]
    fn outside_waits_are_read_from_who_acts_not_from_nouns() {
        let p = plan(vec![item("a", "ana", &[], 1.0)]);
        let f = facts();
        let says = |body: &str| {
            let mut i = item("a", "ana", &[], 1.0);
            i.body = body.into();
            outside_wait(&i, &p, &f).is_some()
        };
        assert!(says("We need our test login from the vendor for this."));
        assert!(says("Needs the certificate the registry issues after the audit."));
        assert!(says("Our account still has to pass the processor's platform review."));
        assert!(!says("Show certificate expiry on the account page."), "a product noun is not an outside party");
        assert!(!says("Daily digest email of expiring domains, kept as a secret setting."));
        assert!(!says("ana's draft goes first; bo has to review it."), "a teammate is not outside");
    }

    #[test]
    fn plan_paths_meet_only_on_the_same_file_or_folder() {
        assert!(paths_meet("web/src/lib/x.ts", "web/src/lib/x.ts"));
        assert!(paths_meet("web/src/lib/*", "web/src/lib/x.ts"));
        assert!(paths_meet("migrations/", "migrations/0042.sql"));
        assert!(!paths_meet("src/app", "src/application.rs"), "a prefix of a name is not its folder");
        assert!(!paths_meet("web/src/app/[id]/a.tsx", "web/src/app/[id]/b.tsx"), "route folders are literal");
    }

    /// A NaN or swapped estimate can't panic or skew; a misspelled dependency says so.
    #[test]
    fn bad_numbers_and_misspelled_waits_are_handled() {
        let mut a = item("a", "ana", &[], 1.0);
        a.estimate = Some(Range3 { low: f64::NAN, likely: 2.0, high: 3.0 });
        let mut b = item("b", "bo", &["mail-sender"], 1.0);
        b.estimate = Some(Range3 { low: 3.0, likely: 1.0, high: 2.0 });
        let r = report(&plan(vec![a, b, cp("e", &["a", "b"])]), &facts());
        assert!(r.forecast.p50.is_finite());
        assert!(ids(&r).contains(&"dangling:b".to_string()), "{:?}", ids(&r));
    }

    /// The Monte Carlo moves together per person: one person's two items spread more than two people's.
    #[test]
    fn draws_are_correlated_per_person() {
        let wide = |i: &mut PlanFileItem| i.estimate = Some(Range3 { low: 1.0, likely: 3.0, high: 8.0 });
        let mut one = vec![item("a", "ana", &[], 3.0), item("b", "ana", &["a"], 3.0)];
        one.iter_mut().for_each(wide);
        let mut two = vec![item("a", "ana", &[], 3.0), item("b", "bo", &["a"], 3.0)];
        two.iter_mut().for_each(wide);
        let spread = |p: Vec<PlanFileItem>| {
            let fc = forecast(&plan(p), &facts());
            fc.p85 - fc.p50
        };
        assert!(spread(one) > spread(two), "a slow week slows all of one person's items");
    }

    /// Measured pace feeds the forecast, pooled toward the team: a slower person's item takes longer.
    #[test]
    fn measured_pace_moves_the_forecast() {
        let p = plan(vec![item("a", "ana", &[], 4.0), cp("e", &["a"])]);
        let mut f = facts();
        let cold = forecast(&p, &f);
        f.cycle_days = [("ana".to_string(), 6.0), ("bo".to_string(), 2.0), ("cy".to_string(), 2.0)].into();
        let measured = forecast(&p, &f);
        assert!(measured.p50 > cold.p50, "{} vs {}", measured.p50, cold.p50);
        assert!(measured.basis.contains("measured"));
    }

    /// The builder's own eval set (fixtures/plans), written alongside the checks: a regression floor, not evidence
    /// of quality (the held-out set in `tests/plan_heldout.rs` is). Prints what it finds.
    #[test]
    fn the_own_eval_set_scores() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/plans");
        let (mut expected, mut found, mut false_blocks, mut cases) = (0, 0, 0, 0);
        for e in
            std::fs::read_dir(&dir).unwrap().flatten().filter(|e| e.path().extension().is_some_and(|x| x == "toml"))
        {
            let case: EvalCase = toml::from_str(&std::fs::read_to_string(e.path()).unwrap()).unwrap();
            let s = score(&case);
            crate::errln!(
                "{}: {}/{} missed {:?}, false blocks {:?}",
                case.name,
                s.found,
                s.expected,
                s.missed,
                s.false_blocks
            );
            expected += s.expected;
            found += s.found;
            false_blocks += s.false_blocks.len();
            cases += 1;
        }
        crate::errln!("own set: {found}/{expected} must-flags, {false_blocks} blocks on good plans, {cases} cases");
        assert!(cases >= 7 && found * 100 >= expected * OWN_FLOOR_PCT && false_blocks == 0);
    }

    const OWN_FLOOR_PCT: usize = 69;

    #[test]
    fn the_same_plan_forecasts_the_same_numbers() {
        let p = plan(vec![item("a", "ana", &[], 2.0), item("b", "bo", &["a"], 3.0), cp("e", &["b"])]);
        assert_eq!(forecast(&p, &facts()), forecast(&p, &facts()));
    }
}
