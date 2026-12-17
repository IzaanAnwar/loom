//! CER-859 C1: the directory and the hub's front door (spec §8.2, §8.3, §9.1, §9.3): enrolling devices (from one of
//! the person's own devices with uv, or by an admin, flagged), rotating a device key with the old key, pairing a
//! FIDO2 key to the device that carries it, services, the deny feed, and connect-time device authentication
//! (TRN-004: a revoked device's connection and ops are refused at once).

mod weft_support;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ed25519_dalek::{Signer as _, SigningKey};
use loom::weft::hub::{ConnectError, Hello, connect_message};
use loom::weft::id;
use loom::weft::verdict::{Refused, Reject, Verdict};
use p256::pkcs8::EncodePublicKey;
use serde_json::json;
use sha2::{Digest, Sha256};
use weft_support::*;

const TABLET: &str = "device:01JD9M2T7K3S4V5W6X7Y8Z9A0J";
const MIA_TABLET: &str = "device:01JD9M2T7K3S4V5W6X7Y8Z9A0K";
const BROKER_DEV: &str = "device:01JD9M2T7K3S4V5W6X7Y8Z9A0M";

fn b64_key(k: &SigningKey) -> String {
    STANDARD.encode(k.verifying_key().to_bytes())
}

fn spki(k: &p256::ecdsa::SigningKey) -> String {
    STANDARD.encode(k.verifying_key().to_public_key_der().unwrap().as_bytes())
}

fn p256_key(seed: &str) -> p256::ecdsa::SigningKey {
    p256::ecdsa::SigningKey::from_slice(&Sha256::digest(seed.as_bytes())).unwrap()
}

fn hello(hub: &mut loom::weft::hub::Hub, device: &str, key: &SigningKey, cursor: u64) -> Hello {
    let nonce = hub.challenge();
    let sig = STANDARD.encode(key.sign(&connect_message(&nonce)).to_bytes());
    Hello { device: device.into(), cursor, fold_version: 1, nonce, sig }
}

/// A person enrolls a new device from one of their own devices with uv; it then signs ops and connects, and its seal
/// key is in the directory. Without uv, from a session, for someone else (unless an admin, flagged), or under a
/// device id already used, it is refused.
#[test]
fn enrolling_a_device_from_an_enrolled_device() {
    let mut s = Space::new();
    let tablet = SigningKey::from_bytes(&[40; 32]);
    let seal = STANDARD.encode([9u8; 32]);
    let se = p256_key("tablet se key");
    let body = json!({"device": TABLET, "key": b64_key(&tablet), "seal_key": seal,
                      "uv_key": {"id": "uk_ana_tablet", "format": "se-p256", "spki": spki(&se)}});
    // From a session: never with uv. From the laptop, which holds no uv key: refused.
    let st = s.kaze.send(&mut s.hub, "device.enroll", TABLET, body.clone(), &[]);
    assert_eq!(st.verdict, rejected(Reject::NotAuthorised), "a session can't enroll devices");
    let st = s.ana_laptop.send(&mut s.hub, "device.enroll", TABLET, body.clone(), &[]);
    assert_eq!(st.verdict, rejected(Reject::UvRequired));
    let st = s.ana.send(&mut s.hub, "device.enroll", TABLET, body.clone(), &[]);
    assert_eq!(st.verdict, Verdict::Accepted);
    let listed = s.hub.directory().into_iter().find(|l| l.device == TABLET).unwrap();
    assert_eq!((listed.owner.as_str(), listed.seal_key.as_deref(), listed.admin_enrolled), ("ana", Some(seal.as_str()), false));
    // The new device signs ops, with its own uv key bound to it.
    let mut t = Author::new(ANA, TABLET, 40);
    (t.uv_id, t.proof) = ("uk_ana_tablet", Proof::SeP256(se));
    assert_eq!(t.send(&mut s.hub, "grant.activate", "grt_t", json!({"budget": 1}), &[]).verdict, Verdict::Accepted);
    let w = hello(&mut s.hub, TABLET, &tablet, 0);
    assert!(s.hub.connect(&w).is_ok());
    // Again under the same id: refused; a restored device comes back under a new id.
    let st = s.ana.send(&mut s.hub, "device.enroll", TABLET, body, &[]);
    assert_eq!(st.verdict, rejected(Reject::IllegalTransition));
    // For mia: only an admin may, and the device is marked admin-enrolled.
    let other = json!({"device": MIA_TABLET, "owner": "mia", "key": b64_key(&SigningKey::from_bytes(&[41; 32]))});
    let st = s.mia.send(&mut s.hub, "device.enroll", MIA_TABLET, json!({"device": MIA_TABLET, "owner": "ana", "key": b64_key(&tablet)}), &[]);
    assert_eq!(st.verdict, rejected(Reject::NotAuthorised), "mia isn't an admin");
    assert_eq!(s.ana.send(&mut s.hub, "device.enroll", MIA_TABLET, other, &[]).verdict, Verdict::Accepted, "ana is");
    let listed = s.hub.directory().into_iter().find(|l| l.device == MIA_TABLET).unwrap();
    assert!(listed.admin_enrolled && listed.owner == "mia", "flagged: the trust assumption of spec 9.1");
    let bad_key = json!({"device": "device:01JD9M2T7K3S4V5W6X7Y8Z9A0N", "key": "AAAA"});
    assert_eq!(s.ana.send(&mut s.hub, "device.enroll", "device:01JD9M2T7K3S4V5W6X7Y8Z9A0N", bad_key, &[]).verdict, rejected(Reject::invariant("key")));
}

/// A device rotates its key with an op signed by the old key and uv; afterwards only the new key signs. Rotating
/// another device's key, or from another device, is refused.
#[test]
fn rotating_a_device_key() {
    let mut s = Space::new();
    let new = SigningKey::from_bytes(&[50; 32]);
    let st = s.ana_laptop.send(&mut s.hub, "device.rotate", ANA_PHONE, json!({"device": ANA_PHONE, "key": b64_key(&new)}), &[]);
    assert_eq!(st.verdict, rejected(Reject::NotAuthorised), "signed by another device");
    let st = s.ana.send(&mut s.hub, "device.rotate", ANA_PHONE, json!({"device": ANA_PHONE, "key": b64_key(&new)}), &[]);
    assert_eq!(st.verdict, Verdict::Accepted, "signed by the old key, with uv");
    let old_signed = s.ana.op(&s.hub, "claim.take", "clm_r", json!({"item": "i"}), &[], json!({}));
    assert_eq!(s.hub.submit(&old_signed), Err(Refused::BadSig), "the old key no longer signs");
    s.ana.key = new.clone();
    assert_eq!(s.ana.send(&mut s.hub, "claim.take", "clm_r2", json!({"item": "i"}), &[]).verdict, Verdict::Accepted);
    let again = s.ana.send(&mut s.hub, "device.rotate", ANA_PHONE, json!({"device": ANA_PHONE, "key": b64_key(&s.ana.key.clone())}), &[]);
    assert_eq!(again.verdict, rejected(Reject::invariant("key")), "a rotation changes the key");
    let st = s.mia.send(&mut s.hub, "device.rotate", MIA_PHONE, json!({"device": ANA_PHONE, "key": b64_key(&new)}), &[]);
    assert_eq!(st.verdict, rejected(Reject::NotAuthorised), "only the device itself");
}

/// A FIDO2 key is paired to the device that carries it: the op is signed by that device, with the person's uv from
/// another of their devices. Afterwards an assertion from the key counts only in an op that device signs (D0-F3).
#[test]
fn pairing_a_security_key_to_the_device_that_carries_it() {
    let mut s = Space::new();
    let fido = p256_key("fido2 key");
    let pair = json!({"device": ANA_LAPTOP, "key_id": "uk_ana_fido", "format": "webauthn", "rp_id": RP, "origin": ORIGIN, "spki": spki(&fido)});
    // Signed by the laptop, the uv from ana's phone key.
    let mut laptop = Author::new(ANA, ANA_LAPTOP, 2);
    let Proof::SeP256(phone_key) = s.ana.proof.clone() else { panic!() };
    (laptop.uv_id, laptop.proof) = ("uk_ana_phone", Proof::SeP256(phone_key));
    laptop.seq = 100;
    // The uv from the signing device itself is not a second device's approval.
    let mut same = Author::new(ANA, ANA_PHONE, 1);
    (same.uv_id, same.proof) = (s.ana.uv_id, s.ana.proof.clone());
    same.seq = 100;
    let pair_phone = json!({"device": ANA_PHONE, "key_id": "uk_x", "format": "webauthn", "rp_id": RP, "origin": ORIGIN, "spki": spki(&fido)});
    assert_eq!(same.send(&mut s.hub, "uv_key.pair", ANA_PHONE, pair_phone, &[]).verdict, rejected(Reject::UvRequired));
    assert_eq!(laptop.send(&mut s.hub, "uv_key.pair", ANA_LAPTOP, pair, &[]).verdict, Verdict::Accepted);
    // The paired key on the laptop: accepted. The same key's assertion in an op the phone signs: refused.
    let mut with_key = Author::new(ANA, ANA_LAPTOP, 2);
    (with_key.uv_id, with_key.proof) = ("uk_ana_fido", Proof::Webauthn(fido.clone()));
    with_key.seq = 200;
    assert_eq!(with_key.send(&mut s.hub, "grant.activate", "grt_fido", json!({"budget": 1}), &[]).verdict, Verdict::Accepted);
    let mut carried = Author::new(ANA, ANA_PHONE, 1);
    (carried.uv_id, carried.proof) = ("uk_ana_fido", Proof::Webauthn(fido));
    carried.seq = 300;
    assert_eq!(carried.send(&mut s.hub, "grant.activate", "grt_fido2", json!({"budget": 1}), &[]).verdict, rejected(Reject::UvRequired));
}

/// Services are enrolled, rotated and revoked by an admin with uv; a revoked service's ops are refused. The deny feed
/// carries every revocation and expiry in order, and a broker catches up from its last position.
#[test]
fn services_and_the_deny_feed() {
    let mut s = Space::new();
    let broker_key = SigningKey::from_bytes(&[60; 32]);
    let enroll = json!({"service": "service:broker", "device": BROKER_DEV, "key": b64_key(&broker_key)});
    assert_eq!(s.mia.send(&mut s.hub, "service.enroll", BROKER_DEV, enroll.clone(), &[]).verdict, rejected(Reject::NotAuthorised));
    assert_eq!(s.ana.send(&mut s.hub, "service.enroll", BROKER_DEV, enroll, &[]).verdict, Verdict::Accepted);
    let mut broker = Author::new("service:broker", BROKER_DEV, 60);
    assert_eq!(broker.send(&mut s.hub, "claim.take", "clm_b", json!({"item": "i"}), &[]).verdict, Verdict::Accepted);
    let rotated = SigningKey::from_bytes(&[61; 32]);
    let st = s.ana.send(&mut s.hub, "service.rotate", BROKER_DEV, json!({"device": BROKER_DEV, "key": b64_key(&rotated)}), &[]);
    assert_eq!(st.verdict, Verdict::Accepted);
    broker.key = rotated;
    assert_eq!(broker.send(&mut s.hub, "claim.take", "clm_b2", json!({"item": "i"}), &[]).verdict, Verdict::Accepted);
    let st = s.ana.send(&mut s.hub, "device.rotate", BROKER_DEV, json!({"device": BROKER_DEV, "key": b64_key(&s.ana.key.clone())}), &[]);
    assert_eq!(st.verdict, rejected(Reject::NotAuthorised), "a service key isn't a person's device");
    s.ana.send(&mut s.hub, "grant.activate", "grt_d", json!({"budget": 1}), &[]);
    let caught_up = s.hub.hub_seq();
    let h = s.head("grt_d");
    s.ana.send(&mut s.hub, "grant.revoke", "grt_d", json!({}), &[("grt_d", &h)]);
    assert_eq!(s.ana.send(&mut s.hub, "service.revoke", BROKER_DEV, json!({"device": BROKER_DEV}), &[]).verdict, Verdict::Accepted);
    assert_eq!(broker.send(&mut s.hub, "claim.take", "clm_b3", json!({"item": "i"}), &[]).verdict, rejected(Reject::NotAuthorised));
    assert_eq!(s.ana.send(&mut s.hub, "device.revoke", ANA_LAPTOP, json!({"device": ANA_LAPTOP}), &[]).verdict, Verdict::Accepted);
    let feed: Vec<(&str, String)> = s.hub.denials(0).iter().map(|d| (d.kind, d.id.clone())).collect();
    assert_eq!(feed, [("grant", "grt_d".to_string()), ("device", BROKER_DEV.to_string()), ("device", ANA_LAPTOP.to_string())]);
    let later = s.hub.denials(caught_up);
    assert_eq!(later.len(), 3, "a restarted broker catches up from its last position");
    assert!(later.windows(2).all(|w| w[0].hub_seq < w[1].hub_seq), "in hub_seq order");
    assert!(s.hub.denials(s.hub.hub_seq()).is_empty());
}

/// TRN-004 and the `hello`: a device connects by signing the hub's own single-use challenge; a reused or foreign
/// challenge, a wrong key, an unknown device and a revoked one are refused, the revoked one at once; a cursor older
/// than retention is told to start from a snapshot.
#[test]
fn connecting_and_a_revoked_device_refused_at_once() {
    let mut s = Space::new();
    let laptop = SigningKey::from_bytes(&[2; 32]);
    let h = hello(&mut s.hub, ANA_LAPTOP, &laptop, 0);
    let w = s.hub.connect(&h).unwrap();
    assert_eq!((w.writer_epoch, w.fold_version, w.snapshot_required), (1, 1, false));
    assert_eq!(s.hub.connect(&h), Err(ConnectError::Nonce), "a challenge is used once");
    let mut foreign = hello(&mut s.hub, ANA_LAPTOP, &laptop, 0);
    foreign.nonce = id::hash_id(b"made up");
    foreign.sig = STANDARD.encode(laptop.sign(&connect_message(&foreign.nonce)).to_bytes());
    assert_eq!(s.hub.connect(&foreign), Err(ConnectError::Nonce), "only this hub's challenges");
    let wrong = hello(&mut s.hub, ANA_LAPTOP, &SigningKey::from_bytes(&[3; 32]), 0);
    assert_eq!(s.hub.connect(&wrong), Err(ConnectError::BadSig));
    let unknown = hello(&mut s.hub, "device:01JD9M2T7K3S4V5W6X7Y8Z9A0P", &laptop, 0);
    assert_eq!(s.hub.connect(&unknown), Err(ConnectError::NotEnrolled));
    s.ana.send(&mut s.hub, "device.revoke", ANA_LAPTOP, json!({"device": ANA_LAPTOP}), &[]);
    let after = hello(&mut s.hub, ANA_LAPTOP, &laptop, 0);
    assert_eq!(s.hub.connect(&after), Err(ConnectError::NotEnrolled), "refused at once");
    let op = s.kaze.send(&mut s.hub, "claim.take", "clm_c", json!({"item": "i"}), &[]);
    assert_eq!(op.verdict, rejected(Reject::NotAuthorised), "and its ops");
    for n in 0..3 {
        s.mia.send(&mut s.hub, "claim.take", &format!("clm_m{n}"), json!({"item": "i"}), &[]);
    }
    s.hub.retain_from(s.hub.hub_seq());
    let mia_key = SigningKey::from_bytes(&[3; 32]);
    let old = hello(&mut s.hub, MIA_PHONE, &mia_key, 1);
    assert!(s.hub.connect(&old).unwrap().snapshot_required);
}
