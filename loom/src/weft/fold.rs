//! The object folds the hub judges with (spec §6): for each op, who may author it on this object now, which existing
//! objects it changes (its compare-and-set set), and whether it is legal from the current state. Each apply works
//! on a copy of the world, so a rejected op changes nothing.
//!
//! A0 covers the folds its contract fixtures need: Ask (with the delivery predicate and the unvetted paths), Fact,
//! Claim and handoff, Wait leases and fires, Grant, Approval and the attempt state machine, devices and read scopes.
//! The other types' folds land with their lanes.

use std::collections::{BTreeMap, BTreeSet};

use ed25519_dalek::VerifyingKey;
use serde_json::Value;

use super::hub::WRITER;
use super::verdict::Reject;

/// An enrolled device: whose it is (a person's name, a `service:` address, or `hub`), its signing key.
#[derive(Debug, Clone)]
pub struct Device {
    pub owner: String,
    pub key: VerifyingKey,
    pub revoked: bool,
}

/// A person's uv key, bound to one device.
#[derive(Debug, Clone)]
pub struct UvKey {
    pub person: String,
    pub device: String,
}

/// The hub's current state.
#[derive(Debug, Clone, Default)]
pub struct World {
    pub objs: BTreeMap<String, Obj>,
    pub devices: BTreeMap<String, Device>,
    pub uv_keys: BTreeMap<String, UvKey>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Obj {
    Ask(Ask),
    Fact(Fact),
    Claim(Claim),
    Msg(Msg),
    Wait(Wait),
    Grant(Grant),
    Approval(Approval),
    Intent(Intent),
    Scope(Scope),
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
    fn s(&self, key: &str) -> Option<&str> {
        self.body.get(key).and_then(Value::as_str)
    }

    fn i(&self, key: &str) -> Option<i64> {
        self.body.get(key).and_then(Value::as_i64)
    }

    fn list(&self, key: &str) -> Vec<String> {
        self.body
            .get(key)
            .and_then(Value::as_array)
            .map(|v| v.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
            .unwrap_or_default()
    }

    fn writer(&self) -> bool {
        self.author == WRITER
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
fn outside_tree(asker: &str, vetter: &str) -> bool {
    let path = |p: &str| p.split_once(':').map(|(_, r)| r.split('#').next().unwrap_or(r).to_string());
    match (path(asker), path(vetter)) {
        (Some(a), Some(v)) => vetter != asker && !v.starts_with(&a),
        _ => false,
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Ask (§6.1)

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AskState {
    Vetting,
    Open,
    NeedsRewrite,
    Held,
    Confirmed,
    Defaulted,
    Escalated,
    Withdrawn,
    Closed,
    Superseded,
    Joined,
}

impl AskState {
    /// In vetting, or open and not held: the states that can absorb a duplicate (§6.1.4).
    fn live(self) -> bool {
        matches!(self, AskState::Vetting | AskState::Open)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Ask {
    pub asker: String,
    pub addressee: String,
    pub kind: String,
    pub state: AskState,
    pub revision: u32,
    /// `(fact key, version)` the ask states as current.
    pub facts: Vec<(String, u64)>,
    /// The revision a vetter outside the asker's tree covered with no unresolved finding.
    pub vetted: Option<u32>,
    /// Delivered before its vetting finished (an urgent gate, or the vetting timeout): marked on every surface.
    pub unvetted: bool,
    pub opened_at: i64,
    pub deadline: Option<i64>,
    pub default: Option<String>,
    /// Option id to its reversibility class (0 to 4).
    pub options: BTreeMap<String, u8>,
    pub answer: Option<String>,
    pub by_default: bool,
    /// A supersede after the ask was closed on its default opened a follow-up; the effect that ran stays.
    pub follow_up: bool,
    pub joined_into: Option<String>,
    /// An R3 or R4 effect of the answer waits for vetting of this revision.
    pub effect_waits: bool,
}

/// How long vetting may take before the ask goes out unvetted, and the deadline under which a gate skips it.
pub const VETTING_TIMEOUT_MS: i64 = 30 * 60_000;

fn fact_refs(refs: &[String]) -> Result<Vec<(String, u64)>, Reject> {
    refs.iter()
        .map(|r| {
            let rest = r.strip_prefix("weft:fact/").ok_or(Reject::invariant("fact_ref"))?;
            let (key, version) = rest.split_once('@').ok_or(Reject::invariant("fact_ref"))?;
            let version = version.split('#').next().unwrap_or(version);
            Ok((key.to_string(), version.parse().map_err(|_| Reject::invariant("fact_ref"))?))
        })
        .collect()
}

/// A8 at hub_at: every fact the ask states exists, is at the authority's current version and is not retracted.
fn facts_current(w: &World, facts: &[(String, u64)]) -> bool {
    facts.iter().all(|(k, v)| matches!(w.objs.get(k), Some(Obj::Fact(f)) if !f.retracted && f.version == *v))
}

/// A14: the one delivery predicate. Facts current, and a vetting that covers this exact revision.
pub fn deliverable(w: &World, ask: &Ask) -> bool {
    facts_current(w, &ask.facts) && ask.vetted == Some(ask.revision)
}

fn ask_mut<'w>(w: &'w mut World, id: &str) -> Result<&'w mut Ask, Reject> {
    match w.objs.get_mut(id) {
        Some(Obj::Ask(a)) => Ok(a),
        _ => Err(Reject::IllegalTransition),
    }
}

fn ask_op(w: &mut World, op: &Op) -> Result<(), Reject> {
    use AskState::*;
    if op.op == "ask.open" {
        if w.objs.contains_key(op.obj) {
            return Err(Reject::IllegalTransition);
        }
        let options: BTreeMap<String, u8> = op
            .body
            .get("options")
            .and_then(Value::as_array)
            .map(|v| {
                v.iter()
                    .filter_map(|o| {
                        let class = o.get("class").and_then(Value::as_u64).and_then(|c| u8::try_from(c).ok())?;
                        Some((o.get("id")?.as_str()?.to_string(), class))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let kind = op.s("kind").unwrap_or("choice").to_string();
        let default = op.s("default").map(str::to_string);
        // A3: a default names an option of class R2 or lower, and gates and permissions have none.
        if let Some(d) = &default
            && (matches!(kind.as_str(), "gate" | "permission") || options.get(d).is_none_or(|c| *c > 2))
        {
            return Err(Reject::invariant("safe_default"));
        }
        let facts = fact_refs(&op.list("facts"))?;
        if !facts_current(w, &facts) {
            return Err(Reject::StaleFact);
        }
        let deadline = op.s("deadline").and_then(super::hlc::parse_ts);
        // A14b: a gate whose deadline is under 30 minutes goes out at once, marked unvetted.
        let urgent = kind == "gate" && deadline.is_some_and(|d| d - op.at < VETTING_TIMEOUT_MS);
        let ask = Ask {
            asker: op.author.to_string(),
            addressee: op.s("addressee").ok_or(Reject::invariant("addressee"))?.to_string(),
            kind,
            state: if urgent { Open } else { Vetting },
            revision: 1,
            facts,
            vetted: None,
            unvetted: urgent,
            opened_at: op.at,
            deadline,
            default,
            options,
            answer: None,
            by_default: false,
            follow_up: false,
            joined_into: None,
            effect_waits: false,
        };
        w.objs.insert(op.obj.to_string(), Obj::Ask(ask));
        return Ok(());
    }
    let snapshot = w.clone();
    let ask = ask_mut(w, op.obj)?;
    match op.op {
        "ask.vet" => {
            if op.writer() {
                // The vetting timeout (§6.1.4): out unvetted after 30 minutes; facts still gate.
                if ask.state != Vetting || op.at < ask.opened_at + VETTING_TIMEOUT_MS {
                    return Err(Reject::IllegalTransition);
                }
                if !facts_current(&snapshot, &ask.facts) {
                    return Err(Reject::StaleFact);
                }
                ask.state = Open;
                ask.unvetted = true;
                return Ok(());
            }
            if op.i("revision") != Some(i64::from(ask.revision)) {
                return Err(Reject::invariant("vet_revision"));
            }
            // An ask answered before its vetting finished (A14b) is still vetted: that releases its R3+ effect.
            if matches!(ask.state, Joined | Withdrawn | Closed) {
                return Err(Reject::IllegalTransition);
            }
            if op.body.get("unresolved").and_then(Value::as_bool) == Some(true) {
                return Ok(());
            }
            if !facts_current(&snapshot, &ask.facts) {
                return Err(Reject::StaleFact);
            }
            ask.vetted = Some(ask.revision);
            ask.unvetted = false;
            ask.effect_waits = false;
            ask.state = if ask.state == Vetting { Open } else { ask.state };
        }
        "ask.reword" => {
            if !matches!(ask.state, Vetting | NeedsRewrite | Open) {
                return Err(Reject::IllegalTransition);
            }
            let facts = fact_refs(&op.list("facts"))?;
            if !facts_current(&snapshot, &facts) {
                return Err(Reject::StaleFact);
            }
            ask.facts = facts;
            ask.revision += 1;
            ask.vetted = None;
            ask.state = Vetting;
        }
        "ask.join" => {
            let into = op.s("into").ok_or(Reject::invariant("join_target"))?.to_string();
            let live = matches!(snapshot.objs.get(&into), Some(Obj::Ask(a)) if a.state.live() && into != op.obj);
            if !ask.state.live() || !live {
                return Err(Reject::IllegalTransition);
            }
            ask.state = Joined;
            ask.joined_into = Some(into);
        }
        "ask.explain" if ask.state == Open => ask.state = NeedsRewrite,
        "ask.hold" if ask.state == Open => ask.state = Held,
        "ask.answer" => {
            if ask.state != Open {
                return Err(Reject::IllegalTransition);
            }
            let option = op.s("option").ok_or(Reject::invariant("option"))?;
            let class = *ask.options.get(option).ok_or(Reject::invariant("option"))?;
            ask.answer = Some(option.to_string());
            ask.state = Confirmed;
            // A14b: an answer to an unvetted ask authorises R2 or lower; anything above waits for vetting.
            ask.effect_waits = class >= 3 && ask.vetted != Some(ask.revision);
        }
        "ask.default" => {
            let due = ask.deadline.is_some_and(|d| op.at >= d);
            if ask.state != Open || !due || ask.default.is_none() {
                return Err(Reject::IllegalTransition);
            }
            ask.answer = ask.default.clone();
            ask.by_default = true;
            ask.state = Defaulted;
        }
        "ask.escalate" => {
            let due = ask.deadline.is_some_and(|d| op.at >= d);
            if ask.state != Open || !due || ask.default.is_some() {
                return Err(Reject::IllegalTransition);
            }
            ask.state = Escalated;
        }
        "ask.close" if matches!(ask.state, Confirmed | Defaulted | Superseded) => ask.state = Closed,
        "ask.withdraw" if matches!(ask.state, Vetting | Open | NeedsRewrite | Held | Escalated) => {
            ask.state = Withdrawn;
        }
        "ask.supersede" => {
            let from_closed = ask.state == Closed && ask.by_default;
            if !matches!(ask.state, Confirmed | Defaulted) && !from_closed {
                return Err(Reject::IllegalTransition);
            }
            let option = op.s("option").ok_or(Reject::invariant("option"))?;
            if !ask.options.contains_key(option) {
                return Err(Reject::invariant("option"));
            }
            ask.answer = Some(option.to_string());
            ask.follow_up = from_closed;
            ask.state = Superseded;
        }
        _ => return Err(Reject::IllegalTransition),
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------------------------
// Fact (§6.4)

#[derive(Debug, Clone, PartialEq)]
pub struct Fact {
    pub authority: String,
    pub version: u64,
    pub retracted: bool,
}

fn fact_op(w: &mut World, op: &Op) -> Result<(), Reject> {
    let version = op.body.get("version").and_then(Value::as_u64);
    if op.op == "fact.assert" && !w.objs.contains_key(op.obj) {
        let fact = Fact { authority: op.author.into(), version: version.unwrap_or(1), retracted: false };
        w.objs.insert(op.obj.into(), Obj::Fact(fact));
        return Ok(());
    }
    let Some(Obj::Fact(f)) = w.objs.get_mut(op.obj) else { return Err(Reject::IllegalTransition) };
    match op.op {
        "fact.assert" => {
            let v = version.ok_or(Reject::invariant("version"))?;
            if v <= f.version {
                return Err(Reject::invariant("version"));
            }
            f.version = v;
            f.retracted = false;
        }
        "fact.retract" if !f.retracted => f.retracted = true,
        _ => return Err(Reject::IllegalTransition),
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------------------------
// Claim and handoff (§6.8.3, §6.9)

#[derive(Debug, Clone, PartialEq)]
pub struct Claim {
    pub holder: String,
    pub item: String,
    pub released: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Msg {
    pub from: String,
    pub to: String,
    pub claims: Vec<String>,
    pub accepted: bool,
}

fn claim_op(w: &mut World, op: &Op) -> Result<(), Reject> {
    match op.op {
        "claim.take" => {
            if w.objs.contains_key(op.obj) {
                return Err(Reject::IllegalTransition);
            }
            let item = op.s("item").ok_or(Reject::invariant("item"))?.to_string();
            w.objs.insert(op.obj.into(), Obj::Claim(Claim { holder: op.author.into(), item, released: false }));
        }
        "claim.release" | "claim.renew" | "claim.move" | "claim.lapse" => {
            let Some(Obj::Claim(c)) = w.objs.get_mut(op.obj) else { return Err(Reject::IllegalTransition) };
            if c.released {
                return Err(Reject::IllegalTransition);
            }
            match op.op {
                "claim.release" | "claim.lapse" => c.released = true,
                "claim.move" => c.holder = op.s("to").ok_or(Reject::invariant("to"))?.into(),
                _ => {}
            }
        }
        "msg.send" => {
            if w.objs.contains_key(op.obj) {
                return Err(Reject::IllegalTransition);
            }
            let msg = Msg {
                from: op.author.into(),
                to: op.s("to").ok_or(Reject::invariant("to"))?.into(),
                claims: op.list("claims"),
                accepted: false,
            };
            w.objs.insert(op.obj.into(), Obj::Msg(msg));
        }
        "msg.accept" => {
            let Some(Obj::Msg(m)) = w.objs.get(op.obj).cloned() else { return Err(Reject::IllegalTransition) };
            if m.accepted {
                return Err(Reject::IllegalTransition);
            }
            // A multi-object op: every claim moves, or none.
            for id in &m.claims {
                match w.objs.get_mut(id) {
                    Some(Obj::Claim(c)) if c.holder == m.from && !c.released => c.holder = m.to.clone(),
                    _ => return Err(Reject::IllegalTransition),
                }
            }
            if let Some(Obj::Msg(msg)) = w.objs.get_mut(op.obj) {
                msg.accepted = true;
            }
        }
        _ => return Err(Reject::IllegalTransition),
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------------------------
// Wait (§6.5)

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitState {
    Armed,
    Fired,
    Done,
    TimedOut,
    Cancelled,
}

/// The evaluator lease (WT3).
#[derive(Debug, Clone, PartialEq)]
pub struct Lease {
    pub device: String,
    pub epoch: u64,
    pub until: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Wait {
    pub armed_by: String,
    pub bound_to: String,
    pub deadline: i64,
    pub state: WaitState,
    pub evaluator: Lease,
    /// The actions planned by each committed fire (WT3b: intent first, results after).
    pub planned: Vec<Value>,
}

/// A lease's default length.
pub const LEASE_MS: i64 = 10 * 60_000;

fn wait_op(w: &mut World, op: &Op) -> Result<(), Reject> {
    if op.op == "wait.arm" {
        if w.objs.contains_key(op.obj) {
            return Err(Reject::IllegalTransition);
        }
        // WT1: bound to a work item. WT9: a deadline at most 7 days ahead.
        let bound_to = op.s("bound_to").ok_or(Reject::invariant("bound"))?.to_string();
        let deadline = op.s("deadline").and_then(super::hlc::parse_ts).ok_or(Reject::invariant("deadline"))?;
        if deadline <= op.at || deadline - op.at > 7 * 86_400_000 {
            return Err(Reject::invariant("deadline"));
        }
        let evaluator = Lease { device: op.device.into(), epoch: 1, until: op.at + LEASE_MS };
        let wait = Wait {
            armed_by: op.author.into(),
            bound_to,
            deadline,
            state: WaitState::Armed,
            evaluator,
            planned: Vec::new(),
        };
        w.objs.insert(op.obj.into(), Obj::Wait(wait));
        return Ok(());
    }
    let Some(Obj::Wait(wait)) = w.objs.get_mut(op.obj) else { return Err(Reject::IllegalTransition) };
    match op.op {
        "wait.lease" => {
            let epoch = op.body.get("epoch").and_then(Value::as_u64).ok_or(Reject::invariant("epoch"))?;
            if epoch <= wait.evaluator.epoch || wait.state != WaitState::Armed {
                return Err(Reject::IllegalTransition);
            }
            wait.evaluator = Lease {
                device: op.s("device").ok_or(Reject::invariant("device"))?.into(),
                epoch,
                until: op.i("lease_until").ok_or(Reject::invariant("lease_until"))?,
            };
        }
        "wait.fire" => {
            if wait.state != WaitState::Armed {
                return Err(Reject::IllegalTransition);
            }
            wait.state = WaitState::Fired;
            wait.planned.push(op.body.get("actions").cloned().unwrap_or(Value::Null));
        }
        "wait.done" if wait.state == WaitState::Fired => wait.state = WaitState::Done,
        "wait.cancel" if wait.state == WaitState::Armed => wait.state = WaitState::Cancelled,
        "wait.timeout" if wait.state == WaitState::Armed && op.at >= wait.deadline => {
            wait.state = WaitState::TimedOut;
        }
        _ => return Err(Reject::IllegalTransition),
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------------------------
// Grant, approval and attempts (§6.3, §9.3, `week1-contracts.md` §2.4)

#[derive(Debug, Clone, PartialEq)]
pub struct Grant {
    pub grantor: String,
    pub budget: u32,
    pub reserved: u32,
    /// hub_at of the revocation, once revoked.
    pub revoked_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Approval {
    pub approver: String,
    pub grant: String,
    pub expires_at: i64,
    pub consumed: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Intent {
    pub approval: String,
    pub grant: String,
    pub executor: String,
    pub at: i64,
    pub start_by: i64,
    pub started: bool,
    pub lapsed: bool,
    pub result: Option<Value>,
}

/// How long an intent's execution claim stands before it lapses.
pub const START_WINDOW_MS: i64 = 30_000;

fn grant_of(w: &World, id: &str) -> Option<Grant> {
    match w.objs.get(id) {
        Some(Obj::Grant(g)) => Some(g.clone()),
        _ => None,
    }
}

fn action_op(w: &mut World, op: &Op) -> Result<(), Reject> {
    match op.op {
        "grant.activate" => {
            if w.objs.contains_key(op.obj) {
                return Err(Reject::IllegalTransition);
            }
            let budget = op.body.get("budget").and_then(Value::as_u64).unwrap_or(1);
            let grant = Grant {
                grantor: op.author.into(),
                budget: u32::try_from(budget).map_err(|_| Reject::invariant("budget"))?,
                reserved: 0,
                revoked_at: None,
            };
            w.objs.insert(op.obj.into(), Obj::Grant(grant));
        }
        "grant.revoke" => {
            let Some(Obj::Grant(g)) = w.objs.get_mut(op.obj) else { return Err(Reject::IllegalTransition) };
            if g.revoked_at.is_some() {
                return Err(Reject::IllegalTransition);
            }
            g.revoked_at = Some(op.at);
        }
        "approval.give" => {
            if w.objs.contains_key(op.obj) {
                return Err(Reject::IllegalTransition);
            }
            let grant = op.s("grant").ok_or(Reject::invariant("grant"))?.to_string();
            if grant_of(w, &grant).is_none_or(|g| g.revoked_at.is_some()) {
                return Err(Reject::NotAuthorised);
            }
            let expires_at = op
                .body
                .pointer("/intent/expires_at")
                .and_then(Value::as_str)
                .and_then(super::hlc::parse_ts)
                .ok_or(Reject::invariant("expires_at"))?;
            let approval = Approval { approver: op.author.into(), grant, expires_at, consumed: false };
            w.objs.insert(op.obj.into(), Obj::Approval(approval));
        }
        "action.intent" => {
            if w.objs.contains_key(op.obj) {
                return Err(Reject::IllegalTransition);
            }
            let approval_id = op.s("approval").ok_or(Reject::invariant("approval"))?.to_string();
            let Some(Obj::Approval(a)) = w.objs.get(&approval_id).cloned() else {
                return Err(Reject::invariant("approval_missing"));
            };
            if a.consumed {
                return Err(Reject::invariant("approval_consumed"));
            }
            if op.at >= a.expires_at {
                return Err(Reject::invariant("approval_expired"));
            }
            let Some(mut g) = grant_of(w, &a.grant) else { return Err(Reject::NotAuthorised) };
            if g.revoked_at.is_some() {
                return Err(Reject::NotAuthorised);
            }
            if g.reserved >= g.budget {
                return Err(Reject::invariant("budget"));
            }
            g.reserved += 1;
            let grant_id = a.grant.clone();
            w.objs.insert(approval_id.clone(), Obj::Approval(Approval { consumed: true, ..a }));
            w.objs.insert(grant_id.clone(), Obj::Grant(g));
            let intent = Intent {
                approval: approval_id,
                grant: grant_id,
                executor: op.s("executor").ok_or(Reject::invariant("executor"))?.into(),
                at: op.at,
                start_by: op.i("start_by").unwrap_or(op.at + START_WINDOW_MS),
                started: false,
                lapsed: false,
                result: None,
            };
            w.objs.insert(op.obj.into(), Obj::Intent(intent));
        }
        "action.started" => {
            let Some(Obj::Intent(i)) = w.objs.get(op.obj).cloned() else { return Err(Reject::IllegalTransition) };
            if op.s("executor") != Some(i.executor.as_str()) {
                return Err(Reject::NotAuthorised);
            }
            if i.started {
                return Err(Reject::invariant("already_started"));
            }
            if i.lapsed || op.at >= i.start_by {
                return Err(Reject::invariant("start_by_passed"));
            }
            if grant_of(w, &i.grant).and_then(|g| g.revoked_at).is_some_and(|r| r >= i.at) {
                return Err(Reject::invariant("revoked"));
            }
            w.objs.insert(op.obj.into(), Obj::Intent(Intent { started: true, ..i }));
        }
        "action.lapsed" => {
            let Some(Obj::Intent(i)) = w.objs.get(op.obj).cloned() else { return Err(Reject::IllegalTransition) };
            if i.started || i.lapsed || op.at < i.start_by {
                return Err(Reject::IllegalTransition);
            }
            // The budget is released; the approval stays consumed.
            if let Some(mut g) = grant_of(w, &i.grant) {
                g.reserved = g.reserved.saturating_sub(1);
                w.objs.insert(i.grant.clone(), Obj::Grant(g));
            }
            w.objs.insert(op.obj.into(), Obj::Intent(Intent { lapsed: true, ..i }));
        }
        "action.result" => {
            let Some(Obj::Intent(i)) = w.objs.get_mut(op.obj) else { return Err(Reject::IllegalTransition) };
            // After the start, a revocation no longer stops the act: its result is recorded.
            if !i.started || i.result.is_some() {
                return Err(Reject::IllegalTransition);
            }
            i.result = Some(op.body.clone());
        }
        _ => return Err(Reject::IllegalTransition),
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------------------------
// Devices and read scopes (§4, §5.7)

#[derive(Debug, Clone, PartialEq)]
pub struct Scope {
    pub creator: String,
    pub objects: BTreeSet<String>,
    pub readers: BTreeSet<String>,
}

fn access_op(w: &mut World, op: &Op) -> Result<(), Reject> {
    match op.op {
        "device.revoke" => {
            let target = op.s("device").ok_or(Reject::invariant("device"))?;
            let d = w.devices.get_mut(target).ok_or(Reject::IllegalTransition)?;
            if d.revoked {
                return Err(Reject::IllegalTransition);
            }
            d.revoked = true;
        }
        "scope.create" => {
            if w.objs.contains_key(op.obj) {
                return Err(Reject::IllegalTransition);
            }
            let scope = Scope {
                creator: op.author.into(),
                objects: op.list("objects").into_iter().collect(),
                readers: BTreeSet::new(),
            };
            w.objs.insert(op.obj.into(), Obj::Scope(scope));
        }
        "scope.add" | "scope.remove" => {
            let Some(Obj::Scope(s)) = w.objs.get_mut(op.obj) else { return Err(Reject::IllegalTransition) };
            let who = op.s("principal").ok_or(Reject::invariant("principal"))?.to_string();
            let changed = if op.op == "scope.add" { s.readers.insert(who) } else { s.readers.remove(&who) };
            if !changed {
                return Err(Reject::IllegalTransition);
            }
        }
        _ => return Err(Reject::IllegalTransition),
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------------------------
// The dispatcher: one arm per op family, each calling its type's fold.

/// The object-level authority for this op on its object now (§5.4 check 4, the part only state can answer).
pub fn authorised(w: &World, op: &Op) -> Result<(), Reject> {
    let me = op.author;
    let ok = match (op.op, w.objs.get(op.obj)) {
        ("ask.reword" | "ask.withdraw", Some(Obj::Ask(a))) => a.asker == me,
        (
            "ask.explain" | "ask.hold" | "ask.answer" | "ask.supersede" | "ask.confirm" | "ask.correct",
            Some(Obj::Ask(a)),
        ) => a.addressee == me,
        ("ask.vet", Some(Obj::Ask(a))) => op.writer() || outside_tree(&a.asker, me),
        ("ask.join" | "ask.close", Some(Obj::Ask(a))) => a.asker == me || me.starts_with("node:") || op.writer(),
        ("claim.renew" | "claim.release", Some(Obj::Claim(c))) => c.holder == me,
        ("msg.accept", Some(Obj::Msg(m))) => m.to == me,
        ("fact.retract", Some(Obj::Fact(f))) => f.authority == me,
        ("fact.assert", Some(Obj::Fact(f))) => f.authority == me,
        ("wait.fire" | "wait.done" | "wait.supersede", Some(Obj::Wait(wt))) => {
            // WT3: the current epoch's holder, before lease_until; or the writer itself.
            let epoch = op.body.get("epoch").and_then(Value::as_u64);
            op.writer()
                || (wt.evaluator.device == op.device && epoch == Some(wt.evaluator.epoch) && op.at < wt.evaluator.until)
        }
        ("wait.cancel", Some(Obj::Wait(wt))) => wt.armed_by == me,
        ("grant.revoke", Some(Obj::Grant(g))) => g.grantor == me,
        ("approval.void", Some(Obj::Approval(a))) => a.approver == me,
        ("action.result", Some(Obj::Intent(i))) => i.executor == me,
        ("scope.add" | "scope.remove", Some(Obj::Scope(s))) => s.creator == me,
        ("device.revoke", _) => op.s("device").and_then(|d| w.devices.get(d)).is_some_and(|d| d.owner == owner_of(me)),
        _ => true,
    };
    if ok { Ok(()) } else { Err(Reject::NotAuthorised) }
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

const CREATES: &[&str] = &[
    "ask.open",
    "claim.take",
    "msg.send",
    "wait.arm",
    "grant.activate",
    "approval.give",
    "scope.create",
    "action.intent",
];

/// The existing objects the op changes: its compare-and-set set (§5.6). A creating op changes its object only if
/// it already exists (then it is illegal); a multi-object op names every object it moves.
pub fn touched(w: &World, op: &Op) -> Result<Vec<String>, Reject> {
    let mut out = Vec::new();
    if !CREATES.contains(&op.op) && w.objs.contains_key(op.obj) {
        out.push(op.obj.to_string());
    }
    match op.op {
        "msg.accept" => {
            if let Some(Obj::Msg(m)) = w.objs.get(op.obj) {
                out.extend(m.claims.iter().filter(|c| w.objs.contains_key(*c)).cloned());
            }
        }
        "action.intent" => {
            if let Some(a) = op.s("approval")
                && let Some(Obj::Approval(ap)) = w.objs.get(a)
            {
                out.push(a.to_string());
                out.push(ap.grant.clone());
            }
        }
        "action.lapsed" => {
            if let Some(Obj::Intent(i)) = w.objs.get(op.obj) {
                out.push(i.grant.clone());
            }
        }
        _ => {}
    }
    Ok(out)
}

/// Objects an accepted op created besides its own `obj` (none in A0's folds).
pub fn created(_w: &World, _op: &Op) -> Vec<String> {
    Vec::new()
}

/// The other objects a stored record moved, as its `expect_head` lists them.
pub fn record_touches(sub: &Value) -> Vec<String> {
    sub.get("expect_head").and_then(Value::as_object).map(|m| m.keys().cloned().collect()).unwrap_or_default()
}

/// Applies an op to the world: legal from the current state and every invariant held, or an error and no change
/// (the caller works on a copy).
pub fn apply(w: &mut World, op: &Op) -> Result<(), Reject> {
    let family = op.op.split('.').next().unwrap_or_default();
    match family {
        "ask" => ask_op(w, op),
        "fact" => fact_op(w, op),
        "claim" | "msg" => claim_op(w, op),
        "wait" => wait_op(w, op),
        "grant" | "approval" | "action" => action_op(w, op),
        "device" | "scope" => access_op(w, op),
        "review" | "recovery" => Ok(()),
        _ => Err(Reject::NotInFoldVersion),
    }
}

/// Who may read what, replayed record by record for one reader's stream.
#[derive(Debug, Default)]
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
}
