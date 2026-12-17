//! The directory (spec §9.1, §8.3): devices and services, their signing and seal keys, and persons' uv keys. A
//! person's later device is enrolled from one of their enrolled devices with uv; a space admin may enroll a device
//! for anyone, and that device is marked admin-enrolled on every surface (the trust assumption of §9.1). A device
//! rotates its key with an op signed by the old key and uv; a FIDO2 key is paired to the device that carries it by an
//! op that device signs, with the person's uv from another of their devices; services are enrolled, rotated and
//! revoked by an admin with uv. Recovery (`person.recover`) lands with the rest of C1.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ed25519_dalek::VerifyingKey;
use serde_json::Value;

use super::{Device, Op, UvKey, World, owner_of};
use crate::uv::{Enrolled, webauthn::EnrolledCredential};
use crate::weft::verdict::Reject;

fn admin(w: &World, op: &Op) -> bool {
    w.admins.contains(&owner_of(op.author))
}

/// A device signing key from base64 (32 bytes).
pub fn signing_key(b64: &str) -> Option<VerifyingKey> {
    let bytes: [u8; 32] = STANDARD.decode(b64).ok()?.try_into().ok()?;
    VerifyingKey::from_bytes(&bytes).ok()
}

/// A seal key: base64 of a 32-byte X25519 public key.
fn seal_key(v: Option<&Value>) -> Result<Option<String>, Reject> {
    match v {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if STANDARD.decode(s).is_ok_and(|b| b.len() == 32) => Ok(Some(s.clone())),
        Some(_) => Err(Reject::invariant("seal_key")),
    }
}

/// A uv key's public material: `{format: "se-p256", spki}` or `{format: "webauthn", rp_id, origin, spki}`, the SPKI
/// in base64.
pub fn uv_material(v: &Value) -> Result<Enrolled, Reject> {
    let s = |k: &str| v.get(k).and_then(Value::as_str).ok_or(Reject::invariant("uv_key"));
    let spki = STANDARD.decode(s("spki")?).map_err(|_| Reject::invariant("uv_key"))?;
    match s("format")? {
        "se-p256" => Enrolled::se_p256(&spki).map_err(|_| Reject::invariant("uv_key")),
        "webauthn" => {
            let key = crate::uv::p256sig::key_from_spki(&spki).map_err(|_| Reject::invariant("uv_key"))?;
            Ok(Enrolled::Webauthn(EnrolledCredential { rp_id: s("rp_id")?.into(), origin: s("origin")?.into(), key }))
        }
        _ => Err(Reject::invariant("uv_key")),
    }
}

pub fn authorised(w: &World, op: &Op) -> bool {
    let me = owner_of(op.author);
    let target = op.s("device").and_then(|d| w.devices.get(d));
    match op.op {
        // For oneself, or by an admin for anyone.
        "device.enroll" => op.s("owner").is_none_or(|o| o == me) || admin(w, op),
        // Signed by the device itself (its old key), its owner's act.
        "device.rotate" | "uv_key.pair" => op.s("device") == Some(op.device) && target.is_some_and(|d| d.owner == me),
        // One of the person's own devices, or a space admin.
        "device.revoke" => target.is_some_and(|d| d.owner == me || admin(w, op)),
        "service.enroll" | "service.rotate" | "service.revoke" => admin(w, op),
        _ => false,
    }
}

pub fn apply(w: &mut World, op: &Op) -> Result<(), Reject> {
    let me = owner_of(op.author);
    let device = op.s("device").ok_or(Reject::invariant("device"))?.to_string();
    let key = || op.s("key").and_then(signing_key).ok_or(Reject::invariant("key"));
    match op.op {
        "device.enroll" | "service.enroll" => {
            if w.devices.contains_key(&device) {
                // A revoked or restored device comes back under a new id, with a fresh chain.
                return Err(Reject::IllegalTransition);
            }
            let owner = if op.op == "service.enroll" {
                let s = op.s("service").ok_or(Reject::invariant("service"))?;
                if !s.starts_with("service:") {
                    return Err(Reject::invariant("service"));
                }
                s.to_string()
            } else {
                op.s("owner").map_or(me.clone(), str::to_string)
            };
            let admin_enrolled = op.op == "device.enroll" && owner != me;
            let d = Device { owner: owner.clone(), key: key()?, revoked: false, seal_key: seal_key(op.body.get("seal_key"))?, admin_enrolled };
            if let Some(uv) = op.body.get("uv_key").filter(|v| !v.is_null()) {
                let id = uv.get("id").and_then(Value::as_str).ok_or(Reject::invariant("uv_key"))?;
                if w.uv_keys.contains_key(id) || op.op == "service.enroll" {
                    return Err(Reject::invariant("uv_key"));
                }
                let material = uv_material(uv)?;
                w.uv_keys.insert(id.into(), UvKey { person: owner, device: device.clone(), material: Some(material) });
            }
            w.devices.insert(device, d);
        }
        "device.rotate" | "service.rotate" => {
            let new = key()?;
            let seal = seal_key(op.body.get("seal_key"))?;
            let d = w.devices.get_mut(&device).ok_or(Reject::IllegalTransition)?;
            let service = d.owner.starts_with("service:");
            if d.revoked || service != (op.op == "service.rotate") {
                return Err(Reject::IllegalTransition);
            }
            if d.key == new {
                return Err(Reject::invariant("key"));
            }
            d.key = new;
            if seal.is_some() {
                d.seal_key = seal;
            }
        }
        "device.revoke" | "service.revoke" => {
            let d = w.devices.get_mut(&device).ok_or(Reject::IllegalTransition)?;
            if d.revoked || d.owner.starts_with("service:") != (op.op == "service.revoke") {
                return Err(Reject::IllegalTransition);
            }
            d.revoked = true;
        }
        "uv_key.pair" => {
            let id = op.s("key_id").ok_or(Reject::invariant("key_id"))?;
            if w.uv_keys.contains_key(id) {
                return Err(Reject::invariant("key_id"));
            }
            let material = uv_material(op.body)?;
            if !matches!(material, Enrolled::Webauthn(_)) {
                return Err(Reject::invariant("uv_key"));
            }
            w.uv_keys.insert(id.into(), UvKey { person: me, device, material: Some(material) });
        }
        _ => return Err(Reject::IllegalTransition),
    }
    Ok(())
}
