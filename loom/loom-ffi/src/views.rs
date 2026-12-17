//! CER-850: what the redesigned desktop pages read beside the core's own answers. Today gets its ask cards in full,
//! why a window shows no decisions, in-flight work grouped by what it waits on with a per-person limit, and the
//! day's moves; board rows get the ask that waits on them and the health of the session on them; an item gets one
//! timeline of facts, edits and stage changes with their causes. Both desktop apps read these, so the grouping and
//! the words live here once.

use std::collections::{BTreeMap, BTreeSet};

use loom::cli::app::App;
use loom::clock::Ts;
use loom::contract::{AgentLinkArgs, HistoryEntry};
use loom::domain::event::ty;
use loom::domain::model::{DecisionKind, DecisionState, Event, LimitStatus, Stage};
use loom::domain::ops::feed::{FeedFilter, FeedLine};
use loom::domain::ops::{self, Ctx, today_board};
use loom::error::Result;
use loom::store::{DecisionQuery, EventQuery, Reader, RunQuery};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Building plus In review a person carries before Today warns: three to four parallel threads is what people hold.
pub(crate) const FLIGHT_LIMIT: usize = 4;
/// Days merged work may wait for a release before Today nudges.
pub(crate) const SHIP_DAYS: u32 = 2;
/// A live session silent this long reads as quiet.
const QUIET_MINUTES: i64 = 10;
/// One silent this long is no longer live.
const GONE_MINUTES: i64 = 24 * 60;
/// Moved today shows at most this many lines.
const MOVED_SHOWN: usize = 12;
/// An item's timeline reads this many of its newest feed lines.
const TIMELINE_LINES: usize = 200;
const MINUTE_MS: i64 = 60_000;
const DAY_MS: i64 = 86_400_000;

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TodayArgs {
    /// Building plus In review per person before the warning; 4 when left out.
    #[serde(default)]
    pub flight_limit: Option<usize>,
    /// Days merged work waits before the ship nudge; 2 when left out.
    #[serde(default)]
    pub ship_days: Option<u32>,
}

/// The session on an item and how it is doing: working, quiet for a while, or waiting on the owner.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct Health {
    pub session: String,
    pub state: &'static str,
    pub minutes: i64,
}

/// What the board marks on each item: the open ask on it (owner only) and the live session on it.
pub(crate) struct Marks {
    asks: BTreeMap<String, &'static str>,
    health: BTreeMap<String, Health>,
}

impl Marks {
    pub(crate) fn read(r: &dyn Reader, ctx: &Ctx, owner: bool) -> Result<Self> {
        let mut asks = BTreeMap::new();
        let mut waiting = BTreeMap::new();
        if owner {
            let open = r.decisions(&DecisionQuery { states: vec![DecisionState::Open], ..Default::default() })?;
            for decision in open {
                if let Some(session) = &decision.asked_by_session {
                    waiting.insert(session.clone(), ());
                }
                if let Some(work) = decision.work_id {
                    let kind = ask_kind(decision.kind, decision.gate_for.map(|g| g.to_string()).as_deref());
                    asks.entry(work).or_insert(kind);
                }
            }
        }
        let mut health = BTreeMap::new();
        let runs = r.runs(&RunQuery { states: ops::live_states(), newest_first: true, ..Default::default() })?;
        for run in runs {
            let (Some(work), Some(session_id)) = (run.work_id, run.session_id) else { continue };
            if health.contains_key(&work) {
                continue;
            }
            let Some(session) = r.session(&session_id)? else { continue };
            let minutes = (ctx.now.unix_ms() - run.last_seen_at.unix_ms()).max(0) / MINUTE_MS;
            let Some(state) = session_state(waiting.contains_key(&session_id), minutes) else { continue };
            health.insert(work, Health { session: ops::msg::session_label(&session), state, minutes });
        }
        Ok(Self { asks, health })
    }

    /// Adds `ask` and `health` to one serialized row.
    fn mark(&self, row: &mut Value) {
        let Some(id) = row.get("id").and_then(Value::as_str).map(str::to_owned) else { return };
        if let Some(kind) = self.asks.get(&id) {
            row["ask"] = json!(kind);
        }
        if let Some(health) = self.health.get(&id) {
            row["health"] = json!(health);
        }
    }

    fn mark_all(&self, rows: &mut Value) {
        for row in rows.as_array_mut().into_iter().flatten() {
            self.mark(row);
        }
    }
}

/// An ask as the owner names it on a card.
/// How a session is doing, or nothing once it has been silent for a day: its program is gone, whatever its run says.
fn session_state(waits: bool, minutes: i64) -> Option<&'static str> {
    match minutes {
        _ if waits => Some("waits"),
        ..QUIET_MINUTES => Some("working"),
        QUIET_MINUTES..GONE_MINUTES => Some("quiet"),
        _ => None,
    }
}

fn ask_kind(kind: DecisionKind, gate: Option<&str>) -> &'static str {
    match (gate, kind) {
        (Some("merge"), _) => "merge_gate",
        (Some(_), _) => "gate",
        (None, DecisionKind::Review) => "review",
        (None, DecisionKind::Approval) => "approval",
        _ => "decision",
    }
}

/// `today.get`: the core's Today with the ask cards in full, why decisions are hidden, in-flight work grouped and
/// checked against the limit, and what moved today.
pub(crate) fn today(app: &mut App, args: TodayArgs) -> Result<Value> {
    let limit = args.flight_limit.unwrap_or(FLIGHT_LIMIT).max(1);
    let ship_days = args.ship_days.unwrap_or(SHIP_DAYS).max(1);
    let (in_agent, agent_session) = (app.caller.in_agent, app.caller.agent_session.clone());
    app.read(|r, ctx| {
        let board = today_board::read(r, ctx)?;
        let owner = board.owner;
        let marks = Marks::read(r, ctx, owner)?;
        let mut view = serde_json::to_value(&board)?;
        for list in ["blocked", "today", "in_progress", "done_today"] {
            marks.mark_all(&mut view[list]);
        }
        let cards: Vec<_> = board.decisions.iter().map(|d| ops::cockpit::card(r, ctx, &d.row)).collect::<Result<_>>()?;
        view["cards"] = serde_json::to_value(cards)?;
        view["hidden"] = if owner { Value::Null } else { hidden(r, ctx, in_agent, agent_session.as_deref())? };
        let groups = in_flight(&view["in_progress"]);
        view["flight"] = flight(&groups, ctx.cfg.me.id.trim(), ctx.now.unix_ms(), limit, ship_days);
        view["in_flight"] = json!(groups);
        view["moved_today"] = json!(moved_today(r, ctx)?);
        view["me"] = json!({"id": ctx.cfg.me.id, "name": ctx.cfg.me.name.clone().unwrap_or_else(|| ctx.cfg.me.id.clone())});
        Ok(view)
    })
}

/// Why this window shows no decisions: an agent session opened it, or loom here has no owner set (or another one).
fn hidden(r: &dyn Reader, ctx: &Ctx, in_agent: bool, agent_session: Option<&str>) -> Result<Value> {
    if in_agent || !ctx.is_human() {
        let named = match ctx.session_id.as_deref().or(agent_session) {
            Some(id) => r.session(id)?.map(|s| ops::msg::session_label(&s)),
            None => None,
        };
        return Ok(json!({"reason": "agent_session", "session": named}));
    }
    if ctx.cfg.me.id.trim().is_empty() {
        return Ok(json!({"reason": "no_owner"}));
    }
    Ok(json!({"reason": "not_owner", "me": ctx.cfg.me.id, "you": ctx.actor.id}))
}

/// In-flight rows by what they wait on: a run (building), a review (in review) or a release (merged, on QA or
/// verified, all waiting to ship).
#[derive(Debug, Default, Serialize)]
struct Groups {
    building: Vec<Value>,
    in_review: Vec<Value>,
    merged: Vec<Value>,
}

fn in_flight(rows: &Value) -> Groups {
    let mut groups = Groups::default();
    for row in rows.as_array().into_iter().flatten() {
        let stage = row.get("stage").and_then(Value::as_str).unwrap_or("planned");
        match stage {
            "in_pr" => groups.in_review.push(row.clone()),
            "merged" | "on_qa" | "qa_verified" => groups.merged.push(row.clone()),
            _ => groups.building.push(row.clone()),
        }
    }
    groups
}

/// The per-person limit (Building plus In review) and the nudge for merged work waiting more than `ship_days`.
fn flight(groups: &Groups, me: &str, now_ms: i64, limit: usize, ship_days: u32) -> Value {
    let mut load: BTreeMap<String, usize> = BTreeMap::new();
    for row in groups.building.iter().chain(&groups.in_review) {
        let person = row.get("accountable_id").and_then(Value::as_str).filter(|p| !p.is_empty()).unwrap_or(me);
        *load.entry(person.to_owned()).or_default() += 1;
    }
    let mut warnings = Vec::new();
    let mut over: Vec<(&String, &usize)> = load.iter().filter(|(_, n)| **n > limit).collect();
    over.sort_by_key(|(person, n)| (person.as_str() != me, std::cmp::Reverse(**n)));
    for (person, n) in over {
        let title = if person == me || person.is_empty() {
            format!("You have {n} in Building and In review; your limit is {limit}")
        } else {
            format!("{person} has {n} in Building and In review; the limit is {limit}")
        };
        warnings.push(json!({"kind": "over_limit", "person": person, "count": n, "title": title,
            "detail": "Finish or hand off one before starting another. Merged work doesn't count."}));
    }
    let cutoff = now_ms - i64::from(ship_days) * DAY_MS;
    let waiting = groups
        .merged
        .iter()
        .filter(|row| since(row).is_some_and(|at| at < cutoff))
        .count();
    if waiting > 0 {
        let items = if waiting == 1 { "1 merged item has".to_owned() } else { format!("{waiting} merged items have") };
        warnings.push(json!({"kind": "waiting_to_ship", "count": waiting,
            "title": format!("{items} waited more than {ship_days} {} to ship", if ship_days == 1 { "day" } else { "days" }),
            "detail": "A release to QA or prod moves them on."}));
    }
    json!({"limit": limit, "ship_days": ship_days, "load": load, "warnings": warnings})
}

/// When a row reached its stage, in unix milliseconds.
fn since(row: &Value) -> Option<i64> {
    let at = row.get("stage_since").or_else(|| row.get("state_since")).and_then(Value::as_str)?;
    at.parse::<Ts>().ok().map(Ts::unix_ms)
}

/// One line of Moved today: an item reached a stage, or its CI failed.
#[derive(Debug, PartialEq, Serialize)]
struct Moved {
    at: Ts,
    work: String,
    title: String,
    /// ok, merged, bad, stage or plain: the mark beside the line.
    tone: &'static str,
    what: String,
    detail: Option<String>,
}

fn moved_today(r: &dyn Reader, ctx: &Ctx) -> Result<Vec<Moved>> {
    let start = day_start(ctx);
    let mut moved = Vec::new();
    for kind in ["stage", "ci"] {
        let filter = FeedFilter { kind: Some(kind.into()), limit: Some(200), ..Default::default() };
        for line in ops::feed::lines(r, ctx, &filter)? {
            if line.at.unix_ms() < start.unix_ms() {
                continue;
            }
            if let Some(entry) = moved_line(&line) {
                moved.push(entry);
            }
        }
    }
    Ok(latest_moves(moved))
}

/// The newest move of each item, newest first.
fn latest_moves(mut moved: Vec<Moved>) -> Vec<Moved> {
    moved.sort_by(|a, b| b.at.cmp(&a.at));
    let mut seen = BTreeSet::new();
    moved.retain(|line| seen.insert(line.work.clone()));
    moved.truncate(MOVED_SHOWN);
    moved
}

fn moved_line(line: &FeedLine) -> Option<Moved> {
    let work = line.works.first()?;
    let (tone, what) = match (line.kind.as_str(), line.verb.as_str()) {
        ("ci", "passed") => return None,
        ("ci", _) => ("bad", "CI failed".to_owned()),
        ("stage", to) => stage_move(to),
        _ => return None,
    };
    let detail = match &line.pr {
        Some(pr) => Some(format!("PR #{} · {}", pr.number, line.who)),
        None => Some(line.who.clone()).filter(|who| !who.is_empty()),
    };
    Some(Moved { at: line.at, work: work.id.clone(), title: work.title.clone(), tone, what, detail })
}

/// A stage an item reached, as Moved today says it.
fn stage_move(to: &str) -> (&'static str, String) {
    match to {
        "building" => ("stage", "Building started".into()),
        "in_pr" => ("stage", "PR opened".into()),
        "merged" => ("merged", "Merged".into()),
        "on_qa" => ("ok", "Reached QA".into()),
        "qa_verified" => ("ok", "Verified on QA".into()),
        "in_prod" => ("ok", "Shipped to prod".into()),
        "cancelled" => ("plain", "Cancelled".into()),
        other => ("plain", format!("Moved to {}", other.replace('_', " "))),
    }
}

/// The start of today, as Today counts it: `[today] utc_offset_minutes` when set, else this computer's midnight.
fn day_start(ctx: &Ctx) -> Ts {
    let now = ctx.now.unix_ms();
    let offset = ctx.cfg.today.utc_offset_minutes.unwrap_or_else(|| loom::sys::local_offset_minutes(now.div_euclid(1000)));
    let east = i64::from(offset) * MINUTE_MS;
    Ts::from_unix_ms((now + east).div_euclid(DAY_MS) * DAY_MS - east)
}

/// `agent.list`: the agent board's rows with their asks and session health, the live sessions with theirs, and the
/// builder slots in use.
pub(crate) fn agent_board(app: &mut App, done: bool) -> Result<Value> {
    app.read(|r, ctx| {
        let owner = ctx.is_human() && ctx.actor.id == ctx.cfg.me.id;
        let marks = Marks::read(r, ctx, owner)?;
        let mut items = serde_json::to_value(today_board::agent_board(r, done)?)?;
        marks.mark_all(&mut items);
        for row in items.as_array_mut().into_iter().flatten() {
            if let Some(id) = row.get("id").and_then(Value::as_str)
                && let Some(shared) = today_board::linked_id(r, id)?
            {
                row["shared_id"] = json!(shared.to_string());
            }
        }
        let builders = ops::capacity::compute(r, ctx)?
            .limits
            .into_iter()
            .find(|limit| limit.name == "builders")
            .map(|limit| json!({"load": limit.load, "limit": limit.limit, "full": limit.status == LimitStatus::Full}));
        Ok(json!({"items": items, "sessions": sessions(r, ctx, owner)?, "builders": builders}))
    })
}

/// One live session for the strip on Agents.
#[derive(Debug, Serialize)]
struct LiveSession {
    id: String,
    name: String,
    state: &'static str,
    minutes: i64,
    work: Option<Value>,
}

fn sessions(r: &dyn Reader, ctx: &Ctx, owner: bool) -> Result<Vec<LiveSession>> {
    let waiting: Vec<String> = if owner {
        r.decisions(&DecisionQuery { states: vec![DecisionState::Open], ..Default::default() })?
            .into_iter()
            .filter_map(|d| d.asked_by_session)
            .collect()
    } else {
        vec![]
    };
    let mut by_session: BTreeMap<String, (Ts, Option<String>)> = BTreeMap::new();
    for run in r.runs(&RunQuery { states: ops::live_states(), newest_first: true, ..Default::default() })? {
        let Some(session) = run.session_id else { continue };
        let entry = by_session.entry(session).or_insert((run.last_seen_at, None));
        if run.last_seen_at > entry.0 {
            entry.0 = run.last_seen_at;
        }
        if entry.1.is_none() {
            entry.1 = run.work_id;
        }
    }
    let mut out = Vec::new();
    for (id, (seen, work)) in by_session {
        let Some(session) = r.session(&id)? else { continue };
        let minutes = (ctx.now.unix_ms() - seen.unix_ms()).max(0) / MINUTE_MS;
        let Some(state) = session_state(waiting.contains(&id), minutes) else { continue };
        let work = match work {
            Some(w) => r.work(&w)?.map(|w| json!({"id": w.id, "title": w.title, "stage": w.stage})),
            None => None,
        };
        out.push(LiveSession { name: ops::msg::session_label(&session), id, state, minutes, work });
    }
    let rank = |s: &LiveSession| match s.state {
        "waits" => 0,
        "quiet" => 1,
        _ => 2,
    };
    out.sort_by(|a, b| rank(a).cmp(&rank(b)).then(a.name.cmp(&b.name)));
    Ok(out)
}

/// `shared.list`: the cached shared cards, each with the ask waiting on this laptop's items that carry it out and
/// the health of the session on them.
pub(crate) fn mark_shared(r: &dyn Reader, ctx: &Ctx, cards: Value) -> Result<Value> {
    let owner = ctx.is_human() && ctx.actor.id == ctx.cfg.me.id;
    let marks = Marks::read(r, ctx, owner)?;
    let mut by_shared: BTreeMap<String, (Option<&'static str>, Option<Health>)> = BTreeMap::new();
    let local: Vec<&String> = marks.asks.keys().chain(marks.health.keys()).collect();
    for id in local {
        let Some(shared) = today_board::linked_id(r, id)? else { continue };
        let entry = by_shared.entry(shared.to_string()).or_default();
        if entry.0.is_none() {
            entry.0 = marks.asks.get(id).copied();
        }
        if entry.1.is_none() {
            entry.1 = marks.health.get(id).cloned();
        }
    }
    let mut cards = cards;
    for card in cards.as_array_mut().into_iter().flatten() {
        let Some((ask, health)) = card.get("id").and_then(Value::as_str).and_then(|id| by_shared.get(id)) else { continue };
        if let Some(ask) = ask {
            card["ask"] = json!(ask);
        }
        if let Some(health) = health {
            card["health"] = json!(health);
        }
    }
    Ok(cards)
}

/// One line of an item's Activity: a fact, a person's edit, a stage change with its cause, or a message.
#[derive(Debug, PartialEq, Serialize)]
pub(crate) struct Entry {
    pub at: Ts,
    /// fact, edit, stage or message.
    pub kind: &'static str,
    /// ok, bad, merged, ask, stage or plain: the mark beside it.
    pub tone: &'static str,
    pub title: String,
    pub detail: Option<String>,
}

/// An item's Activity, newest first: its feed lines (PRs, CI, evidence, decisions, room, deploys) with each stage
/// change saying which fact moved it, and every edit a person made.
pub(crate) fn timeline(r: &dyn Reader, ctx: &Ctx, work: &str, events: &[Event], history: &[HistoryEntry]) -> Result<Vec<Entry>> {
    let filter = FeedFilter { work: Some(work.into()), limit: Some(TIMELINE_LINES), ..Default::default() };
    let mut out = Vec::new();
    for line in ops::feed::lines(r, ctx, &filter)? {
        out.push(match line.kind.as_str() {
            "stage" => stage_entry(r, &line, events)?,
            "room" => Entry { at: line.at, kind: "message", tone: "plain", title: line.text.clone(), detail: None },
            _ => Entry { at: line.at, kind: "fact", tone: fact_tone(&line), title: line.text.clone(), detail: None },
        });
    }
    for change in history.iter().filter(|c| c.field != "stage") {
        out.push(edit_entry(change, ctx.cfg.me.id.trim()));
    }
    out.sort_by(|a, b| b.at.cmp(&a.at));
    Ok(out)
}

/// An edit a person or an agent made. A description is only named: both its versions would fill the page.
fn edit_entry(change: &HistoryEntry, me: &str) -> Entry {
    let field = field_name(&change.field);
    let title = match change.field.as_str() {
        "body_md" | "body" => format!("{field} edited"),
        "horizon" | "plan" => format!("{field}: {} → {}", capitalized(&words(&change.old)), capitalized(&words(&change.new))),
        _ => format!("{field}: {} → {}", words(&change.old), words(&change.new)),
    };
    let by = match change.actor.as_str() {
        actor if actor == me => "By you".to_owned(),
        actor if actor.starts_with("agent:") => "By an agent".to_owned(),
        actor => format!("By {actor}"),
    };
    Entry { at: change.at, kind: "edit", tone: "plain", title, detail: Some(by) }
}

fn stage_entry(r: &dyn Reader, line: &FeedLine, events: &[Event]) -> Result<Entry> {
    let stage = |key: &str| {
        line_data(events, line.at).and_then(|d| d.get(key).and_then(Value::as_str).map(stage_name))
    };
    let to = stage("to").unwrap_or_else(|| stage_name(&line.verb));
    let title = match stage("from") {
        Some(from) => format!("Stage: {from} → {to}"),
        None => format!("Stage: {to}"),
    };
    let cause = line_data(events, line.at)
        .and_then(|d| d.get("cause_seq").and_then(Value::as_i64))
        .map(|seq| r.events(&EventQuery { after_seq: Some(seq - 1), limit: Some(1), ..Default::default() }))
        .transpose()?
        .and_then(|found| found.into_iter().next())
        .map(|event| cause_words(&event.kind));
    let detail = match cause {
        Some(cause) => format!("Because {cause}, by {}", line.who),
        None => format!("By {}", line.who),
    };
    Ok(Entry { at: line.at, kind: "stage", tone: "stage", title, detail: Some(detail) })
}

/// The data of the stage change recorded at `at`.
fn line_data(events: &[Event], at: Ts) -> Option<&Value> {
    events.iter().rev().find(|e| e.kind == ty::WORK_STAGE_CHANGED && e.ts == at).map(|e| &e.data)
}

fn fact_tone(line: &FeedLine) -> &'static str {
    match (line.kind.as_str(), line.verb.as_str(), line.outcome.as_deref()) {
        ("ci", "passed", _) => "ok",
        ("ci", _, _) => "bad",
        ("pr", "merged", _) => "merged",
        ("decision", "asked", _) => "ask",
        (_, _, Some("ok")) => "ok",
        (_, _, Some(_)) => "bad",
        _ => "plain",
    }
}

/// The fact that moved a stage, in words: "a PR opened", "the PR merged".
fn cause_words(kind: &str) -> String {
    match kind {
        ty::PR_OPENED | ty::PR_LINKED => "a PR opened".into(),
        ty::PR_MERGED => "the PR merged".into(),
        ty::PR_CLOSED => "the PR closed".into(),
        ty::PR_CI => "CI reported".into(),
        ty::RUN_STARTED => "a run started".into(),
        ty::DEPLOY_FINISHED => "a deploy finished".into(),
        ty::EVIDENCE_ADDED => "evidence was recorded".into(),
        ty::WORK_CANCELLED => "it was cancelled".into(),
        other if other.starts_with("release.") => "a release has it".into(),
        other => other.replace(['.', '_'], " "),
    }
}

fn stage_name(stage: &str) -> String {
    match stage.parse::<Stage>() {
        Ok(Stage::Planned) => "Planned",
        Ok(Stage::Building) => "Building",
        Ok(Stage::InPr) => "In review",
        Ok(Stage::Merged) => "Merged",
        Ok(Stage::OnQa) => "On QA",
        Ok(Stage::QaVerified) => "Verified",
        Ok(Stage::InProd) => "In prod",
        Ok(Stage::Cancelled) => "Cancelled",
        Err(_) => return stage.replace('_', " "),
    }
    .into()
}

fn field_name(field: &str) -> String {
    match field {
        "horizon" | "plan" => "Plan".into(),
        "body_md" | "body" => "Description".into(),
        "accountable_id" | "assignee" => "Assignee".into(),
        "parent_id" | "parent" => "Module".into(),
        "areas" => "Areas".into(),
        other => capitalized(&other.replace('_', " ")),
    }
}

fn capitalized(text: &str) -> String {
    let mut text = text.to_owned();
    if let Some(first) = text.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    text
}

fn words(value: &Value) -> String {
    let text = match value {
        Value::Null => "none".to_owned(),
        Value::String(s) if s.is_empty() => "none".to_owned(),
        Value::String(s) => s.clone(),
        Value::Array(items) => items.iter().map(words).collect::<Vec<_>>().join(", "),
        other => other.to_string(),
    };
    let short: String = text.chars().take(60).collect();
    if short.len() < text.len() { format!("{short}…") } else { short }
}

/// Links this laptop's item to a shared item, as the owner.
pub(crate) fn link(app: &mut App, args: AgentLinkArgs) -> Result<Value> {
    app.write(loom::domain::model::Source::Ui, |tx, ctx| {
        crate::runtime::require_owner(ctx)?;
        today_board::link(tx, ctx, &args.id, args.shared)?;
        Ok(json!({"id": args.id, "shared_id": args.shared.to_string()}))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(stage: &str, person: Option<&str>, since: &str) -> Value {
        json!({"id": format!("ENG-{stage}"), "stage": stage, "accountable_id": person, "stage_since": since})
    }

    /// Merged, on QA and verified items wait to ship; a PR is in review; the rest is building.
    #[test]
    fn in_flight_groups_by_what_each_item_waits_on() {
        let rows = json!([
            row("building", None, "2026-12-01T00:00:00Z"),
            row("planned", None, "2026-12-01T00:00:00Z"),
            row("in_pr", None, "2026-12-01T00:00:00Z"),
            row("merged", None, "2026-12-01T00:00:00Z"),
            row("on_qa", None, "2026-12-01T00:00:00Z"),
            row("qa_verified", None, "2026-12-01T00:00:00Z"),
        ]);
        let groups = in_flight(&rows);
        assert_eq!((groups.building.len(), groups.in_review.len(), groups.merged.len()), (2, 1, 3));
    }

    /// Building plus In review counts against each person's limit; merged work never does, and waits for a release
    /// gets its own nudge once it is older than the ship window.
    #[test]
    fn flight_warns_per_person_and_nudges_old_merged_work() {
        let now: Ts = "2026-12-16T12:00:00Z".parse().unwrap();
        let old = "2026-12-10T12:00:00Z";
        let fresh = "2026-12-16T09:00:00Z";
        let mut rows = vec![];
        for _ in 0..3 {
            rows.push(row("building", Some("sam"), fresh));
            rows.push(row("in_pr", Some("sam"), fresh));
        }
        rows.push(row("building", Some("maya"), fresh));
        rows.push(row("merged", Some("sam"), old));
        rows.push(row("on_qa", Some("sam"), old));
        rows.push(row("merged", Some("sam"), fresh));
        let groups = in_flight(&json!(rows));
        let view = flight(&groups, "sam", now.unix_ms(), 4, 2);
        let warnings = view["warnings"].as_array().unwrap();
        assert_eq!(warnings.len(), 2, "{view}");
        assert_eq!(warnings[0]["title"], "You have 6 in Building and In review; your limit is 4");
        assert_eq!(warnings[1]["title"], "2 merged items have waited more than 2 days to ship");
        assert_eq!(view["load"]["maya"], 1);
        let tight = flight(&groups, "sam", now.unix_ms(), 8, 1);
        assert_eq!(tight["warnings"][0]["title"], "2 merged items have waited more than 1 day to ship");
        let calm = flight(&groups, "sam", now.unix_ms(), 8, 30);
        assert!(calm["warnings"].as_array().unwrap().is_empty(), "{calm}");
    }

    /// Today on an empty database answers every list the pages read, and an owner reads its ask cards.
    #[test]
    fn today_and_the_agent_board_answer_on_an_empty_database() {
        let dir = std::env::temp_dir().join(format!("loom-ffi-views-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let cfg = loom::config::Config::layered("[self]\nid = \"sam\"\n", "test").unwrap();
        let mut app = App::open_embedded(cfg, &dir.join("loom.db"), loom::cli::app::Caller::default(),
            Box::new(loom::clock::SystemClock)).unwrap();
        let today = today(&mut app, TodayArgs::default()).unwrap();
        assert_eq!(today["me"]["id"], "sam");
        for key in ["cards", "moved_today", "in_flight", "flight"] {
            assert!(!today[key].is_null(), "{key} missing: {today}");
        }
        assert_eq!(today["flight"]["limit"], FLIGHT_LIMIT);
        let board = agent_board(&mut app, false).unwrap();
        assert!(board["items"].as_array().unwrap().is_empty() && board["sessions"].as_array().unwrap().is_empty());
        drop(app);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn stage_moves_read_as_facts() {
        assert_eq!(stage_move("on_qa"), ("ok", "Reached QA".to_owned()));
        assert_eq!(stage_move("merged"), ("merged", "Merged".to_owned()));
        assert_eq!(stage_name("in_pr"), "In review");
        assert_eq!(stage_name("someday"), "someday");
        assert_eq!(cause_words(ty::PR_MERGED), "the PR merged");
        assert_eq!(field_name("horizon"), "Plan");
        assert_eq!(field_name("risk_level"), "Risk level");
        assert_eq!(words(&json!(["a", "b"])), "a, b");
        assert_eq!(words(&Value::Null), "none");
    }

    /// A session silent for a day is gone, unless it still waits on the owner's answer.
    #[test]
    fn a_session_quiet_for_a_day_is_no_longer_live() {
        assert_eq!(session_state(false, 3), Some("working"));
        assert_eq!(session_state(false, 38), Some("quiet"));
        assert_eq!(session_state(false, 23_978), None);
        assert_eq!(session_state(true, 23_978), Some("waits"));
    }

    /// Moved today names each item once, at its latest move, before it is cut to length.
    #[test]
    fn an_item_that_moved_twice_today_shows_its_latest_move() {
        let moved = |work: &str, at: &str, what: &str| Moved {
            at: at.parse().unwrap(), work: work.into(), title: work.into(), tone: "stage", what: what.into(), detail: None,
        };
        let mut day: Vec<Moved> = (0..MOVED_SHOWN).map(|n| moved("A-1", &format!("2026-12-16T11:{:02}:00Z", n + 10), "CI failed")).collect();
        day.push(moved("A-1", "2026-12-16T12:00:00Z", "Merged"));
        day.push(moved("A-2", "2026-12-16T09:00:00Z", "PR opened"));
        let shown: Vec<(String, String)> = latest_moves(day).into_iter().map(|m| (m.work, m.what)).collect();
        assert_eq!(shown, [("A-1".to_owned(), "Merged".to_owned()), ("A-2".to_owned(), "PR opened".to_owned())]);
    }

    /// An edited description is named, never printed in full, and an edit says whether an agent or a person made it.
    #[test]
    fn edits_read_in_plain_words() {
        let change = |field: &str, old: Value, new: Value, actor: &str| HistoryEntry {
            field: field.into(), old, new, actor: actor.into(), at: "2026-12-16T12:00:00Z".parse().unwrap(),
        };
        let body = edit_entry(&change("body_md", json!("## Why\n| a | b |"), json!("## Why not"), "agent:main"), "sam");
        assert_eq!((body.title.as_str(), body.detail.as_deref()), ("Description edited", Some("By an agent")));
        let plan = edit_entry(&change("plan", json!("later"), json!("now"), "sam"), "sam");
        assert_eq!((plan.title.as_str(), plan.detail.as_deref()), ("Plan: Later → Now", Some("By you")));
        let person = edit_entry(&change("accountable_id", Value::Null, json!("maya"), "maya"), "sam");
        assert_eq!((person.title.as_str(), person.detail.as_deref()), ("Assignee: none → maya", Some("By maya")));
    }

    #[test]
    fn asks_are_named_by_their_gate_first() {
        assert_eq!(ask_kind(DecisionKind::Approval, Some("merge")), "merge_gate");
        assert_eq!(ask_kind(DecisionKind::Decision, Some("release")), "gate");
        assert_eq!(ask_kind(DecisionKind::Review, None), "review");
        assert_eq!(ask_kind(DecisionKind::Decision, None), "decision");
    }
}
