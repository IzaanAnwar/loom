//! One identity per person: `[self]` and each `[team]` member, with every GitHub login they use
//! (`gh_login` first, then `aliases`). Sync, the feed, Team and Progress all name people through here.

use serde::{Deserialize, Serialize};

use crate::config::{Config, SelfConfig};
use crate::domain::model::*;
use crate::error::Result;
use crate::store::Tx;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Person {
    pub id: String,
    pub name: String,
    /// Every GitHub login, the primary first.
    pub logins: Vec<String>,
    #[serde(rename = "self")]
    pub is_self: bool,
}

fn person(c: &SelfConfig, is_self: bool) -> Person {
    Person { id: c.id.clone(), name: c.name.clone().unwrap_or_else(|| c.id.clone()), logins: c.logins(), is_self }
}

/// `[self]` first, then `[team]` in config order.
pub fn people(cfg: &Config) -> Vec<Person> {
    std::iter::once(person(&cfg.me, true)).chain(cfg.team.members.iter().map(|m| person(m, false))).collect()
}

/// The person a GitHub login belongs to, ignoring case.
pub fn by_login<'a>(cfg: &'a Config, login: &str) -> Option<&'a SelfConfig> {
    cfg.people().into_iter().find(|p| p.logins().iter().any(|l| l.eq_ignore_ascii_case(login)))
}

/// The actor a GitHub login stands for, in one order everywhere: a configured person (the owner or a teammate, by
/// any of their logins) first, then an actor that already has the login, then a new one (a service for a bot). A
/// person's stored actor is brought up to the config first, so a login they gave up no longer finds them.
pub fn actor_for_login(tx: &mut dyn Tx, cfg: &Config, login: &str, bot: bool) -> Result<String> {
    if let Some(p) = by_login(cfg, login) {
        let primary = p.logins().into_iter().next();
        if tx.actor(&p.id)?.is_none_or(|a| a.gh_login != primary) {
            reconcile(tx, cfg)?;
        }
        return Ok(p.id.clone());
    }
    if let Some(a) = tx.actor_by_gh(login)? {
        return Ok(a.id);
    }
    let mut id = if bot {
        format!("service:{}", login.trim_end_matches("[bot]").to_ascii_lowercase())
    } else {
        login.to_ascii_lowercase()
    };
    if tx.actor(&id)?.is_some() {
        id = format!("gh:{login}");
    }
    tx.upsert_actor(&Actor {
        id: id.clone(),
        kind: if bot { ActorKind::Service } else { ActorKind::Human },
        name: None,
        gh_login: Some(login.to_string()),
        linear_id: None,
        is_self: false,
    })?;
    Ok(id)
}

/// The person an actor id stands for: a person's own id, or the id sync gives a login (`login` lowercased,
/// `gh:<login>`) for any of their logins. None for agents, services and people loom doesn't configure.
pub fn person_of(cfg: &Config, actor_id: &str) -> Option<String> {
    let people = cfg.people();
    if let Some(p) = people.iter().find(|p| p.id == actor_id) {
        return Some(p.id.clone());
    }
    let login = actor_id.strip_prefix("gh:").unwrap_or(actor_id);
    if login.contains(':') {
        return None;
    }
    by_login(cfg, login).map(|p| p.id.clone())
}

/// Who a PR is by: its author's person, else the author's actor id (an unconfigured human or a bot).
pub fn pr_author(cfg: &Config, p: &Pr) -> Option<String> {
    let via_login = p.detail.author_login.as_deref().and_then(|l| by_login(cfg, l)).map(|c| c.id.clone());
    via_login.or_else(|| {
        let id = p.author_id.as_deref()?;
        Some(person_of(cfg, id).unwrap_or_else(|| id.to_string()))
    })
}

/// Folds every actor sync made for one of a person's logins into the person's own actor (its PRs and items
/// move with it), and keeps that actor's primary login and name as configured. Run at each sync.
pub fn reconcile(tx: &mut dyn Tx, cfg: &Config) -> Result<Vec<(String, String)>> {
    let mut merged = Vec::new();
    for p in cfg.people() {
        let logins = p.logins();
        let mut had = tx.actor(&p.id)?;
        if had.is_none() {
            let bare = Actor {
                id: p.id.clone(),
                kind: ActorKind::Human,
                name: p.name.clone(),
                gh_login: None,
                linear_id: None,
                is_self: p.id == cfg.me.id,
            };
            tx.upsert_actor(&bare)?;
            had = Some(bare);
        }
        for login in &logins {
            if let Some(a) = tx.actor_by_gh(login)?
                && a.id != p.id
            {
                tx.merge_actor(&a.id, &p.id)?;
                merged.push((a.id, p.id.clone()));
            }
        }
        let want = Actor {
            id: p.id.clone(),
            kind: ActorKind::Human,
            name: p.name.clone().or_else(|| had.as_ref().and_then(|a| a.name.clone())),
            gh_login: logins.first().cloned(),
            linear_id: had.as_ref().and_then(|a| a.linear_id.clone()),
            is_self: had.as_ref().is_some_and(|a| a.is_self) || p.id == cfg.me.id,
        };
        if had.as_ref() != Some(&want) {
            tx.upsert_actor(&want)?;
        }
    }
    Ok(merged)
}
