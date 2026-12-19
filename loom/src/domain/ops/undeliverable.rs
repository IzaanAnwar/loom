//! A copy whose session went away before reading it ends with a stated reason (`msg.undeliverable`), and the one who
//! sent it is told, so no message is lost without anyone knowing (M7). An ended session's copies also wait for the
//! next session that takes its name.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::msg::{self, Member, Post};
use super::{Ctx, emit};
use crate::domain::event::ty;
use crate::domain::model::Event;
use crate::error::Result;
use crate::store::Tx;

/// Why a session went away, as `msg.undeliverable` states it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gone {
    /// It ended: its copies wait for the next session with its name.
    Ended,
    /// The owner must bring it back: its copies stay in its inbox for when it does.
    Unreachable,
}

impl Gone {
    fn as_str(self) -> &'static str {
        match self {
            Gone::Ended => "ended",
            Gone::Unreachable => "unreachable",
        }
    }

    fn says(self) -> &'static str {
        match self {
            Gone::Ended => "ended",
            Gone::Unreachable => "can't be reached",
        }
    }
}

/// Who is told that a copy never arrived.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Sender {
    Session(String),
    Owner,
}

/// Ends every copy `session` has not read with `gone` as its reason, once each, and tells each sender once about all
/// of theirs. loom's own notices end with no one told: they were about the session that went. Returns how many ended.
pub fn went_away(tx: &mut dyn Tx, ctx: &Ctx, session: &str, gone: Gone) -> Result<usize> {
    let name = match gone {
        Gone::Ended => tx.session(session)?.and_then(|s| s.name),
        Gone::Unreachable => None,
    };
    let loom = super::gate::loom_ctx(tx, ctx)?;
    let mut tell: BTreeMap<Sender, Vec<String>> = BTreeMap::new();
    let mut ended = 0;
    for copy in msg::undelivered(&*tx, session)? {
        let Some(id) = copy.data.get("msg").and_then(Value::as_str).map(str::to_string) else { continue };
        let agent = copy.data.get("to_agent").and_then(Value::as_str);
        let data = json!({"session": session, "to_agent": agent, "reason": gone.as_str(), "held_for": name});
        let key = format!("undeliverable:{id}:{session}:{}", agent.unwrap_or_default());
        let ev = loom.event(ty::MSG_UNDELIVERABLE).subject(id.clone()).data(data).dedupe(key);
        if emit(tx, &loom, ev)?.is_none() {
            continue;
        }
        ended += 1;
        if let (Some(n), Some(seq)) = (&name, id.strip_prefix("M-").and_then(|s| s.parse().ok())) {
            tx.hold_mail(seq, n, ctx.now)?;
        }
        if let Some(who) = sender(&*tx, ctx, &copy, session)? {
            tell.entry(who).or_default().push(id);
        }
    }
    let label = msg::handle(&*tx, &Member::main(session))?;
    for (who, ids) in tell {
        let to = match who {
            Sender::Session(s) => s,
            Sender::Owner => "owner".to_string(),
        };
        let text = notice(&ids, &label, gone, name.as_deref());
        msg::post(tx, &loom, &Post { to: Some(to), text, ..Default::default() })?;
    }
    Ok(ended)
}

/// Who sent `copy`, when someone is there to be told: a live session other than the one that went, or the owner.
fn sender(tx: &dyn Tx, ctx: &Ctx, copy: &Event, gone: &str) -> Result<Option<Sender>> {
    if let Some(s) = copy.data.get("from_session").and_then(Value::as_str).filter(|s| *s != gone) {
        let live = tx.session(s)?.is_some_and(|s| s.ended_at.is_none());
        return Ok(live.then(|| Sender::Session(s.to_string())));
    }
    let actor = copy.data.get("from_actor").and_then(Value::as_str).unwrap_or_default();
    Ok(msg::names_owner(ctx.cfg, actor).then_some(Sender::Owner))
}

fn notice(ids: &[String], label: &str, gone: Gone, name: Option<&str>) -> String {
    let (what, them) = match ids {
        [one] => (one.clone(), "it"),
        _ => (ids.join(", "), "them"),
    };
    let waits = match name {
        Some(n) => format!("{what} wait{} for the next session named {n}. ", if ids.len() == 1 { "s" } else { "" }),
        None => String::new(),
    };
    format!(
        "{what} didn't reach {label}: it {} before reading {them}. {waits}To reach someone now, ask again (`loom room \
         ask --to <name>`) or reroute a request (`loom room reroute {} --to <name>`)",
        gone.says(),
        ids[0]
    )
}
