//! The hub's judging fold, in process (A0; spec §5.4 to §5.8, `week1-contracts.md` §2). Every submission is judged
//! once, on arrival, against the hub's current state, with `hub_at` as the only clock, and stored with its verdict.
//! Checks run in the spec's order: identity and proofs, record identity, fold version, authorship, uv,
//! compare-and-set on every changed object's head, the type's legality and invariants, and the safety checks that
//! gate committed state. An accepted op changes all its objects in one step or none.
//!
//! Around the judge: writer-authored timers with the reconnect window (security expiries never held), a closed hub
//! while the commit ledger is out, per-reader delivery (access changes in order, multi-object ops projected to the
//! objects the reader may see, snapshots for a cursor older than retention), read-checked fetches (`want`,
//! `get_blob`) and diffs within a byte budget.
//!
//! This is the in-process hub model the contract fixtures (A0-F0 to A0-F13) and CORE-001 to CORE-023 run against.
//! The durable writer (lease, ledger, group commit, promotion; C0, C1, C2) wraps the same `judge` step.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use ed25519_dalek::{SigningKey, VerifyingKey};
use serde_json::{Map, Value, json};

use super::fold::{self, Device, Obj, Op, UvKey, World};
use super::id;
use super::registry::{self, Kind, Uv};
use super::verdict::{Refused, Reject, Stamp, Stored, Verdict};

/// The principal the active writer authors timers and executor ops as.
pub const WRITER: &str = "hub:writer";
/// The writer's own device.
pub const WRITER_DEVICE: &str = "hub:1";

/// Checks a person's uv proof in the model format: `(alg, key, challenge, value)`. A uv key enrolled with its public
/// material (`fold::UvKey::material`) is checked by `crate::uv` instead.
pub type UvCheck = fn(&str, &str, &[u8; 32], &str) -> bool;

/// A uv check that accepts nothing: for a hub whose every uv key carries its material.
pub fn no_model_uv(_: &str, _: &str, _: &[u8; 32], _: &str) -> bool {
    false
}

/// The in-process hub for one space.
pub struct Hub {
    pub space: String,
    pub writer_epoch: u64,
    seq: u64,
    hub_at: i64,
    /// The disciplined clock's reading (ms); tests move it. `hub_at = max(previous + 1 ms, clock)`.
    pub clock: i64,
    writer_key: SigningKey,
    writer_seq: u64,
    records: Vec<Stored>,
    /// Per record: the objects whose head it moved, and the post-state of each object it changed.
    moved: Vec<Vec<String>>,
    changed: Vec<BTreeMap<String, Value>>,
    by_id: HashMap<String, usize>,
    by_cid: HashMap<String, usize>,
    heads: BTreeMap<String, String>,
    world: World,
    provenance: HashSet<String>,
    uv_check: UvCheck,
    /// The oldest position still served op by op; a cursor before it gets a snapshot.
    retained_from: u64,
    /// The commit ledger answers: while it doesn't, the hub is closed (no acks, timers or authorisation).
    pub ledger_up: bool,
    /// Connect challenges issued and not yet used.
    nonces: HashSet<String>,
    nonce_seq: u64,
}

/// A revocation or suspension as it committed, pushed to the broker, the proxy and every enforcement point
/// (spec §8.2 `deny`, §9.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Denial {
    pub hub_seq: u64,
    /// `device` (a device or service key), `grant` or `approval`.
    pub kind: &'static str,
    pub id: String,
}

/// A device's `hello` (spec §8.2): who it is, where its cursor is, and its signature over the hub's challenge.
#[derive(Debug, Clone)]
pub struct Hello {
    pub device: String,
    pub cursor: u64,
    pub fold_version: u32,
    pub nonce: String,
    /// Padded base64 Ed25519 over `"weft/1 connect\n" + nonce`.
    pub sig: String,
}

/// The hub's `welcome`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Welcome {
    pub writer_epoch: u64,
    pub hub_seq: u64,
    pub hub_at: i64,
    pub fold_version: u32,
    /// The cursor is older than retention: the device starts from a snapshot.
    pub snapshot_required: bool,
}

/// Why a connection was refused. Each looks the same to the device: the connection closes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectError {
    /// The challenge wasn't issued here, or was already used.
    Nonce,
    /// Not an enrolled device, or a revoked one.
    NotEnrolled,
    BadSig,
}

/// One device in the directory a client reads seal keys from (spec §8.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listing {
    pub device: String,
    pub owner: String,
    pub seal_key: Option<String>,
    pub admin_enrolled: bool,
    pub revoked: bool,
}

/// The bytes a device signs to connect.
pub fn connect_message(nonce: &str) -> Vec<u8> {
    [b"weft/1 connect\n".as_slice(), nonce.as_bytes()].concat()
}

/// A frame of one reader's delivery stream (spec §5.7).
#[derive(Debug, Clone, PartialEq)]
pub enum Frame {
    /// A record the reader may see, projected for that reader: its verdict (a conflict's unreadable winner hidden),
    /// the heads it moved and the post-state of each object it changed, both limited to readable objects. When the
    /// op's own object is unreadable the submission is reduced to `{weft, op, id, redacted: true}`.
    Record {
        hub_seq: u64,
        hub_at: i64,
        rid: String,
        submission: Value,
        verdict: Value,
        moved: Vec<String>,
        objects: BTreeMap<String, Value>,
    },
    /// Objects that became visible at `hub_seq`: their heads and states as of that position.
    ScopeRefresh { hub_seq: u64, objects: BTreeMap<String, (String, Value)> },
    /// Ids that left the reader's view at `hub_seq`.
    Forget { hub_seq: u64, ids: Vec<String> },
    /// The cursor was older than retention: every readable object at `hub_seq`; the reader forgets everything else.
    Snapshot { hub_seq: u64, objects: BTreeMap<String, (String, Value)> },
}

/// A `deliver` answer: frames after the reader's cursor and the watermark the hub considered.
#[derive(Debug, Clone, PartialEq)]
pub struct Deliver {
    pub writer_epoch: u64,
    pub through_seq: u64,
    /// The space's pinned fold version: a device that doesn't know it shows "update needed" and can't push.
    pub fold_version: u32,
    pub frames: Vec<Frame>,
}

/// A diff since a cursor (spec §7.3): the latest state of each changed readable object (`None`: forget it).
#[derive(Debug, Clone, PartialEq)]
pub struct Diff {
    pub through_seq: u64,
    pub changes: BTreeMap<String, Option<Value>>,
    /// The byte budget stopped it early; ask again from `through_seq`.
    pub more: bool,
    /// The cursor was older than retention: `changes` is the whole readable state and anything else is forgotten.
    pub snapshot: bool,
}

/// A timer the writer authors when it falls due.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Due {
    pub op: &'static str,
    pub obj: String,
    pub at: i64,
    /// A security expiry (grant, approval, execution cutoff): never held by a reconnect window.
    pub security: bool,
}

impl Frame {
    /// The frame as served (`conformance/weft-1/schemas/frame.schema.json`): tagged by its kind.
    pub fn to_json(&self) -> Value {
        let headed = |objects: &BTreeMap<String, (String, Value)>| -> Map<String, Value> {
            objects.iter().map(|(o, (h, s))| (o.clone(), json!({"head": h, "state": s}))).collect()
        };
        match self {
            Frame::Record { hub_seq, hub_at, rid, submission, verdict, moved, objects } => json!({
                "record": true, "hub_seq": hub_seq, "hub_at": super::hlc::format_ts(*hub_at), "rid": rid,
                "submission": submission, "verdict": verdict, "moved": moved, "objects": objects}),
            Frame::ScopeRefresh { hub_seq, objects } => {
                json!({"scope_refresh": true, "hub_seq": hub_seq, "objects": headed(objects)})
            }
            Frame::Forget { hub_seq, ids } => json!({"forget": true, "hub_seq": hub_seq, "ids": ids}),
            Frame::Snapshot { hub_seq, objects } => json!({"snapshot": true, "hub_seq": hub_seq, "objects": headed(objects)}),
        }
    }
}

impl Deliver {
    /// The answer as served (`deliver.schema.json`).
    pub fn to_json(&self) -> Value {
        json!({"writer_epoch": self.writer_epoch, "through_seq": self.through_seq, "fold_version": self.fold_version,
               "frames": self.frames.iter().map(Frame::to_json).collect::<Vec<_>>()})
    }
}

/// What a reader is shown for a conflict whose winning op it can't read.
pub const UNSEEN_WINNER: &str = "lost to a change you cannot see";

impl Hub {
    pub fn new(space: &str, clock: i64, uv_check: UvCheck) -> Hub {
        let writer_key = SigningKey::from_bytes(&[0x57; 32]);
        let mut world = World::default();
        world
            .devices
            .insert(WRITER_DEVICE.into(), Device { owner: "hub".into(), key: writer_key.verifying_key(), revoked: false, seal_key: None, admin_enrolled: false });
        Hub {
            space: space.into(),
            writer_epoch: 1,
            seq: 0,
            hub_at: 0,
            clock,
            writer_key,
            writer_seq: 0,
            records: Vec::new(),
            moved: Vec::new(),
            changed: Vec::new(),
            by_id: HashMap::new(),
            by_cid: HashMap::new(),
            heads: BTreeMap::new(),
            world,
            provenance: HashSet::new(),
            uv_check,
            retained_from: 1,
            ledger_up: true,
            nonces: HashSet::new(),
            nonce_seq: 0,
        }
    }

    /// Enrolls a device for `owner` (a person's name, or a `service:` address) outside the op stream: the space's
    /// bootstrap. Later devices come by `device.enroll`.
    pub fn enroll(&mut self, device: &str, owner: &str, key: VerifyingKey) {
        self.world.devices.insert(device.into(), Device { owner: owner.into(), key, revoked: false, seal_key: None, admin_enrolled: false });
    }

    /// Binds a person's uv key to one of their devices, checked by the model's uv function (bootstrap).
    pub fn enroll_uv(&mut self, key: &str, person: &str, device: &str) {
        self.world.uv_keys.insert(key.into(), UvKey { person: person.into(), device: device.into(), material: None });
    }

    /// Binds a person's uv key with its public material (`se-p256` or `webauthn`), checked by `crate::uv`.
    pub fn enroll_uv_key(&mut self, key: &str, person: &str, device: &str, material: crate::uv::Enrolled) {
        self.world
            .uv_keys
            .insert(key.into(), UvKey { person: person.into(), device: device.into(), material: Some(material) });
    }

    /// Makes a person a space admin (bootstrap: the space's creator).
    pub fn set_admin(&mut self, person: &str) {
        self.world.admins.insert(person.into());
    }

    /// The space's pinned fold version.
    pub fn pinned(&self) -> u32 {
        self.world.fold_version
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

    pub fn world(&self) -> &World {
        &self.world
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

    /// Positions before `seq` are no longer served op by op: a reader whose cursor is older gets a snapshot.
    pub fn retain_from(&mut self, seq: u64) {
        self.retained_from = self.retained_from.max(seq.min(self.seq + 1));
    }

    /// Judges one submission. A refused one (bad signature or cid, not a submission, the hub closed) is not stored;
    /// anything else is stored with its verdict, and an identical retry returns the original stamp.
    pub fn submit(&mut self, sub: &Value) -> Result<Stamp, Refused> {
        if !self.ledger_up {
            return Err(Refused::HubClosed);
        }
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
            return Ok(self.store(sub, rid, cid, Verdict::Rejected(Reject::DuplicateIdConflict), false, Judged::none()));
        }
        match self.judge(&parsed, device.as_ref()) {
            Ok((world, judged)) => {
                self.world = world;
                if let Some(p) = &parsed.provenance {
                    self.provenance.insert(p.clone());
                }
                for obj in &judged.moved {
                    self.heads.insert(obj.clone(), rid.clone());
                }
                Ok(self.store(sub, rid, cid, Verdict::Accepted, true, judged))
            }
            Err(v) => Ok(self.store(sub, rid, cid, v, true, Judged::none())),
        }
    }

    fn store(&mut self, sub: &Value, rid: String, cid: String, verdict: Verdict, index: bool, j: Judged) -> Stamp {
        self.seq += 1;
        self.hub_at = (self.hub_at + 1).max(self.clock);
        let stamp = Stamp { rid, hub_seq: self.seq, hub_at: self.hub_at, writer_epoch: self.writer_epoch, verdict };
        self.records.push(Stored { submission: sub.clone(), stamp: stamp.clone() });
        self.moved.push(j.moved);
        self.changed.push(j.changed);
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

    /// Checks 2 to 8 of §5.4. On acceptance, the world after the op, the objects whose head it moves and the
    /// post-state of every object it changed.
    fn judge(&self, p: &Parsed, device: Option<&Device>) -> Result<(World, Judged), Verdict> {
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
        // 3. The op type and every field are in the pinned fold version, and this hub's fold judges it.
        let pinned = self.world.fold_version;
        let Some(entry) = registry::entry(p.op, pinned) else { return Err(reject(Reject::NotInFoldVersion)) };
        if p.fold_version > pinned || p.unknown_field || !fold::judges(p.op) {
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
            Uv::Conditional => fold::needs_uv(&self.world, &op),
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
        let claim = fold::claim_only(&self.world, &op);
        let mut world = self.world.clone();
        fold::apply(&mut world, &op).map_err(reject)?;
        let mut moved: BTreeSet<String> = changes.iter().cloned().collect();
        if !claim && fold::moves_own_head(&world, &op) {
            moved.insert(p.obj.to_string());
        }
        let mut candidates: BTreeSet<String> = moved.clone();
        candidates.insert(p.obj.to_string());
        let changed = candidates
            .into_iter()
            .filter_map(|o| {
                let after = world.objs.get(&o)?;
                (self.world.objs.get(&o) != Some(after)).then(|| (o, state_json(after)))
            })
            .collect();
        Ok((world, Judged { moved: moved.into_iter().collect(), changed }))
    }

    fn uv_ok(&self, p: &Parsed) -> bool {
        let Some(uv) = p.uv else { return false };
        let field = |k: &str| uv.get(k).and_then(Value::as_str);
        let (Some(alg), Some(key)) = (field("alg"), field("key")) else { return false };
        let Some(bound) = self.world.uv_keys.get(key) else { return false };
        // The person's own key, on the signing device; pairing a key to a device takes the uv of another of theirs.
        let on_signer = bound.device == p.device;
        if fold::owner_of(p.principal) != bound.person || on_signer == (p.op == "uv_key.pair") {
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
        match &bound.material {
            Some(material) => crate::uv::verify(material, &challenge, &Value::Object(uv.clone())).is_ok(),
            None => field("value").is_some_and(|value| (self.uv_check)(alg, key, &challenge, value)),
        }
    }

    /// A writer-authored op (a timer or an executor step), signed with the writer's key and judged like any other.
    /// `expect_head` is filled from the current heads of the objects it changes. Panics while the hub is closed:
    /// callers that may run then use `try_author`.
    pub fn author(&mut self, op: &str, obj: &str, body: Value) -> Stamp {
        self.try_author(op, obj, body).expect("the writer's own submission is well formed and the hub is open")
    }

    /// `author`, refused while the hub is closed.
    pub fn try_author(&mut self, op: &str, obj: &str, body: Value) -> Result<Stamp, Refused> {
        if !self.ledger_up {
            return Err(Refused::HubClosed);
        }
        self.writer_seq += 1;
        let probe = Op {
            op,
            obj,
            body: &body,
            author: WRITER,
            device: WRITER_DEVICE,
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
            "author": {"principal": WRITER, "device": WRITER_DEVICE},
            "at": super::hlc::format_ts(self.next_at()),
            "hlc": super::hlc::Hlc { millis: self.next_at(), counter: 0 }.format(),
            "author_seq": self.writer_seq, "seen_seq": self.seq, "fold_version": self.world.fold_version,
            "expect_head": if heads.is_empty() { Value::Null } else { Value::Object(heads) },
            "body": body, "refs": [], "taint": [],
        });
        let sub = id::seal(draft, &self.writer_key, "dk_hub_1").map_err(|e| Refused::Malformed(format!("{e:?}")))?;
        self.submit(&sub)
    }

    /// `authorize` (spec §9.3 step 1): consumes the approval, reserves the grant's budget and commits
    /// `action.intent` with its execution claim (`start_by = hub_at + 30 s`), atomically.
    pub fn authorize(&mut self, intent: &str, approval: &str, executor: &str) -> Stamp {
        let start_by = self.next_at() + fold::START_WINDOW_MS;
        self.author("action.intent", intent, json!({"approval": approval, "executor": executor, "start_by": start_by}))
    }

    /// `start`, by the claim's executor only, before `start_by`, once, with no revocation committed since the
    /// intent. Its commit is the revocation boundary.
    pub fn start(&mut self, intent: &str, executor: &str) -> Stamp {
        self.author("action.started", intent, json!({"executor": executor}))
    }

    // -----------------------------------------------------------------------------------------------------------
    // Connections, the directory and the deny feed (§8.2, §8.3, §9.3).

    /// A fresh, single-use connect challenge.
    pub fn challenge(&mut self) -> String {
        self.nonce_seq += 1;
        let n = id::hash_id(format!("{}|{}|{}", self.space, self.writer_epoch, self.nonce_seq).as_bytes());
        self.nonces.insert(n.clone());
        n
    }

    /// Authenticates a device's `hello` (where mTLS isn't available, spec §8.2): its signature over this hub's own
    /// challenge, used once, from an enrolled device that isn't revoked. A revoked device is refused at once (TRN-004).
    pub fn connect(&mut self, hello: &Hello) -> Result<Welcome, ConnectError> {
        if !self.nonces.remove(&hello.nonce) {
            return Err(ConnectError::Nonce);
        }
        let d = self.world.devices.get(&hello.device).filter(|d| !d.revoked).ok_or(ConnectError::NotEnrolled)?;
        let sig: [u8; 64] = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, &hello.sig)
            .ok()
            .and_then(|b| b.try_into().ok())
            .ok_or(ConnectError::BadSig)?;
        use ed25519_dalek::Verifier as _;
        d.key.verify(&connect_message(&hello.nonce), &ed25519_dalek::Signature::from_bytes(&sig)).map_err(|_| ConnectError::BadSig)?;
        Ok(Welcome {
            writer_epoch: self.writer_epoch,
            hub_seq: self.seq,
            hub_at: self.hub_at,
            fold_version: self.world.fold_version,
            snapshot_required: hello.cursor + 1 < self.retained_from,
        })
    }

    /// The directory: every enrolled device and service with its owner, seal key and marks.
    pub fn directory(&self) -> Vec<Listing> {
        self.world
            .devices
            .iter()
            .filter(|(id, _)| id.as_str() != WRITER_DEVICE)
            .map(|(id, d)| Listing {
                device: id.clone(),
                owner: d.owner.clone(),
                seal_key: d.seal_key.clone(),
                admin_enrolled: d.admin_enrolled,
                revoked: d.revoked,
            })
            .collect()
    }

    /// The deny feed after `after`: every committed revocation and expiry of a device or service key, a grant or an
    /// approval, in `hub_seq` order. A broker restarting catches up from its last position before serving.
    pub fn denials(&self, after: u64) -> Vec<Denial> {
        self.records
            .iter()
            .filter(|r| r.stamp.hub_seq > after && r.stamp.verdict.is_accepted())
            .filter_map(|r| {
                let sub = &r.submission;
                let obj = sub.get("obj").and_then(Value::as_str).unwrap_or_default().to_string();
                let (kind, id) = match sub.get("op").and_then(Value::as_str)? {
                    "device.revoke" | "service.revoke" => ("device", sub.pointer("/body/device")?.as_str()?.to_string()),
                    "grant.revoke" | "grant.expire" => ("grant", obj),
                    "approval.void" | "approval.expire" => ("approval", obj),
                    _ => return None,
                };
                Some(Denial { hub_seq: r.stamp.hub_seq, kind, id })
            })
            .collect()
    }

    // -----------------------------------------------------------------------------------------------------------
    // Timers and the reconnect window (§5.6).

    /// Every timer due at the next hub_at, in due order (time, then object).
    pub fn due(&self) -> Vec<Due> {
        let now = self.next_at();
        let mut out: Vec<Due> = self
            .world
            .objs
            .iter()
            .filter_map(|(id, o)| {
                let (op, at, security) = match o {
                    Obj::Ask(a) => fold::ask::due(a).map(|(op, at)| (op, at, false)),
                    Obj::Wait(w) => fold::wait::due(w).map(|(op, at)| (op, at, false)),
                    Obj::Grant(g) => fold::grant::due(g).map(|(op, at)| (op, at, true)),
                    Obj::Approval(a) => fold::approval::due(a).map(|(op, at)| (op, at, true)),
                    Obj::Intent(i) => fold::action::due(i).map(|(op, at)| (op, at, true)),
                    _ => None,
                }?;
                (at <= now).then(|| Due { op, obj: id.clone(), at, security })
            })
            .collect();
        out.sort_by(|a, b| (a.at, &a.obj).cmp(&(b.at, &b.obj)));
        out
    }

    /// Authors every due timer in due order, each judged against the state then. While a reconnect window is open,
    /// work timers are held (they stay due); security expiries run. Nothing runs while the hub is closed.
    pub fn run_timers(&mut self) -> Vec<Stamp> {
        let mut out = Vec::new();
        if !self.ledger_up {
            return out;
        }
        for d in self.due() {
            if !d.security && self.world.window.is_some() {
                continue;
            }
            if let Ok(s) = self.try_author(d.op, &d.obj, json!({})) {
                out.push(s);
            }
        }
        out
    }

    /// A restart or promotion: the writer commits `recovery.window_open` and accepts device submissions first.
    pub fn restart(&mut self, clock: i64, length_ms: i64) -> Stamp {
        self.clock = clock;
        self.author("recovery.window_open", "window", json!({"length_ms": length_ms}))
    }

    /// At the window's end: commits `recovery.window_close`, then runs the held work timers in due order, judged
    /// against the state at that point. Deadlines were not extended.
    pub fn close_window(&mut self) -> Vec<Stamp> {
        let mut out = vec![self.author("recovery.window_close", "window", json!({}))];
        out.extend(self.run_timers());
        out
    }

    /// Side effects (spec §5.6, CORE-016): the actions committed wait fires planned. Only accepted records count;
    /// nothing a rejected, conflicting or refused op carried runs.
    pub fn effects(&self) -> Vec<(u64, Value)> {
        self.records
            .iter()
            .filter(|r| r.stamp.verdict.is_accepted() && r.submission.get("op").and_then(Value::as_str) == Some("wait.fire"))
            .filter_map(|r| Some((r.stamp.hub_seq, r.submission.pointer("/body/actions")?.clone())))
            .collect()
    }

    // -----------------------------------------------------------------------------------------------------------
    // Delivery and fetches (§5.7, §7.2, §7.3).

    /// The reader's delivery stream after cursor `after`: records it may read, projected for it, with
    /// `scope_refresh` and `forget` at each access change in order. A cursor older than retention gets a snapshot.
    pub fn deliver(&self, reader: &str, after: u64) -> Deliver {
        let done = |frames| Deliver {
            writer_epoch: self.writer_epoch,
            through_seq: self.seq,
            fold_version: self.world.fold_version,
            frames,
        };
        if after + 1 < self.retained_from {
            let (_, objects) = self.readable_now(reader);
            return done(vec![Frame::Snapshot { hub_seq: self.seq, objects }]);
        }
        let mut access = fold::Access::default();
        let mut frames = Vec::new();
        let mut state: BTreeMap<String, (String, Value)> = BTreeMap::new();
        for (i, rec) in self.records.iter().enumerate() {
            let seq = rec.stamp.hub_seq;
            let accepted = rec.stamp.verdict.is_accepted();
            for (o, v) in &self.changed[i] {
                let head = state.get(o).map(|(h, _)| h.clone()).unwrap_or_default();
                state.insert(o.clone(), (head, v.clone()));
            }
            for o in &self.moved[i] {
                if let Some(entry) = state.get_mut(o) {
                    entry.0 = rec.stamp.rid.clone();
                }
            }
            let change = if accepted { access.apply(&rec.submission, reader) } else { fold::AccessChange::None };
            if seq <= after {
                continue;
            }
            match change {
                fold::AccessChange::Gained(objs) => {
                    let objects = objs.into_iter().filter_map(|o| state.get(&o).map(|s| (o, s.clone()))).collect();
                    frames.push(Frame::ScopeRefresh { hub_seq: seq, objects });
                    continue;
                }
                fold::AccessChange::Lost(ids) => {
                    let ids = ids.into_iter().filter(|o| state.contains_key(o)).collect();
                    frames.push(Frame::Forget { hub_seq: seq, ids });
                    continue;
                }
                fold::AccessChange::None => {}
            }
            if let Some(f) = self.project(&access, reader, i) {
                frames.push(f);
            }
        }
        done(frames)
    }

    /// One record as `reader` may see it, or nothing.
    fn project(&self, access: &fold::Access, reader: &str, i: usize) -> Option<Frame> {
        let rec = &self.records[i];
        let sub = &rec.submission;
        let obj = sub.get("obj").and_then(Value::as_str).unwrap_or_default();
        let own = access.may_read(reader, obj);
        let frame = |submission, verdict, moved, objects| Frame::Record {
            hub_seq: rec.stamp.hub_seq,
            hub_at: rec.stamp.hub_at,
            rid: rec.stamp.rid.clone(),
            submission,
            verdict,
            moved,
            objects,
        };
        match &rec.stamp.verdict {
            Verdict::Accepted => {
                let moved: Vec<String> = self.moved[i].iter().filter(|o| access.may_read(reader, o)).cloned().collect();
                let objects: BTreeMap<String, Value> = self.changed[i]
                    .iter()
                    .filter(|(o, _)| access.may_read(reader, o))
                    .map(|(o, v)| (o.clone(), v.clone()))
                    .collect();
                if own {
                    Some(frame(redact_for(access, reader, sub), json!("accepted"), moved, objects))
                } else if !moved.is_empty() || !objects.is_empty() {
                    let reduced = json!({"weft": "1", "op": sub.get("op"), "id": sub.get("id"), "redacted": true});
                    Some(frame(reduced, json!("accepted"), moved, objects))
                } else {
                    None
                }
            }
            Verdict::Conflict { winner } if own => {
                let verdict = if self.winner_readable(access, reader, winner) {
                    rec.stamp.verdict.to_json()
                } else {
                    json!({"conflict": UNSEEN_WINNER})
                };
                Some(frame(redact_for(access, reader, sub), verdict, Vec::new(), BTreeMap::new()))
            }
            Verdict::Conflict { .. } => None,
            // A rejection is visible to its author (CORE-006): the person behind the author's address.
            Verdict::Rejected(_) => {
                let author = sub.pointer("/author/principal").and_then(Value::as_str).unwrap_or_default();
                (fold::owner_of(author) == fold::owner_of(reader))
                    .then(|| frame(sub.clone(), rec.stamp.verdict.to_json(), Vec::new(), BTreeMap::new()))
            }
        }
    }

    fn winner_readable(&self, access: &fold::Access, reader: &str, winner: &str) -> bool {
        self.records
            .iter()
            .find(|r| r.stamp.rid == winner)
            .and_then(|r| r.submission.get("obj").and_then(Value::as_str))
            .is_some_and(|o| access.may_read(reader, o))
    }

    /// Read access as of the latest position, and every readable object with its head and state.
    fn readable_now(&self, reader: &str) -> (fold::Access, BTreeMap<String, (String, Value)>) {
        let mut access = fold::Access::default();
        for rec in self.records.iter().filter(|r| r.stamp.verdict.is_accepted()) {
            access.apply(&rec.submission, reader);
        }
        let objects = self
            .world
            .objs
            .iter()
            .filter(|(id, _)| access.may_read(reader, id))
            .map(|(id, o)| (id.clone(), (self.heads.get(id).cloned().unwrap_or_default(), state_json(o))))
            .collect();
        (access, objects)
    }

    /// `want` (spec §7.2): each requested object the reader may read now, with its head and state; anything
    /// unreadable or unknown is listed as missing, the same either way.
    pub fn want(&self, reader: &str, ids: &[&str]) -> (BTreeMap<String, (String, Value)>, Vec<String>) {
        let (_, readable) = self.readable_now(reader);
        let mut found = BTreeMap::new();
        let mut missing = Vec::new();
        for id in ids {
            match readable.get(*id) {
                Some(s) => {
                    found.insert((*id).to_string(), s.clone());
                }
                None => missing.push((*id).to_string()),
            }
        }
        (found, missing)
    }

    /// A diff since `cursor` within `budget` bytes of changed state (spec §7.3): each changed readable object once,
    /// at its latest state, forgotten ones as `None`. Stops at a frame boundary when the budget would be exceeded
    /// (always taking at least one frame) and says `more`. A cursor older than retention gets a snapshot.
    pub fn diff(&self, reader: &str, cursor: u64, budget: usize) -> Diff {
        let d = self.deliver(reader, cursor);
        let mut changes: BTreeMap<String, Option<Value>> = BTreeMap::new();
        let mut used = 0usize;
        let mut through = cursor;
        for f in &d.frames {
            let (seq, items): (u64, Vec<(String, Option<Value>)>) = match f {
                Frame::Record { hub_seq, objects, .. } => {
                    (*hub_seq, objects.iter().map(|(o, v)| (o.clone(), Some(v.clone()))).collect())
                }
                Frame::ScopeRefresh { hub_seq, objects } => {
                    (*hub_seq, objects.iter().map(|(o, (_, v))| (o.clone(), Some(v.clone()))).collect())
                }
                Frame::Forget { hub_seq, ids } => (*hub_seq, ids.iter().map(|o| (o.clone(), None)).collect()),
                Frame::Snapshot { hub_seq, objects } => {
                    let all = objects.iter().map(|(o, (_, v))| (o.clone(), Some(v.clone()))).collect();
                    return Diff { through_seq: *hub_seq, changes: all, more: false, snapshot: true };
                }
            };
            let size: usize = items.iter().map(|(o, v)| o.len() + v.as_ref().map_or(4, |v| v.to_string().len())).sum();
            if used + size > budget && through > cursor {
                return Diff { through_seq: through, changes, more: true, snapshot: false };
            }
            used += size;
            changes.extend(items);
            through = seq;
        }
        Diff { through_seq: d.through_seq, changes, more: false, snapshot: false }
    }

    /// `get_blob`: the content only if the reader may currently read an object whose accepted op references it. A
    /// refusal looks the same as a missing blob.
    pub fn get_blob(&self, reader: &str, hash: &str, store: &HashMap<String, Vec<u8>>) -> Option<Vec<u8>> {
        let (access, _) = self.readable_now(reader);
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

/// A projection as served: the object's fields with its `type`.
pub fn state_json(o: &Obj) -> Value {
    serde_json::to_value(o).unwrap_or(Value::Null)
}

/// A readable record's submission with the parts naming objects the reader can't read taken out: `expect_head`
/// entries and `weft:` refs. Only the hub serves it; a device takes the `rid` from the frame.
fn redact_for(access: &fold::Access, reader: &str, sub: &Value) -> Value {
    let mut out = sub.clone();
    if let Some(heads) = out.get_mut("expect_head").and_then(Value::as_object_mut) {
        heads.retain(|o, _| access.may_read(reader, o));
    }
    if let Some(refs) = out.get_mut("refs").and_then(Value::as_array_mut) {
        refs.retain(|r| r.as_str().and_then(super::refs::object_of).is_none_or(|o| access.may_read(reader, &o)));
    }
    out
}

/// What judging decided for an accepted op.
struct Judged {
    moved: Vec<String>,
    changed: BTreeMap<String, Value>,
}

impl Judged {
    fn none() -> Judged {
        Judged { moved: Vec::new(), changed: BTreeMap::new() }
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
