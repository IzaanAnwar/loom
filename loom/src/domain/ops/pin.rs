//! Pins: short facts the room keeps in view, globally or on one item: the owner's rules, where QA credentials
//! live (never the values), who owns a release, which branches are frozen. A pin is `pin.added` (its id is
//! `P-<seq>`) until a `pin.removed` names it; nothing else is stored.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Ctx, emit, need_work};
use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::mask::credential_in;
use crate::domain::model::Event;
use crate::error::{Error, Result};
use crate::store::{EventQuery, Reader, Tx};

pub const MAX_CHARS: usize = 600;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum PinKind {
    /// An owner rule every session follows.
    Rule,
    /// Where a credential is kept (a vault entry, a file path), never the value.
    Credentials,
    /// Who cuts a service's release.
    ReleaseOwner,
    /// A branch nobody merges into right now.
    FrozenBranch,
    #[default]
    Note,
}

impl PinKind {
    pub fn as_str(self) -> &'static str {
        match self {
            PinKind::Rule => "rule",
            PinKind::Credentials => "credentials",
            PinKind::ReleaseOwner => "release_owner",
            PinKind::FrozenBranch => "frozen_branch",
            PinKind::Note => "note",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pin {
    pub id: String,
    pub kind: PinKind,
    pub text: String,
    /// The item it is pinned on; none for a global pin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work: Option<String>,
    pub by: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by_handle: Option<String>,
    pub at: Ts,
}

fn pin_of(e: &Event) -> Pin {
    let s = |k: &str| e.data.get(k).and_then(Value::as_str).map(str::to_string);
    Pin {
        id: format!("P-{}", e.seq),
        kind: e.data.get("kind").cloned().and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default(),
        text: s("text").unwrap_or_default(),
        work: e.work_id.clone(),
        by: e.actor_id.clone(),
        by_handle: s("by_handle"),
        at: e.ts,
    }
}

pub fn add(tx: &mut dyn Tx, ctx: &Ctx, kind: PinKind, text: &str, work: Option<&str>) -> Result<Pin> {
    let text = text.trim();
    if text.is_empty() {
        return Err(Error::usage("a pin needs text"));
    }
    if text.chars().count() > MAX_CHARS {
        return Err(Error::usage(format!("a pin is at most {MAX_CHARS} characters; link a doc for the rest")));
    }
    if let Some(what) = credential_in(text) {
        return Err(Error::refused(format!(
            "this pin looks like it carries a credential ({what}). Pin where it is kept (\"QA DB password: 1Password, \
             vault Eng, item qa-db\"), never the value"
        )));
    }
    let work = match work {
        Some(w) => Some(need_work(&*tx, w)?.id),
        None => None,
    };
    let by_handle = match super::msg::me(&*tx, ctx)? {
        Some(m) => Some(super::msg::handle(&*tx, &m)?),
        None => None,
    };
    let ev = ctx
        .event(ty::PIN_ADDED)
        .work(work.as_deref())
        .data(json!({"kind": kind, "text": text, "by_handle": by_handle}));
    let e = emit(tx, ctx, ev)?.ok_or_else(|| Error::internal("pin.added was dropped"))?;
    Ok(pin_of(&e))
}

pub fn remove(tx: &mut dyn Tx, ctx: &Ctx, id: &str, why: Option<&str>) -> Result<Pin> {
    let pin = list(&*tx, None, true)?
        .into_iter()
        .find(|p| p.id.eq_ignore_ascii_case(id.trim()))
        .ok_or_else(|| Error::not_found("pin", id))?;
    let ev = ctx.event(ty::PIN_REMOVED).work(pin.work.as_deref()).subject(pin.id.clone()).data(json!({"why": why}));
    emit(tx, ctx, ev)?;
    Ok(pin)
}

/// Pins in place, oldest first: every one, one item's (with `work`), and with `global` also the global ones.
pub fn list(r: &dyn Reader, work: Option<&str>, global: bool) -> Result<Vec<Pin>> {
    let events =
        r.events(&EventQuery { kinds: vec![ty::PIN_ADDED.into(), ty::PIN_REMOVED.into()], ..Default::default() })?;
    let removed: BTreeSet<String> =
        events.iter().filter(|e| e.kind == ty::PIN_REMOVED).filter_map(|e| e.subject.clone()).collect();
    Ok(events
        .iter()
        .filter(|e| e.kind == ty::PIN_ADDED)
        .map(pin_of)
        .filter(|p| !removed.contains(&p.id))
        .filter(|p| match work {
            Some(w) => p.work.as_deref() == Some(w) || (global && p.work.is_none()),
            None => true,
        })
        .collect())
}
