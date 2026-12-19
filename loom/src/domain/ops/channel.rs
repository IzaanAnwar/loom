//! The room as channels: All, Needs you (messages to the owner), one per repo and one per item with talk
//! in the `room.window`. A channel's stream is its top-level messages, a page at a time, each with its reply count;
//! its open requests; and one-line cards for the items, decisions, PRs and files the messages mention. The owner's
//! unread count per channel comes from a read cursor (the last seq they read there), kept in meta.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;
use serde_json::Value;

use super::msg::{self, Kind, Message};
use super::{Ctx, artefact, settings};
use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::model::*;
use crate::error::{Error, Result};
use crate::store::{EventQuery, Reader, Tx};

const READ: &str = "room.read.";
/// Rows one stream page or channel list reads at most, whatever the window holds.
const SCAN_CAP: usize = 5000;
const BATCH: usize = 400;

pub const ALL: &str = "all";
pub const OWNER: &str = "owner";

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Channel {
    /// `all`, `owner`, `repo:<name>` or a work id.
    pub id: String,
    pub label: String,
    /// all, owner, repo or item.
    pub kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stage: Option<String>,
    pub messages: usize,
    pub unread: usize,
    /// Unread messages that name the owner (`@owner`, `@me` or the owner's name) or are addressed to them.
    pub mentions: usize,
    /// Requests and handoffs nobody answered yet.
    pub open: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_at: Option<Ts>,
}

/// What a channel is, parsed from its id.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Spec {
    All,
    Owner,
    Repo(String),
    Item(String),
    /// A shared item's thread (`shared:<ULID>`): messages naming it, a teammate's or this laptop's.
    Shared(String),
    /// The owner's desk thread with a session or everyone (`ops::desk`), for its read cursor.
    Desk(String),
}

impl Spec {
    /// `channel` read once: an item channel names its item by the id it was created with, whichever label it was
    /// opened by, and that id keys its posts and its read cursor. Returns the spec and the channel's key.
    fn of(r: &dyn Reader, channel: &str) -> Result<(Spec, String)> {
        Ok(match Spec::parse(channel)? {
            Spec::Item(w) => {
                let id = r.resolve_work_id(&w)?.unwrap_or(w);
                (Spec::Item(id.clone()), id)
            }
            spec => (spec, channel.to_string()),
        })
    }

    fn parse(id: &str) -> Result<Spec> {
        Ok(match id {
            ALL | "" => Spec::All,
            OWNER => Spec::Owner,
            _ if id.starts_with(super::desk::PREFIX) && id.len() > super::desk::PREFIX.len() => {
                Spec::Desk(id[super::desk::PREFIX.len()..].to_string())
            }
            _ if id.starts_with("repo:") && id.len() > 5 => Spec::Repo(id[5..].to_string()),
            _ if id.parse::<crate::contract::SharedId>().is_ok() => Spec::Shared(id.to_string()),
            _ if id.contains('-') => Spec::Item(id.to_string()),
            _ => {
                return Err(Error::usage(format!(
                    "unknown channel {id:?}: all, owner, repo:<name>, desk:<session|all>, an item id or a shared item id"
                )));
            }
        })
    }
}

/// The work facts a message's channels need, looked up once per item.
#[derive(Default)]
struct Works(BTreeMap<String, Option<Work>>);

impl Works {
    fn get(&mut self, r: &dyn Reader, id: &str) -> Result<Option<&Work>> {
        if !self.0.contains_key(id) {
            self.0.insert(id.to_string(), r.work(id)?);
        }
        Ok(self.0[id].as_ref())
    }
}

fn is_owner(ctx: &Ctx, m: &Message) -> bool {
    m.from_session.is_none() && m.from_actor == ctx.cfg.me.id
}

fn to_owner(e: &Event) -> bool {
    e.data.get("to_owner").and_then(Value::as_bool) == Some(true)
}

fn reply_to(e: &Event) -> Option<&str> {
    e.data.get("reply_to").and_then(Value::as_str)
}

/// A repo's one channel name: its configured short name (`acme-domains` and `domains` are both
/// `domains`), whichever way a message or item names it.
fn repo_channel(cfg: &crate::config::Config, repo: &str) -> String {
    match cfg.gh.resolve_service(repo) {
        Some((_, name)) => cfg.gh.short_name(&name).to_string(),
        None => cfg.gh.short_name(repo).to_string(),
    }
}

/// Whether a message is from loom itself (an overlap notice, an escalation): the board keeps those quiet unless
/// the owner asks to see them.
/// A message for the owner: addressed to them, or naming them with `@owner`, `@me` or `@<their name>`.
pub fn names_owner(ctx: &Ctx, m: &Message) -> bool {
    if m.to.eq_ignore_ascii_case(OWNER) || m.to.eq_ignore_ascii_case("owner") {
        return true;
    }
    let mut handles = vec!["owner".to_string(), "me".to_string(), ctx.cfg.me.id.to_lowercase()];
    if let Some(n) = ctx.cfg.me.name.as_deref() {
        handles.push(n.to_lowercase());
        handles.extend(n.split_whitespace().next().map(str::to_lowercase));
    }
    m.text.split(|c: char| c.is_whitespace() || "()[]{},;\"'`<>".contains(c)).any(|w| {
        w.strip_prefix('@')
            .map(|h| h.trim_end_matches(['.', ':', '!', '?']).to_lowercase())
            .is_some_and(|h| handles.iter().any(|x| *x == h))
    })
}

/// loom's own word (an overlap, an escalation, a held envelope): kept out of the channels unless asked for. A
/// teammate's message, though loom delivers it, is the teammate's word and shows like any other.
pub fn is_notice(e: &Event) -> bool {
    e.actor_id.starts_with("service:") && super::team::origin(e).is_none()
}

/// The channels a top-level message is in. A message on the owner's desk is private: besides its desk thread it is
/// only in its item's channel, and the owner's word to everyone is in All as well.
fn channels_of(
    r: &dyn Reader,
    ctx: &Ctx,
    works: &mut Works,
    e: &Event,
    m: &Message,
    desk: Option<&str>,
) -> Result<Vec<String>> {
    if desk.is_some() {
        let all = (desk == Some(super::desk::EVERYONE)).then(|| ALL.to_string());
        let owner = to_owner(e).then(|| OWNER.to_string());
        let shared = m.shared_work.clone().filter(|_| m.work.is_none());
        return Ok(all.into_iter().chain(owner).chain(m.work.iter().cloned()).chain(shared).collect());
    }
    let mut out = vec![ALL.to_string()];
    if to_owner(e) {
        out.push(OWNER.to_string());
    }
    if let Some(repo) = m.to.strip_prefix("repo:") {
        out.push(format!("repo:{}", repo_channel(ctx.cfg, repo)));
    }
    if let Some(w) = &m.work {
        if let Some(repo) = works.get(r, w)?.and_then(|w| w.repo.clone()) {
            out.push(format!("repo:{}", repo_channel(ctx.cfg, &repo)));
        }
        out.push(w.clone());
    }
    // A shared item with no local item here (a teammate's thread) is a channel of its own.
    out.extend(m.shared_work.clone().filter(|_| m.work.is_none()));
    let mut seen = BTreeSet::new();
    out.retain(|c| seen.insert(c.clone()));
    Ok(out)
}

fn in_spec(
    r: &dyn Reader,
    ctx: &Ctx,
    works: &mut Works,
    e: &Event,
    m: &Message,
    spec: &Spec,
    desk: Option<&str>,
) -> Result<bool> {
    let everyone = desk == Some(super::desk::EVERYONE);
    if desk.is_some()
        && !(matches!(spec, Spec::Item(_) | Spec::Shared(_) | Spec::Owner) || everyone && matches!(spec, Spec::All))
    {
        return Ok(false);
    }
    Ok(match spec {
        Spec::Desk(_) => false,
        Spec::All => true,
        Spec::Owner => to_owner(e),
        Spec::Item(w) => m.work.as_deref() == Some(w.as_str()),
        Spec::Shared(id) => m.shared_work.as_deref() == Some(id.as_str()),
        Spec::Repo(repo) => {
            let repo = repo_channel(ctx.cfg, repo);
            m.to.strip_prefix("repo:").is_some_and(|to| repo_channel(ctx.cfg, to) == repo)
                || match &m.work {
                    Some(w) => {
                        works.get(r, w)?.and_then(|w| w.repo.clone()).is_some_and(|x| repo_channel(ctx.cfg, &x) == repo)
                    }
                    None => false,
                }
        }
    })
}

fn cursors(r: &dyn Reader) -> Result<BTreeMap<String, i64>> {
    Ok(r.meta_prefix(READ)?
        .into_iter()
        .filter_map(|(k, v)| Some((k.strip_prefix(READ)?.to_string(), v.parse().ok()?)))
        .collect())
}

/// The window's messages, oldest first, bounded by `SCAN_CAP`.
pub(super) fn window(r: &dyn Reader, ctx: &Ctx) -> Result<Vec<Event>> {
    let days = settings::duration(r, ctx.cfg, "room.window")?;
    let mut sent = r.events(&EventQuery {
        kinds: vec![ty::MSG_SENT.to_string()],
        since: Some(ctx.now.minus(days)),
        newest_first: true,
        limit: Some(SCAN_CAP),
        ..Default::default()
    })?;
    sent.reverse();
    Ok(sent)
}

fn open_ids(sent: &[Event]) -> BTreeSet<String> {
    let answered: BTreeSet<&str> = sent.iter().filter_map(reply_to).collect();
    sent.iter()
        .filter(|e| reply_to(e).is_none())
        .map(msg::outgoing)
        .filter(|m| matches!(m.kind, Kind::Request | Kind::Handoff) && !answered.contains(m.id.as_str()))
        .map(|m| m.id)
        .collect()
}

/// `loom room channels` and the board's channel list: All and Needs you first, then the channels with unread
/// messages, then by last activity.
pub fn channels(r: &dyn Reader, ctx: &Ctx) -> Result<Vec<Channel>> {
    let sent = window(r, ctx)?;
    let read = cursors(r)?;
    let open = open_ids(&sent);
    let mut desks = super::desk::Memo::default();
    let mut works = Works::default();
    let mut by: BTreeMap<String, Channel> = BTreeMap::new();
    for (id, label, kind) in [(ALL, "All", "all"), (OWNER, "Needs you", "owner")] {
        by.insert(id.into(), channel(id, label.into(), kind, None));
    }
    let mut root_of: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for e in &sent {
        let m = msg::outgoing(e);
        let waits = open.contains(&m.id) && asker_live(r, ctx, &m)?;
        let desk = super::desk::classify(r, ctx.cfg, e, &mut desks)?;
        let (chans, top) = match (reply_to(e), root_of.get(reply_to(e).unwrap_or_default())) {
            (Some(_), Some(root)) => (root.clone(), false),
            (Some(_), None) if desk.is_some() => (channels_of(r, ctx, &mut works, e, &m, desk.as_deref())?, false),
            (Some(_), None) => (vec![ALL.to_string()], false),
            (None, _) => (channels_of(r, ctx, &mut works, e, &m, desk.as_deref())?, true),
        };
        root_of.insert(m.id.clone(), chans.clone());
        for c in &chans {
            if !by.contains_key(c) {
                let (label, kind, stage) = match c.strip_prefix("repo:") {
                    Some(repo) => (repo.to_string(), "repo", None),
                    None if c.parse::<crate::contract::SharedId>().is_ok() => {
                        let title = crate::link::desktop::cached(r)?
                            .into_iter()
                            .find(|i| i.id.to_string() == *c)
                            .map(|i| i.title);
                        (title.unwrap_or_else(|| c.clone()), "item", None)
                    }
                    None => match works.get(r, c)? {
                        Some(w) => (w.title.clone(), "item", Some(w.stage.as_str().to_string())),
                        None => (c.clone(), "item", None),
                    },
                };
                by.insert(c.clone(), channel(c, label, kind, stage));
            }
            let ch = by.get_mut(c).expect("inserted above");
            ch.messages += usize::from(top);
            ch.open += usize::from(top && waits);
            ch.last_at = Some(m.at);
            if !is_owner(ctx, &m) && !is_notice(e) && e.seq > read.get(c).copied().unwrap_or(0) {
                ch.unread += 1;
                ch.mentions += usize::from(names_owner(ctx, &m));
            }
        }
    }
    let mut fixed = vec![by.remove(ALL).expect("all"), by.remove(OWNER).expect("owner")];
    let mut rest: Vec<Channel> = by.into_values().collect();
    rest.sort_by(|a, b| (b.unread > 0).cmp(&(a.unread > 0)).then(b.last_at.cmp(&a.last_at)).then(a.id.cmp(&b.id)));
    fixed.extend(rest);
    Ok(fixed)
}

fn channel(id: &str, label: String, kind: &'static str, stage: Option<String>) -> Channel {
    Channel { id: id.to_string(), label, kind, stage, messages: 0, unread: 0, mentions: 0, open: 0, last_at: None }
}

/// A top-level message in a stream, with its thread folded to a count.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Post {
    #[serde(flatten)]
    pub message: Message,
    pub replies: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_reply_at: Option<Ts>,
    /// Who replied, first replier first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub repliers: Vec<String>,
    /// A request or handoff nobody answered yet.
    pub open: bool,
    /// The sender in plain words ("Kaze builder").
    pub who: String,
    /// The post names the owner (`names_owner`, the rule the channel's mention count uses),
    /// so the board's "For you" filter needs no rule of its own.
    pub for_owner: bool,
}

/// An item, decision, PR or file a message mentions, as one line.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Ref {
    pub id: String,
    /// work, decision, pr or artefact.
    pub kind: &'static str,
    pub title: String,
    /// The item's stage, the decision's or PR's state.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    /// "2/3 proofs" for an item.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proofs: Option<String>,
    /// An image artefact's file, for a thumbnail.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Page {
    pub channel: String,
    /// Oldest first.
    pub posts: Vec<Post>,
    /// Pass as `before` for the page before this one; absent when there is none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<i64>,
    /// The channel's unanswered requests and handoffs, oldest first.
    pub waiting: Vec<Post>,
    pub refs: BTreeMap<String, Ref>,
    /// The owner read the channel up to this seq.
    pub read_upto: i64,
    /// loom's own notices on this page left out (quiet by default; `notices` shows them).
    pub notices_hidden: usize,
}

/// Whether whoever asked still waits for the reply: the owner always; a session while it is live; a subagent while
/// its run is (the strip showed days-old asks from finished subagents).
fn asker_live(r: &dyn Reader, ctx: &Ctx, m: &Message) -> Result<bool> {
    Ok(match (&m.from_session, &m.from_agent) {
        (_, Some(agent)) => r.run_by_agent(agent)?.is_some_and(|run| run.exec_state.is_live()),
        (Some(s), None) => super::claim::session_live(r, s, ctx.now)?.is_some(),
        (None, None) => true,
    })
}

/// A sender in plain words: the session's name, and its subagent's kind ("Kaze builder").
fn plain_sender(r: &dyn Reader, m: &Message) -> Result<String> {
    let session = match &m.from_session {
        Some(s) => r.session(s)?.map(|s| msg::session_label(&s)).unwrap_or_else(|| s.chars().take(8).collect()),
        None => return Ok(m.from_name.clone().unwrap_or_else(|| m.from_actor.clone())),
    };
    Ok(match &m.from_agent {
        Some(agent) => match r.run_by_agent(agent)? {
            Some(run) if run.kind != RunKind::Session => format!("{session} {}", run.kind.as_str()),
            _ => format!("{session} subagent"),
        },
        None => session,
    })
}

/// One page of a channel's stream: up to `room.page` top-level messages older than `before` (the newest when
/// absent).
pub fn stream(r: &dyn Reader, ctx: &Ctx, channel: &str, before: Option<i64>, notices: bool) -> Result<Page> {
    let (spec, key) = Spec::of(r, channel)?;
    if matches!(spec, Spec::Desk(_)) {
        return Err(Error::usage("a desk thread is read with `loom desk read`, or /api/room/desk"));
    }
    let sent = window(r, ctx)?;
    let mut desks = super::desk::Memo::default();
    let mut notices_hidden = 0;
    let page = settings::count(r, ctx.cfg, "room.page")?.clamp(1, 500) as usize;
    let mut works = Works::default();
    let work_ids = match &spec {
        Spec::Item(w) => vec![super::need_work(r, w)?.id],
        _ => Vec::new(),
    };
    let mut posts: Vec<(Event, Message)> = Vec::new();
    let mut cursor = before;
    let mut scanned = 0;
    let mut dry = false;
    while posts.len() < page && scanned < SCAN_CAP {
        let batch = r.events(&EventQuery {
            kinds: vec![ty::MSG_SENT.to_string()],
            before_seq: cursor,
            work_id: work_ids.first().cloned(),
            newest_first: true,
            limit: Some(BATCH),
            ..Default::default()
        })?;
        scanned += batch.len();
        dry = batch.len() < BATCH;
        for e in batch {
            cursor = Some(e.seq);
            if reply_to(&e).is_some() {
                continue;
            }
            let m = msg::outgoing(&e);
            let desk = super::desk::classify(r, ctx.cfg, &e, &mut desks)?;
            if !super::desk::visible(ctx, desk.as_deref()) {
                continue;
            }
            if in_spec(r, ctx, &mut works, &e, &m, &spec, desk.as_deref())? {
                // An agent's chatter is muted for the owner, but not a message that names them: the
                // channel counts it as a mention, so the owner must find it here.
                let muted = ctx.is_human() && super::team_chat::quiet_for_owner(&m) && !names_owner(ctx, &m);
                if !notices && (is_notice(&e) || muted) {
                    notices_hidden += 1;
                    continue;
                }
                posts.push((e, m));
                if posts.len() == page {
                    break;
                }
            }
        }
        if dry {
            break;
        }
    }
    let more = if posts.len() == page { posts.last().map(|(e, _)| e.seq) } else { (!dry).then_some(cursor).flatten() };
    posts.reverse();
    let posts = for_owner(ctx, with_replies(r, posts)?);
    let open = open_ids(&sent);
    let mut waiting = Vec::new();
    for e in sent.iter().filter(|e| reply_to(e).is_none()) {
        let m = msg::outgoing(e);
        let desk = super::desk::classify(r, ctx.cfg, e, &mut desks)?;
        if super::desk::visible(ctx, desk.as_deref())
            && open.contains(&m.id)
            && asker_live(r, ctx, &m)?
            && in_spec(r, ctx, &mut works, e, &m, &spec, desk.as_deref())?
        {
            waiting.push((e.clone(), m));
        }
    }
    waiting.reverse();
    let waiting = for_owner(ctx, with_replies(r, waiting)?);
    let refs = refs(r, posts.iter().chain(&waiting).map(|p| p.message.text.as_str()))?;
    let read_upto = r.meta(&format!("{READ}{key}"))?.and_then(|v| v.parse().ok()).unwrap_or(0);
    Ok(Page { channel: channel.to_string(), posts, before: more, waiting, refs, read_upto, notices_hidden })
}

fn for_owner(ctx: &Ctx, mut posts: Vec<Post>) -> Vec<Post> {
    for p in &mut posts {
        p.for_owner = names_owner(ctx, &p.message);
    }
    posts
}

fn with_replies(r: &dyn Reader, posts: Vec<(Event, Message)>) -> Result<Vec<Post>> {
    let Some(first) = posts.iter().map(|(e, _)| e.seq).min() else { return Ok(Vec::new()) };
    let ids: Vec<String> = posts.iter().map(|(_, m)| m.id.clone()).collect();
    let replies = r.events(&EventQuery {
        kinds: vec![ty::MSG_SENT.to_string()],
        after_seq: Some(first),
        reply_to: ids,
        ..Default::default()
    })?;
    let mut by: BTreeMap<&str, Vec<Message>> = BTreeMap::new();
    for e in &replies {
        if let Some(p) = reply_to(e) {
            by.entry(p).or_default().push(msg::outgoing(e));
        }
    }
    let mut who: BTreeMap<String, String> = BTreeMap::new();
    for (_, m) in &posts {
        let key = format!("{:?}/{:?}/{}", m.from_session, m.from_agent, m.from_actor);
        if let std::collections::btree_map::Entry::Vacant(slot) = who.entry(key) {
            slot.insert(plain_sender(r, m)?);
        }
    }
    Ok(posts
        .into_iter()
        .map(|(_, m)| {
            let who = who
                .get(&format!("{:?}/{:?}/{}", m.from_session, m.from_agent, m.from_actor))
                .cloned()
                .unwrap_or_default();
            let rs = by.get(m.id.as_str()).map(Vec::as_slice).unwrap_or_default();
            let mut repliers: Vec<String> = Vec::new();
            for x in rs {
                let who = x.from_name.clone().unwrap_or_else(|| x.from_actor.clone());
                if !repliers.contains(&who) {
                    repliers.push(who);
                }
            }
            Post {
                open: matches!(m.kind, Kind::Request | Kind::Handoff) && rs.is_empty(),
                replies: rs.len(),
                last_reply_at: rs.last().map(|x| x.at),
                repliers,
                who,
                for_owner: false,
                message: m,
            }
        })
        .collect())
}

/// The ids a message's text mentions: items and decisions by id, PRs by URL, files by `A-n`.
pub fn mentions(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for word in text.split(|c: char| c.is_whitespace() || "()[]{},;\"'`<>".contains(c)) {
        let word = word.trim_end_matches(['.', ':', '!', '?']);
        if word.contains("/pull/") && word.starts_with("https://github.com/") {
            out.push(word.to_string());
            continue;
        }
        let Some((prefix, n)) = word.split_once('-') else { continue };
        let id_like = !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit());
        let prefix_ok = prefix != "M"
            && crate::domain::item_key::key_shaped(prefix)
            && !prefix.bytes().any(|b| b.is_ascii_lowercase());
        if id_like && prefix_ok && !out.iter().any(|x| x == word) {
            out.push(word.to_string());
        }
    }
    out
}

const MAX_REFS: usize = 60;

pub(super) fn refs<'a>(r: &dyn Reader, texts: impl Iterator<Item = &'a str>) -> Result<BTreeMap<String, Ref>> {
    let mut out = BTreeMap::new();
    for id in texts.flat_map(mentions) {
        if out.len() >= MAX_REFS || out.contains_key(&id) {
            continue;
        }
        if let Some(found) = one_ref(r, &id)? {
            out.insert(id, found);
        }
    }
    Ok(out)
}

fn one_ref(r: &dyn Reader, id: &str) -> Result<Option<Ref>> {
    if id.starts_with("https://") {
        return Ok(r.pr(id)?.map(|p| Ref {
            id: id.to_string(),
            kind: "pr",
            title: format!("{}#{} {}", p.repo, p.number, p.title.unwrap_or_default()).trim_end().to_string(),
            state: Some(p.state.as_str().to_string()),
            proofs: None,
            image: None,
        }));
    }
    if let Some(d) = id.strip_prefix("D-").and(r.decision(id)?) {
        return Ok(Some(Ref {
            id: id.to_string(),
            kind: "decision",
            title: d.what,
            state: Some(d.state.as_str().to_string()),
            proofs: None,
            image: None,
        }));
    }
    if id.starts_with("A-") {
        return Ok(artefact::get(r, id).ok().map(|a| Ref {
            id: id.to_string(),
            kind: "artefact",
            image: a.stored.mime.starts_with("image/").then(|| format!("/api/artefacts/{}/file", a.id)),
            title: a.name,
            state: None,
            proofs: None,
        }));
    }
    let Some(w) = r.work(id)? else { return Ok(None) };
    let proofs = r.proofs(&w.id)?;
    let done = proofs.iter().filter(|p| p.evidence_id.is_some()).count();
    Ok(Some(Ref {
        id: w.id.clone(),
        kind: "work",
        title: w.title,
        state: Some(w.stage.as_str().to_string()),
        proofs: (!proofs.is_empty()).then(|| format!("{done}/{} proofs", proofs.len())),
        image: None,
    }))
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Read {
    pub channel: String,
    pub upto: i64,
}

/// The owner read `channel` up to `upto` (the newest message when absent); a cursor never moves back. `all`
/// marks every channel read.
pub fn mark_read(tx: &mut dyn Tx, ctx: &Ctx, channel: &str, upto: Option<i64>) -> Result<Read> {
    let (spec, key) = Spec::of(&*tx, channel)?;
    let upto = match upto {
        Some(n) => n,
        None => tx
            .events(&EventQuery {
                kinds: vec![ty::MSG_SENT.to_string()],
                newest_first: true,
                limit: Some(1),
                ..Default::default()
            })?
            .first()
            .map_or(0, |e| e.seq),
    };
    let ids: Vec<String> = if spec == Spec::All && channel == ALL {
        channels(&*tx, ctx)?.into_iter().map(|c| c.id).collect()
    } else {
        vec![key]
    };
    for id in ids {
        let key = format!("{READ}{id}");
        let was: i64 = tx.meta(&key)?.and_then(|v| v.parse().ok()).unwrap_or(0);
        if upto > was {
            tx.set_meta(&key, &upto.to_string())?;
        }
    }
    Ok(Read { channel: channel.to_string(), upto })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mentions_find_items_decisions_files_and_pr_urls() {
        let got = mentions(
            "ITEM-249 is in review (D-12), see A-7 and https://github.com/acme/x/pull/70. Not UTF-8, x-1 or M-",
        );
        assert_eq!(got, ["ITEM-249", "D-12", "A-7", "https://github.com/acme/x/pull/70", "UTF-8"]);
    }

    #[test]
    fn a_channel_id_is_all_owner_a_repo_or_an_item() {
        assert_eq!(Spec::parse("all").unwrap(), Spec::All);
        assert_eq!(Spec::parse("owner").unwrap(), Spec::Owner);
        assert_eq!(Spec::parse("repo:app").unwrap(), Spec::Repo("app".into()));
        assert_eq!(Spec::parse("ITEM-9").unwrap(), Spec::Item("ITEM-9".into()));
        assert!(Spec::parse("repo:").is_err());
        assert!(Spec::parse("nonsense").is_err());
    }
}
