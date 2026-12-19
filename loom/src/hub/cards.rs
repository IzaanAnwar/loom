//! The commitment board. A card is a team outcome (TEAM-n) with the hub's own fields (its feature, words,
//! priority, target date, release notes, what it is paused for); everything that moves it comes from the facts
//! laptops send: its parts' stages, owner questions, the assignee's snapshot of its forecast and waits, PRs, CI and
//! usage. The shapes match `web/src/lib/hub-types.ts` field for field (`hub-fixture.json`).

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::board::{DECISION_ANSWERED, ITEM_STAGE};
use super::insights::{MISTAKE, PR_MERGED};
use super::model::*;
use crate::clock::Ts;
use crate::domain::model::Stage;
use crate::error::{Error, Result};
use crate::kpi::insights::week_of;
use crate::store::hub::{HubStore, NewCardRows};

/// Snapshot facts: a laptop's current view of one thing (`data.key`), the newest per person replacing the last.
pub const SNAP_PREFIX: &str = "snap.";
/// Per card: its forecast, its waits on people and outside, its PRs (`data.key` the card id).
pub const SNAP_CARD: &str = "snap.card";
/// Per laptop: live agent sessions and reviews owed (`data.key` the laptop's own id).
pub const SNAP_PERSON: &str = "snap.person";
/// Per repo: the newest merge's CI on its target branch and the oldest run still waiting.
pub const SNAP_CI: &str = "snap.ci";
/// Per laptop, day and model: tokens and estimated cost (`data.key` = `<laptop>|<day>|<model>`).
pub const SNAP_USAGE: &str = "snap.usage";
/// A merged change whose CI went red on the target branch after the merge (once per PR).
pub const RED_AFTER_MERGE: &str = "ci.red_after_merge";
/// A prod release of a repo (a paused card waiting for one moves on).
pub const RELEASE_PROD: &str = "release.prod";
pub const PR_OPENED: &str = "pr.opened";
/// A PR closed without a merge, a review of one (its state only), and CI finished on a PR head.
pub const PR_CLOSED: &str = "pr.closed";
pub const PR_REVIEWED: &str = "pr.reviewed";
pub const PR_CI: &str = "pr.ci";

/// The fact kinds a card reads from under it: stages, PRs, answers (rejections), mistakes and red merges.
const CARD_FACTS: [&str; 9] =
    [ITEM_STAGE, PR_OPENED, PR_MERGED, PR_CLOSED, PR_REVIEWED, PR_CI, DECISION_ANSWERED, MISTAKE, RED_AFTER_MERGE];
/// A card snapshot older than this many days no longer counts.
const SNAP_FRESH_DAYS: u64 = 14;
/// A forecast sampling fewer finished items than this is thin.
pub const THIN_SAMPLE: u32 = 10;
/// A card's whole history (the panel's read) keeps every line people made on the hub, up to this many, and up to
/// this many lines from the laptops' facts; the board's card carries the newest `HISTORY_SHORT`.
const HISTORY_MAX: usize = 200;
pub const HISTORY_SHORT: usize = 10;
const SHIPPED_DAYS: u64 = 14;
const OTHER_MAX: usize = 30;
/// A laptop's sessions count as live this long after its last snapshot.
const SESSIONS_FRESH: std::time::Duration = std::time::Duration::from_secs(30 * 60);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Column {
    Shaping,
    Building,
    Waiting,
    OnQa,
    Verified,
    Shipped,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Wait {
    pub kind: String,
    pub who: String,
    pub what: String,
    pub since: Ts,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pause {
    pub kind: String,
    #[serde(rename = "ref")]
    pub reference: String,
    pub until: String,
    pub text: String,
    pub since: Ts,
    pub by: String,
    #[serde(default)]
    pub met_at: Option<Ts>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Rollup {
    pub planned: u32,
    pub building: u32,
    pub in_pr: u32,
    pub merged: u32,
    pub on_qa: u32,
    pub qa_verified: u32,
    pub in_prod: u32,
    pub total: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Rework {
    pub reopened: u32,
    pub review_rounds: u32,
    pub rejected_rounds: u32,
    pub mistakes_escaped: u32,
    pub red_after_merge: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Forecast {
    pub p50: String,
    pub p85: String,
    pub sample_size: u32,
    pub thin: bool,
    pub basis: String,
    pub at: Ts,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CardPr {
    pub url: String,
    pub repo: Option<String>,
    pub number: Option<i64>,
    pub state: String,
    pub ci: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Part {
    pub person: String,
    pub work_id: String,
    /// What the person's laptop shows the item as, once `loom work rekey` moved it (`ItemLabels`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub repo: Option<String>,
    pub stage: Stage,
    pub since: Ts,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct HistoryEntry {
    pub at: Ts,
    pub kind: String,
    pub by: Option<String>,
    pub text: String,
    /// The PR it is about (https only, as the hub takes them).
    pub link: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Card {
    pub id: String,
    pub parent: Option<String>,
    pub modules: Vec<String>,
    pub title: String,
    pub description: String,
    pub priority: String,
    pub target_date: Option<String>,
    pub assignee: Option<String>,
    pub repo: Option<String>,
    pub jira_key: Option<String>,
    pub jira_status: Option<String>,
    pub release_notes: String,
    pub column: Column,
    pub column_since: Ts,
    pub waiting: Vec<Wait>,
    pub paused: Option<Pause>,
    pub rollup: Rollup,
    pub rework: Rework,
    pub forecast: Option<Forecast>,
    pub at_risk: bool,
    pub risk_reasons: Vec<String>,
    pub prs: Vec<CardPr>,
    pub parts: Vec<Part>,
    pub history: Vec<HistoryEntry>,
    pub created_by: String,
    pub created_at: Ts,
    pub closed_at: Option<Ts>,
    /// Closed without shipping (`closed`, in Shipped) or cancelled (`cancelled`, off the board's columns),
    /// and why.
    pub ended: Option<String>,
    pub end_reason: Option<String>,
    /// Its labels, its size, whether a Jira story was asked for and isn't made yet, how many comments it
    /// has, its links to other cards, and the cards not yet shipped that block it.
    pub labels: Vec<String>,
    pub estimate: Option<String>,
    pub jira_wanted: bool,
    /// The comments not deleted (the panel reads them with the whole history: `story::story`).
    pub comment_count: usize,
    pub links: Vec<super::story::LinkView>,
    pub blocked_by: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PersonRef {
    pub id: String,
    pub name: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct HubBoard {
    pub at: Ts,
    pub cards: Vec<Card>,
    pub people: Vec<PersonRef>,
    pub repos: Vec<String>,
    /// Every label on the board's cards, for its filter.
    pub labels: Vec<String>,
    /// The Jira project the hub keeps stories in (none: no Jira), and the Jira site its keys open on.
    pub jira_project: Option<String>,
    pub jira_site: Option<String>,
}

/// `hub_meta` keys: the Jira project the server syncs (set when it starts) and the site `acli` is signed
/// in to (set by the sync).
pub const META_JIRA_PROJECT: &str = "jira.project";
/// Other Jira projects whose keys people may link to a card by hand (`--jira-projects`, comma-separated).
pub const META_JIRA_PROJECTS: &str = "jira.projects";
pub const META_JIRA_SITE: &str = "jira.site";

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct OtherWork {
    pub work_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub title: String,
    pub stage: Stage,
    pub since: Ts,
    pub repo: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct OwnerDecision {
    pub id: String,
    pub person: String,
    pub text: String,
    pub product: Option<String>,
    pub card: Option<String>,
    pub asked_at: Ts,
    pub answered_at: Option<Ts>,
    pub age_secs: i64,
    pub also: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Usage {
    pub tokens: i64,
    pub cost_usd: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CardWait {
    #[serde(flatten)]
    pub wait: Wait,
    pub card: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PersonView {
    pub id: String,
    pub name: Option<String>,
    pub commitments: Vec<String>,
    pub waits_on_them: Vec<CardWait>,
    pub live_sessions: u32,
    pub sessions_at: Option<Ts>,
    pub other_work: Vec<OtherWork>,
    pub usage_week: Usage,
    pub last_seen: Option<Ts>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CardRef {
    pub id: String,
    pub title: String,
    pub assignee: Option<String>,
    pub column: Column,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AtRisk {
    #[serde(flatten)]
    pub card: CardRef,
    pub reasons: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct VerifiedPart {
    pub card: String,
    pub person: String,
    pub work_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub since: Ts,
    pub age_secs: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RepoRelease {
    pub repo: String,
    pub waiting: Vec<VerifiedPart>,
    pub oldest_secs: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Running {
    pub workflow: String,
    pub status: String,
    pub since: Ts,
    pub age_secs: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CiHealth {
    pub repo: String,
    pub branch: Option<String>,
    pub head_sha: Option<String>,
    pub red_on_head: bool,
    pub failing: Vec<String>,
    pub oldest_running: Option<Running>,
    pub reported_by: String,
    pub at: Ts,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PersonUsage {
    pub person: String,
    #[serde(flatten)]
    pub usage: Usage,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CostWeek {
    #[serde(flatten)]
    pub total: Usage,
    pub by_person: Vec<PersonUsage>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CardWaitOn {
    #[serde(flatten)]
    pub wait: Wait,
    pub card: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Overview {
    pub at: Ts,
    pub shipped_this_week: Vec<CardRef>,
    pub at_risk: Vec<AtRisk>,
    pub owner_decisions: Vec<OwnerDecision>,
    pub external_waits: Vec<CardWaitOn>,
    pub person_waits: Vec<CardWaitOn>,
    pub verified_not_released: Vec<RepoRelease>,
    pub ci: Vec<CiHealth>,
    pub cost_week: CostWeek,
}

/// A card's column, in this precedence: every live part in prod with its prod checks passing is Shipped; every one
/// QA verified or further is Verified; every one merged or further is On QA; else an open wait (or an active pause)
/// is Waiting; else any part is Building; no part yet (no local breakdown) is Shaping. Only parts' stages count,
/// which laptops derive from PRs, merges, deploys and releases: an agent marking its item done moves nothing.
pub fn column(live: &[(Stage, bool)], waiting: bool) -> Column {
    if !live.is_empty() {
        if live.iter().all(|(s, checked)| *s == Stage::InProd && *checked) {
            return Column::Shipped;
        }
        if live.iter().all(|(s, _)| *s >= Stage::QaVerified) {
            return Column::Verified;
        }
        if live.iter().all(|(s, _)| *s >= Stage::Merged) {
            return Column::OnQa;
        }
    }
    match (waiting, live.is_empty()) {
        (true, _) => Column::Waiting,
        (false, true) => Column::Shaping,
        (false, false) => Column::Building,
    }
}

/// One question's words reduced to a key: the same question asked twice is one row.
pub fn twin_key(text: &str) -> String {
    text.to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn day(t: Ts) -> String {
    t.to_string().chars().take(10).collect()
}

fn s<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(Value::as_str)
}

/// What each person's laptops show their moved items as, from the `labels` their snapshots carry: a card snapshot
/// for the card's parts, a person snapshot for their other work. The hub matches an item by its work id (the first
/// id it had); only what people read takes the label.
#[derive(Default)]
pub struct ItemLabels {
    /// (person, card, work id): from the person's snapshot of that card.
    under: BTreeMap<(String, String, String), String>,
    /// (person, work id): from the person's laptops' snapshots of themselves, the newest last.
    other: BTreeMap<(String, String), String>,
}

impl ItemLabels {
    /// The labels at `now`: a card snapshot older than two weeks is set aside, as the board sets it aside (a laptop
    /// unlinked since names nothing), and each kind is read oldest first, so the newest snapshot's label stands.
    pub fn read(db: &dyn HubStore, now: Ts) -> Result<ItemLabels> {
        let mut out = ItemLabels::default();
        let fresh = now.minus(std::time::Duration::from_secs(SNAP_FRESH_DAYS * 86_400));
        let mut cards: Vec<Snapshot> = db.snapshots(SNAP_CARD)?.into_iter().filter(|x| x.at >= fresh).collect();
        cards.sort_by_key(|x| x.at);
        for sn in cards {
            for (work, label) in labels_in(&sn.data) {
                out.under.insert((sn.person_id.clone(), sn.key.clone(), work), label);
            }
        }
        let mut people = db.snapshots(SNAP_PERSON)?;
        people.sort_by_key(|x| x.at);
        for sn in people {
            for (work, label) in labels_in(&sn.data) {
                out.other.insert((sn.person_id.clone(), work), label);
            }
        }
        Ok(out)
    }

    /// The label `person` shows `work` with: under `card` when it is a card's part, else as their other work.
    pub fn of(&self, card: Option<&str>, person: &str, work: &str) -> Option<String> {
        let under = card.and_then(|c| self.under.get(&(person.to_string(), c.to_string(), work.to_string())));
        under.or_else(|| self.other.get(&(person.to_string(), work.to_string()))).cloned()
    }

    /// `work` as people read it: its label, else its id.
    pub fn name(&self, card: Option<&str>, person: &str, work: &str) -> String {
        self.of(card, person, work).unwrap_or_else(|| work.to_string())
    }
}

/// A snapshot's `labels` ({work id: label}) whose id and label both have an item id's shape (`item_key::id_shaped`,
/// as an envelope's `work` must): anything else never reaches a page or the daily report.
fn labels_in(data: &Value) -> impl Iterator<Item = (String, String)> + '_ {
    use crate::domain::item_key::id_shaped;
    data.get("labels")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter(|(work, _)| id_shaped(work))
        .filter_map(|(work, label)| Some((work.clone(), label.as_str().filter(|l| id_shaped(l))?.to_string())))
}

/// Everything the board reads, once per request.
struct World {
    now: Ts,
    labels: ItemLabels,
    outcomes: Vec<Outcome>,
    rows: BTreeMap<String, CardRow>,
    items: BTreeMap<String, Vec<ItemState>>,
    decisions: Vec<PersonDecision>,
    snaps: Vec<Snapshot>,
    facts: BTreeMap<String, Vec<Fact>>,
    releases: Vec<Fact>,
    story: super::story::Story,
}

impl World {
    /// `only`: the one card a read shows (its labels and links are read, no other card's).
    fn read(db: &dyn HubStore, now: Ts, only: Option<&str>) -> Result<World> {
        let outcomes = db.outcomes(now.minus(std::time::Duration::from_secs(SHIPPED_DAYS * 86_400)))?;
        let rows: BTreeMap<String, CardRow> = db.cards()?.into_iter().map(|c| (c.id.clone(), c)).collect();
        let mut items = BTreeMap::new();
        for o in &outcomes {
            items.insert(o.id.clone(), db.outcome_items(&o.id)?);
        }
        let ids: Vec<String> = outcomes.iter().map(|o| o.id.clone()).collect();
        let mut facts: BTreeMap<String, Vec<Fact>> = BTreeMap::new();
        for f in db.facts_of(&ids, &CARD_FACTS)? {
            if let Some(o) = &f.outcome_id {
                facts.entry(o.clone()).or_default().push(f);
            }
        }
        let since = now.minus(std::time::Duration::from_secs(90 * 86_400));
        // A laptop's card snapshot older than two weeks is set aside: one unlinked since must not hold a card in
        // Waiting (live laptops send theirs again weekly).
        let fresh = now.minus(std::time::Duration::from_secs(SNAP_FRESH_DAYS * 86_400));
        let snaps = db.snapshots(SNAP_CARD)?.into_iter().filter(|x| x.at >= fresh).collect();
        // Prod releases: each card's history names those of its repos, and a card paused for one moves on (which
        // also reads the stages that reached prod).
        let paused_for_release = rows.values().any(|r| r.pause.as_ref().is_some_and(|p| p["kind"] == "release"));
        let kinds: &[&str] = if paused_for_release { &[RELEASE_PROD, ITEM_STAGE] } else { &[RELEASE_PROD] };
        let releases = db.facts_since(kinds, since)?;
        let shown: Vec<&str> =
            outcomes.iter().map(|o| o.id.as_str()).filter(|o| only.is_none_or(|x| x == *o)).collect();
        let story = super::story::Story::read(db, &shown, &outcomes)?;
        Ok(World {
            story,
            now,
            labels: ItemLabels::read(db, now)?,
            decisions: db.person_decisions(since)?,
            snaps,
            releases,
            outcomes,
            rows,
            items,
            facts,
        })
    }

    fn modules(&self, id: &str) -> Vec<String> {
        self.rows.values().filter(|r| r.parent_id.as_deref() == Some(id)).map(|r| r.id.clone()).collect()
    }

    /// The card and its modules (two levels: a module has none of its own).
    fn family(&self, id: &str) -> Vec<String> {
        std::iter::once(id.to_string()).chain(self.modules(id)).collect()
    }
}

/// When a pause's condition became true, if it has.
fn met(w: &World, cards: &BTreeMap<String, (Column, Ts)>, p: &Pause) -> Option<Ts> {
    match p.kind.as_str() {
        "decision" => {
            let (person, d) = p.reference.split_once(':')?;
            let row = w.decisions.iter().find(|x| x.person_id == person && x.decision == d)?;
            row.answered_at.filter(|_| !row.open())
        }
        "release" => w
            .releases
            .iter()
            .filter(|f| f.at >= p.since && f.repo.as_deref() == Some(p.reference.as_str()))
            .filter(|f| f.kind == RELEASE_PROD || s(&f.data, "stage") == Some(Stage::InProd.as_str()))
            .map(|f| f.at)
            .min(),
        "card" => {
            let (col, since) = cards.get(&p.reference)?;
            let need = match p.until.as_str() {
                "merged" => Column::OnQa,
                "verified" => Column::Verified,
                _ => Column::Shipped,
            };
            (*col >= need).then_some((*since).max(p.since))
        }
        _ => None,
    }
}

fn owner_waits(w: &World, family: &[String]) -> Vec<Wait> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    let mut open: Vec<&PersonDecision> =
        w.decisions.iter().filter(|d| d.open() && d.outcome_id.as_ref().is_some_and(|o| family.contains(o))).collect();
    open.sort_by_key(|d| d.asked_at);
    for d in open {
        let text = d.text.clone().unwrap_or_else(|| d.decision.clone());
        if !seen.insert((d.person_id.clone(), twin_key(&text))) {
            continue;
        }
        out.push(Wait {
            kind: "owner".into(),
            who: d.person_id.clone(),
            what: text,
            since: d.asked_at.unwrap_or(w.now),
        });
    }
    out
}

fn snap_waits(w: &World, family: &[String]) -> Vec<Wait> {
    let mut out = Vec::new();
    for sn in w.snaps.iter().filter(|x| family.contains(&x.key)) {
        for x in sn.data.get("waits").and_then(Value::as_array).into_iter().flatten() {
            let Ok(wait) = serde_json::from_value::<Wait>(x.clone()) else { continue };
            if matches!(wait.kind.as_str(), "person" | "external") && !out.contains(&wait) {
                out.push(wait);
            }
        }
    }
    out
}

/// The card's forecast: the assignee's snapshot of it, else the newest; a feature without one takes its modules'
/// latest range.
fn forecast(w: &World, id: &str, assignee: Option<&str>, modules: &[String]) -> Option<Forecast> {
    let of = |key: &str| -> Option<Forecast> {
        let mut snaps: Vec<&Snapshot> =
            w.snaps.iter().filter(|x| x.key == key && x.data.get("forecast").is_some()).collect();
        snaps.sort_by_key(|x| (Some(x.person_id.as_str()) == assignee, x.at));
        snaps.last().and_then(|x| serde_json::from_value(x.data["forecast"].clone()).ok())
    };
    if let Some(f) = of(id) {
        return Some(f);
    }
    let parts: Vec<Forecast> = modules.iter().filter_map(|m| of(m)).collect();
    let last = parts.iter().max_by(|a, b| a.p85.cmp(&b.p85))?.clone();
    Some(Forecast {
        p50: parts.iter().map(|f| f.p50.clone()).max().unwrap_or_default(),
        sample_size: parts.iter().map(|f| f.sample_size).min().unwrap_or(0),
        thin: parts.iter().any(|f| f.thin),
        basis: "its modules' latest finish".into(),
        ..last
    })
}

fn rework(facts: &[&Fact]) -> Rework {
    let mut r = Rework::default();
    let mut best: BTreeMap<(String, String), Stage> = BTreeMap::new();
    let mut reopened = BTreeSet::new();
    for f in facts {
        match f.kind.as_str() {
            ITEM_STAGE => {
                let (Some(work), Some(stage)) = (&f.work_id, s(&f.data, "stage").and_then(|x| x.parse::<Stage>().ok()))
                else {
                    continue;
                };
                if stage == Stage::Cancelled {
                    continue;
                }
                let key = (f.person_id.clone(), work.clone());
                match best.get(&key) {
                    Some(b) if stage < *b => {
                        reopened.insert(key);
                    }
                    Some(b) if *b >= stage => {}
                    _ => {
                        best.insert(key, stage);
                    }
                }
            }
            PR_MERGED => r.review_rounds += f.data.get("review_rounds").and_then(Value::as_u64).unwrap_or(0) as u32,
            DECISION_ANSWERED if f.data.get("rejected").and_then(Value::as_bool) == Some(true) => {
                r.rejected_rounds += 1
            }
            MISTAKE if s(&f.data, "outcome") == Some("escaped") => r.mistakes_escaped += 1,
            RED_AFTER_MERGE => r.red_after_merge += 1,
            _ => {}
        }
    }
    r.reopened = reopened.len() as u32;
    r
}

/// The parts in prod whose prod checks have not passed, as their laptops' card snapshots list them.
fn unchecked(w: &World, family: &[String]) -> BTreeSet<(String, String)> {
    let mut out = BTreeSet::new();
    for sn in w.snaps.iter().filter(|x| family.contains(&x.key)) {
        for id in sn.data.get("unchecked").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
            out.insert((sn.person_id.clone(), id.to_string()));
        }
    }
    out
}

fn prs(w: &World, family: &[String], facts: &[&Fact]) -> Vec<CardPr> {
    let mut by: BTreeMap<String, (Ts, CardPr)> = BTreeMap::new();
    for f in facts.iter().filter(|f| f.kind == PR_OPENED || f.kind == PR_MERGED) {
        let Some(url) = s(&f.data, "pr") else { continue };
        let state = if f.kind == PR_MERGED { "merged" } else { "open" };
        let pr =
            CardPr { url: url.into(), repo: f.repo.clone(), number: pr_number(url), state: state.into(), ci: None };
        if by.get(url).is_none_or(|(at, p)| f.at >= *at && p.state != "merged") {
            by.insert(url.into(), (f.at, pr));
        }
    }
    for sn in w.snaps.iter().filter(|x| family.contains(&x.key)) {
        for x in sn.data.get("prs").and_then(Value::as_array).into_iter().flatten() {
            let Ok(pr) = serde_json::from_value::<CardPr>(x.clone()) else { continue };
            if by.get(&pr.url).is_none_or(|(at, p)| sn.at >= *at && p.state != "merged") {
                by.insert(pr.url.clone(), (sn.at, pr));
            }
        }
    }
    let mut out: Vec<CardPr> = by
        .into_values()
        .map(|(_, mut p)| {
            if p.state != "open" {
                p.ci = None;
            }
            p
        })
        .collect();
    out.sort_by(|a, b| a.url.cmp(&b.url));
    out
}

fn pr_number(url: &str) -> Option<i64> {
    url.rsplit('/').next().and_then(|n| n.parse().ok())
}

/// Everything that happened to a card, newest first: what people did on the hub (its own record) and what the
/// laptops' facts say (`story::fact_history`). `full`: the panel's read, where the facts never push out a line
/// people made; else the board's newest `HISTORY_SHORT`.
fn history(db: &dyn HubStore, w: &World, id: &str, facts: &[&Fact], closed: Option<Ts>, full: bool) -> Result<Vec<HistoryEntry>> {
    let max = if full { HISTORY_MAX } else { HISTORY_SHORT };
    let mut out: Vec<HistoryEntry> = db
        .card_events(id, max)?
        .into_iter()
        .map(|e| HistoryEntry { at: e.at, kind: e.kind, by: e.by, text: e.text, link: None })
        .collect();
    let mut from_facts = super::story::fact_history(id, facts, &w.releases, closed, &w.labels);
    from_facts.truncate(max);
    out.extend(from_facts);
    // Stable: entries at one time keep the order they were made in.
    out.sort_by(|a, b| b.at.cmp(&a.at));
    if !full {
        out.truncate(HISTORY_SHORT);
    }
    Ok(out)
}

fn risk(card: &Card, today: &str) -> Vec<String> {
    let mut out = Vec::new();
    if card.column == Column::Shipped || card.ended.is_some() {
        return out;
    }
    if let Some(t) = &card.target_date {
        if today > t.as_str() {
            out.push(format!("past its target date {t}"));
        } else if let Some(f) = card.forecast.as_ref().filter(|f| f.p85.as_str() > t.as_str()) {
            out.push(format!("likely done {} (P85), after the target {t}", f.p85));
        }
    }
    out
}

/// Every card on the board: open ones and those shipped in the last 14 days, features before their modules.
pub fn cards(db: &dyn HubStore, now: Ts) -> Result<Vec<Card>> {
    cards_of(db, now, None)
}

/// The board's cards, or only `only` with its whole history (a single-card read: every card's column is still
/// worked out, as pauses and links read other cards', but nothing else of theirs).
fn cards_of(db: &dyn HubStore, now: Ts, only: Option<&str>) -> Result<Vec<Card>> {
    let w = World::read(db, now, only)?;
    let parts_of = |id: &str| -> Vec<(String, ItemState)> {
        w.family(id)
            .iter()
            .flat_map(|o| w.items.get(o).cloned().unwrap_or_default().into_iter().map(move |i| (o.clone(), i)))
            .collect()
    };
    // Columns before pauses, modules first, so a feature and a pause on another card read settled columns.
    let mut settled: BTreeMap<String, (Column, Ts)> = BTreeMap::new();
    let mut order: Vec<&Outcome> = w.outcomes.iter().collect();
    order.sort_by_key(|o| (w.rows.get(&o.id).is_none_or(|r| r.parent_id.is_none()), o.num));
    let mut base = BTreeMap::new();
    for o in &order {
        let fam = w.family(&o.id);
        let not_yet = unchecked(&w, &fam);
        let parts = parts_of(&o.id);
        let live: Vec<(Stage, bool)> = parts
            .iter()
            .filter_map(|(_, i)| i.stage.parse::<Stage>().ok().map(|st| (st, i)))
            .filter(|(st, _)| *st != Stage::Cancelled)
            .map(|(st, i)| (st, !not_yet.contains(&(i.person_id.clone(), i.work_id.clone()))))
            .collect();
        let mut waits = owner_waits(&w, &fam);
        waits.extend(snap_waits(&w, &fam));
        waits.sort_by_key(|x| x.since);
        let since =
            parts.iter().map(|(_, i)| i.since).chain(waits.iter().map(|x| x.since)).max().unwrap_or(o.created_at);
        settled.insert(o.id.clone(), (column(&live, !waits.is_empty()), since));
        base.insert(o.id.clone(), (live, waits, since));
    }
    let mut out = Vec::new();
    for o in order {
        if only.is_some_and(|x| x != o.id) {
            continue;
        }
        let row = w.rows.get(&o.id).cloned().unwrap_or_else(|| CardRow {
            id: o.id.clone(),
            priority: "none".into(),
            ..Default::default()
        });
        let Some((live, waits, mut since)) = base.remove(&o.id) else { continue };
        let paused = row.pause.as_ref().and_then(|p| serde_json::from_value::<Pause>(p.clone()).ok()).map(|mut p| {
            p.met_at = met(&w, &settled, &p);
            p
        });
        let pause_open = paused.as_ref().is_some_and(|p| p.met_at.is_none());
        if let Some(p) = &paused {
            since = since.max(p.met_at.unwrap_or(p.since));
        }
        let col = match o.ended.as_deref() {
            Some(CLOSED) => Column::Shipped,
            _ => column(&live, !waits.is_empty() || pause_open),
        };
        let since = match (col, o.closed_at) {
            (Column::Shipped, Some(c)) => c,
            _ => since,
        };
        let fam = w.family(&o.id);
        let facts: Vec<&Fact> = fam.iter().flat_map(|f| w.facts.get(f).into_iter().flatten()).collect();
        let parts: Vec<Part> = parts_of(&o.id)
            .into_iter()
            .filter_map(|(_, i)| {
                Some(Part {
                    stage: i.stage.parse().ok()?,
                    label: w.labels.of(Some(&i.outcome_id), &i.person_id, &i.work_id),
                    person: i.person_id,
                    work_id: i.work_id,
                    repo: i.repo,
                    since: i.since,
                })
            })
            .collect();
        let mut rollup = Rollup::default();
        for p in parts.iter().filter(|p| p.stage != Stage::Cancelled) {
            rollup.total += 1;
            match p.stage {
                Stage::Planned => rollup.planned += 1,
                Stage::Building => rollup.building += 1,
                Stage::InPr => rollup.in_pr += 1,
                Stage::Merged => rollup.merged += 1,
                Stage::OnQa => rollup.on_qa += 1,
                Stage::QaVerified => rollup.qa_verified += 1,
                Stage::InProd => rollup.in_prod += 1,
                Stage::Cancelled => {}
            }
        }
        let modules = w.modules(&o.id);
        let mut card = Card {
            parent: row.parent_id.clone(),
            title: o.title.clone(),
            description: row.description.clone(),
            priority: row.priority.clone(),
            target_date: row.target_date.clone(),
            assignee: o.assignee_id.clone(),
            repo: o.repo.clone(),
            jira_key: o.jira_key.clone(),
            jira_status: o.jira_status.clone(),
            release_notes: row.release_notes.clone(),
            column: col,
            column_since: since,
            waiting: waits,
            paused,
            rollup,
            rework: rework(&facts),
            forecast: forecast(&w, &o.id, o.assignee_id.as_deref(), &modules),
            at_risk: false,
            risk_reasons: vec![],
            prs: prs(&w, &fam, &facts),
            parts,
            history: history(db, &w, &o.id, &facts, o.closed_at.filter(|_| o.ended.is_none()), only.is_some())?,
            created_by: o.created_by.clone(),
            created_at: o.created_at,
            closed_at: o.closed_at,
            ended: o.ended.clone(),
            end_reason: o.end_reason.clone(),
            labels: w.story.labels(&o.id),
            estimate: row.estimate.clone(),
            jira_wanted: row.jira_want && o.jira_key.is_none(),
            comment_count: db.card_comment_count(&o.id)?,
            links: vec![],
            blocked_by: vec![],
            modules,
            id: o.id.clone(),
        };
        card.risk_reasons = risk(&card, &day(now));
        card.at_risk = !card.risk_reasons.is_empty();
        out.push(card);
    }
    // Links read every card's settled column: a block holds until the blocking card ships (a pause never holds a
    // shipped card back).
    let columns: BTreeMap<String, Column> = settled.iter().map(|(id, (c, _))| (id.clone(), *c)).collect();
    for c in &mut out {
        c.links = w.story.links(&c.id, &columns);
        c.blocked_by = c
            .links
            .iter()
            .filter(|l| l.kind == super::story::LinkKind::BlockedBy && !l.done)
            .map(|l| l.card.clone())
            .collect();
    }
    out.sort_by_key(|c| (c.parent.clone().unwrap_or_else(|| c.id.clone()), c.parent.is_some(), c.id.clone()));
    Ok(out)
}

pub fn board(db: &dyn HubStore, now: Ts) -> Result<HubBoard> {
    let cards = cards(db, now)?;
    let people = db.people()?.into_iter().map(|p| PersonRef { id: p.id, name: p.name }).collect();
    let mut repos: Vec<String> = cards
        .iter()
        .filter_map(|c| c.repo.clone())
        .chain(cards.iter().flat_map(|c| c.parts.iter().filter_map(|p| p.repo.clone())))
        .chain(db.reservations(None)?.into_iter().map(|r| r.repo))
        .collect();
    repos.sort();
    repos.dedup();
    let mut labels: Vec<String> = cards.iter().flat_map(|c| c.labels.clone()).collect();
    labels.sort();
    labels.dedup();
    let meta = |k: &str| -> Result<Option<String>> { Ok(db.meta(k)?.filter(|v| !v.is_empty())) };
    Ok(HubBoard {
        at: now,
        cards,
        people,
        repos,
        labels,
        jira_project: meta(META_JIRA_PROJECT)?,
        jira_site: meta(META_JIRA_SITE)?,
    })
}

/// Open owner questions, the same question from one person once (its other ids in `also`), oldest first.
pub fn owner_decisions(db: &dyn HubStore, now: Ts) -> Result<Vec<OwnerDecision>> {
    let since = now.minus(std::time::Duration::from_secs(90 * 86_400));
    let mut open: Vec<PersonDecision> = db.person_decisions(since)?.into_iter().filter(PersonDecision::open).collect();
    open.sort_by_key(|d| d.asked_at);
    let mut out: Vec<OwnerDecision> = Vec::new();
    let mut at: BTreeMap<(String, String), usize> = BTreeMap::new();
    for d in open {
        let text = d.text.clone().unwrap_or_else(|| d.decision.clone());
        let id = format!("{}:{}", d.person_id, d.decision);
        let key = (d.person_id.clone(), twin_key(&text));
        if let Some(i) = at.get(&key) {
            out[*i].also.push(id);
            continue;
        }
        let asked = d.asked_at.unwrap_or(now);
        at.insert(key, out.len());
        out.push(OwnerDecision {
            id,
            person: d.person_id,
            text,
            product: d.product,
            card: d.outcome_id,
            asked_at: asked,
            answered_at: d.answered_at,
            age_secs: now.secs_since(asked).max(0),
            also: vec![],
        });
    }
    Ok(out)
}

/// Usage per person from `since` on, from each laptop's daily snapshots.
pub fn usage_since(db: &dyn HubStore, since: Ts) -> Result<BTreeMap<String, Usage>> {
    let from = day(since);
    let mut out: BTreeMap<String, Usage> = BTreeMap::new();
    for sn in db.snapshots(SNAP_USAGE)? {
        if s(&sn.data, "day").is_none_or(|d| d < from.as_str()) {
            continue;
        }
        let u = out.entry(sn.person_id.clone()).or_default();
        u.tokens += sn.data.get("tokens").and_then(Value::as_i64).unwrap_or(0);
        u.cost_usd += sn.data.get("cost_usd").and_then(Value::as_f64).unwrap_or(0.0);
    }
    for u in out.values_mut() {
        u.cost_usd = (u.cost_usd * 100.0).round() / 100.0;
    }
    Ok(out)
}

/// Per repo, the CI of the newest head any laptop saw (the latest merge), the newest report of it on a tie: a
/// laptop that hasn't seen the latest merge never hides a red head.
pub fn ci(db: &dyn HubStore, now: Ts) -> Result<Vec<CiHealth>> {
    let head = |sn: &Snapshot| (s(&sn.data, "merged_at").and_then(|t| t.parse::<Ts>().ok()), sn.at);
    let mut by: BTreeMap<String, Snapshot> = BTreeMap::new();
    for sn in db.snapshots(SNAP_CI)? {
        if by.get(&sn.key).is_none_or(|b| head(&sn) > head(b)) {
            by.insert(sn.key.clone(), sn);
        }
    }
    Ok(by
        .into_values()
        .map(|sn| {
            let d = &sn.data;
            let running = d.get("oldest_running").filter(|v| v.is_object()).and_then(|r| {
                let since: Ts = s(r, "since")?.parse().ok()?;
                Some(Running {
                    workflow: s(r, "workflow").unwrap_or_default().into(),
                    status: s(r, "status").unwrap_or("queued").into(),
                    age_secs: now.secs_since(since).max(0),
                    since,
                })
            });
            CiHealth {
                repo: sn.key.clone(),
                branch: s(d, "branch").map(str::to_string),
                head_sha: s(d, "head_sha").map(str::to_string),
                red_on_head: d.get("red_on_head").and_then(Value::as_bool).unwrap_or(false),
                failing: serde_json::from_value(d.get("failing").cloned().unwrap_or(json!([]))).unwrap_or_default(),
                oldest_running: running,
                reported_by: sn.person_id.clone(),
                at: sn.at,
            }
        })
        .collect())
}

fn card_ref(c: &Card) -> CardRef {
    CardRef { id: c.id.clone(), title: c.title.clone(), assignee: c.assignee.clone(), column: c.column }
}

pub fn overview(db: &dyn HubStore, now: Ts) -> Result<Overview> {
    let cards = cards(db, now)?;
    let week = week_of(now);
    let mut releases: BTreeMap<String, Vec<VerifiedPart>> = BTreeMap::new();
    let mut external = Vec::new();
    let mut person = Vec::new();
    // Leaf cards first: a feature's parts and waits are its modules' too, each counted once, under its module.
    let mut leaves_first: Vec<&Card> = cards.iter().collect();
    leaves_first.sort_by_key(|c| !c.modules.is_empty());
    let mut seen_parts = BTreeSet::new();
    let mut seen_waits = Vec::new();
    for c in leaves_first {
        for p in c.parts.iter().filter(|p| p.stage == Stage::QaVerified) {
            if !seen_parts.insert((p.person.clone(), p.work_id.clone())) {
                continue;
            }
            releases.entry(p.repo.clone().unwrap_or_else(|| "(no repo)".into())).or_default().push(VerifiedPart {
                card: c.id.clone(),
                person: p.person.clone(),
                work_id: p.work_id.clone(),
                label: p.label.clone(),
                since: p.since,
                age_secs: now.secs_since(p.since).max(0),
            });
        }
        for x in &c.waiting {
            if seen_waits.contains(x) {
                continue;
            }
            seen_waits.push(x.clone());
            let row = CardWaitOn { wait: x.clone(), card: c.id.clone() };
            match x.kind.as_str() {
                "external" => external.push(row),
                "person" => person.push(row),
                _ => {}
            }
        }
    }
    let verified_not_released = releases
        .into_iter()
        .map(|(repo, mut waiting)| {
            waiting.sort_by(|a, b| b.age_secs.cmp(&a.age_secs));
            let oldest_secs = waiting.first().map(|w| w.age_secs).unwrap_or(0);
            RepoRelease { repo, waiting, oldest_secs }
        })
        .collect();
    let usage = usage_since(db, week)?;
    let total = Usage {
        tokens: usage.values().map(|u| u.tokens).sum(),
        cost_usd: (usage.values().map(|u| u.cost_usd).sum::<f64>() * 100.0).round() / 100.0,
    };
    Ok(Overview {
        at: now,
        shipped_this_week: cards
            .iter()
            .filter(|c| c.column == Column::Shipped && c.ended.is_none() && c.closed_at.is_some_and(|t| t >= week))
            .map(card_ref)
            .collect(),
        at_risk: cards
            .iter()
            .filter(|c| c.at_risk)
            .map(|c| AtRisk { card: card_ref(c), reasons: c.risk_reasons.clone() })
            .collect(),
        owner_decisions: owner_decisions(db, now)?,
        external_waits: external,
        person_waits: person,
        verified_not_released,
        ci: ci(db, now)?,
        cost_week: CostWeek {
            total,
            by_person: usage.into_iter().map(|(person, usage)| PersonUsage { person, usage }).collect(),
        },
    })
}

pub fn people(db: &dyn HubStore, now: Ts) -> Result<Vec<PersonView>> {
    let cards = cards(db, now)?;
    let decisions = owner_decisions(db, now)?;
    let usage = usage_since(db, week_of(now))?;
    let seen = db.last_seen()?;
    let sessions = db.snapshots(SNAP_PERSON)?;
    let items = db.person_items()?;
    let labels = ItemLabels::read(db, now)?;
    let fresh = now.minus(SESSIONS_FRESH);
    let shipped_since = now.minus(std::time::Duration::from_secs(SHIPPED_DAYS * 86_400));
    let mut out = Vec::new();
    for p in db.people()? {
        let mut waits: Vec<CardWait> = decisions
            .iter()
            .filter(|d| d.person == p.id)
            .map(|d| CardWait {
                wait: Wait { kind: "owner".into(), who: p.id.clone(), what: d.text.clone(), since: d.asked_at },
                card: d.card.clone(),
            })
            .collect();
        let mut leaves_first: Vec<&Card> = cards.iter().collect();
        leaves_first.sort_by_key(|c| !c.modules.is_empty());
        for c in leaves_first {
            for x in c.waiting.iter().filter(|x| x.kind == "person" && x.who == p.id) {
                if !waits.iter().any(|w| w.wait == *x) {
                    waits.push(CardWait { wait: x.clone(), card: Some(c.id.clone()) });
                }
            }
        }
        waits.sort_by_key(|w| w.wait.since);
        let mine: Vec<&Snapshot> = sessions.iter().filter(|x| x.person_id == p.id && x.at >= fresh).collect();
        let mut other: Vec<OtherWork> = items
            .iter()
            .filter(|i| i.person_id == p.id && i.outcome_id.is_none() && i.root)
            .filter_map(|i| {
                let stage: Stage = i.stage.parse().ok()?;
                let gone = stage == Stage::Cancelled || (stage == Stage::InProd && i.since < shipped_since);
                (!gone).then(|| OtherWork {
                    work_id: i.work_id.clone(),
                    label: labels.of(None, &p.id, &i.work_id),
                    title: i.title.clone().unwrap_or_default(),
                    stage,
                    since: i.since,
                    repo: i.repo.clone(),
                })
            })
            .collect();
        other.sort_by(|a, b| b.since.cmp(&a.since));
        other.truncate(OTHER_MAX);
        out.push(PersonView {
            commitments: cards
                .iter()
                .filter(|c| c.assignee.as_deref() == Some(p.id.as_str()) && c.closed_at.is_none())
                .map(|c| c.id.clone())
                .collect(),
            waits_on_them: waits,
            live_sessions: mine
                .iter()
                .map(|x| x.data.get("live_sessions").and_then(Value::as_u64).unwrap_or(0) as u32)
                .sum(),
            sessions_at: mine.iter().map(|x| x.at).max(),
            other_work: other,
            usage_week: usage.get(&p.id).cloned().unwrap_or_default(),
            last_seen: seen.get(&p.id).copied(),
            name: p.name,
            id: p.id,
        });
    }
    Ok(out)
}

// ---- writes

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CardInput {
    pub title: String,
    #[serde(default)]
    pub parent: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub priority: Option<String>,
    #[serde(default)]
    pub target_date: Option<String>,
    #[serde(default)]
    pub assignee: Option<String>,
    #[serde(default)]
    pub repo: Option<String>,
    #[serde(default)]
    pub jira_key: Option<String>,
    #[serde(default)]
    pub release_notes: Option<String>,
    /// Labels, a size, and whether the hub's Jira sync makes a story for it (a card may have none).
    #[serde(default)]
    pub labels: Option<Vec<String>>,
    #[serde(default)]
    pub estimate: Option<String>,
    #[serde(default)]
    pub jira_story: Option<bool>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PauseInput {
    pub kind: String,
    #[serde(rename = "ref")]
    pub reference: String,
    pub until: String,
}

/// A field that may be absent (unchanged), null (cleared) or set.
fn some_or_null<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> std::result::Result<Option<Option<T>>, D::Error> {
    Option::<T>::deserialize(d).map(Some)
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CardEdit {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub priority: Option<String>,
    #[serde(default, deserialize_with = "some_or_null")]
    pub target_date: Option<Option<String>>,
    #[serde(default, deserialize_with = "some_or_null")]
    pub repo: Option<Option<String>>,
    #[serde(default, deserialize_with = "some_or_null")]
    pub jira_key: Option<Option<String>>,
    /// The Jira key the editor saw (null: none, and no story asked for). A card whose key or ask changed
    /// since is refused, so an undo never undoes someone else's change.
    #[serde(default, deserialize_with = "some_or_null")]
    pub expect_jira_key: Option<Option<String>>,
    #[serde(default)]
    pub release_notes: Option<String>,
    #[serde(default, deserialize_with = "some_or_null")]
    pub pause: Option<Option<PauseInput>>,
    /// The whole new set of labels.
    #[serde(default)]
    pub labels: Option<Vec<String>>,
    #[serde(default, deserialize_with = "some_or_null")]
    pub estimate: Option<Option<String>>,
    /// Ask the hub's Jira sync for a story (true), or take the ask back (false).
    #[serde(default)]
    pub jira_story: Option<bool>,
    /// Cancel the card, with why: it leaves the board's columns and its assignee's item is cancelled.
    #[serde(default)]
    pub cancel: Option<String>,
    /// Close it as done without shipping, with why.
    #[serde(default)]
    pub close: Option<String>,
}

pub const CLOSED: &str = "closed";
pub const CANCELLED: &str = "cancelled";

/// Who besides a card's creator and assignee may close or cancel it: the hub's host (`loom hub cancel|close`).
pub const HUB_ADMIN: &str = "hub-admin";

/// Closes (done without shipping) or cancels a card by hand, with why; its modules still open end with it.
/// Only its creator, its assignee or the hub's host may, and a card that shipped or already ended stays
/// as it is.
pub fn end(db: &dyn HubStore, by: &str, id: &str, ended: &str, reason: &str, now: Ts) -> Result<Card> {
    let o = db.outcome(id)?.ok_or_else(|| Error::usage(format!("no card {id}")))?;
    if by != HUB_ADMIN && by != o.created_by && o.assignee_id.as_deref() != Some(by) {
        return Err(Error::refused(format!(
            "only {id}'s creator ({}) or its owner{} closes or cancels it",
            o.created_by,
            o.assignee_id.as_deref().map(|a| format!(" ({a})")).unwrap_or_default()
        )));
    }
    let reason = check_text("the reason", reason.trim())?;
    if reason.is_empty() {
        return Err(Error::usage(format!("say why the card is {ended}")));
    }
    if let Some(e) = &o.ended {
        return Err(Error::refused(format!("{id} is already {e}")));
    }
    if let Some(at) = o.closed_at {
        return Err(Error::refused(format!("{id} shipped ({at}); a shipped card stays shipped")));
    }
    let mut ids = vec![id.to_string()];
    for c in db.cards()?.into_iter().filter(|c| c.parent_id.as_deref() == Some(id)) {
        if db.outcome(&c.id)?.is_some_and(|m| m.ended.is_none() && m.closed_at.is_none()) {
            ids.push(c.id);
        }
    }
    for x in &ids {
        db.end_outcome(x, ended, &reason, by, now)?;
        let what = if x == id { "this card".to_string() } else { format!("this module with {id}") };
        let verb = if ended == CANCELLED { "cancelled" } else { "closed without shipping" };
        event(db, x, now, by, ended, format!("{verb} {what}: {reason}"))?;
    }
    card(db, id, now)
}

const TEXT_MAX: usize = 4_000;
const PRIORITIES: [&str; 5] = ["urgent", "high", "medium", "low", "none"];

fn check_priority(p: &str) -> Result<String> {
    PRIORITIES
        .contains(&p)
        .then(|| p.to_string())
        .ok_or_else(|| Error::usage(format!("priority is one of {}", PRIORITIES.join(", "))))
}

/// A YYYY-MM-DD date from the year 2000 on: a date picker's half-typed year ("0002") is no target.
fn check_date(d: &str) -> Result<String> {
    let ok = d.len() == 10 && format!("{d}T00:00:00Z").parse::<Ts>().is_ok();
    if !ok {
        return Err(Error::usage(format!("{d:?} is no YYYY-MM-DD date")));
    }
    if d[..4].parse::<u32>().is_ok_and(|y| y < 2000) {
        return Err(Error::usage(format!("{d:?} is before the year 2000")));
    }
    Ok(d.to_string())
}

fn check_text(what: &str, t: &str) -> Result<String> {
    if t.chars().count() > TEXT_MAX {
        return Err(Error::usage(format!("{what} is at most {TEXT_MAX} characters")));
    }
    if let Some(c) = crate::domain::mask::credential_in(t) {
        return Err(Error::refused(format!("{what} looks like it carries a credential ({c})")));
    }
    Ok(t.trim().to_string())
}

/// The Jira projects this hub links: its own (`--jira-project`) and the ones it allows by hand.
pub fn linked_projects(db: &dyn HubStore) -> Result<Vec<String>> {
    let mut allowed: Vec<String> = db.meta(META_JIRA_PROJECT)?.into_iter().filter(|p| !p.is_empty()).collect();
    for p in db.meta(META_JIRA_PROJECTS)?.unwrap_or_default().split(',') {
        let p = p.trim();
        if !p.is_empty() && !allowed.iter().any(|a| a == p) {
            allowed.push(p.to_string());
        }
    }
    Ok(allowed)
}

/// A key people link by hand belongs to the hub's Jira project or one it allows: the hub writes its
/// section into that story, so only projects its host chose. It is no other card's story either: two cards on one
/// story would each write their own title to it.
fn linkable(db: &dyn HubStore, key: &str) -> Result<()> {
    if let Some(holder) = db.jira_holder(key)? {
        let ended = db.outcome(&holder)?.and_then(|o| o.ended).map(|e| format!(", which is {e}")).unwrap_or_default();
        return Err(Error::refused(format!(
            "Jira story {key} is linked to {holder}{ended}: unlink it from {holder} first (one card per story)"
        )));
    }
    let allowed = linked_projects(db)?;
    let project = key.split_once('-').map(|(p, _)| p).unwrap_or_default();
    if allowed.iter().any(|a| a == project) {
        return Ok(());
    }
    Err(Error::refused(if allowed.is_empty() {
        format!("{key} can't be linked: this hub links no Jira project (its host starts it with --jira-project)")
    } else {
        format!("{key} is in Jira project {project}, which this hub doesn't link; it links {}", allowed.join(", "))
    }))
}

fn check_jira(k: &str) -> Result<String> {
    let ok = k.split_once('-').is_some_and(|(p, n)| {
        !p.is_empty()
            && p.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
            && !n.is_empty()
            && n.chars().all(|c| c.is_ascii_digit())
    });
    ok.then(|| k.to_string()).ok_or_else(|| Error::usage(format!("{k:?} is no Jira key such as ABC-12")))
}

fn event(db: &dyn HubStore, card: &str, at: Ts, by: &str, kind: &str, text: String) -> Result<()> {
    db.add_card_event(&CardEvent { card_id: card.into(), at, by: Some(by.into()), kind: kind.into(), text })
}

fn check_title(t: &str) -> Result<String> {
    let t = t.trim();
    if t.is_empty() || t.chars().count() > 300 {
        return Err(Error::usage("a card needs a title of up to 300 characters"));
    }
    check_text("the title", t)
}

/// A repo as `name` or `owner/name`: letters, digits, `-`, `_` and `.`, up to 100 characters; empty is none.
fn check_repo(r: Option<&str>) -> Result<Option<String>> {
    let Some(r) = r.map(str::trim).filter(|r| !r.is_empty()) else { return Ok(None) };
    let part = |p: &str| {
        !p.is_empty() && !p.starts_with('.') && p.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
    };
    let ok = r.len() <= 100 && r.split('/').count() <= 2 && r.split('/').all(part);
    ok.then(|| Some(r.to_string())).ok_or_else(|| Error::usage(format!("{:?} is no repo such as app or acme/app", cut(r))))
}

fn cut(s: &str) -> String {
    s.chars().take(100).collect()
}

/// A card's fields, every one checked before anything is written.
struct NewCard {
    title: String,
    repo: Option<String>,
    assignee: Option<String>,
    jira: Option<String>,
    labels: Vec<String>,
    row: CardRow,
}

/// The Jira project the hub's sync keeps stories in; asking for a story needs one.
fn jira_project(db: &dyn HubStore) -> Result<String> {
    db.meta(META_JIRA_PROJECT)?.filter(|p| !p.is_empty()).ok_or_else(|| {
        Error::usage("this hub keeps no Jira project: start it with --jira-project to make Jira stories")
    })
}

fn check_card(db: &dyn HubStore, input: CardInput) -> Result<NewCard> {
    let parent_id = match input.parent.as_deref().filter(|p| !p.is_empty()) {
        None => None,
        Some(p) => {
            let parent = db.card(p)?;
            if db.outcome(p)?.is_none() {
                return Err(Error::usage(format!("no card {p}")));
            }
            if parent.is_some_and(|r| r.parent_id.is_some()) {
                return Err(Error::usage(format!("{p} is a module: a module has no modules of its own")));
            }
            Some(p.to_string())
        }
    };
    if let Some(a) = &input.assignee
        && db.person(a)?.is_none()
    {
        return Err(Error::usage(format!("no person {a} on this hub")));
    }
    let jira = input.jira_key.as_deref().filter(|k| !k.is_empty()).map(check_jira).transpose()?;
    if let Some(k) = &jira {
        linkable(db, k)?;
    }
    // A card with its key given has its story already.
    let jira_want = input.jira_story == Some(true) && jira.is_none();
    if jira_want {
        jira_project(db)?;
    }
    Ok(NewCard {
        title: check_title(&input.title)?,
        repo: check_repo(input.repo.as_deref())?,
        jira,
        labels: super::story::check_labels(input.labels.as_deref().unwrap_or_default())?,
        assignee: input.assignee,
        row: CardRow {
            estimate: input.estimate.as_deref().filter(|e| !e.trim().is_empty()).map(super::story::check_estimate).transpose()?,
            jira_want,
            jira_made: false,
            jira_note: None,
            jira_tries: 0,
            jira_retry_at: None,
            id: String::new(),
            parent_id,
            description: check_text("the description", input.description.as_deref().unwrap_or(""))?,
            priority: check_priority(input.priority.as_deref().unwrap_or("none"))?,
            target_date: input.target_date.as_deref().filter(|d| !d.is_empty()).map(check_date).transpose()?,
            release_notes: check_text("the release notes", input.release_notes.as_deref().unwrap_or(""))?,
            pause: None,
        },
    })
}

/// Writes checked cards, each with its outcome (which lands on its assignee's laptop as an item), fields, labels and
/// history, and `also` (a split's own line on its feature) in one transaction: all of it or none. The ids written.
fn insert_cards(
    db: &dyn HubStore,
    prefix: &str,
    by: &str,
    cards: Vec<NewCard>,
    now: Ts,
    also: impl FnOnce(&[String]) -> Vec<CardEvent>,
) -> Result<Vec<String>> {
    let new = cards
        .iter()
        .map(|c| super::NewOutcome {
            title: c.title.clone(),
            repo: c.repo.clone(),
            assignee: c.assignee.clone(),
            jira_key: c.jira.clone(),
        })
        .collect();
    let outcomes = super::draft_outcomes(db, prefix, by, new, now)?;
    let ids: Vec<String> = outcomes.iter().map(|o| o.id.clone()).collect();
    let line = |card: &str, kind: &str, text: String| CardEvent { card_id: card.into(), at: now, by: Some(by.into()), kind: kind.into(), text };
    let rows: Vec<NewCardRows> = outcomes
        .into_iter()
        .zip(cards)
        .map(|(outcome, c)| {
            let to = outcome.assignee_id.as_deref().map(|a| format!(" and assigned it to {a}")).unwrap_or_default();
            let mut events = vec![line(&outcome.id, "created", format!("created this card{to}"))];
            if let Some(k) = &c.jira {
                events.push(line(&outcome.id, "jira", format!("linked Jira story {k}")));
            }
            if c.row.jira_want {
                events.push(line(&outcome.id, "jira", "asked for a Jira story".into()));
            }
            NewCardRows { row: CardRow { id: outcome.id.clone(), ..c.row }, labels: c.labels, events, outcome }
        })
        .collect();
    db.insert_cards(&rows, &also(&ids))?;
    Ok(ids)
}

/// A new card: an outcome (which lands on its assignee's laptop as an item) with the hub's fields.
pub fn create(db: &dyn HubStore, prefix: &str, by: &str, input: CardInput, now: Ts) -> Result<Card> {
    let c = check_card(db, input)?;
    let id = insert_cards(db, prefix, by, vec![c], now, |_| Vec::new())?.remove(0);
    card(db, &id, now)
}

/// Modules of a feature, each a card of its own under it (repo and priority from the feature unless given). Every
/// module is checked before any is written: one bad module makes none.
/// With `jira_stories`, the hub's Jira sync makes one story per module (each names its feature and its own card).
pub fn split(
    db: &dyn HubStore,
    prefix: &str,
    by: &str,
    id: &str,
    modules: Vec<CardInput>,
    jira_stories: bool,
    now: Ts,
) -> Result<Vec<Card>> {
    let parent = db.outcome(id)?.ok_or_else(|| Error::usage(format!("no card {id}")))?;
    let prow = db.card(id)?.unwrap_or_default();
    if prow.parent_id.is_some() {
        return Err(Error::usage(format!("{id} is a module: split its feature instead")));
    }
    if modules.is_empty() || modules.len() > 50 {
        return Err(Error::usage("a split names 1 to 50 modules"));
    }
    let mut keys = std::collections::BTreeSet::new();
    for (n, m) in modules.iter().enumerate() {
        if let Some(k) = m.jira_key.as_deref().filter(|k| !k.is_empty())
            && !keys.insert(k)
        {
            return Err(Error::usage(format!("module {}: Jira story {k} is named by another module; one card per story", n + 1)));
        }
    }
    let mut checked = Vec::new();
    for (n, mut m) in modules.into_iter().enumerate() {
        m.parent = Some(id.to_string());
        m.repo = m.repo.or_else(|| parent.repo.clone());
        if m.priority.is_none() && !prow.priority.is_empty() {
            m.priority = Some(prow.priority.clone());
        }
        if jira_stories {
            m.jira_story = Some(true);
        }
        let c = check_card(db, m).map_err(|e| Error { message: format!("module {}: {}", n + 1, e.message), ..e })?;
        checked.push(c);
    }
    let jira = match (jira_stories, checked.len()) {
        (false, _) => "",
        (true, 1) => ", with a Jira story",
        (true, _) => ", each with a Jira story",
    };
    let ids = insert_cards(db, prefix, by, checked, now, |ids| {
        let list = match ids.split_last() {
            Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
            _ => ids.join(""),
        };
        let text = format!("split into {list}{jira}");
        vec![CardEvent { card_id: id.into(), at: now, by: Some(by.into()), kind: "split".into(), text }]
    })?;
    let mut all: BTreeMap<String, Card> = cards(db, now)?.into_iter().map(|c| (c.id.clone(), c)).collect();
    ids.iter()
        .map(|i| all.remove(i).ok_or_else(|| Error::usage(format!("no card {i} on the board"))))
        .collect()
}

pub fn assign(db: &dyn HubStore, by: &str, id: &str, assignee: Option<String>, now: Ts) -> Result<Card> {
    let before = db.outcome(id)?.ok_or_else(|| Error::usage(format!("no card {id}")))?.assignee_id;
    let o = super::assign_outcome(db, id, assignee, now)?;
    if o.assignee_id != before {
        let text = o.assignee_id.as_deref().map(|a| format!("assigned to {a}")).unwrap_or_else(|| "unassigned".into());
        event(db, id, now, by, "assigned", text)?;
    }
    card(db, id, now)
}

fn pause_of(db: &dyn HubStore, id: &str, by: &str, p: PauseInput, now: Ts) -> Result<Pause> {
    let r = p.reference.trim().to_string();
    let text = match (p.kind.as_str(), p.until.as_str()) {
        ("release", "released") if !r.is_empty() && r.len() <= 100 => format!("the next prod release of {r}"),
        ("decision", "answered") => {
            let ok = r.split_once(':').is_some_and(|(who, d)| !who.is_empty() && d.starts_with("D-"));
            if !ok {
                return Err(Error::usage("a decision pause names <person>:<D-n>"));
            }
            format!("{r} answered")
        }
        ("card", "merged" | "verified" | "shipped") => {
            if r == id || db.outcome(&r)?.is_none() {
                return Err(Error::usage(format!("{r} is not another card")));
            }
            format!("{r} {}", p.until)
        }
        _ => {
            return Err(Error::usage(
                "a pause waits for a release (until released), a decision (until answered) or a card (until merged, \
                 verified or shipped)",
            ));
        }
    };
    Ok(Pause { kind: p.kind, reference: r, until: p.until, text, since: now, by: by.into(), met_at: None })
}

/// Changes a card's fields. Each change that changes something is one line of its history, saying what changed.
/// A Jira key is linked, changed or cleared by hand here (the sync then moves its status); asking for a story
/// leaves the making to the sync.
pub fn edit(db: &dyn HubStore, by: &str, id: &str, e: CardEdit, now: Ts) -> Result<Card> {
    match (&e.cancel, &e.close) {
        (Some(_), Some(_)) => return Err(Error::usage("a card is cancelled or closed, not both")),
        (Some(r), None) => return end(db, by, id, CANCELLED, r, now),
        (None, Some(r)) => return end(db, by, id, CLOSED, r, now),
        (None, None) => {}
    }
    let o = db.outcome(id)?.ok_or_else(|| Error::usage(format!("no card {id}")))?;
    let mut row =
        db.card(id)?.unwrap_or_else(|| CardRow { id: id.into(), priority: "none".into(), ..Default::default() });
    let before = row.clone();
    if let Some(seen) = &e.expect_jira_key
        && (o.jira_key != *seen || (seen.is_none() && row.jira_want))
    {
        return Err(Error::refused("the card changed meanwhile: its Jira story is not what you saw"));
    }
    // Every field is checked before anything is written.
    let title = e.title.as_deref().map(check_title).transpose()?;
    let repo = e.repo.as_ref().map(|r| check_repo(r.as_deref())).transpose()?;
    if let Some(d) = &e.description {
        row.description = check_text("the description", d)?;
    }
    if let Some(p) = &e.priority {
        row.priority = check_priority(p)?;
    }
    if let Some(t) = &e.target_date {
        row.target_date = t.as_deref().filter(|d| !d.is_empty()).map(check_date).transpose()?;
    }
    if let Some(n) = &e.release_notes {
        row.release_notes = check_text("the release notes", n)?;
    }
    if let Some(x) = &e.estimate {
        row.estimate = x.as_deref().filter(|x| !x.trim().is_empty()).map(super::story::check_estimate).transpose()?;
    }
    let labels = e.labels.as_deref().map(super::story::check_labels).transpose()?;
    let key = e.jira_key.as_ref().map(|k| k.as_deref().filter(|k| !k.is_empty()).map(check_jira).transpose()).transpose()?;
    if let Some(Some(k)) = &key
        && o.jira_key.as_deref() != Some(k.as_str())
    {
        linkable(db, k)?;
    }
    if e.jira_story == Some(true) && o.jira_key.is_none() && key.as_ref().is_none_or(Option::is_none) {
        jira_project(db)?;
    }
    let pause = match e.pause {
        Some(Some(p)) => Some(Some(pause_of(db, id, by, p, now)?)),
        Some(None) => Some(None),
        None => None,
    };

    // The key is written first: it is the one write the database can still refuse (another card took the story).
    let new_key = key.filter(|k| *k != o.jira_key);
    if let Some(k) = &new_key {
        db.set_jira_key(id, k.as_deref())?;
    }

    let mut lines: Vec<(&str, String)> = Vec::new();
    let new_title = title.filter(|t| *t != o.title);
    let new_repo = repo.filter(|r| *r != o.repo);
    if new_title.is_some() || new_repo.is_some() {
        db.edit_outcome(id, new_title.as_deref().unwrap_or(&o.title), new_repo.clone().unwrap_or(o.repo.clone()).as_deref())?;
    }
    if let Some(t) = &new_title {
        lines.push(("edited", format!("renamed it from \u{201c}{}\u{201d} to \u{201c}{t}\u{201d}", o.title)));
    }
    if let Some(r) = &new_repo {
        lines.push(("edited", r.as_deref().map(|r| format!("set the repo to {r}")).unwrap_or_else(|| "cleared the repo".into())));
    }
    if row.description != before.description {
        lines.push(("edited", if row.description.is_empty() { "cleared the description".into() } else { "edited the description".into() }));
    }
    if row.priority != before.priority {
        lines.push(("edited", format!("changed the priority from {} to {}", before.priority, row.priority)));
    }
    if row.target_date != before.target_date {
        let t = row.target_date.as_deref().map(|d| format!("set the target date to {d}"));
        lines.push(("edited", t.unwrap_or_else(|| "cleared the target date".into())));
    }
    if row.release_notes != before.release_notes {
        lines.push(("edited", "edited the release notes".into()));
    }
    if row.estimate != before.estimate {
        let t = row.estimate.as_deref().map(|x| format!("set the size to {}", x.to_uppercase()));
        lines.push(("estimate", t.unwrap_or_else(|| "cleared the size".into())));
    }
    if let Some(new) = &labels {
        let old: Vec<String> = db.card_labels(id)?;
        let added: Vec<&String> = new.iter().filter(|l| !old.contains(l)).collect();
        let removed: Vec<&String> = old.iter().filter(|l| !new.contains(l)).collect();
        if !added.is_empty() || !removed.is_empty() {
            db.set_card_labels(id, new)?;
            let list = |v: &[&String]| v.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ");
            let mut parts = Vec::new();
            if !added.is_empty() {
                parts.push(format!("added the label{} {}", if added.len() == 1 { "" } else { "s" }, list(&added)));
            }
            if !removed.is_empty() {
                parts.push(format!("removed the label{} {}", if removed.len() == 1 { "" } else { "s" }, list(&removed)));
            }
            lines.push(("labels", parts.join("; ")));
        }
    }
    // Jira: a key by hand replaces any ask; a changed or cleared key forgets what the hub wrote to the old story.
    let (mut want, mut made, mut note) = (before.jira_want, before.jira_made, before.jira_note.clone());
    if let Some(k) = new_key {
        (want, made, note) = (false, false, None);
        lines.push((
            "jira",
            match (&o.jira_key, &k) {
                (None, Some(n)) => format!("linked Jira story {n}"),
                (Some(old), Some(n)) => format!("changed Jira story {old} to {n}"),
                (Some(old), None) => format!("unlinked Jira story {old}"),
                (None, None) => unreachable!("k differs from the old key"),
            },
        ));
    }
    let has_key = db.outcome(id)?.and_then(|x| x.jira_key).is_some();
    match e.jira_story {
        Some(true) if !has_key && !want => {
            want = true;
            lines.push(("jira", "asked for a Jira story".into()));
        }
        Some(false) if want => {
            want = false;
            lines.push(("jira", "took back the ask for a Jira story".into()));
        }
        _ => {}
    }
    if (want, made, &note) != (before.jira_want, before.jira_made, &before.jira_note) {
        db.set_card_jira(id, want, made, note.as_deref())?;
    }
    match pause {
        Some(Some(p)) => {
            lines.push(("paused", format!("paused until {}", p.text)));
            row.pause = Some(serde_json::to_value(&p)?);
        }
        Some(None) if row.pause.is_some() => {
            lines.push(("resumed", "resumed".to_string()));
            row.pause = None;
        }
        _ => {}
    }
    db.put_card(&row)?;
    for (k, t) in lines {
        event(db, id, now, by, k, t)?;
    }
    card(db, id, now)
}

/// One card as the board shows it (its newest history lines), read on its own.
pub fn card(db: &dyn HubStore, id: &str, now: Ts) -> Result<Card> {
    let (mut c, _) = card_with_history(db, id, now)?;
    c.history.truncate(HISTORY_SHORT);
    Ok(c)
}

/// One card and its whole history, newest first.
pub fn card_with_history(db: &dyn HubStore, id: &str, now: Ts) -> Result<(Card, Vec<HistoryEntry>)> {
    let c = cards_of(db, now, Some(id))?.into_iter().next().ok_or_else(|| Error::usage(format!("no card {id} on the board")))?;
    let history = c.history.clone();
    Ok((c, history))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_column_follows_a_fixed_precedence() {
        use Stage::*;
        assert_eq!(column(&[], false), Column::Shaping);
        assert_eq!(column(&[], true), Column::Waiting);
        assert_eq!(column(&[(Planned, true)], false), Column::Building);
        assert_eq!(column(&[(Building, true), (InPr, true)], true), Column::Waiting);
        assert_eq!(column(&[(Merged, true), (OnQa, true)], true), Column::OnQa, "merged work is on QA whatever waits");
        assert_eq!(column(&[(QaVerified, true), (InProd, true)], false), Column::Verified);
        assert_eq!(column(&[(InProd, false), (InProd, true)], false), Column::Verified, "prod checks not passing");
        assert_eq!(column(&[(InProd, true), (InProd, true)], true), Column::Shipped);
        assert_eq!(column(&[(InProd, true), (Building, true)], false), Column::Building);
    }

    /// S28: a snapshot's label is an item id of the envelope's shape (an ASCII letter-or-digit key, `-`, digits) and
    /// at most 64 characters; anything else is left out, so it never reaches a page or the daily report.
    #[test]
    fn only_a_label_of_an_item_ids_shape_is_read() {
        let long = format!("{}-1", "K".repeat(63));
        let data = serde_json::json!({"labels": {
            "ITEM-1": "OPS-1",
            "ITEM-2": "<img src=x>-2",
            "ITEM-3": "ÖPS-3",
            "ITEM-4": long,
            "ITEM-5": "OPS-5x",
            "<b>-6": "OPS-6",
        }});
        let read: Vec<(String, String)> = labels_in(&data).collect();
        assert_eq!(read, vec![("ITEM-1".to_string(), "OPS-1".to_string())]);
    }

    #[test]
    fn the_same_question_twice_has_one_key() {
        assert_eq!(twin_key("Send the reminder by SMS too?"), twin_key("send the  reminder by sms too"));
        assert_ne!(twin_key("Ship it?"), twin_key("Hold it?"));
    }
}
