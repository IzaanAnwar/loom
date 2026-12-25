//! The desktop pages' answers beside the core's own, as JSON. Today gets its ask cards in full, why a window
//! shows no decisions, its work in flight and what moved today; board rows get the ask that waits on them and the
//! health of the session on them; shared cards get their Activity. The rules and the words are in `loom::domain::ops`
//! (`in_flight`, `moved_today`, `moved_since`, `timeline`), so every surface says the same; this file only puts them
//! together.

use std::collections::BTreeMap;

use loom::cli::app::App;
use loom::contract::{AgentLinkArgs, HistoryEntry, WorkSinceArgs};
use loom::domain::model::LimitStatus;
use loom::domain::ops::doing::{Ask, Doing, Health};
use loom::domain::ops::in_flight::{self, InFlight};
use loom::domain::ops::timeline::{self, SharedComment};
use loom::domain::ops::today_board::AgentFilter;
use loom::domain::ops::{self, Ctx, epic_rows, moved_since, moved_today, today_board};
use loom::error::Result;
use loom::link::desktop;
use loom::store::Reader;
use serde::Deserialize;
use serde::de::DeserializeOwned;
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
    /// The agent board too (its open or its finished items) and the shared cards, from the same read of what is
    /// going on.
    #[serde(default)]
    pub agents: Option<AgentFilter>,
}

/// `today.get`: the core's Today with the ask cards in full, why decisions are hidden, in-flight work grouped and
/// checked against the limit, and what moved today. With `agents`, the agent board and the shared cards too, marked
/// from the same read; the shared cards are left out while the hub link stands refused, which `shared.list` says.
pub(crate) fn today(app: &mut App, args: TodayArgs, link_refused: bool) -> Result<Value> {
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
        // Full throttle: whether it is on, what it would cover, its line and end while on; and the owner's asks loom
        // answered for him in the last day.
        let throttle = ops::throttle::active(r, ctx.now)?;
        let mut state = json!({"on": throttle.is_some(), "reach": ops::throttle::reach(r, ctx.cfg, throttle.as_ref())?});
        if let Some(t) = &throttle {
            state["line"] = json!(ops::throttle::owner_line(t));
            state["until"] = json!(t.until);
        }
        view["throttle"] = state;
        let presence = ops::cockpit::presence(r)?;
        view["presence"] = json!({"away": ops::cockpit::owner_away(r, ctx)?, "away_until": presence.away_until});
        view["decided_for_you"] = if owner { json!(ops::digest::decided_for_you(r, ctx.now)?) } else { json!([]) };
        view["me"] =
            json!({"id": ctx.cfg.me.id, "name": ctx.cfg.me.name.clone().unwrap_or_else(|| ctx.cfg.me.id.clone())});
        if let Some(filter) = args.agents {
            view["agents"] = agents(r, ctx, &doing, filter)?;
            if !link_refused {
                view["shared"] = shared(r, ctx, &doing)?;
            }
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
pub(crate) fn agent_board(app: &mut App, filter: AgentFilter) -> Result<Value> {
    app.read(|r, ctx| agents(r, ctx, &Doing::read(r, ctx, today_board::reads_as_owner(ctx))?, filter))
}

/// The agent board: its items (open, or finished), the live sessions and the builders' load.
fn agents(r: &dyn Reader, ctx: &Ctx, doing: &Doing, filter: AgentFilter) -> Result<Value> {
    let mut items = serde_json::to_value(today_board::agent_board(r, ctx, doing, filter)?)?;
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

/// `shared.list`: the cached shared cards, marked.
pub(crate) fn shared_list(r: &dyn Reader, ctx: &Ctx) -> Result<Value> {
    mark_shared(r, ctx, serde_json::to_value(desktop::cached(r)?)?)
}

/// Shared cards marked from one read of what is going on: a changed card's answer, in the shape `shared.list` gives.
pub(crate) fn mark_shared(r: &dyn Reader, ctx: &Ctx, cards: Value) -> Result<Value> {
    mark(r, ctx, &Doing::read(r, ctx, today_board::reads_as_owner(ctx))?, cards)
}

/// The cached shared cards, marked from what today.get read already.
fn shared(r: &dyn Reader, ctx: &Ctx, doing: &Doing) -> Result<Value> {
    mark(r, ctx, doing, serde_json::to_value(desktop::cached(r)?)?)
}

/// Shared cards by their short names, each with its Activity, the ask waiting on this laptop's items that carry it
/// out and the health of the session on them.
fn mark(r: &dyn Reader, ctx: &Ctx, doing: &Doing, mut cards: Value) -> Result<Value> {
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
        let id = card.get("id").and_then(Value::as_str).unwrap_or_default().to_owned();
        let history: Vec<HistoryEntry> = entries(&id, "history", &card["history"]);
        let comments: Vec<SharedComment> = entries(&id, "comments", &card["comments"]);
        card["timeline"] = json!(timeline::of_shared(&history, &comments, me, |id| titles.get(id).cloned()));
        let Some(title) = card.get("title").and_then(Value::as_str) else { continue };
        card["short"] = json!(epic_rows::short_name(title));
        let Some((ask, health)) = by_shared.get(&id) else { continue };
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

/// A shared card's list, each entry read on its own: one the hub wrote in a shape this laptop can't read is left out
/// and logged, and the rest still show. The log names the card, the list and the entry, never its contents.
fn entries<T: DeserializeOwned>(card: &str, list: &str, value: &Value) -> Vec<T> {
    let mut read = Vec::new();
    for (at, entry) in value.as_array().into_iter().flatten().enumerate() {
        match T::deserialize(entry) {
            Ok(entry) => read.push(entry),
            Err(e) => eprintln!("loom desktop: shared item {card}: left out {list} entry {at} ({:?})", e.classify()),
        }
    }
    read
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
    use loom::clock::FixedClock;

    /// Today on an empty database answers every list the pages read, and an owner reads its ask cards; with the agent
    /// board asked for, the board and the shared cards come in the same answer.
    #[test]
    fn today_and_the_agent_board_answer_on_an_empty_database() {
        let dir = std::env::temp_dir().join(format!("loom-ffi-views-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let cfg = loom::config::Config::layered("[self]\nid = \"sam\"\n", "test").unwrap();
        let clock = FixedClock::new("2026-12-16T12:00:00Z".parse().unwrap());
        let mut app =
            App::open_embedded(cfg, &dir.join("loom.db"), loom::cli::app::Caller::default(), Box::new(clock)).unwrap();
        let view = today(&mut app, TodayArgs::default(), false).unwrap();
        assert_eq!(view["me"]["id"], "sam");
        for key in ["cards", "moved_today", "in_flight", "flight"] {
            assert!(!view[key].is_null(), "{key} missing: {view}");
        }
        assert!(view.get("agents").is_none() && view.get("shared").is_none(), "only when asked for");
        let off = (&view["throttle"]["on"], &view["decided_for_you"]);
        assert_eq!(off, (&json!(false), &json!([])), "full throttle is off");
        assert!(view["throttle"]["line"].is_null() && view["throttle"]["reach"]["logins"].is_array());
        assert_eq!(view["flight"]["limit"], ops::in_flight::LIMIT);
        let board = agent_board(&mut app, AgentFilter::Open).unwrap();
        assert!(board["items"].as_array().unwrap().is_empty() && board["sessions"].as_array().unwrap().is_empty());
        let args = TodayArgs { agents: Some(AgentFilter::Done), ..Default::default() };
        let with_board = today(&mut app, args, false).unwrap();
        assert_eq!(with_board["agents"]["items"], json!([]));
        assert_eq!(with_board["shared"], json!([]));
        let refused = TodayArgs { agents: Some(AgentFilter::Open), ..Default::default() };
        assert!(today(&mut app, refused, true).unwrap().get("shared").is_none(), "shared.list says why it is refused");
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
        let asked = today(&mut app, TodayArgs::default(), false).unwrap();
        assert_eq!(
            asked["cards"][0]["short"], "Keep hidden columns out?",
            "an ask is named by what it is about: {asked}"
        );
        drop(app);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// While full throttle is on, Today says so in the owner's words with when it ends, and the owner's window lists
    /// what loom decided for him; another person's window on the same database lists none of it.
    #[test]
    fn today_says_full_throttle_and_what_loom_decided_for_the_owner() {
        use loom::domain::event::ty;
        let dir = std::env::temp_dir().join(format!("loom-ffi-views-throttle-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cfg = loom::config::Config::layered("[self]\nid = \"sam\"\n", "test").unwrap();
        let clock = || Box::new(FixedClock::new("2026-12-16T12:00:00Z".parse().unwrap()));
        let caller = loom::cli::app::Caller::default();
        let mut app = App::open_embedded(cfg.clone(), &dir.join("loom.db"), caller, clock()).unwrap();
        let until: loom::clock::Ts = "2026-12-17T12:00:00Z".parse().unwrap();
        let decided = app
            .write(loom::domain::model::Source::Cli, |tx, ctx| {
                let data = json!({"until": until, "owners": ["sam-gh"]});
                ops::emit(tx, ctx, ctx.event(ty::THROTTLE_ON).subject("full").data(data))?;
                let ask = loom::domain::input::DecisionAsk {
                    kind: loom::domain::model::DecisionKind::Decision,
                    what: "From Nami, the item cache: index by item id or by label?".into(),
                    ask: "Index the cache by item id?".into(),
                    unblocks: "The cache".into(),
                    options: vec!["By item id".into(), "By label".into()],
                    gate_for: None,
                    work_id: None,
                };
                let d = ops::decide::ask(tx, ctx, &ask)?;
                let data = json!({"option": "By item id", "kind": "design"});
                ops::emit(tx, ctx, ctx.event(ty::DECISION_AUTO).decision(&d.id).data(data))?;
                Ok(d.id)
            })
            .unwrap();
        let view = today(&mut app, TodayArgs::default(), false).unwrap();
        assert_eq!((&view["throttle"]["on"], &view["throttle"]["until"]), (&json!(true), &json!(until)));
        let line = view["throttle"]["line"].as_str().unwrap();
        assert!(line.contains("without asking you") && line.contains("repos under sam-gh"), "{line}");
        assert!(!line.contains("the owner") && !line.contains('`'), "it speaks to the owner: {line}");
        assert_eq!(view["decided_for_you"][0]["id"], json!(decided));
        drop(app);

        let caller = loom::cli::app::Caller { actor_id: Some("kai".into()), ..Default::default() };
        let mut other = App::open_embedded(cfg, &dir.join("loom.db"), caller, clock()).unwrap();
        let view = today(&mut other, TodayArgs::default(), false).unwrap();
        assert_eq!((&view["owner"], &view["decided_for_you"]), (&json!(false), &json!([])), "{view}");
        assert!(view["throttle"]["line"].is_string(), "every window says full throttle is on");
        drop(other);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A shared card's Activity keeps every entry it can read and leaves out only the one it can't.
    #[test]
    fn an_unreadable_activity_entry_is_left_out_alone() {
        let history = json!([
            {"field": "title", "old": "A", "new": "B", "actor": "sam", "at": "2026-12-16T12:00:00Z"},
            {"field": "title", "old": "B", "new": "C", "actor": "sam", "at": "not a time"},
            {"field": "title", "old": "C", "new": "D", "actor": "sam", "at": "2026-12-16T13:00:00Z"},
        ]);
        let read: Vec<HistoryEntry> = entries("S-1", "history", &history);
        assert_eq!(read.iter().map(|e| e.new.as_str().unwrap()).collect::<Vec<_>>(), ["B", "D"]);
        assert!(entries::<HistoryEntry>("S-1", "history", &Value::Null).is_empty());
    }
}
