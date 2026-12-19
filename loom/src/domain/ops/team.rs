//! The team room on this laptop: sending to a teammate or one of their sessions, and what a teammate's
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
use crate::domain::item_key::Labels;
use crate::domain::model::*;
use crate::domain::team::rules::{Action, Inbound, ItemRow, PresenceRow, Share, StatusAnswer, UsageRow, Verdict};
use crate::domain::team::{ACCEPTS_ITEM_LABELS, Address, Envelope, TeamKind, TeamTransport};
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
pub fn service<'a>(tx: &mut dyn Tx, ctx: &Ctx<'a>) -> Result<Ctx<'a>> {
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
    pub shared_work: Option<crate::contract::SharedId>,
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
    match out.kind {
        TeamKind::Request => super::settings::need_flag(&*tx, ctx.cfg, "team.asks", "asking a teammate")?,
        TeamKind::Handoff => super::settings::need_flag(&*tx, ctx.cfg, "team.handoffs", "handing work to a teammate")?,
        _ => {}
    }
    let from_session = match msg::me(&*tx, ctx)? {
        Some(m) => Some(msg::handle(&*tx, &Member::main(&m.session))?),
        None => None,
    };
    let detail = match out.kind {
        TeamKind::Handoff => super::team_handoff::context(&*tx, ctx, out.work.as_deref(), out.detail.clone())?,
        _ => out.detail.clone(),
    };
    let labels = Labels::load(&*tx)?;
    let asks_status = out.kind == TeamKind::Status && out.reply_to.is_none();
    let env = Envelope {
        id: super::new_id(ctx.now),
        from: Address { person: me(ctx), session: from_session },
        to: to.clone(),
        kind: out.kind,
        text: out.text.trim().to_string(),
        work: out.work.clone(),
        work_label: out
            .work
            .as_deref()
            .map(|w| labels.show(w))
            .filter(|l| out.work.as_deref() != Some(*l))
            .map(str::to_string),
        accepts: if asks_status { vec![ACCEPTS_ITEM_LABELS.to_string()] } else { vec![] },
        covered_by: out.covered_by.clone(),
        reply_to: out.reply_to.clone(),
        detail,
        shared_work: out.shared_work,
        sent_at: ctx.now,
    };
    env.check()?;
    // The local session it went out from: an accepted hand-over releases only that session's claims.
    let data = json!({"envelope": env, "msg": out.msg, "session": ctx.session_id});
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

/// Records envelopes as taken by the hub, so `pending` no longer lists them.
pub fn mark_pushed(tx: &mut dyn Tx, ctx: &Ctx, ids: &[String]) -> Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    emit(tx, ctx, ctx.event(PUSHED).data(json!({"ids": ids})))?;
    Ok(())
}

/// Where this laptop's pulls continue from.
pub fn cursor(r: &dyn Reader) -> Result<Option<String>> {
    r.meta(CURSOR)
}

/// Moves the pull cursor forward, never back (round 8): a numeric cursor older than the stored one is ignored.
pub fn set_cursor(tx: &mut dyn Tx, cursor: &str) -> Result<()> {
    let older = match (tx.meta(CURSOR)?.and_then(|c| c.parse::<u64>().ok()), cursor.parse::<u64>().ok()) {
        (Some(have), Some(new)) => new < have,
        _ => false,
    };
    if older {
        return Ok(());
    }
    tx.set_meta(CURSOR, cursor)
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

/// One envelope this laptop sent, as `team.queued` recorded it.
struct Ours {
    env: Envelope,
    /// The local message it went out as (`M-n`).
    msg: Option<String>,
    /// The local session that sent it.
    session: Option<String>,
}

/// The envelope this laptop sent that `id` names, when `from` is the person it went to. A reply or
/// ack binds to the teammate the original was for, so another teammate can't answer or accept for them.
fn ours(r: &dyn Reader, id: &str, from: &Address) -> Result<Option<Ours>> {
    let e = r.events(&EventQuery {
        kinds: vec![QUEUED.into()],
        subject: Some(id.to_string()),
        limit: Some(1),
        ..Default::default()
    })?;
    let s = |e: &Event, k: &str| e.data.get(k).and_then(Value::as_str).map(str::to_string);
    Ok(e.first()
        .and_then(|e| Some(Ours { env: envelope_of(e)?, msg: s(e, "msg"), session: s(e, "session") }))
        .filter(|o| o.env.to.person.eq_ignore_ascii_case(&from.person)))
}

/// The queued envelope a local message (`M-n`) went out as, when it went to a teammate.
pub fn queued_for(r: &dyn Reader, msg: &str, since: crate::clock::Ts) -> Result<Option<Envelope>> {
    Ok(r.events(&EventQuery { kinds: vec![QUEUED.into()], since: Some(since), ..Default::default() })?
        .iter()
        .find(|e| e.data.get("msg").and_then(Value::as_str) == Some(msg))
        .and_then(envelope_of))
}

/// `reply_to` names an envelope this laptop received from the same person: the sender's follow-up
/// to its own message (a cancel, a reroute).
fn theirs(r: &dyn Reader, id: &str, from: &Address) -> Result<bool> {
    let e = r.events(&EventQuery {
        kinds: vec![RECEIVED.into()],
        subject: Some(id.to_string()),
        limit: Some(1),
        ..Default::default()
    })?;
    Ok(e.first().is_some_and(|e| {
        e.data
            .get("from")
            .and_then(Value::as_str)
            .and_then(|f| Address::parse(f))
            .is_some_and(|a| a.person.eq_ignore_ascii_case(&from.person))
    }))
}

/// The local message that delivered teammate envelope `id`, if it was delivered.
fn delivered_as(r: &dyn Reader, id: &str, since: crate::clock::Ts) -> Result<Option<String>> {
    Ok(r.events(&EventQuery {
        kinds: vec![super::super::event::ty::MSG_SENT.into()],
        since: Some(since),
        ..Default::default()
    })?
    .iter()
    .find(|e| e.actor_id == ACTOR && e.data.get("team").and_then(|t| t.get("id")).and_then(Value::as_str) == Some(id))
    .map(|e| format!("M-{}", e.seq)))
}

/// Applies one arrived envelope, once: `Some(action)` for what the inbound rules did, `None` when loom answered it
/// itself (a status question).
pub fn receive(tx: &mut dyn Tx, ctx: &Ctx, env: &Envelope) -> Result<Option<Action>> {
    let loom = service(tx, ctx)?;
    if tx.has_dedupe(&format!("team.in:{}", safe_id(&env.id)))? {
        return Ok(Some(Action::Drop));
    }
    let checked = env.check().and_then(|_| {
        if env.to.person.eq_ignore_ascii_case(&me(ctx)) {
            Ok(())
        } else {
            Err(Error::refused(format!("it was for {}", env.to.person)))
        }
    });
    // A sender's follow-up to its own message counts as answering only when that message was let in
    // here; one to a held message waits with it (a cancel settles both), one to a message not let in is dropped.
    let since = ctx.now.minus(msg::WAITS_FOR);
    let mut follows: Option<String> = None;
    let answers = match &env.reply_to {
        Some(id) if ours(&*tx, id, &env.from)?.is_some() => true,
        Some(id) if theirs(&*tx, id, &env.from)? => {
            let delivered = delivered_as(&*tx, id, since)?.is_some();
            if !delivered {
                follows = Some(id.clone());
            }
            delivered
        }
        _ => false,
    };
    let verdict = match (checked, &follows) {
        (Err(e), _) => Verdict { action: Action::Drop, why: e.message },
        (Ok(()), Some(orig)) => match open_held(&*tx)?.into_iter().find(|h| h.envelope.id == *orig) {
            Some(h) if super::request::named(env.detail.as_ref()) == Some(super::request::Status::Cancelled) => {
                // Quick review: its held follow-ups go with it, so nothing is left stranded.
                for f in held_follow_ups(&*tx, &h.envelope)? {
                    dropped(tx, &loom, &f, "its sender cancelled the message it followed")?;
                }
                dropped(tx, &loom, &h.envelope, "its sender cancelled it")?;
                Verdict { action: Action::Drop, why: "a cancel of a message held here".into() }
            }
            Some(_) => Verdict { action: Action::Hold, why: "a follow-up to a message held here waits with it".into() },
            None => Verdict { action: Action::Drop, why: "a follow-up to a message that was not let in here".into() },
        },
        (Ok(()), None) => switched(&*tx, ctx, env, answers, Inbound::from_config(&ctx.cfg.team)?.decide(env, answers))?,
    };
    let id = safe_id(&env.id);
    let ev = loom.event(RECEIVED).subject(id.clone()).data(json!({
        "id": id, "from": safe_label(&env.from), "kind": env.kind, "action": verdict.action, "why": verdict.why,
    }));
    emit(tx, &loom, ev.dedupe(format!("team.in:{id}")))?;
    match verdict.action {
        Action::Drop => {
            dropped(tx, &loom, env, &verdict.why)?;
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
                    "a team {} from {} is held for you ({}); no agent sees it until you release it: `loom room team \
                     held`",
                    env.kind.as_str(),
                    env.from.label(),
                    verdict.why
                ),
            )?;
            Ok(Some(Action::Hold))
        }
        // One envelope this laptop can't deliver is dropped with a notice; it never fails the sync,
        // which would keep the cursor and block every later envelope.
        // Quick review: a store error aborts the sync (the cursor stays, so the envelope comes again); only an
        // envelope this laptop can't take is dropped, and what it half wrote is rolled back first.
        Action::Deliver => {
            tx.savepoint(ADMIT)?;
            match admit(tx, ctx, env) {
                Ok(a) => {
                    tx.release_savepoint(ADMIT)?;
                    Ok(if a == Admitted::Answered { None } else { Some(Action::Deliver) })
                }
                Err(e) if e.code == crate::error::ErrorCode::Internal => Err(e),
                Err(_) => {
                    tx.rollback_to(ADMIT)?;
                    tx.release_savepoint(ADMIT)?;
                    dropped(tx, &loom, env, "it could not be delivered here")?;
                    Ok(Some(Action::Drop))
                }
            }
        }
    }
}

const ADMIT: &str = "team_admit";

/// The owner's switches hold what the rules would deliver: a request (or a reply that answers nothing of
/// ours) while `team.asks` is off, a hand-over while `team.handoffs` is off.
fn switched(r: &dyn Reader, ctx: &Ctx, env: &Envelope, answers: bool, v: Verdict) -> Result<Verdict> {
    if v.action != Action::Deliver {
        return Ok(v);
    }
    let key = match env.kind {
        TeamKind::Request => "team.asks",
        TeamKind::Reply | TeamKind::Ack if !answers => "team.asks",
        TeamKind::Handoff => "team.handoffs",
        _ => return Ok(v),
    };
    if super::settings::flag(r, ctx.cfg, key)? {
        return Ok(v);
    }
    Ok(Verdict { action: Action::Hold, why: format!("{key} is off on this laptop") })
}

/// The held follow-ups of `orig` from its sender, then theirs, in arrival order: what waits on it.
fn held_follow_ups(r: &dyn Reader, orig: &Envelope) -> Result<Vec<Envelope>> {
    let open: Vec<Envelope> = open_held(r)?.into_iter().map(|h| h.envelope).collect();
    let mut out: Vec<Envelope> = Vec::new();
    let mut parents = vec![orig.id.clone()];
    while let Some(p) = parents.pop() {
        let next: Vec<Envelope> = open
            .iter()
            .filter(|e| {
                e.reply_to.as_deref() == Some(p.as_str())
                    && e.from.person.eq_ignore_ascii_case(&orig.from.person)
                    && !out.iter().any(|o| o.id == e.id)
            })
            .cloned()
            .collect();
        for e in next {
            parents.push(e.id.clone());
            out.push(e);
        }
    }
    let order: Vec<&str> = open.iter().map(|e| e.id.as_str()).collect();
    out.sort_by_key(|e| order.iter().position(|id| *id == e.id));
    Ok(out)
}

/// Records a drop: who, what kind and why, never the text; the owner gets a notice.
fn dropped(tx: &mut dyn Tx, loom: &Ctx, env: &Envelope, why: &str) -> Result<()> {
    let ev = loom.event(DROPPED).subject(safe_id(&env.id)).data(json!({
        "id": safe_id(&env.id), "from": safe_label(&env.from), "kind": env.kind, "why": why,
    }));
    emit(tx, loom, ev)?;
    notice(
        tx,
        loom,
        &format!(
            "loom dropped a team {} from {} ({why}); its text was not kept",
            env.kind.as_str(),
            safe_label(&env.from)
        ),
    )
}

/// An envelope's id as the record keeps it: itself when it passes the checks, else a digest, so nothing a
/// refused envelope carried lands in an event.
fn safe_id(id: &str) -> String {
    if !id.trim().is_empty() && id.len() <= 64 && crate::domain::mask::credential_in(id).is_none() {
        return id.to_string();
    }
    use sha2::Digest;
    let h: String = sha2::Sha256::digest(id.as_bytes()).iter().take(8).map(|b| format!("{b:02x}")).collect();
    format!("rejected-{h}")
}

/// A sender as the record names it: its address when that passes the checks, else only its person when that does.
fn safe_label(a: &Address) -> String {
    let ok = |s: &str| Address::parse(s).is_some() && crate::domain::mask::credential_in(s).is_none();
    if ok(&a.label()) {
        a.label()
    } else if ok(&a.person) {
        a.person.clone()
    } else {
        "a sender whose address failed the checks".to_string()
    }
}

/// What letting an envelope in did.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "as")]
pub enum Admitted {
    /// It reached the room as this local message.
    Delivered { sent: Sent },
    /// A status question loom answered itself; no agent saw it.
    Answered,
    /// A sender's follow-up cancelled its own message before anyone had it: both are dropped.
    Cancelled,
}

/// Lets an envelope in, whether the inbound rules delivered it or the owner released it: a status
/// question is answered by loom, an accepting ack from the teammate a hand-over went to releases its claims, a
/// sender's follow-up reaches whoever has its message, anything else reaches the room as data.
fn admit(tx: &mut dyn Tx, ctx: &Ctx, env: &Envelope) -> Result<Admitted> {
    let loom = service(tx, ctx)?;
    if env.kind == TeamKind::Status && env.reply_to.is_none() {
        answer_status(tx, ctx, env)?;
        return Ok(Admitted::Answered);
    }
    let since = ctx.now.minus(msg::WAITS_FOR);
    let ours = match &env.reply_to {
        Some(id) => ours(&*tx, id, &env.from)?,
        None => None,
    };
    if let Some(o) = &ours
        && env.kind == TeamKind::Ack
        && o.env.kind == TeamKind::Handoff
        && accepts(env)
    {
        handed_away(tx, &loom, o, env)?;
    }
    if ours.is_none()
        && let Some(id) = &env.reply_to
        && theirs(&*tx, id, &env.from)?
    {
        let local = delivered_as(&*tx, id, since)?;
        let cancels = super::request::named(env.detail.as_ref()) == Some(super::request::Status::Cancelled);
        if local.is_none() && cancels {
            // Still held (or never let in): the cancel settles it, and nobody is told about either.
            let open = held(&*tx, &Ctx { actor: super::self_actor(ctx.cfg), ..ctx.clone() })?;
            if let Some(h) = open.iter().find(|h| h.envelope.id == *id) {
                dropped(tx, &loom, &h.envelope, "its sender cancelled it")?;
            }
            dropped(tx, &loom, env, "a cancel of a message nobody here had")?;
            return Ok(Admitted::Cancelled);
        }
        return Ok(Admitted::Delivered { sent: deliver(tx, &loom, env, local, true)? });
    }
    Ok(Admitted::Delivered { sent: deliver(tx, &loom, env, ours.and_then(|o| o.msg), false)? })
}

/// An ack that accepts what it answers (`detail.accepted`).
fn accepts(env: &Envelope) -> bool {
    env.detail.as_ref().and_then(|d| d.get("accepted")).and_then(Value::as_bool) == Some(true)
}

/// A line to the owner from the team room: names and kinds, never a teammate's text.
fn notice(tx: &mut dyn Tx, loom: &Ctx, text: &str) -> Result<()> {
    msg::post(tx, loom, &Post { to: Some("owner".into()), text: text.to_string(), ..Default::default() })?;
    Ok(())
}

/// Puts a teammate's envelope in the room: to the session it names (else this laptop's orchestrator; a name with
/// no live session waits in its mailbox), as data from another laptop, never the owner's words. A reply to this
/// laptop's message is a reply to it, so it reaches the session that sent it; a sender's follow-up to its own
/// message (`follow_up`) reaches whoever got that message.
fn deliver(tx: &mut dyn Tx, loom: &Ctx, env: &Envelope, local: Option<String>, follow_up: bool) -> Result<Sent> {
    let kind = match env.kind {
        TeamKind::Fyi | TeamKind::Status => Kind::Fyi,
        TeamKind::Request => Kind::Request,
        TeamKind::Reply | TeamKind::Ack => Kind::Reply,
        TeamKind::Handoff => Kind::Handoff,
    };
    // Review of #113 (M2): each laptop numbers its own items, so a teammate's id names an item here only when it is a
    // team outcome (one id on every board), or when the envelope answers this laptop's own message about its item.
    let answers_ours = local.is_some() && !follow_up;
    let mut work = None;
    if let Some(w) = &env.work
        && outcome(&*tx, w)?.is_some()
        && (answers_ours || is_team_outcome(&*tx, w)?)
    {
        work = Some(w.clone());
    }
    let status = (env.kind == TeamKind::Status)
        .then(|| env.detail.clone().and_then(|d| serde_json::from_value::<StatusAnswer>(d).ok()))
        .flatten();
    // A hand-over of an item this board doesn't have stays a hand-over; accepting it makes the item here. A status
    // answer keeps only the shape this laptop reads, whatever a later one added.
    let detail = match (&kind, &work, &env.detail) {
        (Kind::Handoff, None, d) => {
            let mut d = d.clone().unwrap_or_else(|| json!({}));
            d["team_work"] = json!(env.work);
            if let Some(label) = &env.work_label {
                d["team_work_label"] = json!(label);
            }
            Some(d)
        }
        _ if env.kind == TeamKind::Status => status.as_ref().map(serde_json::to_value).transpose()?,
        (_, _, d) => d.clone(),
    };
    let text = match &env.covered_by {
        Some(d) => format!("{} (covered by {d} on {}'s board)", env.text, env.from.person),
        None => env.text.clone(),
    };
    let text = match status {
        Some(a) if text.trim().is_empty() => a.text(&env.from.label()),
        _ if text.trim().is_empty() => format!("{} from {}", env.kind.as_str(), env.from.label()),
        _ => text,
    };
    let reply_to = local.filter(|_| kind == Kind::Reply);
    let mut team = json!({"id": env.id, "from": env.from, "kind": env.kind, "work": env.work,
        "shared_work": env.shared_work, "reply_to": env.reply_to});
    if let Some(label) = &env.work_label {
        team["work_label"] = json!(label);
    }
    let p = Post {
        kind: if reply_to.is_none() && kind == Kind::Reply { Kind::Fyi } else { kind },
        to: if reply_to.is_some() { None } else { Some(target(&*tx, loom, env)?) },
        text,
        work,
        shared_work: env.shared_work,
        follow_up: follow_up && reply_to.is_some(),
        reply_to,
        detail,
        team: Some(team),
        ..Default::default()
    };
    msg::post(tx, loom, &p)
}

/// Where a teammate's envelope goes here: the session it names when that is a session or a name the room keeps mail
/// for, else this laptop's orchestrator, else its most recently active live session (most laptops never
/// name an orchestrator, and mail to the role waited unread); the orchestrator mailbox only when no session is live.
/// A role, `all`, the owner, or a name the room can't take is never a target.
fn target(r: &dyn Reader, loom: &Ctx, env: &Envelope) -> Result<String> {
    if let Some(s) = &env.to.session
        && matches!(msg::To::parse(r, loom, s), Ok(msg::To::Session(_) | msg::To::Mailbox(_)))
    {
        return Ok(s.clone());
    }
    let live: Vec<_> = r.live_sessions()?.into_iter().filter(|s| !s.is_guest()).collect();
    if let Some(o) = live.iter().find(|s| s.is_orchestrator) {
        return Ok(o.id.clone());
    }
    Ok(live.into_iter().max_by_key(|s| s.last_seen_at).map(|s| s.id).unwrap_or_else(|| "orchestrator".into()))
}

/// A teammate accepted this laptop's hand-over: the claims it named leave the session that sent it (the receiver's
/// laptop moved them to its own on accept). Another live local session's claim stays, as a local handoff keeps it.
fn handed_away(tx: &mut dyn Tx, loom: &Ctx, sent: &Ours, ack: &Envelope) -> Result<()> {
    let Some(work) = &sent.env.work else { return Ok(()) };
    let mut targets = vec![(ClaimKind::Work, work.clone())];
    let d = sent.env.detail.clone().unwrap_or_default();
    let list = |k: &str| d.get(k).and_then(Value::as_array).cloned().unwrap_or_default();
    targets.extend(list("branches").iter().filter_map(Value::as_str).map(|b| (ClaimKind::Branch, b.to_string())));
    targets.extend(list("prs").iter().filter_map(Value::as_str).map(|p| (ClaimKind::Pr, p.to_string())));
    let why = format!("{} accepted {}", ack.from.label(), sent.env.id);
    super::claim::hand_away(tx, loom, sent.session.as_deref(), &targets, &why)?;
    // A team outcome moves on the hub (it reassigns it to the teammate who accepted); a local item leaves
    // this board and carries on on theirs.
    if !is_team_outcome(&*tx, work)?
        && let Some(w) = outcome(&*tx, work)?
        && !matches!(w.state, WorkState::Done | WorkState::Cancelled)
    {
        super::work::cancel(tx, loom, work, &format!("handed over to {}, who accepted it", ack.from.person))?;
    }
    Ok(())
}

/// A team board outcome's id (`TEAM-12`): its prefix is the linked hub's.
pub fn is_team_outcome(r: &dyn Reader, id: &str) -> Result<bool> {
    let prefix = hub_key(r)?;
    Ok(prefix.is_some_and(|p| id.split_once('-').is_some_and(|(x, n)| x == p && n.parse::<i64>().is_ok_and(|n| n > 0))))
}

/// The item a team id names on this board: only the item with exactly that id, never one a local label names. A
/// teammate's ids and the hub's are theirs; this board's labels mean nothing there.
pub fn outcome(r: &dyn Reader, id: &str) -> Result<Option<Work>> {
    Ok(r.work(id)?.filter(|w| w.id == id))
}

/// The key the linked team hub gives its outcomes.
pub fn hub_key(r: &dyn Reader) -> Result<Option<String>> {
    r.meta("link.prefix")
}

/// Refuses `key` for local items when the linked hub's outcomes take it: a local label would then name a team id.
pub fn refuse_hub_key(r: &dyn Reader, key: &str) -> Result<()> {
    match hub_key(r)? {
        Some(hub) if hub.eq_ignore_ascii_case(key) => Err(Error::usage(format!(
            "{key} is the team hub's key: its outcomes are {hub}-n, so local items take another key"
        ))),
        _ => Ok(()),
    }
}

/// Accepting a teammate's hand-over of an item this board doesn't have makes it here: a team outcome under
/// its team id, any other item as a new local item that says where it came from. Returns its id here.
pub fn take_over(
    tx: &mut dyn Tx,
    ctx: &Ctx,
    theirs: &str,
    their_label: Option<&str>,
    from: &str,
    title: Option<&str>,
    note: &str,
) -> Result<String> {
    if let Some(w) = outcome(&*tx, theirs)?
        && is_team_outcome(&*tx, theirs)?
    {
        return Ok(w.id);
    }
    let title = title
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("{from}'s {}", their_label.unwrap_or(theirs)));
    let input = crate::domain::input::WorkCreate {
        title,
        body_md: format!("Handed over by {from} (their {}).\n\n{note}", their_label.unwrap_or(theirs)),
        kind: Some(WorkType::Feature),
        horizon: Some(Horizon::Now),
        ..Default::default()
    };
    if is_team_outcome(&*tx, theirs)? {
        let num: i64 = theirs.rsplit_once('-').and_then(|(_, n)| n.parse().ok()).unwrap_or(0);
        return Ok(super::work::create_team(tx, ctx, &input, theirs, num)?.work.id);
    }
    Ok(super::work::create(tx, ctx, &input)?.work.id)
}

/// A line to the owner from the team room, as loom's team service (a held team board assignment).
pub fn tell_owner(tx: &mut dyn Tx, ctx: &Ctx, text: &str) -> Result<()> {
    let loom = service(tx, ctx)?;
    notice(tx, &loom, text)
}

/// What this laptop can say about itself, before the outbound rules cut it.
pub fn status_fields(r: &dyn Reader) -> Result<StatusAnswer> {
    let labels = Labels::load(r)?;
    let mut presence = Vec::new();
    let mut items = std::collections::BTreeMap::new();
    for s in r.live_sessions()?.into_iter().filter(|s| !s.is_guest()) {
        let status = super::room::presence(r, &s.id)?.map(|(st, _)| st).unwrap_or_else(|| "live".into());
        let label = msg::session_label(&s);
        let session =
            if crate::domain::mask::credential_in(&label).is_some() { "(withheld)".to_string() } else { label };
        presence.push(PresenceRow { session, status });
        let runs =
            r.runs(&RunQuery { session_id: Some(s.id.clone()), states: super::live_states(), ..Default::default() })?;
        let claimed = r.claims(Some(&s.id))?.into_iter().filter(|c| c.kind == ClaimKind::Work).map(|c| c.target);
        for w in runs.iter().filter_map(|run| run.work_id.clone()).chain(claimed) {
            if items.contains_key(&w) {
                continue;
            }
            if let Some(work) = r.work(&w)? {
                // A title that looks like a credential is withheld, never sent.
                let title = if crate::domain::mask::credential_in(&work.title).is_some() {
                    "(title withheld: it looks like it carries a credential)".to_string()
                } else {
                    work.title
                };
                let label = Some(labels.show(&w)).filter(|l| *l != w).map(str::to_string);
                items.insert(w.clone(), ItemRow { id: w, label, title, stage: work.stage.as_str().to_string() });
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
    let mut answer = status_fields(&*tx)?.allowed(share);
    if !env.accepts.iter().any(|a| a == ACCEPTS_ITEM_LABELS) {
        answer = answer.without_labels();
    }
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
    open_held(r)
}

/// The held envelopes not yet released or dropped.
fn open_held(r: &dyn Reader) -> Result<Vec<Held>> {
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

/// `loom room team release <id>`: the owner lets a held envelope in; it is applied as if the rules had delivered it
/// (`admit`): a status question is answered, an accepting ack releases its hand-over's claims.
pub fn release(tx: &mut dyn Tx, ctx: &Ctx, id: &str) -> Result<Admitted> {
    let ctx = ctx.as_owner(
        "only the owner releases a held team message: `loom room team release` in a terminal, or the board",
    )?;
    let env = need_held(&*tx, &ctx, id)?;
    // Quick review: its held follow-ups are released with it, in arrival order, each let in as delivery would.
    let follow_ups = held_follow_ups(&*tx, &env)?;
    let mut first = None;
    for e in std::iter::once(&env).chain(&follow_ups) {
        let ev = ctx.event(RELEASED).subject(e.id.clone()).data(json!({"from": e.from.label(), "kind": e.kind}));
        emit(tx, &ctx, ev)?;
        let admitted = admit(tx, &ctx, e)?;
        first.get_or_insert(admitted);
    }
    Ok(first.expect("the released envelope"))
}

/// `loom team drop <id>`: the owner turns a held envelope away; its text is not kept in the record.
pub fn drop_held(tx: &mut dyn Tx, ctx: &Ctx, id: &str, why: Option<&str>) -> Result<()> {
    let ctx = ctx.as_owner("only the owner drops a held team message")?;
    let env = need_held(&*tx, &ctx, id)?;
    // Quick review: its held follow-ups go with it.
    let follow_ups = held_follow_ups(&*tx, &env)?;
    for e in std::iter::once(&env).chain(&follow_ups) {
        let ev = ctx.event(DROPPED).subject(e.id.clone()).data(json!({
            "id": e.id, "from": e.from.label(), "kind": e.kind, "why": why.unwrap_or("the owner dropped it"),
        }));
        emit(tx, &ctx, ev)?;
    }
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
