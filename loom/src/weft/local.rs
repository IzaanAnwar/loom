//! The device-side cache applier in loom's database (spec §5.7, §12.1): the other half of the `project::apply` split.
//! The hub judges (`weft::hub`); the device applies what the hub committed and queues what it made offline.
//!
//! - A `deliver` answer is written as events: each record frame as an event named for its op (source `sync`, the
//!   record's `rid` as its dedupe key, the weft columns filled), each access change as a `weft.scope_refresh`,
//!   `weft.forget` or `weft.snapshot` event. `project::apply` routes them here, so the cache (`weft_object`) is a
//!   projection like any other: a rebuild replays the log onto the same rows.
//! - Older event types fold through the read aliases (`weft::alias`) into legacy objects, so one read model covers
//!   asks written as decisions and asks written as weft ops.
//! - The outbox holds ops made here in `author_seq` order until the hub's verdict on each comes back; the device's
//!   own hash chain (`weft_chain`) gives the next op its `author_seq` and `prev_author`.
//! - The delivery watermark per space (`weft_cursor`) is `through_seq`, never the last record received.

use serde_json::{Value, json};

use super::alias;
use super::fold::{self, Ask, AskState, Obj};
use super::hlc;
use super::hub::{Deliver, Frame};
use crate::clock::Ts;
use crate::domain::event::NewEvent;
use crate::domain::model::{Event, Source};
use crate::error::{Error, Result};
use crate::store::{Reader, Tx};

/// The loom-local event types that carry a delivery stream's access changes.
pub const SCOPE_REFRESH: &str = "weft.scope_refresh";
pub const FORGET: &str = "weft.forget";
pub const SNAPSHOT: &str = "weft.snapshot";

/// One cached object.
#[derive(Debug, Clone, PartialEq)]
pub struct WeftObject {
    pub obj: String,
    pub ty: String,
    pub head: Option<String>,
    pub hub_seq: Option<u64>,
    pub state: Value,
    pub legacy: bool,
    pub event_seq: i64,
}

/// A space's delivery watermark on this device.
#[derive(Debug, Clone, PartialEq)]
pub struct WeftCursor {
    pub space: String,
    pub reader: String,
    pub through_seq: u64,
    pub writer_epoch: u64,
    pub fold_version: u32,
}

/// The weft columns of an op's event.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WeftColumns {
    pub cid: Option<String>,
    pub rid: Option<String>,
    pub hlc: Option<String>,
    pub hub_seq: Option<u64>,
    pub hub_at: Option<String>,
    pub writer_epoch: Option<u64>,
    pub author_device: Option<String>,
    pub author_seq: Option<u64>,
    pub prev_author: Option<String>,
    pub sig: Option<String>,
    pub uv: Option<String>,
    /// `tentative`, `accepted`, `conflict`, or `rejected:<code>`.
    pub op_status: Option<String>,
}

/// What a delivery changed here.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Received {
    /// Events written (records and access changes); a record already in the log is not written twice.
    pub events: usize,
    /// Ops of this device's outbox whose verdict came back.
    pub judged: Vec<(String, String)>,
}

/// The status a verdict is stored as.
pub fn status_of(verdict: &Value) -> String {
    if verdict == "accepted" {
        return "accepted".into();
    }
    if verdict.get("conflict").is_some() {
        return "conflict".into();
    }
    match verdict.get("rejected").and_then(Value::as_str) {
        Some(code) => format!("rejected:{code}"),
        None => "unknown".into(),
    }
}

fn columns(sub: &Value, rid: &str, hub_seq: u64, hub_at: i64, epoch: u64, status: String) -> WeftColumns {
    let s = |k: &str| sub.get(k).and_then(Value::as_str).map(str::to_string);
    WeftColumns {
        cid: s("cid"),
        rid: Some(rid.to_string()),
        hlc: s("hlc"),
        hub_seq: Some(hub_seq),
        hub_at: Some(hlc::format_ts(hub_at)),
        writer_epoch: Some(epoch),
        author_device: sub.pointer("/author/device").and_then(Value::as_str).map(str::to_string),
        author_seq: sub.get("author_seq").and_then(Value::as_u64),
        prev_author: s("prev_author"),
        sig: sub.get("sig").map(Value::to_string),
        uv: sub.get("uv").filter(|v| !v.is_null()).map(Value::to_string),
        op_status: Some(status),
    }
}

/// Writes one `deliver` answer for `space` as events, in order, projects each, moves the watermark and takes judged
/// ops out of the outbox. A frame from an older writer epoch than the cursor's is ignored.
pub fn receive(tx: &mut dyn Tx, space: &str, reader: &str, d: &Deliver, now: Ts) -> Result<Received> {
    let cursor = tx.weft_cursor(space)?;
    if cursor.as_ref().is_some_and(|c| d.writer_epoch < c.writer_epoch) {
        return Ok(Received::default());
    }
    let mut out = Received::default();
    let actor = |sub: &Value| sub.pointer("/author/principal").and_then(Value::as_str).unwrap_or("hub:writer").to_string();
    for f in &d.frames {
        let (ev, cols) = match f {
            Frame::Record { hub_seq, hub_at, rid, submission, verdict, moved, objects } => {
                let op = submission.get("op").and_then(Value::as_str).unwrap_or_default();
                let status = status_of(verdict);
                let mut ev = NewEvent::new(op, &actor(submission), Source::Sync);
                ev.subject = submission.get("obj").and_then(Value::as_str).map(str::to_string);
                ev.data = json!({"space": space, "submission": submission, "verdict": verdict, "moved": moved,
                                 "objects": objects});
                ev.dedupe = Some(format!("weft:{rid}"));
                if let Some(id) = submission.get("id").and_then(Value::as_str)
                    && tx.weft_dequeue(id)?
                {
                    out.judged.push((id.to_string(), status.clone()));
                }
                let cols = columns(submission, rid, *hub_seq, *hub_at, d.writer_epoch, status);
                (ev, Some(cols))
            }
            Frame::ScopeRefresh { hub_seq, objects } | Frame::Snapshot { hub_seq, objects } => {
                let kind = if matches!(f, Frame::Snapshot { .. }) { SNAPSHOT } else { SCOPE_REFRESH };
                let mut ev = NewEvent::new(kind, "hub:writer", Source::Sync);
                let objects: serde_json::Map<String, Value> =
                    objects.iter().map(|(o, (h, s))| (o.clone(), json!({"head": h, "state": s}))).collect();
                ev.data = json!({"space": space, "hub_seq": hub_seq, "objects": objects});
                ev.dedupe = Some(format!("weft:{space}:{kind}:{hub_seq}:{reader}"));
                (ev, None)
            }
            Frame::Forget { hub_seq, ids } => {
                let mut ev = NewEvent::new(FORGET, "hub:writer", Source::Sync);
                ev.data = json!({"space": space, "hub_seq": hub_seq, "ids": ids});
                ev.dedupe = Some(format!("weft:{space}:{FORGET}:{hub_seq}:{reader}"));
                (ev, None)
            }
        };
        if let Some(e) = tx.insert_event(&ev, &crate::domain::ops::new_id(now), now)? {
            if let Some(c) = cols {
                tx.weft_stamp_event(e.seq, &c)?;
            }
            apply(tx, &e)?;
            out.events += 1;
        }
    }
    tx.weft_set_cursor(&WeftCursor {
        space: space.into(),
        reader: reader.into(),
        through_seq: d.through_seq,
        writer_epoch: d.writer_epoch,
        fold_version: d.fold_version,
    })?;
    Ok(out)
}

/// Queues an op made here (offline or not yet sent) and advances this device's chain to it.
pub fn queue(tx: &mut dyn Tx, space: &str, sub: &Value, now: Ts) -> Result<()> {
    let device = sub.pointer("/author/device").and_then(Value::as_str).ok_or_else(|| Error::usage("no author.device"))?;
    let seq = sub.get("author_seq").and_then(Value::as_u64).ok_or_else(|| Error::usage("no author_seq"))?;
    let cid = sub.get("cid").and_then(Value::as_str).ok_or_else(|| Error::usage("no cid"))?;
    let expected = next_seq(&*tx, device)?;
    if seq != expected.0 || sub.get("prev_author").and_then(Value::as_str) != expected.1.as_deref() {
        return Err(Error::refused(format!(
            "{device}'s next op is author_seq {} after {}; this one is {seq}",
            expected.0,
            expected.1.as_deref().unwrap_or("nothing")
        )));
    }
    tx.weft_queue(space, sub, now)?;
    tx.weft_set_chain(device, seq, cid)
}

/// The next `author_seq` and `prev_author` this device signs with.
pub fn next_seq(r: &dyn Reader, device: &str) -> Result<(u64, Option<String>)> {
    Ok(match r.weft_chain(device)? {
        Some((seq, cid)) => (seq + 1, Some(cid)),
        None => (1, None),
    })
}

/// `project::apply`'s arm for weft events: an op record, an access change, or an older event type read through a
/// read alias. Anything else is not the cache's.
pub fn apply(tx: &mut dyn Tx, ev: &Event) -> Result<()> {
    match ev.kind.as_str() {
        SCOPE_REFRESH | SNAPSHOT => {
            if ev.kind == SNAPSHOT {
                tx.weft_clear_objects()?;
            }
            let hub_seq = ev.data.get("hub_seq").and_then(Value::as_u64);
            for (obj, v) in ev.data.get("objects").and_then(Value::as_object).into_iter().flatten() {
                let state = v.get("state").cloned().unwrap_or(Value::Null);
                let head = v.get("head").and_then(Value::as_str).filter(|h| !h.is_empty()).map(str::to_string);
                put(tx, obj, head, hub_seq, state, false, ev.seq)?;
            }
        }
        FORGET => {
            for id in ev.data.get("ids").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
                tx.weft_drop_object(id)?;
            }
        }
        _ if ev.data.get("submission").is_some() && fold::route(&ev.kind).is_some() => {
            if status_of(&ev.data["verdict"]) != "accepted" {
                return Ok(());
            }
            let rid = ev.dedupe.as_deref().and_then(|d| d.strip_prefix("weft:")).map(str::to_string);
            let hub_seq = tx.weft_event_hub_seq(ev.seq)?;
            let moved: Vec<&str> =
                ev.data.get("moved").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect();
            for (obj, state) in ev.data.get("objects").and_then(Value::as_object).into_iter().flatten() {
                let head = if moved.contains(&obj.as_str()) {
                    rid.clone()
                } else {
                    tx.weft_object(obj)?.and_then(|o| o.head)
                };
                put(tx, obj, head, hub_seq, state.clone(), false, ev.seq)?;
            }
            for obj in moved {
                if let Some(mut o) = tx.weft_object(obj)? {
                    o.head = rid.clone();
                    o.event_seq = ev.seq;
                    tx.weft_put_object(&o)?;
                }
            }
        }
        _ => {
            if let Some(a) = alias::read(ev) {
                legacy(tx, ev, &a)?;
            }
        }
    }
    Ok(())
}

fn put(tx: &mut dyn Tx, obj: &str, head: Option<String>, hub_seq: Option<u64>, state: Value, legacy: bool, seq: i64) -> Result<()> {
    let ty = state.get("type").and_then(Value::as_str).unwrap_or("unknown").to_string();
    tx.weft_put_object(&WeftObject { obj: obj.into(), ty, head, hub_seq, state, legacy, event_seq: seq })
}

/// Folds an older event, read as a weft op, into a legacy object: asks from decisions. Rulings and messages are read
/// through the aliases by their own packages' read models (A3, C5); nothing here stores them.
fn legacy(tx: &mut dyn Tx, ev: &Event, a: &alias::Aliased) -> Result<()> {
    if !a.op.starts_with("ask.") {
        return Ok(());
    }
    let current = tx.weft_object(&a.obj)?.and_then(|o| serde_json::from_value::<Obj>(o.state).ok());
    let at = ev.ts.unix_ms();
    let body = &a.body;
    let s = |k: &str| body.get(k).and_then(Value::as_str).map(str::to_string);
    let next = match (a.op, current) {
        ("ask.open", _) => Some(Ask {
            asker: s("asker").unwrap_or_default(),
            addressee: s("addressee").unwrap_or_default(),
            kind: s("kind").unwrap_or_default(),
            state: AskState::Open,
            revision: 1,
            facts: Vec::new(),
            vetted: None,
            unvetted: false,
            opened_at: at,
            deadline: None,
            default: None,
            options: Default::default(),
            answer: None,
            by_default: false,
            follow_up: false,
            joined_into: None,
            effect_waits: false,
            legacy: true,
        }),
        ("ask.join", _) => Some(Ask {
            asker: s("asker").unwrap_or_default(),
            addressee: "role:owner".into(),
            kind: "decision".into(),
            state: AskState::Joined,
            revision: 1,
            facts: Vec::new(),
            vetted: None,
            unvetted: false,
            opened_at: at,
            deadline: None,
            default: None,
            options: Default::default(),
            answer: None,
            by_default: false,
            follow_up: false,
            joined_into: s("into"),
            effect_waits: false,
            legacy: true,
        }),
        (op, Some(Obj::Ask(mut ask))) => {
            match op {
                "ask.answer" | "ask.relay" => {
                    ask.state = AskState::Confirmed;
                    ask.answer = s("option");
                }
                "ask.supersede" => {
                    ask.state = AskState::Superseded;
                    ask.answer = s("option");
                }
                "ask.close" => ask.state = AskState::Closed,
                "ask.withdraw" => ask.state = AskState::Withdrawn,
                "ask.explain" => ask.state = AskState::NeedsRewrite,
                "ask.reword" => {
                    ask.revision += 1;
                    ask.state = AskState::Open;
                }
                _ => {}
            }
            Some(ask)
        }
        // An alias for a decision the cache never saw opened (a `note`, or a log that starts later): nothing to fold.
        _ => None,
    };
    if let Some(ask) = next {
        let state = serde_json::to_value(Obj::Ask(ask)).map_err(|e| Error::internal(format!("weft object: {e}")))?;
        put(tx, &a.obj, None, None, state, true, ev.seq)?;
    }
    Ok(())
}
