//! The device side (spec §5.7, §5.6 "Offline", §5.8): a cache of what the device's principal may read, labelled
//! with the delivery watermark, and an outbox of tentative ops sent in `author_seq` order on reconnect. Nothing a
//! device did offline has an effect outside it until the hub commits it. A device that doesn't know the space's
//! pinned fold version shows the ops it can't judge as opaque (their type name only) and pushes nothing until it
//! updates. `weft::local` keeps the same cache in loom's database.

use std::collections::BTreeMap;

use serde_json::Value;

use super::hub::{Deliver, Frame, Hub, UNSEEN_WINNER};
use super::registry;
use super::verdict::{Refused, Stamp};

/// One device's cache and outbox.
#[derive(Debug)]
pub struct Cache {
    pub reader: String,
    /// The fold versions this device's binary knows.
    pub known_version: u32,
    /// The delivery watermark: every position up to it was considered for this reader, filtered ones included.
    pub through_seq: u64,
    pub writer_epoch: u64,
    /// Visible objects and their heads.
    pub heads: BTreeMap<String, String>,
    /// Visible objects' states, as the hub projected them.
    pub objects: BTreeMap<String, Value>,
    /// Ops made here and not yet judged, shown as tentative.
    pub outbox: Vec<Value>,
    /// What the hub said of each sent op, by op id.
    pub verdicts: BTreeMap<String, Stamp>,
    /// Conflicts as this reader is shown them, by op id: the winning rid, or "lost to a change you cannot see".
    pub conflicts: BTreeMap<String, String>,
    /// Rejections of this person's own ops, by op id: the code.
    pub rejected: BTreeMap<String, Value>,
    /// Records of op types this binary doesn't know: `(hub_seq, op type)`, shown by name, never judged.
    pub opaque: Vec<(u64, String)>,
    /// The space pins a fold version this binary doesn't know.
    pub update_needed: bool,
}

impl Cache {
    pub fn new(reader: &str) -> Cache {
        Cache::knowing(reader, *registry::KNOWN_FOLD_VERSIONS.iter().max().unwrap_or(&1))
    }

    /// A cache on a binary that knows fold versions up to `known_version`.
    pub fn knowing(reader: &str, known_version: u32) -> Cache {
        Cache {
            reader: reader.into(),
            known_version,
            through_seq: 0,
            writer_epoch: 0,
            heads: BTreeMap::new(),
            objects: BTreeMap::new(),
            outbox: Vec::new(),
            verdicts: BTreeMap::new(),
            conflicts: BTreeMap::new(),
            rejected: BTreeMap::new(),
            opaque: Vec::new(),
            update_needed: false,
        }
    }

    /// Applies a `deliver` answer in order: records set the states and heads they carry, `scope_refresh` adds
    /// objects as of its position, `forget` drops them, a snapshot replaces everything. A frame from an older writer
    /// epoch is ignored.
    pub fn apply(&mut self, d: &Deliver) {
        if d.writer_epoch < self.writer_epoch {
            return;
        }
        self.writer_epoch = d.writer_epoch;
        self.update_needed = d.fold_version > self.known_version;
        for f in &d.frames {
            match f {
                Frame::Record { hub_seq, rid, submission, verdict, moved, objects, .. } => {
                    let op = submission.get("op").and_then(Value::as_str).unwrap_or_default();
                    let id = submission.get("id").and_then(Value::as_str).unwrap_or_default();
                    if registry::entry(op, self.known_version).is_none() {
                        self.opaque.push((*hub_seq, op.to_string()));
                        continue;
                    }
                    if *verdict == "accepted" {
                        for (o, v) in objects {
                            self.objects.insert(o.clone(), v.clone());
                        }
                        for o in moved {
                            self.heads.insert(o.clone(), rid.clone());
                        }
                    } else if let Some(w) = verdict.get("conflict").and_then(Value::as_str) {
                        self.conflicts.insert(id.into(), w.into());
                    } else if let Some(code) = verdict.get("rejected") {
                        self.rejected.insert(id.into(), code.clone());
                    }
                }
                Frame::ScopeRefresh { objects, .. } => {
                    for (o, (head, state)) in objects {
                        self.heads.insert(o.clone(), head.clone());
                        self.objects.insert(o.clone(), state.clone());
                    }
                }
                Frame::Forget { ids, .. } => {
                    for id in ids {
                        self.heads.remove(id);
                        self.objects.remove(id);
                    }
                }
                Frame::Snapshot { objects, .. } => {
                    self.heads = objects.iter().map(|(o, (h, _))| (o.clone(), h.clone())).collect();
                    self.objects = objects.iter().map(|(o, (_, s))| (o.clone(), s.clone())).collect();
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

    /// Sends the outbox in `author_seq` order; each op is judged on arrival. Returns the refused ones. A device that
    /// needs an update sends nothing and keeps its outbox.
    pub fn flush(&mut self, hub: &mut Hub) -> Vec<(Value, Refused)> {
        self.sync(hub);
        if self.update_needed {
            return Vec::new();
        }
        let mut out = std::mem::take(&mut self.outbox);
        out.sort_by_key(|s| s.get("author_seq").and_then(Value::as_u64).unwrap_or(0));
        let mut refused = Vec::new();
        for sub in out {
            match hub.submit(&sub) {
                Ok(stamp) => {
                    let id = sub.get("id").and_then(Value::as_str).unwrap_or_default().to_string();
                    self.verdicts.insert(id, stamp);
                }
                Err(Refused::HubClosed) => self.outbox.push(sub),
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
