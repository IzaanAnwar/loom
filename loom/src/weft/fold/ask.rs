//! Ask (spec §6.1): the lifecycle the hub judges, the one delivery predicate (`deliverable`), the urgent-gate and
//! vetting-timeout paths with R3+ effects waiting for vetting, defaults and supersede. Interpretation, relay and the
//! A12 split land with A2 (CER-855) in this file.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Obj, Op, World, fact, kind, outside_tree, owner_of};
use crate::weft::registry::Kind;
use crate::weft::verdict::Reject;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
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
    pub fn live(self) -> bool {
        matches!(self, AskState::Vetting | AskState::Open)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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
    /// Folded from loom's older decision events through a read alias (`weft::alias`), never judged by a hub.
    #[serde(default)]
    pub legacy: bool,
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

/// A14: the one delivery predicate. Facts current at `at` (hub_at), and a vetting that covers this exact revision.
pub fn deliverable(w: &World, ask: &Ask, at: i64) -> bool {
    fact::facts_current(w, &ask.facts, at) && ask.vetted == Some(ask.revision)
}

fn ask_mut<'w>(w: &'w mut World, id: &str) -> Result<&'w mut Ask, Reject> {
    match w.objs.get_mut(id) {
        Some(Obj::Ask(a)) => Ok(a),
        _ => Err(Reject::IllegalTransition),
    }
}

/// Who may act on this ask now.
pub fn authorised(w: &World, op: &Op) -> bool {
    let me = op.author;
    match (op.op, w.objs.get(op.obj)) {
        ("ask.open", _) | ("ask.default" | "ask.escalate", _) => true,
        ("ask.reword" | "ask.withdraw" | "ask.close", Some(Obj::Ask(a))) => a.asker == me,
        ("ask.explain" | "ask.hold" | "ask.answer" | "ask.supersede", Some(Obj::Ask(a))) => a.addressee == me,
        ("ask.vet", Some(Obj::Ask(a))) => op.writer() || outside_tree(&a.asker, me),
        // The asker, or the addressee's own node (dedupe at the addressee).
        ("ask.join", Some(Obj::Ask(a))) => {
            a.asker == me || (kind(me) == Some(Kind::Node) && owner_of(me) == owner_of(&a.addressee))
        }
        // An op on an ask that doesn't exist is judged by the fold (illegal), not refused here.
        (_, None) => true,
        _ => false,
    }
}

/// `ask.answer` and `ask.supersede` need uv on a gate or permission ask.
pub fn needs_uv(w: &World, op: &Op) -> bool {
    super::gate_or_permission(w, op.obj)
}

pub fn apply(w: &mut World, op: &Op) -> Result<(), Reject> {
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
        if !fact::facts_current(w, &facts, op.at) {
            return Err(Reject::StaleFact);
        }
        let deadline = op.ts("deadline");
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
            legacy: false,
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
                if !fact::facts_current(&snapshot, &ask.facts, op.at) {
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
            if !fact::facts_current(&snapshot, &ask.facts, op.at) {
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
            if !fact::facts_current(&snapshot, &facts, op.at) {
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

/// The ask's deadline timer, if one is due to be authored at or after `at`: `ask.default` when it has a default,
/// else `ask.escalate`. Work timers: held through a reconnect window.
pub fn due(ask: &Ask) -> Option<(&'static str, i64)> {
    if ask.state != AskState::Open {
        return None;
    }
    let deadline = ask.deadline?;
    Some((if ask.default.is_some() { "ask.default" } else { "ask.escalate" }, deadline))
}
