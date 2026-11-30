//! CER-632: a team message's sender sees how far it got. The recipient's laptop reports, per envelope it received,
//! whether its rules held, delivered or dropped it and whether the session read it; the hub keeps the furthest state
//! and hands it to the sender's laptop on its next pass, where `loom room show M-n` shows it. A laptop offline
//! queues both ways: its sends wait in the event log, its reports are worked out again on the next pass.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Ctx, emit};
use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::model::*;
use crate::domain::team::shared::{MAX_LIST, Receipt, ReceiptState};
use crate::domain::team::{Envelope, TeamKind};
use crate::error::Result;
use crate::store::{EventQuery, Reader, Tx};

pub const RECEIPTS: &str = "team.receipts";
/// A receipt for one of this laptop's envelopes, recorded once per state.
pub const RECEIPT: &str = "team.receipt";
/// What this laptop last reported for each envelope it received: `{id: [state, received at]}`.
const REPORTED: &str = "team.receipts.reported";
/// How long receipts are reported and asked for.
const WINDOW: std::time::Duration = std::time::Duration::from_secs(7 * 24 * 3600);

fn str_of<'a>(e: &'a Event, k: &str) -> Option<&'a str> {
    e.data.get(k).and_then(Value::as_str)
}

fn reported(r: &dyn Reader) -> Result<BTreeMap<String, (ReceiptState, Ts)>> {
    Ok(r.meta(REPORTED)?.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default())
}

/// The receipts this laptop owes its teammates: envelopes received in the window whose state moved since the last
/// report. Status questions are answered, not receipted. None while `team.receipts` is off.
pub fn owed(r: &dyn Reader, ctx: &Ctx) -> Result<Vec<Receipt>> {
    if !super::settings::flag(r, ctx.cfg, RECEIPTS)? {
        return Ok(vec![]);
    }
    let since = ctx.now.minus(WINDOW);
    let at = |kinds: &[&str]| -> Result<BTreeMap<String, Ts>> {
        let q = EventQuery {
            kinds: kinds.iter().map(|k| k.to_string()).collect(),
            since: Some(since),
            ..Default::default()
        };
        Ok(r.events(&q)?.into_iter().filter_map(|e| Some((e.subject?, e.ts))).collect())
    };
    let released = at(&[super::team::RELEASED])?;
    let dropped = at(&[super::team::DROPPED])?;
    // The local message each delivered envelope became.
    let mut local: BTreeMap<String, i64> = BTreeMap::new();
    for e in r.events(&EventQuery { kinds: vec![ty::MSG_SENT.into()], since: Some(since), ..Default::default() })? {
        if e.actor_id == super::team::ACTOR
            && let Some(id) = e.data.get("team").and_then(|t| t.get("id")).and_then(Value::as_str)
        {
            local.entry(id.to_string()).or_insert(e.seq);
        }
    }
    let done = reported(r)?;
    let mut out = Vec::new();
    let q = EventQuery { kinds: vec![super::team::RECEIVED.into()], since: Some(since), ..Default::default() };
    for e in r.events(&q)? {
        let (Some(id), Some(action)) = (str_of(&e, "id"), str_of(&e, "action")) else { continue };
        if str_of(&e, "kind") == Some(TeamKind::Status.as_str()) || id.starts_with("rejected-") {
            continue;
        }
        let mut receipt = Receipt { id: id.to_string(), state: ReceiptState::Held, at: e.ts, session: None };
        match action {
            "drop" => receipt.state = ReceiptState::Dropped,
            "hold" if !released.contains_key(id) => {
                if let Some(t) = dropped.get(id) {
                    receipt = Receipt { state: ReceiptState::Dropped, at: *t, ..receipt };
                }
            }
            _ => {
                // In the room there, waiting in a mailbox until a session takes it, or in a session's inbox.
                receipt.state = ReceiptState::Delivered;
                if let Some(seq) = local.get(id) {
                    let rq = EventQuery {
                        kinds: vec![ty::MSG_RECEIVED.into()],
                        subject: Some(format!("M-{seq}")),
                        ..Default::default()
                    };
                    if let Some(got) = r.events(&rq)?.into_iter().max_by_key(|g| g.delivered_at.is_some()) {
                        let session = match &got.to_session {
                            Some(s) => r.session(s)?.and_then(|s| s.name),
                            None => None,
                        };
                        receipt = match got.delivered_at {
                            Some(seen) => Receipt { state: ReceiptState::Read, at: seen, session, ..receipt },
                            None => Receipt { state: ReceiptState::Delivered, at: got.ts, session, ..receipt },
                        };
                    }
                }
            }
        }
        if done.get(id).is_none_or(|(s, _)| *s < receipt.state) {
            out.push(receipt);
        }
    }
    out.truncate(MAX_LIST);
    Ok(out)
}

/// Records what the hub took, and forgets reports older than the window.
pub fn mark_reported(tx: &mut dyn Tx, now: Ts, sent: &[Receipt]) -> Result<()> {
    let mut done = reported(&*tx)?;
    for r in sent {
        done.insert(r.id.clone(), (r.state, now));
    }
    let since = now.minus(WINDOW);
    done.retain(|_, (_, at)| *at >= since);
    tx.set_meta(REPORTED, &serde_json::to_string(&done)?)
}

/// The furthest receipt recorded for each of this laptop's envelopes.
fn furthest(r: &dyn Reader, since: Ts) -> Result<BTreeMap<String, Receipt>> {
    let mut out: BTreeMap<String, Receipt> = BTreeMap::new();
    for e in r.events(&EventQuery { kinds: vec![RECEIPT.into()], since: Some(since), ..Default::default() })? {
        let Ok(rc) = serde_json::from_value::<Receipt>(e.data) else { continue };
        if out.get(&rc.id).is_none_or(|have| have.state < rc.state) {
            out.insert(rc.id.clone(), rc);
        }
    }
    Ok(out)
}

/// This laptop's envelopes, sent in the window, whose receipts may still move. None while `team.receipts` is off.
pub fn wanted(r: &dyn Reader, ctx: &Ctx) -> Result<Vec<String>> {
    if !super::settings::flag(r, ctx.cfg, RECEIPTS)? {
        return Ok(vec![]);
    }
    let since = ctx.now.minus(WINDOW);
    let have = furthest(r, since)?;
    let pending: Vec<String> = super::team::pending(r)?.into_iter().map(|e| e.id).collect();
    let q = EventQuery {
        kinds: vec![super::team::QUEUED.into()],
        since: Some(since),
        newest_first: true,
        ..Default::default()
    };
    Ok(r.events(&q)?
        .into_iter()
        .filter_map(|e| serde_json::from_value::<Envelope>(e.data.get("envelope")?.clone()).ok())
        .filter(|env| env.kind != TeamKind::Status && !pending.contains(&env.id))
        .filter(|env| have.get(&env.id).is_none_or(|rc| !rc.state.is_final()))
        .map(|env| env.id)
        .take(MAX_LIST)
        .collect())
}

/// Records the receipts the hub returned, once per envelope and state.
pub fn record(tx: &mut dyn Tx, ctx: &Ctx, receipts: &[Receipt]) -> Result<usize> {
    let mut n = 0;
    for rc in receipts {
        let ev = ctx.event(RECEIPT).subject(rc.id.clone()).data(json!(rc));
        if emit(tx, ctx, ev.dedupe(format!("{RECEIPT}:{}:{}", rc.id, rc.state.as_str())))?.is_some() {
            n += 1;
        }
    }
    Ok(n)
}

/// One team envelope a local message went out as, and how far it got.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Delivery {
    /// The teammate (`person` or `person/session`) it went to.
    pub to: String,
    /// `queued` (not yet on the hub), `sent` (on the hub, no word from their laptop yet), or a receipt's state.
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<Ts>,
    /// The session it reached there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
}

/// How far message `msg` (`M-n`, sent at `sent_at`) got on teammates' laptops.
pub fn deliveries(r: &dyn Reader, msg: &str, sent_at: Ts) -> Result<Vec<Delivery>> {
    let q = EventQuery { kinds: vec![super::team::QUEUED.into()], since: Some(sent_at), ..Default::default() };
    let envs: Vec<Envelope> = r
        .events(&q)?
        .into_iter()
        .filter(|e| str_of(e, "msg") == Some(msg))
        .filter_map(|e| serde_json::from_value(e.data.get("envelope")?.clone()).ok())
        .collect();
    if envs.is_empty() {
        return Ok(vec![]);
    }
    let pending: Vec<String> = super::team::pending(r)?.into_iter().map(|e| e.id).collect();
    let have = furthest(r, sent_at)?;
    Ok(envs
        .into_iter()
        .map(|env| match have.get(&env.id) {
            Some(rc) => Delivery {
                to: env.to.label(),
                state: rc.state.as_str().into(),
                at: Some(rc.at),
                session: rc.session.clone(),
            },
            None => Delivery {
                to: env.to.label(),
                state: if pending.contains(&env.id) { "queued" } else { "sent" }.into(),
                at: None,
                session: None,
            },
        })
        .collect())
}
