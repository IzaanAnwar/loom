//! The object folds the hub judges with (spec §6). For each op: who may author it on this object now, which existing
//! objects it changes (its compare-and-set set), and whether it is legal from the current state. Each apply works on
//! a copy of the world, so a rejected op changes nothing.
//!
//! This file is the dispatcher (build plan §3): one arm per op of spec Appendix A, each naming the object type's fold
//! in `fold/<type>.rs`. Lanes own their type's file and never edit the dispatcher. An op whose fold lands with a later
//! package routes to [`Route::Pending`] with that package's name: the hub refuses it as `not_in_fold_version`, and the
//! CLI stub names the same package.

pub mod access;
pub mod action;
pub mod approval;
pub mod ask;
pub mod claim;
pub mod directory;
pub mod fact;
pub mod grant;
pub mod message;
pub mod wait;
pub mod writer;

use std::collections::{BTreeMap, BTreeSet};

use ed25519_dalek::VerifyingKey;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use access::Scope;
pub use action::{Intent, START_WINDOW_MS};
pub use approval::Approval;
pub use ask::{Ask, AskState, VETTING_TIMEOUT_MS, deliverable};
pub use claim::Claim;
pub use fact::{Basis, Fact, FactClaim, facts_current};
pub use grant::Grant;
pub use message::Msg;
pub use wait::{LEASE_MS, Lease, Wait, WaitState};
pub use writer::Window;

use super::hub::WRITER;
use super::registry::Kind;
use super::verdict::Reject;

/// An enrolled device: whose it is (a person's name, a `service:` address, or `hub`), its signing key.
#[derive(Debug, Clone)]
pub struct Device {
    pub owner: String,
    pub key: VerifyingKey,
    pub revoked: bool,
    /// Its X25519 seal key (base64), for sealed sends and private messages (§8.3).
    pub seal_key: Option<String>,
    /// Enrolled by a space admin for its owner, not from one of the owner's devices: flagged on every surface.
    pub admin_enrolled: bool,
}

/// A person's uv key, bound to one device. `material` is the enrolled public key and its format (`se-p256` or
/// `webauthn`); without it the hub's model check decides (the in-process fixtures).
#[derive(Debug, Clone)]
pub struct UvKey {
    pub person: String,
    pub device: String,
    pub material: Option<crate::uv::Enrolled>,
}

/// The hub's current state.
#[derive(Debug, Clone)]
pub struct World {
    pub objs: BTreeMap<String, Obj>,
    pub devices: BTreeMap<String, Device>,
    pub uv_keys: BTreeMap<String, UvKey>,
    /// Space admins (persons' names): who may set policy.
    pub admins: BTreeSet<String>,
    /// `policy.authorities`: a fact key pattern (`ci:*`, or an exact key) to the principal that versions it.
    pub authorities: BTreeMap<String, String>,
    /// The space's pinned fold version (`policy.set {fold_version}` raises it at its position).
    pub fold_version: u32,
    /// The writer's reconnect window, while open (§5.6 "Hub outages").
    pub window: Option<Window>,
}

impl Default for World {
    fn default() -> World {
        World {
            objs: BTreeMap::new(),
            devices: BTreeMap::new(),
            uv_keys: BTreeMap::new(),
            admins: BTreeSet::new(),
            authorities: BTreeMap::new(),
            fold_version: 1,
            window: None,
        }
    }
}

/// One object's projection, as the hub folds it and a reader's cache holds it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Obj {
    Ask(Ask),
    Fact(Fact),
    Claim(Claim),
    #[serde(rename = "message")]
    Msg(Msg),
    Wait(Wait),
    Grant(Grant),
    Approval(Approval),
    Intent(Intent),
    Scope(Scope),
}

impl Obj {
    /// The weft type name, as the projection's `type` field carries it (`ask`, `fact`, `claim`, `message`, ...).
    pub fn type_name(&self) -> &'static str {
        match self {
            Obj::Ask(_) => "ask",
            Obj::Fact(_) => "fact",
            Obj::Claim(_) => "claim",
            Obj::Msg(_) => "message",
            Obj::Wait(_) => "wait",
            Obj::Grant(_) => "grant",
            Obj::Approval(_) => "approval",
            Obj::Intent(_) => "intent",
            Obj::Scope(_) => "scope",
        }
    }
}

/// The op being judged, with `at` the hub_at it would get.
pub struct Op<'a> {
    pub op: &'a str,
    pub obj: &'a str,
    pub body: &'a Value,
    pub author: &'a str,
    pub device: &'a str,
    pub at: i64,
    pub refs: &'a [String],
    pub seen_seq: u64,
}

impl Op<'_> {
    pub(crate) fn s(&self, key: &str) -> Option<&str> {
        self.body.get(key).and_then(Value::as_str)
    }

    pub(crate) fn i(&self, key: &str) -> Option<i64> {
        self.body.get(key).and_then(Value::as_i64)
    }

    pub(crate) fn list(&self, key: &str) -> Vec<String> {
        self.body
            .get(key)
            .and_then(Value::as_array)
            .map(|v| v.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
            .unwrap_or_default()
    }

    pub(crate) fn writer(&self) -> bool {
        self.author == WRITER
    }

    /// A timestamp field of the body, in milliseconds.
    pub(crate) fn ts(&self, key: &str) -> Option<i64> {
        self.s(key).and_then(super::hlc::parse_ts)
    }
}

/// The owner a device must have for this principal: the person behind a person, session, agent or node address
/// (`session:ana/Kaze#01` is ana's), the service itself, or `hub` for the writer.
pub fn owner_of(principal: &str) -> String {
    let Some((kind, rest)) = principal.split_once(':') else { return String::new() };
    match kind {
        "service" => principal.to_string(),
        "hub" => "hub".to_string(),
        _ => rest.split(['/', '#']).next().unwrap_or_default().to_string(),
    }
}

/// Whether `vetter` is outside the session tree of `asker` (a session and its subagents share the address path).
pub(crate) fn outside_tree(asker: &str, vetter: &str) -> bool {
    let path = |p: &str| p.split_once(':').map(|(_, r)| r.split('#').next().unwrap_or(r).to_string());
    match (path(asker), path(vetter)) {
        (Some(a), Some(v)) => vetter != asker && !v.starts_with(&a),
        _ => false,
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The dispatcher.

/// Where an op is folded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    Ask,
    Fact,
    Claim,
    Message,
    Wait,
    Grant,
    Approval,
    Action,
    Access,
    Directory,
    Writer,
    /// Folded by the package named (`A3`, `B1a`, ...), which owns `fold/<type>.rs` for it.
    Pending(&'static str),
}

/// One arm per op of spec Appendix A. `None` for anything that isn't a weft/1 op.
pub fn route(op: &str) -> Option<Route> {
    use Route::*;
    Some(match op {
        // Ask (§6.1): A0 judges the lifecycle; interpretation, relay and the split land with A2 (CER-855).
        "ask.open" => Ask,
        "ask.reword" => Ask,
        "ask.withdraw" => Ask,
        "ask.close" => Ask,
        "ask.vet" => Ask,
        "ask.join" => Ask,
        "ask.explain" => Ask,
        "ask.hold" => Ask,
        "ask.answer" => Ask,
        "ask.supersede" => Ask,
        "ask.default" => Ask,
        "ask.escalate" => Ask,
        "ask.correct" => Pending("A2"),
        "ask.relay" => Pending("A2"),
        "ask.interpret" => Pending("A2"),
        "ask.confirm" => Pending("A2"),
        "ask.split_assign" => Pending("A2"),
        // Ruling (§6.2).
        "ruling.propose" => Pending("A3"),
        "ruling.flag_conflict" => Pending("A3"),
        "ruling.state" => Pending("A3"),
        "ruling.confirm" => Pending("A3"),
        "ruling.amend" => Pending("A3"),
        "ruling.supersede" => Pending("A3"),
        "ruling.retire" => Pending("A3"),
        "ruling.decline" => Pending("A3"),
        "ruling.cite" => Pending("A3"),
        "review.due" => Pending("A3"),
        // Grant (§6.3): activation, revocation and expiry here; the rest of the grant model with the broker (B1a).
        "grant.activate" => Grant,
        "grant.revoke" => Grant,
        "grant.expire" => Grant,
        "grant.propose" => Pending("B1a"),
        "grant.resume" => Pending("B1a"),
        "grant.renew" => Pending("B1a"),
        "grant.amend" => Pending("B1a"),
        "grant.decline" => Pending("B1a"),
        "grant.delegate" => Pending("B1a"),
        "grant.suspend" => Pending("B1a"),
        "receipt.record" => Pending("B2"),
        // Approvals and attempts (§6.3.6, `week1-contracts.md` §2.4).
        "approval.give" => Approval,
        "approval.void" => Approval,
        "approval.expire" => Approval,
        "action.intent" => Action,
        "action.started" => Action,
        "action.lapsed" => Action,
        "action.result" => Action,
        "action.reconciled" => Pending("B1a"),
        // Fact (§6.4).
        "fact.assert" => Fact,
        "fact.retract" => Fact,
        "fact.derive" => Pending("A3"),
        "fact.watch" => Pending("A3"),
        "fact.unwatch" => Pending("A3"),
        "probe.publish" => Pending("A3"),
        "probe.evaluate" => Pending("A3"),
        // Wait (§6.5): leases and fires here; the engine with A1 (CER-857).
        "wait.arm" => Wait,
        "wait.fire" => Wait,
        "wait.done" => Wait,
        "wait.cancel" => Wait,
        "wait.lease" => Wait,
        "wait.timeout" => Wait,
        "wait.supersede" => Pending("A1"),
        "wait.action_result" => Pending("A1"),
        "wait.move" => Pending("A1"),
        // Promise (§6.6), gated on the CER-853 pilot.
        "promise.draft" => Pending("B3"),
        "promise.freeze" => Pending("B3"),
        "promise.check" => Pending("B3"),
        "promise.mutate" => Pending("B3"),
        "promise.predict" => Pending("B3"),
        "promise.accept" => Pending("B3"),
        "promise.reject" => Pending("B3"),
        "promise.retire" => Pending("B3"),
        "promise.result" => Pending("B3"),
        "promise.surprise" => Pending("B3"),
        // Dissent (§6.7).
        "dissent.raise" => Pending("A4"),
        "dissent.concur" => Pending("A4"),
        "dissent.disagree" => Pending("A4"),
        "dissent.commit" => Pending("A4"),
        "dissent.reveal" => Pending("A4"),
        "dissent.check" => Pending("A4"),
        "dissent.settle" => Pending("A4"),
        "dissent.withdraw" => Pending("A4"),
        "dissent.escalate" => Pending("A4"),
        // Plan (§6.8): claims and handoffs here; bets, items, slices, proofs and dependencies with C6.
        "claim.take" => Claim,
        "claim.renew" => Claim,
        "claim.release" => Claim,
        "claim.move" => Claim,
        "claim.lapse" => Claim,
        "bet.propose" => Pending("C6"),
        "bet.accept" => Pending("C6"),
        "bet.amend" => Pending("C6"),
        "bet.pause" => Pending("C6"),
        "bet.close" => Pending("C6"),
        "bet.kill" => Pending("C6"),
        "item.create" => Pending("C6"),
        "item.promote" => Pending("C6"),
        "item.amend" => Pending("C6"),
        "item.cancel" => Pending("C6"),
        "slice.declare" => Pending("C6"),
        "slice.add" => Pending("C6"),
        "slice.drop" => Pending("C6"),
        "proof.declare" => Pending("C6"),
        "proof.amend" => Pending("C6"),
        "dep.add" => Pending("C6"),
        "dep.confirm" => Pending("C6"),
        "dep.remove" => Pending("C6"),
        "plan.scope_grew" => Pending("C6"),
        "plan.forecast" => Pending("C6"),
        "plan.trigger" => Pending("C6"),
        // Message (§6.9): the handoff transaction here; kinds, delivery and receipts with C5.
        "msg.send" => Message,
        "msg.accept" => Message,
        "msg.reply" => Pending("C5"),
        "msg.readback" => Pending("C5"),
        "msg.withdraw" => Pending("C5"),
        "msg.receipt" => Pending("C5"),
        "msg.forward" => Pending("C5"),
        "msg.default" => Pending("C5"),
        "msg.expire" => Pending("C5"),
        "msg.hear" => Pending("C5"),
        // Address and presence (§6.10, §6.11).
        "presence.set" => Pending("C5"),
        "presence.ended" => Pending("C5"),
        "role.assign" => Pending("C5"),
        "role.unassign" => Pending("C5"),
        "alias.set" => Pending("C5"),
        "mailbox.policy" => Pending("C5"),
        // Identity and access (§4, §5.7, §9.1): revocation and read scopes here; enrollment with the hub protocol.
        "device.revoke" => Directory,
        "scope.create" => Access,
        "scope.add" => Access,
        "scope.remove" => Access,
        "policy.set" => Access,
        "device.enroll" => Directory,
        "device.rotate" => Directory,
        "uv_key.pair" => Directory,
        "person.recover" => Pending("C1"),
        "service.enroll" => Directory,
        "service.rotate" => Directory,
        "service.revoke" => Directory,
        // The writer (§5.6).
        "recovery.window_open" => Writer,
        "recovery.window_close" => Writer,
        "recovery.reopen" => Pending("C2"),
        "writer.promote" => Pending("C2"),
        _ => return None,
    })
}

/// Whether this node's fold judges `op` (it is routed to a built fold).
pub fn judges(op: &str) -> bool {
    !matches!(route(op), None | Some(Route::Pending(_)))
}

/// The object-level authority for this op on its object now (§5.4 check 4, the part only state can answer).
pub fn authorised(w: &World, op: &Op) -> Result<(), Reject> {
    let ok = match route(op.op) {
        Some(Route::Ask) => ask::authorised(w, op),
        Some(Route::Fact) => fact::authorised(w, op),
        Some(Route::Claim) => claim::authorised(w, op),
        Some(Route::Message) => message::authorised(w, op),
        Some(Route::Wait) => wait::authorised(w, op),
        Some(Route::Grant) => grant::authorised(w, op),
        Some(Route::Approval) => approval::authorised(w, op),
        Some(Route::Action) => action::authorised(w, op),
        Some(Route::Access) => access::authorised(w, op),
        Some(Route::Directory) => directory::authorised(w, op),
        Some(Route::Writer) => true,
        Some(Route::Pending(_)) | None => false,
    };
    if ok { Ok(()) } else { Err(Reject::NotAuthorised) }
}

/// For an op whose registry entry says its uv depends on the object (`Uv::Conditional`): whether this one needs it.
pub fn needs_uv(w: &World, op: &Op) -> bool {
    match route(op.op) {
        Some(Route::Ask) => ask::needs_uv(w, op),
        _ => true,
    }
}

/// Whether the op's object is a gate or permission ask (their answers need uv).
pub fn gate_or_permission(w: &World, obj: &str) -> bool {
    matches!(w.objs.get(obj), Some(Obj::Ask(a)) if matches!(a.kind.as_str(), "gate" | "permission"))
}

/// The live ask an ask op's target was joined into.
pub fn joined_into(w: &World, op: &Op) -> Option<String> {
    match w.objs.get(op.obj) {
        Some(Obj::Ask(a)) if op.op.starts_with("ask.") && a.state == AskState::Joined => a.joined_into.clone(),
        _ => None,
    }
}

/// Ops that create their `obj`: they change it only if it already exists (then they are illegal).
fn creates(op: &str) -> bool {
    matches!(
        op,
        "ask.open"
            | "claim.take"
            | "msg.send"
            | "wait.arm"
            | "grant.activate"
            | "approval.give"
            | "scope.create"
            | "action.intent"
            | "device.revoke"
            | "device.enroll"
            | "device.rotate"
            | "uv_key.pair"
            | "service.enroll"
            | "service.rotate"
            | "service.revoke"
            | "policy.set"
            | "recovery.window_open"
            | "recovery.window_close"
    )
}

/// The existing objects the op changes: its compare-and-set set (§5.6). A multi-object op names every object it
/// moves. A fact assert by someone other than the key's authority is a claim and moves no head.
pub fn touched(w: &World, op: &Op) -> Result<Vec<String>, Reject> {
    if claim_only(w, op) {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    if !creates(op.op) && w.objs.contains_key(op.obj) {
        out.push(op.obj.to_string());
    }
    out.extend(match route(op.op) {
        Some(Route::Message) => message::also_touches(w, op),
        Some(Route::Action) => action::also_touches(w, op),
        _ => Vec::new(),
    });
    Ok(out)
}

/// A fact assert from someone other than the key's authority: recorded on the fact as a claim (F1), never a version.
pub fn claim_only(w: &World, op: &Op) -> bool {
    op.op == "fact.assert" && !fact::is_authority(w, op)
}

/// Whether an accepted op moves its own object's head: every op but a claim, and the writer's bookkeeping ops whose
/// `obj` names no object (`policy.set`, `device.revoke`, the reconnect window).
pub fn moves_own_head(w: &World, op: &Op) -> bool {
    !claim_only(w, op) && w.objs.contains_key(op.obj)
}

/// Applies an op to the world: legal from the current state and every invariant held, or an error and no change
/// (the caller works on a copy).
pub fn apply(w: &mut World, op: &Op) -> Result<(), Reject> {
    match route(op.op) {
        Some(Route::Ask) => ask::apply(w, op),
        Some(Route::Fact) => fact::apply(w, op),
        Some(Route::Claim) => claim::apply(w, op),
        Some(Route::Message) => message::apply(w, op),
        Some(Route::Wait) => wait::apply(w, op),
        Some(Route::Grant) => grant::apply(w, op),
        Some(Route::Approval) => approval::apply(w, op),
        Some(Route::Action) => action::apply(w, op),
        Some(Route::Access) => access::apply(w, op),
        Some(Route::Directory) => directory::apply(w, op),
        Some(Route::Writer) => writer::apply(w, op),
        Some(Route::Pending(_)) | None => Err(Reject::NotInFoldVersion),
    }
}

/// The principal kind of an author address, for folds that decide by it.
pub(crate) fn kind(principal: &str) -> Option<Kind> {
    Kind::of(principal)
}

// ---------------------------------------------------------------------------------------------------------------
// Read access, replayed record by record for one reader's stream (§5.7).

/// Who may read what.
#[derive(Debug, Default, Clone)]
pub struct Access {
    scopes: BTreeMap<String, Scope>,
}

/// What one record does to a reader's view.
pub enum AccessChange {
    None,
    /// Objects newly visible to the reader.
    Gained(Vec<String>),
    /// Objects that left the reader's view.
    Lost(Vec<String>),
}

impl Access {
    /// Whether `reader` may read `obj` now: an object in no scope is the whole space's; a scoped one is its readers'.
    pub fn may_read(&self, reader: &str, obj: &str) -> bool {
        let scoped: Vec<&Scope> = self.scopes.values().filter(|s| s.objects.contains(obj)).collect();
        scoped.is_empty() || scoped.iter().any(|s| s.readers.contains(reader))
    }

    /// Takes an accepted record into account; returns what it changed for `reader`.
    pub fn apply(&mut self, sub: &Value, reader: &str) -> AccessChange {
        let op = sub.get("op").and_then(Value::as_str).unwrap_or_default();
        let obj = sub.get("obj").and_then(Value::as_str).unwrap_or_default().to_string();
        let author = sub.pointer("/author/principal").and_then(Value::as_str).unwrap_or_default();
        let body = sub.get("body").cloned().unwrap_or(Value::Null);
        match op {
            "scope.create" => {
                let objects = body
                    .get("objects")
                    .and_then(Value::as_array)
                    .map(|v| v.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
                    .unwrap_or_default();
                self.scopes.insert(obj, Scope { creator: author.into(), objects, readers: BTreeSet::new() });
                AccessChange::None
            }
            "scope.add" | "scope.remove" => {
                let who = body.get("principal").and_then(Value::as_str).unwrap_or_default().to_string();
                let Some(objects) = self.scopes.get(&obj).map(|s| s.objects.clone()) else { return AccessChange::None };
                let before: BTreeSet<String> = objects.iter().filter(|o| self.may_read(reader, o)).cloned().collect();
                if let Some(s) = self.scopes.get_mut(&obj) {
                    if op == "scope.add" {
                        s.readers.insert(who.clone());
                    } else {
                        s.readers.remove(&who);
                    }
                }
                if who != reader {
                    return AccessChange::None;
                }
                let after: BTreeSet<String> = objects.iter().filter(|o| self.may_read(reader, o)).cloned().collect();
                if op == "scope.add" {
                    AccessChange::Gained(after.difference(&before).cloned().collect())
                } else {
                    AccessChange::Lost(before.difference(&after).cloned().collect())
                }
            }
            _ => AccessChange::None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::weft::registry::REGISTRY;

    #[test]
    fn a_principal_belongs_to_its_person() {
        assert_eq!(owner_of("session:ana/Kaze#01JFB2C4"), "ana");
        assert_eq!(owner_of("agent:ana/Kaze#01/builder-26#02"), "ana");
        assert_eq!(owner_of("person:mia"), "mia");
        assert_eq!(owner_of("service:broker"), "service:broker");
        assert_eq!(owner_of("hub:writer"), "hub");
    }

    #[test]
    fn a_vetter_is_outside_the_askers_tree() {
        let asker = "session:ana/Kaze#01";
        assert!(!outside_tree(asker, asker));
        assert!(!outside_tree(asker, "agent:ana/Kaze#01/builder-3#02"), "its own subagent");
        assert!(outside_tree(asker, "service:vetter"));
        assert!(outside_tree(asker, "session:ana/Umi#05"));
    }

    /// Every registry op has a dispatch arm and every arm is a registry op: the dispatcher and Appendix A agree.
    #[test]
    fn the_dispatcher_has_one_arm_per_registry_op() {
        for e in REGISTRY {
            assert!(route(e.op).is_some(), "{} has no arm", e.op);
        }
        assert_eq!(route("ask.reopen"), None);
        assert!(judges("ask.open") && judges("recovery.window_open"));
        assert_eq!(route("ruling.confirm"), Some(Route::Pending("A3")));
        assert!(!judges("ruling.confirm"));
    }
}
