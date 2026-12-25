//! Guests: a room member that is not a Claude Code session on this machine, such as the owner's session in
//! the Claude desktop app. The owner adds one by name from a terminal (`loom room guest add`); it holds a bearer
//! token for the board's `/api/guest` routes only, and it speaks and is reached in the room as itself.
//!
//! A guest is a session row (`guest:<key>`, named as added) with no runs and no hooks, so the room's routing by name,
//! mailboxes and replies reach it unchanged. Its access is the newest `guest.added` for its key unless a later
//! `guest.revoked` ended it or its `until` passed; only the SHA-256 of its token is recorded.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::msg::{self, Kind, Member, Message, Post, Sent};
use super::{Ctx, emit};
use crate::clock::Ts;
use crate::config::Config;
use crate::domain::event::ty;
use crate::domain::model::*;
use crate::error::{Error, Result};
use crate::store::{EventQuery, Reader, Tx};

/// Every guest acts as this agent actor, in its own session: what it writes is never the owner's.
pub const ACTOR: &str = "agent:guest";
/// Starts every guest token, so the credential checks know one (`mask::TOKEN_PREFIXES`).
pub const TOKEN_PREFIX: &str = "loomg_";
/// The room messages `GET /api/guest/room` shows besides the unread ones.
pub const RECENT: usize = 30;
const NAME_MAX: usize = 40;
const RESERVED: &[&str] = &["all", "owner", "parent", "orchestrator", "supervisor", "guest"];

/// One guest as `loom room guest list` shows it; never its token or the token's hash.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Guest {
    pub name: String,
    pub session_id: String,
    /// When the owner added it or last refreshed its token.
    pub created: Ts,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<Ts>,
    /// Its last call to the guest API.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen: Option<Ts>,
    /// `active`, `revoked` or `expired`.
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<Ts>,
    pub added_by: String,
}

impl Guest {
    pub fn active(&self) -> bool {
        self.state == "active"
    }
}

/// `loom room guest add`: the guest and the token, printed once.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Added {
    pub guest: Guest,
    pub token: String,
    pub link: String,
}

/// The token's SHA-256 as hex: all that is recorded of it.
pub fn hash(token: &str) -> String {
    Sha256::digest(token.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

fn key(name: &str) -> String {
    name.to_ascii_lowercase()
}

pub fn session_id(name: &str) -> String {
    format!("{GUEST_SESSION_PREFIX}{}", key(name))
}

struct Record {
    guest: Guest,
    token_sha256: String,
}

fn records(r: &dyn Reader, now: Ts) -> Result<BTreeMap<String, Record>> {
    let events = r.events(&EventQuery {
        kinds: vec![ty::GUEST_ADDED.to_string(), ty::GUEST_REVOKED.to_string()],
        ..Default::default()
    })?;
    let mut out: BTreeMap<String, Record> = BTreeMap::new();
    for e in events {
        let Some(k) = e.subject.clone() else { continue };
        let s = |f: &str| e.data.get(f).and_then(Value::as_str).map(str::to_string);
        if e.kind == ty::GUEST_ADDED {
            let guest = Guest {
                name: s("name").unwrap_or_else(|| k.clone()),
                session_id: s("session").unwrap_or_else(|| session_id(&k)),
                created: e.ts,
                until: s("until").and_then(|u| u.parse().ok()),
                last_seen: None,
                state: "active".into(),
                ended_at: None,
                added_by: e.actor_id.clone(),
            };
            out.insert(k, Record { guest, token_sha256: s("token_sha256").unwrap_or_default() });
        } else if let Some(rec) = out.get_mut(&k).filter(|rec| rec.guest.ended_at.is_none()) {
            rec.guest.state = if s("reason").as_deref() == Some("expired") { "expired" } else { "revoked" }.into();
            rec.guest.ended_at = Some(e.ts);
        }
    }
    for rec in out.values_mut() {
        let g = &mut rec.guest;
        if g.ended_at.is_none() && g.until.is_some_and(|u| now >= u) {
            g.state = "expired".into();
        }
        g.last_seen = super::room::presence(r, &g.session_id)?.map(|(_, at)| at);
    }
    Ok(out)
}

/// Every guest ever added, newest first.
pub fn list(r: &dyn Reader, now: Ts) -> Result<Vec<Guest>> {
    let mut all: Vec<Guest> = records(r, now)?.into_values().map(|rec| rec.guest).collect();
    all.sort_by(|a, b| b.created.cmp(&a.created).then(a.name.cmp(&b.name)));
    Ok(all)
}

/// The active guest holding `token`, if any.
pub fn by_token(r: &dyn Reader, now: Ts, token: &str) -> Result<Option<Guest>> {
    if !token.starts_with(TOKEN_PREFIX) {
        return Ok(None);
    }
    let want = hash(token);
    Ok(records(r, now)?
        .into_values()
        .find(|rec| rec.guest.active() && same(&rec.token_sha256, &want))
        .map(|rec| rec.guest))
}

fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn valid_name(cfg: &Config, name: &str) -> Result<()> {
    let ok = !name.is_empty()
        && name.chars().count() <= NAME_MAX
        && name.chars().all(|c| c.is_ascii_alphanumeric() || "-_".contains(c))
        && name.chars().any(|c| c.is_ascii_alphabetic());
    if !ok {
        return Err(Error::usage(format!(
            "a guest's name is 1 to {NAME_MAX} letters, digits, '-' or '_', with a letter: what `--to` names it"
        )));
    }
    if RESERVED.iter().any(|r| r.eq_ignore_ascii_case(name)) || msg::names_owner(cfg, name) {
        return Err(Error::usage(format!("{name:?} already means something to `--to`; pick another name")));
    }
    Ok(())
}

/// Adds a guest, or gives an existing one a new token (the old one stops working) and a new `until`.
/// `token_sha256` is the hash of the token the caller generated and prints once.
pub fn add(tx: &mut dyn Tx, ctx: &Ctx, name: &str, until: Option<Ts>, token_sha256: &str) -> Result<Guest> {
    let ctx = ctx.as_owner_for(
        crate::owner::Act::Grant,
        &format!("let the guest {} into loom's room", name.trim()),
        "only the owner adds a guest: `loom room guest add <name>` in a terminal",
    )?;
    let name = name.trim();
    valid_name(ctx.cfg, name)?;
    if until.is_some_and(|u| u <= ctx.now) {
        return Err(Error::usage("--until is in the past"));
    }
    let sid = session_id(name);
    let taken = tx
        .live_sessions()?
        .into_iter()
        .any(|s| s.id != sid && s.name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(name)));
    if taken {
        return Err(Error::refused(format!(
            "a live session is called {name:?}; its messages would reach both. Pick another name"
        )));
    }
    let data = json!({
        "name": name,
        "session": sid,
        "until": until.map(|u| u.to_string()),
        "token_sha256": token_sha256,
    });
    emit(tx, &ctx, ctx.event(ty::GUEST_ADDED).subject(key(name)).data(data))?;
    msg::deliver_held(tx, &ctx, &msg::ended_box(&sid), &sid)?;
    find(&*tx, ctx.now, name)
}

fn find(r: &dyn Reader, now: Ts, name: &str) -> Result<Guest> {
    records(r, now)?.remove(&key(name)).map(|rec| rec.guest).ok_or_else(|| Error::not_found("guest", name))
}

/// Ends a guest's access at once: its token stops working and it leaves the room.
pub fn revoke(tx: &mut dyn Tx, ctx: &Ctx, name: &str) -> Result<Guest> {
    let ctx = ctx.as_owner("only the owner revokes a guest: `loom room guest revoke <name>` in a terminal")?;
    let g = find(&*tx, ctx.now, name.trim())?;
    if g.ended_at.is_none() {
        end(tx, &ctx, &g, "revoked")?;
    }
    find(&*tx, ctx.now, name.trim())
}

fn end(tx: &mut dyn Tx, ctx: &Ctx, g: &Guest, reason: &str) -> Result<()> {
    let data = json!({"session": g.session_id, "reason": reason});
    emit(tx, ctx, ctx.event(ty::GUEST_REVOKED).subject(key(&g.name)).data(data))?;
    Ok(())
}

/// Ends the guests whose `until` passed, so they leave the room (`run::sweep`).
pub fn sweep(tx: &mut dyn Tx, ctx: &Ctx) -> Result<()> {
    for g in list(&*tx, ctx.now)?.into_iter().filter(|g| g.state == "expired" && g.ended_at.is_none()) {
        end(tx, ctx, &g, "expired")?;
    }
    Ok(())
}

/// The context a guest's API call acts in: its own session, as the guest actor, never under a grant.
pub fn ctx<'a>(cfg: &'a Config, now: Ts, g: &Guest) -> Ctx<'a> {
    Ctx {
        cfg,
        now,
        actor: Actor {
            id: ACTOR.into(),
            kind: ActorKind::Agent,
            name: Some(g.name.clone()),
            gh_login: None,
            linear_id: None,
            is_self: false,
        },
        session_id: Some(g.session_id.clone()),
        run_id: None,
        source: Source::Ui,
        grant: None,
        on_behalf_of: None,
    }
}

/// A guest call is its sign of life: `busy` after it sent something, `idle` after a read; `quiet` follows from
/// silence as for a session.
pub fn seen(tx: &mut dyn Tx, ctx: &Ctx, busy: bool) -> Result<()> {
    let Some(sid) = ctx.session_id.as_deref() else { return Ok(()) };
    super::session::touch(tx, ctx, sid)?;
    super::room::touch_presence(tx, sid, if busy { "busy" } else { "idle" }, ctx.now)
}

/// A room member as a guest sees it: who, what kind, and whether it is around.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GuestMember {
    pub handle: String,
    pub kind: String,
    pub status: String,
    pub last_seen_at: Ts,
}

/// `GET /api/guest/room`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GuestRoom {
    pub me: String,
    pub members: Vec<GuestMember>,
    /// Its unread messages in full, oldest first.
    pub unread: Vec<Message>,
    /// The last day's messages to it, to all, or from it, at most `RECENT`, oldest first.
    pub recent: Vec<Message>,
}

fn me(ctx: &Ctx) -> Result<Member> {
    ctx.session_id.as_deref().map(Member::main).ok_or_else(|| Error::internal("a guest call without its session"))
}

pub fn room(r: &dyn Reader, ctx: &Ctx) -> Result<GuestRoom> {
    let me = me(ctx)?;
    let name = msg::handle(r, &me)?;
    let members = super::room::who(r, ctx, false)?
        .members
        .into_iter()
        .map(|m| GuestMember { handle: m.handle, kind: m.kind, status: m.status, last_seen_at: m.last_seen_at })
        .collect();
    let sent = r.events(&EventQuery {
        kinds: vec![ty::MSG_SENT.to_string()],
        since: Some(ctx.now.minus(msg::BROADCAST_FOR)),
        newest_first: true,
        ..Default::default()
    })?;
    let mut recent: Vec<Message> = sent
        .iter()
        .map(msg::outgoing)
        .filter(|m| {
            m.to.eq_ignore_ascii_case("all")
                || m.to.eq_ignore_ascii_case(&name)
                || m.recipients.contains(&me.session)
                || m.from_session.as_deref() == Some(me.session.as_str())
        })
        .take(RECENT)
        .collect();
    recent.reverse();
    Ok(GuestRoom { me: name, members, unread: msg::list_for(r, ctx.now, &me, false)?, recent })
}

/// `POST /api/guest/messages`.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct GuestPost {
    #[serde(default)]
    pub to: Option<String>,
    pub text: String,
    #[serde(default)]
    pub reply_to: Option<String>,
    /// `fyi` (the default) or `request`; with `reply_to` it is always a reply, to that message's sender.
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub work: Option<String>,
}

/// Says, asks or replies as the guest, through the room's one posting path (its credential and size checks too).
pub fn post(tx: &mut dyn Tx, ctx: &Ctx, p: GuestPost) -> Result<Sent> {
    let blank = |v: &Option<String>| v.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    let (to, reply_to, work) = (blank(&p.to), blank(&p.reply_to), blank(&p.work));
    let kind = match (reply_to.is_some(), p.kind.as_deref().map(str::trim)) {
        (_, Some(k)) if !["", "fyi", "request", "reply"].contains(&k) => {
            return Err(Error::usage(format!("unknown message kind {k:?}: fyi or request")));
        }
        (true, _) => Kind::Reply,
        (false, Some("request")) => Kind::Request,
        (false, _) => Kind::Fyi,
    };
    if to.is_none() && reply_to.is_none() {
        return Err(Error::usage(
            "who is it for? `to` names a member (as the room lists it), owner or all; `reply_to` answers a message \
             (M-n)",
        ));
    }
    msg::post(tx, ctx, &Post { kind, to, text: p.text, work, reply_to, ..Default::default() })
}

/// Marks the guest's unread messages up to `M-<upto>` seen (all of them without `upto`); the ids it marked.
pub fn mark_read(tx: &mut dyn Tx, ctx: &Ctx, upto: Option<i64>) -> Result<Vec<String>> {
    let me = me(ctx)?;
    let unread = msg::list_for(&*tx, ctx.now, &me, false)?;
    let number = |id: &str| id.strip_prefix("M-").and_then(|n| n.parse::<i64>().ok()).unwrap_or(i64::MAX);
    let ids: Vec<String> =
        unread.iter().filter(|m| upto.is_none_or(|u| number(&m.id) <= u)).map(|m| m.id.clone()).collect();
    if ids.is_empty() {
        return Ok(ids);
    }
    msg::mark_seen(tx, ctx, &me, &ids)
}
