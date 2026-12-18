//! The desktop pages' answers beside the core's own, as JSON. Today gets its ask cards in full, why a window
//! shows no decisions, its work in flight and what moved today; board rows get the ask that waits on them and the
//! health of the session on them; shared cards get their Activity. The rules and the words are in `loom::domain::ops`
//! (`in_flight`, `moved_today`, `timeline`), so every surface says the same; this file only puts them together.

use std::collections::BTreeMap;

use loom::cli::app::App;
use loom::contract::{AgentLinkArgs, HistoryEntry, WorkSinceArgs};
use loom::domain::model::LimitStatus;
use loom::domain::ops::doing::{Ask, Doing, Health};
use loom::domain::ops::in_flight::{self, InFlight};
use loom::domain::ops::timeline::{self, SharedComment};
use loom::domain::ops::{self, Ctx, epic_rows, moved_since, moved_today, today_board};
use loom::error::Result;
use loom::store::Reader;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TodayArgs {
    /// Building plus In review per person before the warning; 4 when left out.
    #[serde(default)]
    pub flight_limit: Option<usize>,
    /// Days merged work waits before the ship nudge; 2 when left out.
    #[serde(default)]
    pub ship_days: Option<u32>,
    /// The agent board too, open items or (true) finished ones, from the same read of what is going on.
    #[serde(default)]
    pub agents: Option<bool>,
}

/// `today.get`: the core's Today with the ask cards in full, why decisions are hidden, in-flight work grouped and
/// checked against the limit, and what moved today.
pub(crate) fn today(app: &mut App, args: TodayArgs) -> Result<Value> {
    let limit = args.flight_limit.unwrap_or(in_flight::LIMIT).max(1);
    let ship_days = args.ship_days.unwrap_or(in_flight::SHIP_DAYS).max(1);
    let (in_agent, agent_session) = (app.caller.in_agent, app.caller.agent_session.clone());
    app.read(|r, ctx| {
        let doing = Doing::read(r, ctx, today_board::reads_as_owner(ctx))?;
        let board = today_board::read_with(r, ctx, &doing)?;
        let owner = board.owner;
        let mut view = serde_json::to_value(&board)?;
        let mut cards = Vec::new();
        for decision in &board.decisions {
            let mut card = serde_json::to_value(ops::cockpit::card(r, ctx, &decision.row)?)?;
            card["short"] = json!(ops::ask_card::short_name(&decision.row.decision.what));
            cards.push(card);
        }
        view["cards"] = json!(cards);
        for ask in view["asks"].as_array_mut().into_iter().flatten() {
            let short = ask.get("text").and_then(Value::as_str).map(ops::ask_card::short_name);
            ask["short"] = json!(short);
        }
        view["hidden"] = if owner { Value::Null } else { hidden(r, ctx, in_agent, agent_session.as_deref())? };
        let groups = InFlight::group(&board.in_progress);
        view["flight"] = json!(groups.check(ctx.cfg.me.id.trim(), ctx.now, limit, ship_days));
        view["in_flight"] = json!(groups);
        view["moved_today"] = json!(moved_today::read(r, ctx)?);
        view["me"] =
            json!({"id": ctx.cfg.me.id, "name": ctx.cfg.me.name.clone().unwrap_or_else(|| ctx.cfg.me.id.clone())});
        if let Some(done) = args.agents {
            view["agents"] = agents(r, ctx, &doing, done)?;
        }
        Ok(view)
    })
}

/// `work.since`: the open items that moved since the owner last looked at Work, and the ones that are stuck and why.
pub(crate) fn work_since(app: &mut App, args: WorkSinceArgs) -> Result<Value> {
    app.read(|r, ctx| Ok(serde_json::to_value(moved_since::read(r, ctx, args.since)?)?))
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

/// `agent.list`: the agent board's rows with their asks and session health, the live sessions with theirs, and the
/// builder slots in use.
pub(crate) fn agent_board(app: &mut App, done: bool) -> Result<Value> {
    app.read(|r, ctx| agents(r, ctx, &Doing::read(r, ctx, today_board::reads_as_owner(ctx))?, done))
}

/// The agent board: its items (open, or finished), the live sessions and the builders' load.
fn agents(r: &dyn Reader, ctx: &Ctx, doing: &Doing, done: bool) -> Result<Value> {
    let mut items = serde_json::to_value(today_board::agent_board(r, ctx, doing, done)?)?;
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
    Ok(json!({"items": items, "sessions": doing.sessions(), "builders": builders}))
}

/// `shared.list`: the cached shared cards by their short names, each with the ask waiting on this laptop's items that
/// carry it out and the health of the session on them.
pub(crate) fn mark_shared(r: &dyn Reader, ctx: &Ctx, mut cards: Value) -> Result<Value> {
    let doing = Doing::read(r, ctx, today_board::reads_as_owner(ctx))?;
    let mut by_shared: BTreeMap<String, (Option<&Ask>, Option<&Health>)> = BTreeMap::new();
    for id in doing.works() {
        let Some(shared) = today_board::linked_id(r, id)? else { continue };
        let entry = by_shared.entry(shared.to_string()).or_default();
        entry.0 = entry.0.or(doing.ask(id));
        entry.1 = entry.1.or(doing.health(id));
    }
    let titles: BTreeMap<String, String> = cards
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|card| Some((card.get("id")?.as_str()?.to_owned(), card.get("title")?.as_str()?.to_owned())))
        .collect();
    let me = ctx.cfg.me.id.trim();
    for card in cards.as_array_mut().into_iter().flatten() {
        let history: Vec<HistoryEntry> = serde_json::from_value(card["history"].clone()).unwrap_or_default();
        let comments: Vec<SharedComment> = serde_json::from_value(card["comments"].clone()).unwrap_or_default();
        card["timeline"] = json!(timeline::of_shared(&history, &comments, me, |id| titles.get(id).cloned()));
        let Some(title) = card.get("title").and_then(Value::as_str) else { continue };
        card["short"] = json!(epic_rows::short_name(title));
        let Some((ask, health)) = card.get("id").and_then(Value::as_str).and_then(|id| by_shared.get(id)) else {
            continue;
        };
        if let Some(ask) = ask {
            card["ask"] = json!(ask.kind);
            card["ask_id"] = json!(ask.ask_id);
        }
        if let Some(health) = health {
            card["health"] = json!(health);
        }
    }
    Ok(cards)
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

    /// Today on an empty database answers every list the pages read, and an owner reads its ask cards.
    #[test]
    fn today_and_the_agent_board_answer_on_an_empty_database() {
        let dir = std::env::temp_dir().join(format!("loom-ffi-views-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let cfg = loom::config::Config::layered("[self]\nid = \"sam\"\n", "test").unwrap();
        let mut app = App::open_embedded(
            cfg,
            &dir.join("loom.db"),
            loom::cli::app::Caller::default(),
            Box::new(loom::clock::SystemClock),
        )
        .unwrap();
        let today = today(&mut app, TodayArgs::default()).unwrap();
        assert_eq!(today["me"]["id"], "sam");
        for key in ["cards", "moved_today", "in_flight", "flight"] {
            assert!(!today[key].is_null(), "{key} missing: {today}");
        }
        assert_eq!(today["flight"]["limit"], ops::in_flight::LIMIT);
        let board = agent_board(&mut app, false).unwrap();
        assert!(board["items"].as_array().unwrap().is_empty() && board["sessions"].as_array().unwrap().is_empty());
        let ask = loom::domain::input::DecisionAsk {
            kind: loom::domain::model::DecisionKind::Decision,
            what: "From Nami, ENG-4 (export): keep hidden columns out? They are off by default.".into(),
            ask: "Keep hidden columns out of the file?".into(),
            unblocks: "The export".into(),
            options: vec!["Yes".into(), "No".into()],
            gate_for: None,
            work_id: None,
        };
        app.write(loom::domain::model::Source::Cli, |tx, ctx| ops::decide::ask(tx, ctx, &ask)).unwrap();
        let asked = super::today(&mut app, TodayArgs::default()).unwrap();
        assert_eq!(
            asked["cards"][0]["short"], "Keep hidden columns out?",
            "an ask is named by what it is about: {asked}"
        );
        drop(app);
        let _ = std::fs::remove_dir_all(dir);
    }
}
