//! The hub's judging fold, in process (A0; spec §5.4 to §5.7, `week1-contracts.md` §2). Every submission is judged
//! once, on arrival, against the hub's current state, with `hub_at` as the only clock, and stored with its verdict.
//! Checks run in the spec's order: identity and proofs, record identity, fold version, authorship, uv,
//! compare-and-set on every changed object's head, the type's legality and invariants, and the safety checks that
//! gate committed state. An accepted op changes all its objects in one step or none.
//!
//! This is the in-process hub model the contract fixtures (A0-F0 to A0-F13) run against. The durable writer (lease,
//! ledger, group commit, recovery window; C0 and C1) wraps the same `judge` step.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use ed25519_dalek::{SigningKey, VerifyingKey};
use serde_json::{Map, Value, json};

use super::fold::{self, Device, Obj, Op, UvKey, World};
use super::id;
use super::registry::{self, Kind, Uv};
use super::verdict::{Refused, Reject, Stamp, Stored, Verdict};

/// The principal the active writer authors timers and executor ops as.
pub const WRITER: &str = "hub:writer";

/// Checks a person's uv proof: `(alg, key, challenge, value)`. The production formats (`se-p256`, `webauthn`) are
/// D0's verifier; the model takes any function.
pub type UvCheck = fn(&str, &str, &[u8; 32], &str) -> bool;

/// The in-process hub for one space.
pub struct Hub {
    pub space: String,
    /// The space's pinned fold version.
    pub pinned: u32,
    pub writer_epoch: u64,
    seq: u64,
    hub_at: i64,
    /// The disciplined clock's reading (ms); tests move it. `hub_at = max(previous + 1 ms, clock)`.
    pub clock: i64,
    writer_key: SigningKey,
    writer_seq: u64,
    records: Vec<Stored>,
    by_id: HashMap<String, usize>,
    by_cid: HashMap<String, usize>,
    heads: BTreeMap<String, String>,
    world: World,
    provenance: HashSet<String>,
    uv_check: UvCheck,
}

/// A frame of one reader's delivery stream (spec §5.7).
#[derive(Debug, Clone, PartialEq)]
pub enum Frame {
    /// A record the reader may see, its verdict projected for that reader.
    Record { hub_seq: u64, submission: Value, verdict: Value },
    /// Objects that became visible at `hub_seq`, with their heads then.
    ScopeRefresh { hub_seq: u64, objects: BTreeMap<String, String> },
    /// Ids that left the reader's view at `hub_seq`.
    Forget { hub_seq: u64, ids: Vec<String> },
}

/// A `deliver` answer: frames after the reader's cursor and the watermark the hub considered.
#[derive(Debug, Clone, PartialEq)]
pub struct Deliver {
    pub writer_epoch: u64,
    pub through_seq: u64,
    pub frames: Vec<Frame>,
}

/// What a reader is shown for a conflict whose winning op it can't read.
pub const UNSEEN_WINNER: &str = "lost to a change you cannot see";

impl Hub {
    pub fn new(space: &str, clock: i64, uv_check: UvCheck) -> Hub {
        let writer_key = SigningKey::from_bytes(&[0x57; 32]);
        let mut world = World::default();
        world
            .devices
            .insert("hub:1".into(), Device { owner: "hub".into(), key: writer_key.verifying_key(), revoked: false });
        Hub {
            space: space.into(),
            pinned: 1,
            writer_epoch: 1,
            seq: 0,
            hub_at: 0,
            clock,
            writer_key,
            writer_seq: 0,
            records: Vec::new(),
            by_id: HashMap::new(),
            by_cid: HashMap::new(),
            heads: BTreeMap::new(),
            world,
            provenance: HashSet::new(),
            uv_check,
        }
    }

    /// Enrolls a device for `owner` (a person's name, or a `service:` address) outside the op stream: the space's
    /// bootstrap. Later devices come by `device.enroll`.
    pub fn enroll(&mut self, device: &str, owner: &str, key: VerifyingKey) {
        self.world.devices.insert(device.into(), Device { owner: owner.into(), key, revoked: false });
    }

    /// Binds a person's uv key to one of their devices (bootstrap; later by `uv_key.pair`).
    pub fn enroll_uv(&mut self, key: &str, person: &str, device: &str) {
        self.world.uv_keys.insert(key.into(), UvKey { person: person.into(), device: device.into() });
    }

    pub fn hub_seq(&self) -> u64 {
        self.seq
    }

    pub fn hub_at(&self) -> i64 {
        self.hub_at
    }

    /// The `rid` of an object's last accepted op.
    pub fn head(&self, obj: &str) -> Option<&str> {
        self.heads.get(obj).map(String::as_str)
    }

    pub fn obj(&self, obj: &str) -> Option<&Obj> {
        self.world.objs.get(obj)
    }

    pub fn device(&self, id: &str) -> Option<&Device> {
        self.world.devices.get(id)
    }

    pub fn record(&self, hub_seq: u64) -> Option<&Stored> {
        self.records.get(usize::try_from(hub_seq).ok()?.checked_sub(1)?)
    }

    pub fn records(&self) -> &[Stored] {
        &self.records
    }

    /// The record stored for an op id.
    pub fn by_id(&self, op_id: &str) -> Option<&Stored> {
        self.by_id.get(op_id).map(|i| &self.records[*i])
    }

    /// Judges one submission. A refused one (bad signature or cid, not a submission) is not stored; anything else is
    /// stored with its verdict, and an identical retry returns the original stamp.
    pub fn submit(&mut self, sub: &Value) -> Result<Stamp, Refused> {
        let parsed = Parsed::read(sub)?;
        let rid = id::rid(sub).map_err(|e| Refused::Malformed(format!("{e:?}")))?;
        let cid = id::cid(sub).map_err(|e| Refused::Malformed(format!("{e:?}")))?;
        if parsed.cid != cid {
            return Err(Refused::BadSig);
        }
        let device = self.world.devices.get(parsed.device).cloned();
        if let Some(d) = &device
            && !id::verify(&d.key, &cid, parsed.sig)
        {
            return Err(Refused::BadSig);
        }
        // Record identity: one submission per op id.
        if let Some(i) = self.by_id.get(parsed.id) {
            let original = &self.records[*i];
            if original.stamp.rid == rid {
                return Ok(original.stamp.clone());
            }
            return Ok(self.store(sub, rid, cid, Verdict::Rejected(Reject::DuplicateIdConflict), false));
        }
        let verdict = match self.judge(&parsed, device.as_ref()) {
            Ok(world) => {
                let touched = world.1;
                self.world = world.0;
                if let Some(p) = &parsed.provenance {
                    self.provenance.insert(p.clone());
                }
                let stamp = self.store(sub, rid.clone(), cid, Verdict::Accepted, true);
                for obj in touched {
                    self.heads.insert(obj, rid.clone());
                }
                return Ok(stamp);
            }
            Err(v) => v,
        };
        Ok(self.store(sub, rid, cid, verdict, true))
    }

    fn store(&mut self, sub: &Value, rid: String, cid: String, verdict: Verdict, index: bool) -> Stamp {
        self.seq += 1;
        self.hub_at = (self.hub_at + 1).max(self.clock);
        let stamp = Stamp { rid, hub_seq: self.seq, hub_at: self.hub_at, writer_epoch: self.writer_epoch, verdict };
        self.records.push(Stored { submission: sub.clone(), stamp: stamp.clone() });
        let at = self.records.len() - 1;
        if index {
            if let Some(op_id) = sub.get("id").and_then(Value::as_str) {
                self.by_id.insert(op_id.into(), at);
            }
            self.by_cid.entry(cid).or_insert(at);
        }
        stamp
    }

    /// The hub_at the next record gets.
    fn next_at(&self) -> i64 {
        (self.hub_at + 1).max(self.clock)
    }

    /// Checks 2 to 8 of §5.4. On acceptance, the world after the op and the objects whose head it moves.
    fn judge(&self, p: &Parsed, device: Option<&Device>) -> Result<(World, Vec<String>), Verdict> {
        let reject = |r: Reject| Verdict::Rejected(r);
        // 2. The device is enrolled, not revoked, and bound to the author's person (or hosts the session).
        let Some(device) = device else { return Err(reject(Reject::NotAuthorised)) };
        if device.revoked || device.owner != fold::owner_of(p.principal) {
            return Err(reject(Reject::NotAuthorised));
        }
        // A dependent op whose earlier tentative op from the same device did not win (§5.6).
        for dep in &p.deps {
            if let Some(i) = self.by_cid.get(dep) {
                let rec = &self.records[*i];
                let same_device = rec.submission.pointer("/author/device").and_then(Value::as_str) == Some(p.device);
                if same_device && !rec.stamp.verdict.is_accepted() {
                    return Err(reject(Reject::PrerequisiteLost));
                }
            }
        }
        // 3. The op type and every field are in the pinned fold version.
        let Some(entry) = registry::entry(p.op, self.pinned) else { return Err(reject(Reject::NotInFoldVersion)) };
        if p.fold_version > self.pinned || p.unknown_field {
            return Err(reject(Reject::NotInFoldVersion));
        }
        // 4. The principal kind may author it; the writer's ops come only from the writer's own device.
        let Some(kind) = Kind::of(p.principal) else { return Err(reject(Reject::NotAuthorised)) };
        if !entry.authors.contains(&kind) || (kind == Kind::Writer) != (device.owner == "hub") {
            return Err(reject(Reject::NotAuthorised));
        }
        let at = self.next_at();
        let op = Op {
            op: p.op,
            obj: p.obj,
            body: p.body,
            author: p.principal,
            device: p.device,
            at,
            refs: &p.refs,
            seen_seq: p.seen_seq,
        };
        // The object-level authority: addressee, asker, holder, grantor, lease holder.
        fold::authorised(&self.world, &op).map_err(reject)?;
        // 5. uv where the op needs it, from the author's own enrolled key on this device.
        let needs_uv = match entry.uv {
            Uv::Never => false,
            Uv::Always => true,
            Uv::GateOrPermission => fold::gate_or_permission(&self.world, p.obj),
        };
        if needs_uv {
            if matches!(kind, Kind::Session | Kind::Agent) {
                return Err(reject(Reject::UvFromSession));
            }
            if !self.uv_ok(p) {
                return Err(reject(Reject::UvRequired));
            }
        }
        if let Some(e) = &p.provenance
            && self.provenance.contains(e)
        {
            return Err(reject(Reject::ProvenanceUsed));
        }
        // An op on an ask that was joined into another (§5.6): ops committed before the join stand.
        if let Some(live) = fold::joined_into(&self.world, &op) {
            return Err(reject(Reject::PrerequisiteJoined { live }));
        }
        // 6. Compare-and-set: every object the op changes is listed, and its head hasn't moved.
        let changes = fold::touched(&self.world, &op).map_err(reject)?;
        for obj in changes.iter().filter(|o| self.heads.contains_key(*o)) {
            if !p.expect_head.contains_key(obj) {
                return Err(reject(Reject::MissingHead));
            }
        }
        for obj in &changes {
            if let (Some(head), Some(want)) = (self.heads.get(obj), p.expect_head.get(obj))
                && head != want
            {
                return Err(Verdict::Conflict { winner: head.clone() });
            }
        }
        // 7 and 8. Legal from the current state, invariants and gating checks at hub_at, all objects or none.
        let mut world = self.world.clone();
        fold::apply(&mut world, &op).map_err(reject)?;
        let mut moved: BTreeSet<String> = changes.into_iter().collect();
        moved.insert(p.obj.to_string());
        moved.extend(fold::created(&world, &op));
        Ok((world, moved.into_iter().collect()))
    }

    fn uv_ok(&self, p: &Parsed) -> bool {
        let Some(uv) = p.uv else { return false };
        let field = |k: &str| uv.get(k).and_then(Value::as_str);
        let (Some(alg), Some(key), Some(value)) = (field("alg"), field("key"), field("value")) else { return false };
        let Some(bound) = self.world.uv_keys.get(key) else { return false };
        if bound.device != p.device || fold::owner_of(p.principal) != bound.person {
            return false;
        }
        let challenge = match p.op {
            "approval.give" => {
                let Some(intent) = p.body.get("intent") else { return false };
                match id::approve_challenge(intent) {
                    Ok(c) => c,
                    Err(_) => return false,
                }
            }
            _ => id::uv_challenge(p.cid),
        };
        (self.uv_check)(alg, key, &challenge, value)
    }

    /// A writer-authored op (a timer or an executor step), signed with the writer's key and judged like any other.
    /// `expect_head` is filled from the current heads of the objects it changes.
    pub fn author(&mut self, op: &str, obj: &str, body: Value) -> Stamp {
        self.writer_seq += 1;
        let probe = Op {
            op,
            obj,
            body: &body,
            author: WRITER,
            device: "hub:1",
            at: self.next_at(),
            refs: &[],
            seen_seq: self.seq,
        };
        let heads: Map<String, Value> = fold::touched(&self.world, &probe)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|o| self.heads.get(&o).map(|h| (o, json!(h))))
            .collect();
        let draft = json!({
            "weft": "1", "op": op, "id": format!("op_hub{:020}", self.writer_seq), "obj": obj, "space": self.space,
            "author": {"principal": WRITER, "device": "hub:1"},
            "at": super::hlc::format_ts(self.next_at()),
            "hlc": super::hlc::Hlc { millis: self.next_at(), counter: 0 }.format(),
            "author_seq": self.writer_seq, "seen_seq": self.seq, "fold_version": self.pinned,
            "expect_head": if heads.is_empty() { Value::Null } else { Value::Object(heads) },
            "body": body, "refs": [], "taint": [],
        });
        let sub = id::seal(draft, &self.writer_key, "dk_hub_1").expect("the writer's draft has a canonical form");
        self.submit(&sub).expect("the writer's own submission is well formed")
    }

    /// `authorize` (spec §9.3 step 1): consumes the approval, reserves the grant's budget and commits
    /// `action.intent` with its execution claim (`start_by = hub_at + 30 s`), atomically.
    pub fn authorize(&mut self, intent: &str, approval: &str, executor: &str) -> Stamp {
        let start_by = self.next_at() + 30_000;
        self.author("action.intent", intent, json!({"approval": approval, "executor": executor, "start_by": start_by}))
    }

    /// `start`, by the claim's executor only, before `start_by`, once, with no revocation committed since the
    /// intent. Its commit is the revocation boundary.
    pub fn start(&mut self, intent: &str, executor: &str) -> Stamp {
        self.author("action.started", intent, json!({"executor": executor}))
    }

    /// The reader's delivery stream after cursor `after`: records it may read, with `scope_refresh` and `forget` at
    /// each access change in order. A cursor older than retention would get a snapshot; the model retains all.
    pub fn deliver(&self, reader: &str, after: u64) -> Deliver {
        let mut access = fold::Access::default();
        let mut frames = Vec::new();
        let mut heads: BTreeMap<String, String> = BTreeMap::new();
        for rec in &self.records {
            let seq = rec.stamp.hub_seq;
            let obj = rec.submission.get("obj").and_then(Value::as_str).unwrap_or_default().to_string();
            let accepted = rec.stamp.verdict.is_accepted();
            if accepted {
                for o in std::iter::once(obj.clone()).chain(fold::record_touches(&rec.submission)) {
                    heads.insert(o, rec.stamp.rid.clone());
                }
            }
            let change = if accepted { access.apply(&rec.submission, reader) } else { fold::AccessChange::None };
            if seq <= after {
                continue;
            }
            match change {
                fold::AccessChange::Gained(objs) => {
                    let objects =
                        objs.into_iter().filter_map(|o| heads.get(&o).map(|h| (o.clone(), h.clone()))).collect();
                    frames.push(Frame::ScopeRefresh { hub_seq: seq, objects });
                    continue;
                }
                fold::AccessChange::Lost(ids) => {
                    let ids = ids.into_iter().filter(|o| heads.contains_key(o)).collect();
                    frames.push(Frame::Forget { hub_seq: seq, ids });
                    continue;
                }
                fold::AccessChange::None => {}
            }
            if !access.may_read(reader, &obj) {
                continue;
            }
            let verdict = match &rec.stamp.verdict {
                Verdict::Conflict { winner } if !self.winner_readable(&access, reader, winner) => {
                    json!({"conflict": UNSEEN_WINNER})
                }
                v => v.to_json(),
            };
            frames.push(Frame::Record { hub_seq: seq, submission: rec.submission.clone(), verdict });
        }
        Deliver { writer_epoch: self.writer_epoch, through_seq: self.seq, frames }
    }

    fn winner_readable(&self, access: &fold::Access, reader: &str, winner: &str) -> bool {
        self.records
            .iter()
            .find(|r| r.stamp.rid == winner)
            .and_then(|r| r.submission.get("obj").and_then(Value::as_str))
            .is_some_and(|o| access.may_read(reader, o))
    }

    /// `get_blob`: the content only if the reader may currently read an object whose accepted op references it. A
    /// refusal looks the same as a missing blob.
    pub fn get_blob(&self, reader: &str, hash: &str, store: &HashMap<String, Vec<u8>>) -> Option<Vec<u8>> {
        let mut access = fold::Access::default();
        for rec in self.records.iter().filter(|r| r.stamp.verdict.is_accepted()) {
            access.apply(&rec.submission, reader);
        }
        let wanted = format!("blob:{hash}");
        let referenced = self.records.iter().filter(|r| r.stamp.verdict.is_accepted()).any(|r| {
            let refs = r.submission.get("refs").and_then(Value::as_array);
            let obj = r.submission.get("obj").and_then(Value::as_str).unwrap_or_default();
            refs.is_some_and(|refs| refs.iter().any(|x| x.as_str() == Some(wanted.as_str())))
                && access.may_read(reader, obj)
        });
        if referenced { store.get(hash).cloned() } else { None }
    }
}

/// The fields of a submission the hub reads, checked for shape.
struct Parsed<'a> {
    op: &'a str,
    id: &'a str,
    obj: &'a str,
    principal: &'a str,
    device: &'a str,
    cid: &'a str,
    sig: &'a str,
    uv: Option<&'a Map<String, Value>>,
    deps: Vec<String>,
    refs: Vec<String>,
    seen_seq: u64,
    fold_version: u32,
    expect_head: BTreeMap<String, String>,
    body: &'a Value,
    provenance: Option<String>,
    unknown_field: bool,
}

impl<'a> Parsed<'a> {
    fn read(sub: &'a Value) -> Result<Parsed<'a>, Refused> {
        let bad = |what: &str| Refused::Malformed(what.to_string());
        let map = sub.as_object().ok_or_else(|| bad("not an object"))?;
        if let Some(k) = id::STAMP_KEYS.iter().find(|k| map.contains_key(**k)) {
            return Err(bad(&format!("carries the stamp key {k}")));
        }
        let s = |k: &str| map.get(k).and_then(Value::as_str).ok_or_else(|| bad(k));
        if s("weft")? != "1" {
            return Err(bad("weft"));
        }
        let author = map.get("author").and_then(Value::as_object).ok_or_else(|| bad("author"))?;
        let a = |k: &str| author.get(k).and_then(Value::as_str).ok_or_else(|| bad(k));
        let list = |k: &str| -> Vec<String> {
            map.get(k)
                .and_then(Value::as_array)
                .map(|v| v.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
                .unwrap_or_default()
        };
        let expect_head = match map.get("expect_head") {
            None | Some(Value::Null) => BTreeMap::new(),
            Some(Value::Object(m)) => m
                .iter()
                .map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_string())).ok_or_else(|| bad("expect_head")))
                .collect::<Result<_, _>>()?,
            Some(_) => return Err(bad("expect_head")),
        };
        let sig = map.get("sig").and_then(|v| v.get("value")).and_then(Value::as_str).ok_or(Refused::BadSig)?;
        Ok(Parsed {
            op: s("op")?,
            id: s("id")?,
            obj: s("obj")?,
            principal: a("principal")?,
            device: a("device")?,
            cid: s("cid")?,
            sig,
            uv: map.get("uv").and_then(Value::as_object),
            deps: list("deps"),
            refs: list("refs"),
            seen_seq: map.get("seen_seq").and_then(Value::as_u64).ok_or_else(|| bad("seen_seq"))?,
            fold_version: map
                .get("fold_version")
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok())
                .ok_or_else(|| bad("fold_version"))?,
            expect_head,
            body: map.get("body").filter(|b| b.is_object()).ok_or_else(|| bad("body"))?,
            provenance: map
                .get("provenance")
                .and_then(|p| p.get("event_id"))
                .and_then(Value::as_str)
                .map(str::to_string),
            unknown_field: map.keys().any(|k| !registry::FIELDS.contains(&k.as_str())),
        })
    }
}
