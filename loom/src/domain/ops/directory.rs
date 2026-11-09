//! Who can be mentioned and assigned: the people loom knows and the sessions of the last week.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::{Ctx, self_actor};
use crate::domain::model::*;
use crate::error::Result;
use crate::store::Reader;

const RECENT: Duration = Duration::from_secs(7 * 86_400);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Directory {
    /// The owner's actor id.
    #[serde(rename = "self")]
    pub me: String,
    /// Humans, the owner first.
    pub people: Vec<Actor>,
    /// Live sessions and those seen in the last 7 days, newest first.
    pub sessions: Vec<Session>,
}

pub fn get(r: &dyn Reader, ctx: &Ctx) -> Result<Directory> {
    let me = self_actor(ctx.cfg);
    let mut people: Vec<Actor> =
        r.actors()?.into_iter().filter(|a| a.kind == ActorKind::Human && a.id != me.id).collect();
    for m in &ctx.cfg.team.members {
        if !people.iter().any(|p| p.id == m.id || (m.gh_login.is_some() && p.gh_login == m.gh_login)) {
            people.push(Actor {
                id: m.id.clone(),
                kind: ActorKind::Human,
                name: m.name.clone(),
                gh_login: m.gh_login.clone(),
                linear_id: None,
                is_self: false,
            });
        }
    }
    people.sort_by(|a, b| a.id.cmp(&b.id));
    people.insert(0, me.clone());
    Ok(Directory { me: me.id, people, sessions: r.sessions_since(ctx.now.minus(RECENT))? })
}
