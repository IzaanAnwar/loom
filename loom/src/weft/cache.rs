//! The device side (spec §5.7, §5.6 "Offline"): a cache of what the device's principal may read, labelled with the
//! delivery watermark, and an outbox of tentative ops sent in `author_seq` order on reconnect. Nothing a device did
//! offline has an effect outside it until the hub commits it.

use std::collections::BTreeMap;

use serde_json::Value;

use super::hub::{Deliver, Frame, Hub, UNSEEN_WINNER};
use super::verdict::{Refused, Stamp};

/// One device's cache and outbox.
#[derive(Debug, Default)]
pub struct Cache {
    pub reader: String,
    /// The delivery watermark: every position up to it was considered for this reader, filtered ones included.
    pub through_seq: u64,
    pub writer_epoch: u64,
    /// Visible objects and their heads.
    pub heads: BTreeMap<String, String>,
    /// Ops made here and not yet judged, shown as tentative.
    pub outbox: Vec<Value>,
    /// What the hub said of each sent op, by op id.
    pub verdicts: BTreeMap<String, Stamp>,
    /// Conflicts as this reader is shown them, by op id: the winning rid, or "lost to a change you cannot see".
    pub conflicts: BTreeMap<String, String>,
}

impl Cache {
    pub fn new(reader: &str) -> Cache {
        Cache { reader: reader.into(), ..Default::default() }
    }

    /// Applies a `deliver` answer in order: records move heads, `scope_refresh` adds objects as of its position,
    /// `forget` drops them. A frame from an older writer epoch is ignored.
    pub fn apply(&mut self, d: &Deliver) {
        if d.writer_epoch < self.writer_epoch {
            return;
        }
        self.writer_epoch = d.writer_epoch;
        for f in &d.frames {
            match f {
                Frame::Record { submission, verdict, .. } => {
                    let obj = submission.get("obj").and_then(Value::as_str).unwrap_or_default();
                    let id = submission.get("id").and_then(Value::as_str).unwrap_or_default();
                    if *verdict == "accepted" {
                        if let Ok(rid) = super::id::rid(submission) {
                            self.heads.insert(obj.into(), rid.clone());
                            for o in super::fold::record_touches(submission) {
                                self.heads.insert(o, rid.clone());
                            }
                        }
                    } else if let Some(w) = verdict.get("conflict").and_then(Value::as_str) {
                        self.conflicts.insert(id.into(), w.into());
                    }
                }
                Frame::ScopeRefresh { objects, .. } => {
                    self.heads.extend(objects.iter().map(|(k, v)| (k.clone(), v.clone())));
                }
                Frame::Forget { ids, .. } => {
                    for id in ids {
                        self.heads.remove(id);
                    }
                }
            }
        }
        self.through_seq = d.through_seq;
    }

    /// Reconnects: fetches everything after the cursor and applies it.
    pub fn sync(&mut self, hub: &Hub) {
        let d = hub.deliver(&self.reader, self.through_seq);
        self.apply(&d);
    }

    /// Queues an op made offline.
    pub fn queue(&mut self, sub: Value) {
        self.outbox.push(sub);
    }

    /// Sends the outbox in `author_seq` order; each op is judged on arrival. Returns the refused ones.
    pub fn flush(&mut self, hub: &mut Hub) -> Vec<(Value, Refused)> {
        let mut out = std::mem::take(&mut self.outbox);
        out.sort_by_key(|s| s.get("author_seq").and_then(Value::as_u64).unwrap_or(0));
        let mut refused = Vec::new();
        for sub in out {
            match hub.submit(&sub) {
                Ok(stamp) => {
                    let id = sub.get("id").and_then(Value::as_str).unwrap_or_default().to_string();
                    self.verdicts.insert(id, stamp);
                }
                Err(e) => refused.push((sub, e)),
            }
        }
        self.sync(hub);
        refused
    }

    /// Whether this reader was shown a conflict for op `id` whose winner it can't read.
    pub fn lost_unseen(&self, id: &str) -> bool {
        self.conflicts.get(id).is_some_and(|w| w == UNSEEN_WINNER)
    }
}
