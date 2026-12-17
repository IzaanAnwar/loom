//! Identity and access (spec §4, §5.7, §9.1): device revocation, read scopes and the space policy (fact authorities
//! and the pinned fold version). Enrollment, rotation, uv key pairing and recovery land with C1 in this file.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Obj, Op, World, owner_of};
use crate::weft::verdict::Reject;

/// A read-access scope: the objects in it are readable only by its readers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Scope {
    pub creator: String,
    pub objects: BTreeSet<String>,
    pub readers: BTreeSet<String>,
}

pub fn authorised(w: &World, op: &Op) -> bool {
    match (op.op, w.objs.get(op.obj)) {
        ("scope.add" | "scope.remove", Some(Obj::Scope(s))) => s.creator == op.author,
        // A person's own device, or a space admin.
        ("device.revoke", _) => op.s("device").and_then(|d| w.devices.get(d)).is_some_and(|d| {
            let me = owner_of(op.author);
            d.owner == me || w.admins.contains(&me)
        }),
        ("policy.set", _) => w.admins.contains(&owner_of(op.author)),
        _ => true,
    }
}

pub fn apply(w: &mut World, op: &Op) -> Result<(), Reject> {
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
            let scope =
                Scope { creator: op.author.into(), objects: op.list("objects").into_iter().collect(), readers: BTreeSet::new() };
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
        "policy.set" => {
            if let Some(authorities) = op.body.get("authorities") {
                let map = authorities.as_object().ok_or(Reject::invariant("authorities"))?;
                for (pattern, who) in map {
                    match who {
                        Value::Null => {
                            w.authorities.remove(pattern);
                        }
                        Value::String(p) if super::kind(p).is_some() => {
                            w.authorities.insert(pattern.clone(), p.clone());
                        }
                        _ => return Err(Reject::invariant("authorities")),
                    }
                }
            }
            if let Some(v) = op.body.get("fold_version") {
                // §5.8: raising takes effect at this position; it never goes back.
                let v = v.as_u64().and_then(|v| u32::try_from(v).ok()).ok_or(Reject::invariant("fold_version"))?;
                if v < w.fold_version || !crate::weft::registry::KNOWN_FOLD_VERSIONS.contains(&v) {
                    return Err(Reject::invariant("fold_version"));
                }
                w.fold_version = v;
            }
        }
        _ => return Err(Reject::IllegalTransition),
    }
    Ok(())
}
