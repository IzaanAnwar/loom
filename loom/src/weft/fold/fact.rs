//! Fact (spec §6.4): one authority per key, from the space's `policy.authorities` (a person is the authority for
//! what they declare); its asserts version the key, anyone else's are kept apart as claims that never satisfy
//! anything (F1, F3). Watches, derivation and probes land with A3 in this file.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Obj, Op, World, kind};
use crate::weft::registry::Kind;
use crate::weft::verdict::Reject;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Basis {
    /// Read by the authority from the system of record.
    Observed,
    /// Computed by a node from other facts.
    Derived,
    /// A person said so.
    Declared,
    /// Only others' statements so far: never current.
    Claimed,
}

/// A non-authority statement about a key, kept apart from its value.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FactClaim {
    pub by: String,
    pub value: Value,
    pub at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Fact {
    /// Who versions the key; `None` while nobody authoritative has asserted it and no policy names one.
    pub authority: Option<String>,
    /// 0 until the authority's first assert.
    pub version: u64,
    pub value: Value,
    pub basis: Basis,
    pub observed_at: i64,
    /// After `observed_at + valid_for_ms` the fact is stale until re-observed; `None` is "for as long as its scope".
    pub valid_for_ms: Option<i64>,
    pub retracted: bool,
    pub claims: Vec<FactClaim>,
}

/// The principal that versions `key`: the longest `policy.authorities` pattern that matches (`ns:*` or the exact
/// key).
pub fn policy_authority<'w>(w: &'w World, key: &str) -> Option<&'w str> {
    w.authorities
        .iter()
        .filter(|(pattern, _)| match pattern.strip_suffix('*') {
            Some(prefix) => key.starts_with(prefix),
            None => pattern.as_str() == key,
        })
        .max_by_key(|(pattern, _)| pattern.len())
        .map(|(_, who)| who.as_str())
}

/// Whether the op's author is the authority for its fact key: the fact's recorded authority; for a key without one,
/// the policy's, else a person declaring it.
pub fn is_authority(w: &World, op: &Op) -> bool {
    match w.objs.get(op.obj) {
        Some(Obj::Fact(Fact { authority: Some(a), .. })) => a == op.author,
        _ => match policy_authority(w, op.obj) {
            Some(a) => a == op.author,
            None => kind(op.author) == Some(Kind::Person),
        },
    }
}

/// F3 and A8 at `at`: every fact exists with an authority, at the stated version, not claimed, not retracted, and
/// not past `observed_at + valid_for_ms`.
pub fn facts_current(w: &World, facts: &[(String, u64)], at: i64) -> bool {
    facts.iter().all(|(k, v)| match w.objs.get(k) {
        Some(Obj::Fact(f)) => {
            f.authority.is_some()
                && f.basis != Basis::Claimed
                && !f.retracted
                && f.version == *v
                && f.valid_for_ms.is_none_or(|valid| at < f.observed_at.saturating_add(valid))
        }
        _ => false,
    })
}

pub fn authorised(w: &World, op: &Op) -> bool {
    match op.op {
        // Anyone may assert; the fold decides whether it versions the key or is a claim.
        "fact.assert" => true,
        "fact.retract" => is_authority(w, op),
        _ => false,
    }
}

pub fn apply(w: &mut World, op: &Op) -> Result<(), Reject> {
    let value = op.body.get("value").cloned().unwrap_or(Value::Null);
    let observed_at = op.ts("observed_at").unwrap_or(op.at);
    let valid_for_ms = op.i("valid_for_ms");
    match op.op {
        "fact.assert" if !is_authority(w, op) => {
            let claim = FactClaim { by: op.author.into(), value, at: op.at };
            let authority = policy_authority(w, op.obj).map(str::to_string);
            match w.objs.get_mut(op.obj) {
                Some(Obj::Fact(f)) => f.claims.push(claim),
                Some(_) => return Err(Reject::IllegalTransition),
                None => {
                    let fact = Fact {
                        authority,
                        version: 0,
                        value: Value::Null,
                        basis: Basis::Claimed,
                        observed_at,
                        valid_for_ms: None,
                        retracted: false,
                        claims: vec![claim],
                    };
                    w.objs.insert(op.obj.into(), Obj::Fact(fact));
                }
            }
        }
        "fact.assert" => {
            let version = op.body.get("version").and_then(Value::as_u64);
            let basis = match op.s("basis") {
                Some("derived") => return Err(Reject::invariant("basis")),
                Some("declared") => Basis::Declared,
                Some("observed") => Basis::Observed,
                None if kind(op.author) == Some(Kind::Person) => Basis::Declared,
                None => Basis::Observed,
                Some(_) => return Err(Reject::invariant("basis")),
            };
            let author = op.author.to_string();
            match w.objs.get_mut(op.obj) {
                Some(Obj::Fact(f)) => {
                    // F2: a lower version is refused; the same version re-observes (stale back to current).
                    let v = version.unwrap_or(f.version.max(1));
                    if v < f.version.max(1) {
                        return Err(Reject::invariant("version"));
                    }
                    f.authority = Some(author);
                    f.version = v;
                    f.value = value;
                    f.basis = basis;
                    f.observed_at = observed_at;
                    f.valid_for_ms = valid_for_ms;
                    f.retracted = false;
                }
                Some(_) => return Err(Reject::IllegalTransition),
                None => {
                    let fact = Fact {
                        authority: Some(author),
                        version: version.unwrap_or(1).max(1),
                        value,
                        basis,
                        observed_at,
                        valid_for_ms,
                        retracted: false,
                        claims: Vec::new(),
                    };
                    w.objs.insert(op.obj.into(), Obj::Fact(fact));
                }
            }
        }
        "fact.retract" => match w.objs.get_mut(op.obj) {
            Some(Obj::Fact(f)) if !f.retracted && f.version > 0 => f.retracted = true,
            _ => return Err(Reject::IllegalTransition),
        },
        _ => return Err(Reject::IllegalTransition),
    }
    Ok(())
}
