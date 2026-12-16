use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{Ctx, desk, msg, room, team};
use crate::clock::Ts;
use crate::contract::SharedId;
use crate::domain::event::ty;
use crate::domain::model::ActorKind;
use crate::domain::team::rules::PresenceRow;
use crate::error::Result;
use crate::store::{EventQuery, Reader};

#[derive(Debug, Default, Serialize)]
pub struct CatchUp {
    pub messages: usize,
    pub threads: Vec<CatchUpThread>,
}

#[derive(Debug, Serialize)]
pub struct CatchUpThread {
    pub title: String,
    pub unread: usize,
    pub oldest: String,
    pub latest: String,
}

pub fn summarize(messages: &[msg::Message]) -> CatchUp {
    let mut counts = BTreeMap::new();
    for mail in messages {
        let thread = mail.shared_work.as_deref().or(mail.work.as_deref()).or(mail.from_name.as_deref()).unwrap_or(&mail.from_actor);
        let row = counts.entry(thread).or_insert_with(|| CatchUpThread {
            title: thread.into(), unread: 0, oldest: mail.id.clone(), latest: mail.id.clone(),
        });
        row.unread += 1;
        row.latest.clone_from(&mail.id);
    }
    let mut threads: Vec<_> = counts.into_values().collect();
    threads.sort_by(|a, b| b.unread.cmp(&a.unread).then(a.title.cmp(&b.title)));
    CatchUp { messages: messages.len(), threads }
}

pub fn catch_up(r: &dyn Reader, ctx: &Ctx) -> Result<CatchUp> {
    let mail = if let Some(member) = msg::me(r, ctx)? {
        msg::list_for(r, ctx.now, &member, false)?
    } else if ctx.is_human() {
        msg::for_owner(r, ctx.now)?
    } else {
        vec![]
    };
    Ok(summarize(&mail))
}

pub fn thread(r: &dyn Reader, ctx: &Ctx, shared: SharedId) -> Result<Vec<msg::Message>> {
    let id = shared.to_string();
    let query = EventQuery { kinds: vec![ty::MSG_SENT.into()], ..Default::default() };
    let mut desks = desk::Memo::default();
    let mut result = Vec::new();
    for event in r.events(&query)? {
        if event.data["shared_work"].as_str() == Some(id.as_str())
            && room::readable(r, ctx, &format!("M-{}", event.seq), &mut desks).is_ok()
        {
            result.push(msg::outgoing(&event));
        }
    }
    Ok(result)
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TeammateSession {
    pub address: String,
    pub status: String,
}

#[derive(Deserialize)]
struct PublishedPresence {
    at: Ts,
    sessions: Vec<PresenceRow>,
}

pub fn teammates(r: &dyn Reader, ctx: &Ctx) -> Result<Vec<TeammateSession>> {
    let Some(link) = crate::link::linked(r)? else { return Ok(vec![]) };
    let prefix = format!("desktop.{}.presence.", crate::hub::http::sha256_hex(&link.url));
    let mut sessions = BTreeMap::new();
    for (key, body) in r.meta_prefix(&prefix)? {
        let Some(person) = key.strip_prefix(&prefix) else { continue };
        if team::teammate(ctx.cfg, person).is_none() {
            continue;
        }
        let published: PublishedPresence = serde_json::from_str(&body)?;
        if ctx.now.secs_since(published.at) > 180 {
            continue;
        }
        for row in published.sessions {
            let address = format!("{person}/{}", row.session);
            if team::teammate(ctx.cfg, &address).is_some() {
                sessions.insert(address.clone(), TeammateSession { address, status: row.status });
            }
        }
    }
    Ok(sessions.into_values().collect())
}

pub fn quiet_for_owner(message: &msg::Message) -> bool {
    message.from_actor.starts_with("agent:")
        && !(message.kind == msg::Kind::Request && matches!(message.to.as_str(), "owner" | "you"))
}

pub fn local_false_positive(ctx: &Ctx, post: &msg::Post, rule: &str) -> bool {
    post.confirm_public
        && ctx.actor.kind == ActorKind::Human
        && ctx.actor.is_self
        && ctx.source == crate::domain::model::Source::Cli
        && matches!(rule, "a secret-named value" | "a login and password")
}
