//! The team room on this laptop (CER-561): sending to a teammate or one of their sessions, and what a teammate's
//! envelope does here. Outgoing envelopes wait in the event log (`team.queued`) until a transport takes them
//! (`team.pushed`), so a laptop offline queues and catches up; incoming ones are kept once by id (`team.in:<id>`)
//! and go through this laptop's inbound rules (`domain::team::rules`): delivered into the room as a teammate's data,
//! held for the owner (`team.held`; no agent reads it until the owner releases it), or dropped with a notice that
//! names the sender and kind only (`team.dropped`).
//!
//! The hub's link calls `sync` with its transport; tests use `domain::team::MemoryHub`.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::msg::{self, Kind, Member, Post, Sent};
use super::{Ctx, emit};
use crate::domain::model::*;
use crate::domain::team::rules::{Action, Inbound, ItemRow, PresenceRow, Share, StatusAnswer, UsageRow, Verdict};
use crate::domain::team::{Address, Envelope, TeamKind, TeamTransport};
use crate::error::{Error, Result};
use crate::store::{EventQuery, Reader, RunQuery, Tx};

pub const QUEUED: &str = "team.queued";
pub const PUSHED: &str = "team.pushed";
pub const RECEIVED: &str = "team.received";
pub const HELD: &str = "team.held";
pub const RELEASED: &str = "team.released";
pub const DROPPED: &str = "team.dropped";
const CURSOR: &str = "team.cursor";
/// loom's own actor for what the team room writes locally: a service, so its words are never the owner's.
pub const ACTOR: &str = "service:team";

fn actor() -> Actor {
    Actor {
        id: ACTOR.into(),
        kind: ActorKind::Service,
        name: Some("Team room".into()),
        gh_login: None,
        linear_id: None,
        is_self: false,
    }
}

/// loom's team-room context: no session, the team service as its actor.
fn service<'a>(tx: &mut dyn Tx, ctx: &Ctx<'a>) -> Result<Ctx<'a>> {
    if tx.actor(ACTOR)?.is_none() {
        tx.upsert_actor(&actor())?;
    }
    Ok(Ctx { actor: actor(), session_id: None, run_id: None, grant: None, on_behalf_of: None, ..ctx.clone() })
}

/// This laptop's person, as teammates address it.
pub fn me(ctx: &Ctx) -> String {
    ctx.cfg.me.id.clone()
}

/// A `--to` that names a teammate (`person` or `person/session`), when it does.
pub fn teammate(cfg: &crate::config::Config, spec: &str) -> Option<Address> {
    let a = Address::parse(spec)?;
    cfg.team
        .members
        .iter()
        .any(|m| m.id.eq_ignore_ascii_case(&a.person) && !m.id.eq_ignore_ascii_case(&cfg.me.id))
        .then_some(a)
}

/// What a session asks to send to a teammate.
#[derive(Clone, Debug, Default)]
pub struct Outgoing {
    pub kind: TeamKind,
    pub text: String,
    pub work: Option<String>,
    pub covered_by: Option<String>,
    pub reply_to: Option<String>,
    pub detail: Option<Value>,
    /// The local message (`M-n`) it was sent as: a teammate's reply comes back to its sender.
    pub msg: Option<String>,
}

/// Queues an envelope to `to` if the outbound rules let it leave: team messages need `share.messages`. Returns it.
pub fn queue(tx: &mut dyn Tx, ctx: &Ctx, to: &Address, out: &Outgoing) -> Result<Envelope> {
    let share = Share::from_config(&ctx.cfg.team.share)?;
    if out.kind != TeamKind::Status && !share.messages {
        return Err(Error::refused("this laptop shares no team messages ([team.share] messages = false)"));
    }
    let from_session = match msg::me(&*tx, ctx)? {
        Some(m) => Some(msg::handle(&*tx, &Member::main(&m.session))?),
        None => None,
    };
    let env = Envelope {
        id: super::new_id(ctx.now),
        from: Address { person: me(ctx), session: from_session },
        to: to.clone(),
        kind: out.kind,
        text: out.text.trim().to_string(),
        work: out.work.clone(),
        covered_by: out.covered_by.clone(),
        reply_to: out.reply_to.clone(),
        detail: out.detail.clone(),
        sent_at: ctx.now,
    };
    env.check()?;
    let data = json!({"envelope": env, "msg": out.msg});
    emit(tx, ctx, ctx.event(QUEUED).subject(env.id.clone()).data(data).dedupe(format!("team.out:{}", env.id)))?;
    Ok(env)
}

fn envelope_of(e: &Event) -> Option<Envelope> {
    serde_json::from_value(e.data.get("envelope")?.clone()).ok()
}

/// Envelopes queued and not yet taken by a transport, oldest first.
pub fn pending(r: &dyn Reader) -> Result<Vec<Envelope>> {
    let pushed: std::collections::BTreeSet<String> = r
        .events(&EventQuery { kinds: vec![PUSHED.into()], ..Default::default() })?
        .iter()
        .flat_map(|e| e.data.get("ids").and_then(Value::as_array).cloned().unwrap_or_default())
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect();
    Ok(r.events(&EventQuery { kinds: vec![QUEUED.into()], ..Default::default() })?
        .iter()
        .filter_map(envelope_of)
        .filter(|e| !pushed.contains(&e.id))
        .collect())
}

/// What one `sync` did.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Synced {
    pub pushed: usize,
    pub pulled: usize,
    pub delivered: usize,
    pub held: usize,
    pub dropped: usize,
    pub answered: usize,
    /// The transport failed: what is queued stays queued for the next sync.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offline: Option<String>,
}

/// Pushes what is queued, then pulls and applies what arrived. A transport error leaves everything queued and the
/// cursor where it was; the next sync sends and pulls again, and ids keep both ends from doubling anything.
pub fn sync(tx: &mut dyn Tx, ctx: &Ctx, t: &mut dyn TeamTransport) -> Result<Synced> {
    let mut out = Synced::default();
    let queued = pending(&*tx)?;
    if !queued.is_empty() {
        if let Err(e) = t.send(&queued) {
            out.offline = Some(e.message);
            return Ok(out);
        }
        let ids: Vec<&str> = queued.iter().map(|e| e.id.as_str()).collect();
        emit(tx, ctx, ctx.event(PUSHED).data(json!({"ids": ids})))?;
        out.pushed = queued.len();
    }
    let cursor = tx.meta(CURSOR)?;
    let pulled = match t.pull(&me(ctx), cursor.as_deref()) {
        Ok(p) => p,
        Err(e) => {
            out.offline = Some(e.message);
            return Ok(out);
        }
    };
    for env in &pulled.envelopes {
        out.pulled += 1;
        match receive(tx, ctx, env)? {
            Some(Action::Deliver) => out.delivered += 1,
            Some(Action::Hold) => out.held += 1,
            Some(Action::Drop) => out.dropped += 1,
            None => out.answered += 1,
        }
    }
    // Answers to status questions go out in the same sync.
    let answers = pending(&*tx)?;
    if !answers.is_empty() && t.send(&answers).is_ok() {
        let ids: Vec<&str> = answers.iter().map(|e| e.id.as_str()).collect();
        emit(tx, ctx, ctx.event(PUSHED).data(json!({"ids": ids})))?;
        out.pushed += answers.len();
    }
    if let Some(c) = pulled.cursor {
        tx.set_meta(CURSOR, &c)?;
    }
    Ok(out)
}

/// The envelope this laptop sent that `id` names, with the local message it went out as.
fn ours(r: &dyn Reader, id: &str) -> Result<Option<(Envelope, Option<String>)>> {
    let e = r.events(&EventQuery {
        kinds: vec![QUEUED.into()],
        subject: Some(id.to_string()),
        limit: Some(1),
        ..Default::default()
    })?;
    Ok(e.first().and_then(|e| Some((envelope_of(e)?, e.data.get("msg").and_then(Value::as_str).map(str::to_string)))))
}

/// Applies one arrived envelope, once: `Some(action)` for what the inbound rules did, `None` when loom answered it
/// itself (a status question) or applied it (a teammate accepting this laptop's hand-over).
pub fn receive(tx: &mut dyn Tx, ctx: &Ctx, env: &Envelope) -> Result<Option<Action>> {
    let loom = service(tx, ctx)?;
    if tx.has_dedupe(&format!("team.in:{}", env.id))? {
        return Ok(Some(Action::Drop));
    }
    let checked = env.check().and_then(|_| {
        if env.to.person.eq_ignore_ascii_case(&me(ctx)) {
            Ok(())
        } else {
            Err(Error::refused(format!("it was for {}", env.to.person)))
        }
    });
    let answers = match &env.reply_to {
        Some(id) => ours(&*tx, id)?,
        None => None,
    };
    let verdict = match checked {
        Err(e) => Verdict { action: Action::Drop, why: e.message },
        Ok(()) => Inbound::from_config(&ctx.cfg.team)?.decide(env, answers.is_some()),
    };
    let ev = loom.event(RECEIVED).subject(env.id.clone()).data(json!({
        "id": env.id, "from": env.from.label(), "kind": env.kind, "action": verdict.action, "why": verdict.why,
    }));
    emit(tx, &loom, ev.dedupe(format!("team.in:{}", env.id)))?;
    match verdict.action {
        Action::Drop => {
            let ev = loom.event(DROPPED).subject(env.id.clone()).data(json!({
                "id": env.id, "from": env.from.label(), "kind": env.kind, "why": verdict.why,
            }));
            emit(tx, &loom, ev)?;
            notice(
                tx,
                &loom,
                &format!(
                    "loom dropped a team {} from {} ({}); its text was not kept",
                    env.kind.as_str(),
                    env.from.label(),
                    verdict.why
                ),
            )?;
            Ok(Some(Action::Drop))
        }
        Action::Hold => {
            emit(
                tx,
                &loom,
                loom.event(HELD).subject(env.id.clone()).data(json!({"envelope": env, "why": verdict.why})),
            )?;
            notice(
                tx,
                &loom,
                &format!(
                    "a team {} from {} is held for you ({}); no agent sees it until you release it: `loom team held`",
                    env.kind.as_str(),
                    env.from.label(),
                    verdict.why
                ),
            )?;
            Ok(Some(Action::Hold))
        }
        Action::Deliver => {
            if env.kind == TeamKind::Status && env.reply_to.is_none() {
                answer_status(tx, ctx, env)?;
                return Ok(None);
            }
            if env.kind == TeamKind::Ack
                && let Some((sent, _)) = &answers
                && sent.kind == TeamKind::Handoff
            {
                handed_away(tx, &loom, sent, env)?;
            }
            deliver(tx, &loom, env, answers.and_then(|(_, m)| m))?;
            Ok(Some(Action::Deliver))
        }
    }
}

/// A line to the owner from the team room: names and kinds, never a teammate's text.
fn notice(tx: &mut dyn Tx, loom: &Ctx, text: &str) -> Result<()> {
    msg::post(tx, loom, &Post { to: Some("owner".into()), text: text.to_string(), ..Default::default() })?;
    Ok(())
}

/// Puts a teammate's envelope in the room: to the session it names (else this laptop's orchestrator; a name with
/// no live session waits in its mailbox), as data from another laptop, never the owner's words. A reply to this
/// laptop's message is a reply to it, so it reaches the session that sent it.
fn deliver(tx: &mut dyn Tx, loom: &Ctx, env: &Envelope, local: Option<String>) -> Result<Sent> {
    let kind = match env.kind {
        TeamKind::Fyi | TeamKind::Status => Kind::Fyi,
        TeamKind::Request => Kind::Request,
        TeamKind::Reply | TeamKind::Ack => Kind::Reply,
        TeamKind::Handoff => Kind::Handoff,
    };
    let work = env.work.clone().filter(|w| tx.work(w).ok().flatten().is_some());
    let kind = if kind == Kind::Handoff && work.is_none() { Kind::Request } else { kind };
    let text = match &env.covered_by {
        Some(d) => format!("{} (covered by {d} on {}'s board)", env.text, env.from.person),
        None => env.text.clone(),
    };
    let text = if text.trim().is_empty() { format!("{} from {}", env.kind.as_str(), env.from.label()) } else { text };
    let reply_to = local.filter(|_| kind == Kind::Reply);
    let p = Post {
        kind: if reply_to.is_none() && kind == Kind::Reply { Kind::Fyi } else { kind },
        to: if reply_to.is_some() {
            None
        } else {
            Some(env.to.session.clone().unwrap_or_else(|| "orchestrator".into()))
        },
        text,
        work,
        reply_to,
        detail: env.detail.clone(),
        team: Some(json!({"id": env.id, "from": env.from, "kind": env.kind})),
        ..Default::default()
    };
    msg::post(tx, loom, &p)
}

/// A teammate accepted this laptop's hand-over: the claims it named leave this laptop's sessions (the receiver's
/// laptop moved them to its own on accept).
fn handed_away(tx: &mut dyn Tx, loom: &Ctx, sent: &Envelope, ack: &Envelope) -> Result<()> {
    let Some(work) = &sent.work else { return Ok(()) };
    let mut targets = vec![(ClaimKind::Work, work.clone())];
    let d = sent.detail.clone().unwrap_or_default();
    let list = |k: &str| d.get(k).and_then(Value::as_array).cloned().unwrap_or_default();
    targets.extend(list("branches").iter().filter_map(Value::as_str).map(|b| (ClaimKind::Branch, b.to_string())));
    targets.extend(list("prs").iter().filter_map(Value::as_str).map(|p| (ClaimKind::Pr, p.to_string())));
    super::claim::hand_away(tx, loom, &targets, &format!("{} accepted {}", ack.from.label(), sent.id))?;
    Ok(())
}

/// What this laptop can say about itself, before the outbound rules cut it.
pub fn status_fields(r: &dyn Reader) -> Result<StatusAnswer> {
    let mut presence = Vec::new();
    let mut items = std::collections::BTreeMap::new();
    for s in r.live_sessions()?.into_iter().filter(|s| !s.is_guest()) {
        let status = super::room::presence(r, &s.id)?.map(|(st, _)| st).unwrap_or_else(|| "live".into());
        presence.push(PresenceRow { session: msg::session_label(&s), status });
        let runs =
            r.runs(&RunQuery { session_id: Some(s.id.clone()), states: super::live_states(), ..Default::default() })?;
        for w in runs.iter().filter_map(|run| run.work_id.clone()) {
            if let Some(work) = r.work(&w)? {
                items.insert(w.clone(), ItemRow { id: w, title: work.title, stage: work.stage.as_str().to_string() });
            }
        }
    }
    let mut usage = Vec::new();
    for w in ["five_hour", "seven_day"] {
        if let Some(s) = r.latest_usage(w)? {
            usage.push(UsageRow { window: s.window, pct: s.pct });
        }
    }
    Ok(StatusAnswer { presence: Some(presence), items: Some(items.into_values().collect()), usage: Some(usage) })
}

/// Answers a teammate's status question on its own, with only the fields the outbound rules allow.
fn answer_status(tx: &mut dyn Tx, ctx: &Ctx, env: &Envelope) -> Result<()> {
    let share = Share::from_config(&ctx.cfg.team.share)?;
    let answer = status_fields(&*tx)?.allowed(share);
    let loom = service(tx, ctx)?;
    let out = Outgoing {
        kind: TeamKind::Status,
        text: String::new(),
        reply_to: Some(env.id.clone()),
        detail: Some(serde_json::to_value(&answer)?),
        ..Default::default()
    };
    queue(tx, &loom, &env.from, &out)?;
    Ok(())
}

/// One held envelope as the owner reads it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Held {
    pub envelope: Envelope,
    pub why: String,
}

fn settled(r: &dyn Reader) -> Result<std::collections::BTreeSet<String>> {
    Ok(r.events(&EventQuery { kinds: vec![RELEASED.into(), DROPPED.into()], ..Default::default() })?
        .into_iter()
        .filter_map(|e| e.subject)
        .collect())
}

/// `loom team held`: the envelopes waiting for the owner. Only the owner reads them; an agent is refused.
pub fn held(r: &dyn Reader, ctx: &Ctx) -> Result<Vec<Held>> {
    if !ctx.is_human() {
        return Err(Error::refused("held team messages are the owner's to read and release"));
    }
    let done = settled(r)?;
    Ok(r.events(&EventQuery { kinds: vec![HELD.into()], ..Default::default() })?
        .iter()
        .filter(|e| e.subject.as_ref().is_none_or(|s| !done.contains(s)))
        .filter_map(|e| {
            Some(Held {
                envelope: envelope_of(e)?,
                why: e.data.get("why").and_then(Value::as_str).unwrap_or_default().to_string(),
            })
        })
        .collect())
}

fn need_held(r: &dyn Reader, ctx: &Ctx, id: &str) -> Result<Envelope> {
    held(r, ctx)?
        .into_iter()
        .map(|h| h.envelope)
        .find(|e| e.id == id.trim())
        .ok_or_else(|| Error::not_found("held team message", id))
}

/// `loom team release <id>`: the owner lets a held envelope in; it is delivered as if the rules had said so.
pub fn release(tx: &mut dyn Tx, ctx: &Ctx, id: &str) -> Result<Sent> {
    let ctx =
        ctx.as_owner("only the owner releases a held team message: `loom team release` in a terminal, or the board")?;
    let env = need_held(&*tx, &ctx, id)?;
    let loom = service(tx, &ctx)?;
    emit(
        tx,
        &ctx,
        ctx.event(RELEASED).subject(env.id.clone()).data(json!({"from": env.from.label(), "kind": env.kind})),
    )?;
    let local = match &env.reply_to {
        Some(r) => ours(&*tx, r)?.and_then(|(_, m)| m),
        None => None,
    };
    deliver(tx, &loom, &env, local)
}

/// `loom team drop <id>`: the owner turns a held envelope away; its text is not kept in the record.
pub fn drop_held(tx: &mut dyn Tx, ctx: &Ctx, id: &str, why: Option<&str>) -> Result<()> {
    let ctx = ctx.as_owner("only the owner drops a held team message")?;
    let env = need_held(&*tx, &ctx, id)?;
    let ev = ctx.event(DROPPED).subject(env.id.clone()).data(json!({
        "id": env.id, "from": env.from.label(), "kind": env.kind, "why": why.unwrap_or("the owner dropped it"),
    }));
    emit(tx, &ctx, ev)?;
    Ok(())
}

/// The teammate envelope a local message carries (`data.team`), when it came from another laptop.
pub fn origin(e: &Event) -> Option<(String, Address, TeamKind)> {
    let t = e.data.get("team")?;
    Some((
        t.get("id")?.as_str()?.to_string(),
        serde_json::from_value(t.get("from")?.clone()).ok()?,
        serde_json::from_value(t.get("kind")?.clone()).ok()?,
    ))
}
