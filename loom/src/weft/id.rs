//! Record identity (`week1-contracts.md` §2.1): `cid` over the submission without its proofs, `rid` over the whole
//! submission, the device signature over the cid, and the two uv challenges. Hashes are `sha256-` + 52 lowercase
//! unpadded base32 characters (RFC 4648 alphabet).

use base64::Engine as _;
use ed25519_dalek::{Signature, Signer as _, SigningKey, Verifier as _, VerifyingKey};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use super::jcs::{self, JcsError};

/// The keys `cid` leaves out: the proofs made over it.
pub const PROOF_KEYS: [&str; 3] = ["cid", "sig", "uv"];
/// Keys a submission never carries: the hub's stamp.
pub const STAMP_KEYS: [&str; 5] = ["rid", "hub_seq", "hub_at", "writer_epoch", "verdict"];
const OP_DOMAIN: &[u8] = b"weft/1 op\n";
const UV_DOMAIN: &[u8] = b"weft/1 uv\n";
const APPROVE_DOMAIN: &[u8] = b"weft/1 approve\n";

/// Why a submission's identity can't be computed or doesn't hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdError {
    NotAnObject,
    /// It carries a key of the hub's stamp.
    Stamped(&'static str),
    Jcs(JcsError),
    /// `cid` is missing or is not the hash of the submission.
    BadCid,
    /// `sig` is missing, malformed, or doesn't verify.
    BadSig,
}

impl From<JcsError> for IdError {
    fn from(e: JcsError) -> Self {
        IdError::Jcs(e)
    }
}

/// `sha256-` + lowercase unpadded base32 of SHA-256 over `bytes`.
pub fn hash_id(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    format!("sha256-{}", data_encoding::BASE32_NOPAD.encode(&digest).to_ascii_lowercase())
}

/// Whether `s` has a hash id's shape: `sha256-` and 52 characters of `[a-z2-7]`.
pub fn is_hash_id(s: &str) -> bool {
    s.strip_prefix("sha256-")
        .is_some_and(|h| h.len() == 52 && h.bytes().all(|b| matches!(b, b'a'..=b'z' | b'2'..=b'7')))
}

fn object(sub: &Value) -> Result<&Map<String, Value>, IdError> {
    let map = sub.as_object().ok_or(IdError::NotAnObject)?;
    if let Some(k) = STAMP_KEYS.iter().find(|k| map.contains_key(**k)) {
        return Err(IdError::Stamped(k));
    }
    Ok(map)
}

/// The submission's `cid`: the hash of its JCS bytes without `cid`, `sig` and `uv`.
pub fn cid(sub: &Value) -> Result<String, IdError> {
    let mut map = object(sub)?.clone();
    for k in PROOF_KEYS {
        map.remove(k);
    }
    Ok(hash_id(&jcs::canonical(&Value::Object(map))?))
}

/// The submission's `rid`: the hash of the JCS bytes of all of it, proofs included.
pub fn rid(sub: &Value) -> Result<String, IdError> {
    object(sub)?;
    Ok(hash_id(&jcs::canonical(sub)?))
}

/// The bytes a device signs for a cid.
pub fn op_message(cid: &str) -> Vec<u8> {
    [OP_DOMAIN, cid.as_bytes()].concat()
}

/// `sig.value`: padded base64 of Ed25519 over `"weft/1 op\n" + cid`.
pub fn sign(key: &SigningKey, cid: &str) -> String {
    base64::engine::general_purpose::STANDARD.encode(key.sign(&op_message(cid)).to_bytes())
}

/// Whether `value` (padded base64) is `key`'s signature over the cid.
pub fn verify(key: &VerifyingKey, cid: &str, value: &str) -> bool {
    let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(value) else { return false };
    let Ok(sig) = Signature::from_slice(&bytes) else { return false };
    key.verify(&op_message(cid), &sig).is_ok()
}

/// Seals a draft submission: computes its `cid`, signs it with `key` (named `key_id`), and returns the submission
/// with `cid` and `sig` set (and `uv` null when the draft has none).
pub fn seal(mut draft: Value, key: &SigningKey, key_id: &str) -> Result<Value, IdError> {
    let id = cid(&draft)?;
    let value = sign(key, &id);
    let map = draft.as_object_mut().ok_or(IdError::NotAnObject)?;
    map.insert("cid".into(), Value::String(id));
    map.insert("sig".into(), serde_json::json!({"alg": "ed25519", "key": key_id, "value": value}));
    map.entry("uv").or_insert(Value::Null);
    Ok(draft)
}

/// Checks a received submission: its `cid` is its hash and `sig` verifies under `key`. Returns its `rid`.
pub fn check(sub: &Value, key: &VerifyingKey) -> Result<String, IdError> {
    let want = cid(sub)?;
    if sub.get("cid").and_then(Value::as_str) != Some(want.as_str()) {
        return Err(IdError::BadCid);
    }
    let sig = sub.get("sig").ok_or(IdError::BadSig)?;
    if sig.get("alg").and_then(Value::as_str) != Some("ed25519") {
        return Err(IdError::BadSig);
    }
    let value = sig.get("value").and_then(Value::as_str).ok_or(IdError::BadSig)?;
    if !verify(key, &want, value) {
        return Err(IdError::BadSig);
    }
    rid(sub)
}

/// The 32-byte uv challenge for an op: SHA-256(`"weft/1 uv\n"` || cid).
pub fn uv_challenge(cid: &str) -> [u8; 32] {
    Sha256::digest([UV_DOMAIN, cid.as_bytes()].concat()).into()
}

/// The fields of an approval intent, exactly these seven, all strings (spec §9.1).
pub const INTENT_KEYS: [&str; 7] =
    ["approval_id", "ask", "channel_device", "digest", "expires_at", "requester", "space"];

/// Why an approval intent has more than one byte form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IntentError {
    /// A field missing, unknown, not a string, or not in its shape.
    Field(String),
}

/// The approval challenge: SHA-256(`"weft/1 approve\n"` || JCS(intent)), for an intent of exactly the seven fields in
/// their one-byte-form shapes (`intent_has_one_byte_form`).
pub fn approve_challenge(intent: &Value) -> Result<[u8; 32], IntentError> {
    let map = intent.as_object().ok_or_else(|| IntentError::Field("intent".into()))?;
    if let Some(k) = map.keys().find(|k| !INTENT_KEYS.contains(&k.as_str())) {
        return Err(IntentError::Field(k.clone()));
    }
    for k in INTENT_KEYS {
        let v = map.get(k).and_then(Value::as_str).ok_or_else(|| IntentError::Field(k.into()))?;
        let shaped = match k {
            "approval_id" => ulid_after(v, "apr_"),
            "ask" => ulid_after(v, "ask_"),
            "channel_device" => ulid_after(v, "device:"),
            "digest" => is_hash_id(v),
            "space" => v.starts_with("space:") && printable(v),
            "requester" => printable(v) && !v.is_empty(),
            "expires_at" => millis_utc(v),
            _ => false,
        };
        if !shaped {
            return Err(IntentError::Field(k.into()));
        }
    }
    let bytes = jcs::canonical(intent).map_err(|_| IntentError::Field("intent".into()))?;
    Ok(Sha256::digest([APPROVE_DOMAIN, &bytes].concat()).into())
}

/// The canonical action's digest, in the intent's `digest` form.
pub fn action_digest(action: &Value) -> Result<String, JcsError> {
    Ok(hash_id(&jcs::canonical(action)?))
}

fn printable(s: &str) -> bool {
    s.bytes().all(|b| (0x20..0x7f).contains(&b))
}

/// `prefix` then a 26-character Crockford base32 ULID.
pub fn ulid_after(s: &str, prefix: &str) -> bool {
    s.strip_prefix(prefix).is_some_and(|u| {
        u.len() == 26 && u.bytes().all(|b| b.is_ascii_digit() || (b.is_ascii_uppercase() && !b"ILOU".contains(&b)))
    })
}

/// Exactly `YYYY-MM-DDTHH:MM:SS.mmmZ`.
pub fn millis_utc(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 24
        && b.iter().enumerate().all(|(i, c)| match i {
            4 | 7 => *c == b'-',
            10 => *c == b'T',
            13 | 16 => *c == b':',
            19 => *c == b'.',
            23 => *c == b'Z',
            _ => c.is_ascii_digit(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    /// Spike D0's vectors (§4). The op challenge is the spike's own; the action and intent are the spike's with neutral
    /// names, their digest and challenge computed by an independent implementation (Python's `json` with sorted keys
    /// and `hashlib`), which reproduces the spike's original digest byte for byte.
    #[test]
    fn the_spike_d0_vectors_hold() {
        let action = json!({"args":{"changes":[{"name":"www","op":"upsert","ttl":300,"type":"CNAME","value":"edge.example.com."}]},
            "plan":"sha256-test-plan-not-real","resource":"dns:example.com/zone","verb":"dns.apply","weft":"weft/1"});
        assert_eq!(
            jcs::canonical_string(&action).unwrap(),
            r#"{"args":{"changes":[{"name":"www","op":"upsert","ttl":300,"type":"CNAME","value":"edge.example.com."}]},"plan":"sha256-test-plan-not-real","resource":"dns:example.com/zone","verb":"dns.apply","weft":"weft/1"}"#
        );
        let digest = action_digest(&action).unwrap();
        assert_eq!(digest, "sha256-wtyn7n6xeglygoi62aosnpwf4rhvd34z3dz7p6sl3yqo4bo5lnra");
        let intent = json!({"approval_id":"apr_01KCTD0TESTVECT0R000000001","ask":"ask_01KCTD0TESTVECT0R000000002",
            "channel_device":"device:01KCTD0TESTVECT0R000000003","digest":digest,"expires_at":"2026-12-16T15:30:00.000Z",
            "requester":"agent:ana/Kaze#01KCTD0A/builder-26#01KCTD0B","space":"space:acme"});
        assert_eq!(
            hex(&approve_challenge(&intent).unwrap()),
            "2e2a5bce97d1696e4da8a4ef4bc099f5458285898e43418bc7cb82f50c9185ab"
        );
        let cid = format!("sha256-{}", "a".repeat(52));
        assert_eq!(hex(&uv_challenge(&cid)), "1da7b9d3ab302eb98af6c1c5538c81a5c3368db1d339f64c92a77f0be3ac123a");
    }

    #[test]
    fn an_intent_has_one_byte_form_or_none() {
        let good = json!({"approval_id":"apr_01KCTD0TESTVECT0R000000001","ask":"ask_01KCTD0TESTVECT0R000000002",
            "channel_device":"device:01KCTD0TESTVECT0R000000003","digest":format!("sha256-{}", "b".repeat(52)),
            "expires_at":"2026-12-16T15:30:00.000Z","requester":"person:ana","space":"space:acme"});
        assert!(approve_challenge(&good).is_ok());
        let with = |k: &str, v: Value| {
            let mut i = good.clone();
            i[k] = v;
            approve_challenge(&i)
        };
        assert_eq!(with("expires_at", json!("2026-12-16T15:30:00Z")), Err(IntentError::Field("expires_at".into())));
        assert_eq!(with("digest", json!("sha256-ABC")), Err(IntentError::Field("digest".into())));
        assert_eq!(with("ask", json!("ask_01kctd0testvect0r000000002")), Err(IntentError::Field("ask".into())));
        assert_eq!(with("space", json!(7)), Err(IntentError::Field("space".into())));
        assert_eq!(with("extra", json!("x")), Err(IntentError::Field("extra".into())));
        let mut missing = good.clone();
        missing.as_object_mut().unwrap().remove("requester");
        assert_eq!(approve_challenge(&missing), Err(IntentError::Field("requester".into())));
    }

    fn key(seed: u8) -> SigningKey {
        SigningKey::from_bytes(&[seed; 32])
    }

    fn draft() -> Value {
        json!({"weft":"1","op":"ask.open","id":"op_01JFB3X7QK2V9D4M8N6P0R1S2T","obj":"ask_01JFB3X7QJ8W2E5F7G9H1J3K4L",
            "space":"space:acme","author":{"principal":"person:ana","device":"device:01JD9M2T7K3S4V5W6X7Y8Z9A0B"},
            "at":"2026-12-17T09:14:03.120Z","hlc":"2026-12-17T09:14:03.120Z.000003","author_seq":1,"seen_seq":0,
            "fold_version":1,"expect_head":null,"body":{"question":"Ship it?"},"refs":[],"taint":[]})
    }

    /// A0-F0's identity rules: `rid` changes when only `uv` changes, `cid` does not; a stamp key is refused.
    #[test]
    fn cid_leaves_out_the_proofs_and_rid_covers_them() {
        let sealed = seal(draft(), &key(1), "dk_1").unwrap();
        let cid0 = sealed["cid"].as_str().unwrap().to_string();
        assert!(is_hash_id(&cid0), "{cid0}");
        assert_eq!(cid(&sealed).unwrap(), cid0);
        let rid0 = check(&sealed, &key(1).verifying_key()).unwrap();
        assert!(is_hash_id(&rid0) && rid0 != cid0);
        let mut with_uv = sealed.clone();
        with_uv["uv"] = json!({"alg": "se-p256", "key": "uk_1", "value": "AAAA"});
        assert_eq!(cid(&with_uv).unwrap(), cid0, "cid does not change with uv");
        assert_ne!(rid(&with_uv).unwrap(), rid0, "rid does");
        let mut reordered = Map::new();
        for (k, v) in sealed.as_object().unwrap().iter().rev() {
            reordered.insert(k.clone(), v.clone());
        }
        assert_eq!(rid(&Value::Object(reordered)).unwrap(), rid0, "key order is not identity");
        let mut stamped = sealed.clone();
        stamped["hub_seq"] = json!(3);
        assert_eq!(rid(&stamped), Err(IdError::Stamped("hub_seq")));
    }

    #[test]
    fn a_changed_body_or_another_key_fails_the_check() {
        let sealed = seal(draft(), &key(1), "dk_1").unwrap();
        let mut changed = sealed.clone();
        changed["body"]["question"] = json!("Ship it now?");
        assert_eq!(check(&changed, &key(1).verifying_key()), Err(IdError::BadCid));
        assert_eq!(check(&sealed, &key(2).verifying_key()), Err(IdError::BadSig));
        let mut garbled = sealed.clone();
        garbled["sig"]["value"] = json!("not base64!");
        assert_eq!(check(&garbled, &key(1).verifying_key()), Err(IdError::BadSig));
        let sig = sealed["sig"]["value"].as_str().unwrap();
        assert!(sig.ends_with('='), "padded base64: {sig}");
        assert!(verify(&key(1).verifying_key(), sealed["cid"].as_str().unwrap(), sig));
    }
}
