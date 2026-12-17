//! Shared helpers for the Weft conformance tests: authors on devices with their keys, chains and uv proofs, and a
//! space whose uv keys are real (`se-p256` on ana's phone, `webauthn` on mia's).
#![allow(dead_code)]

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use ed25519_dalek::SigningKey;
use loom::uv::{self, Enrolled};
use loom::weft::fold::Obj;
use loom::weft::hlc::{format_ts, parse_ts};
use loom::weft::hub::Hub;
use loom::weft::id;
use loom::weft::verdict::{Reject, Stamp, Verdict};
use p256::ecdsa::signature::Signer as _;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

pub const SPACE: &str = "space:acme";
pub const T0: &str = "2026-12-17T09:00:00.000Z";
pub const ANA_PHONE: &str = "device:01JD9M2T7K3S4V5W6X7Y8Z9A0B";
pub const ANA_LAPTOP: &str = "device:01JD9M2T7K3S4V5W6X7Y8Z9A0C";
pub const MIA_PHONE: &str = "device:01JD9M2T7K3S4V5W6X7Y8Z9A0D";
pub const VETTER_DEV: &str = "device:01JD9M2T7K3S4V5W6X7Y8Z9A0E";
pub const RESTORED: &str = "device:01JD9M2T7K3S4V5W6X7Y8Z9A0G";
pub const ANA: &str = "person:ana";
pub const MIA: &str = "person:mia";
pub const KAZE: &str = "session:ana/Kaze#01JFB2C4";
pub const VETTER: &str = "service:vetter";
pub const RP: &str = "weft.example.org";
pub const ORIGIN: &str = "https://weft.example.org";

pub fn t0() -> i64 {
    parse_ts(T0).unwrap()
}

pub fn vectors(name: &str) -> Value {
    let path = format!("{}/conformance/weft-1/vectors/{name}", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_slice(&std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"))).unwrap()
}

pub fn rejected(r: Reject) -> Verdict {
    Verdict::Rejected(r)
}

/// How an author proves user verification.
#[derive(Clone)]
pub enum Proof {
    None,
    SeP256(p256::ecdsa::SigningKey),
    Webauthn(p256::ecdsa::SigningKey),
}

pub fn se_proof(key: &p256::ecdsa::SigningKey, key_id: &str, challenge: &[u8; 32]) -> Value {
    let sig: p256::ecdsa::Signature = key.sign(challenge);
    json!({"alg": "se-p256", "key": key_id, "value": STANDARD.encode(sig.normalize_s().to_der().as_bytes())})
}

pub fn webauthn_proof(key: &p256::ecdsa::SigningKey, key_id: &str, challenge: &[u8; 32]) -> Value {
    let mut data = Sha256::digest(RP.as_bytes()).to_vec();
    data.push(uv::webauthn::FLAG_UP | uv::webauthn::FLAG_UV);
    data.extend_from_slice(&1u32.to_be_bytes());
    let client = format!(
        r#"{{"challenge":"{}","crossOrigin":false,"origin":"{ORIGIN}","type":"webauthn.get"}}"#,
        URL_SAFE_NO_PAD.encode(challenge)
    );
    let mut signed = data.clone();
    signed.extend_from_slice(&Sha256::digest(client.as_bytes()));
    let sig: p256::ecdsa::Signature = key.sign(&signed);
    json!({"alg": "webauthn", "key": key_id, "authenticator_data": URL_SAFE_NO_PAD.encode(&data),
           "client_data_json": URL_SAFE_NO_PAD.encode(client.as_bytes()),
           "signature": URL_SAFE_NO_PAD.encode(sig.normalize_s().to_der().as_bytes())})
}

/// One author on one device: its key, its own `author_seq` and the device's hash chain.
pub struct Author {
    pub principal: &'static str,
    pub device: &'static str,
    pub key: SigningKey,
    pub seq: u64,
    pub prev: Option<String>,
    pub uv_id: &'static str,
    pub proof: Proof,
}

impl Author {
    pub fn new(principal: &'static str, device: &'static str, seed: u8) -> Author {
        Author { principal, device, key: SigningKey::from_bytes(&[seed; 32]), seq: 0, prev: None, uv_id: "", proof: Proof::None }
    }

    pub fn tag(&self) -> String {
        id::hash_id(format!("{}|{}", self.principal, self.device).as_bytes())[7..15].to_string()
    }

    pub fn draft(&mut self, hub: &Hub, op: &str, obj: &str, body: Value, heads: &[(&str, &str)], extra: Value) -> Value {
        self.seq += 1;
        let expect: serde_json::Map<String, Value> = heads.iter().map(|(o, h)| (o.to_string(), json!(h))).collect();
        let mut draft = json!({
            "weft": "1", "op": op, "id": format!("op_{}_{:06}", self.tag(), self.seq),
            "obj": obj, "space": SPACE, "author": {"principal": self.principal, "device": self.device},
            "at": format_ts(hub.clock), "hlc": format!("{}.{:06}", format_ts(hub.clock), self.seq),
            "author_seq": self.seq, "seen_seq": hub.hub_seq(), "fold_version": 1,
            "expect_head": if expect.is_empty() { Value::Null } else { Value::Object(expect) },
            "body": body, "refs": [], "taint": [],
        });
        if let Some(p) = &self.prev {
            draft["prev_author"] = json!(p);
        }
        if let Value::Object(more) = extra {
            for (k, v) in more {
                draft[k] = v;
            }
        }
        draft
    }

    /// Seals a draft: the uv proof over its cid (or an approval's intent), then the device signature.
    pub fn seal(&mut self, mut draft: Value) -> Value {
        let cid = id::cid(&draft).unwrap();
        let challenge = match draft.pointer("/body/intent") {
            Some(intent) if draft["op"] == "approval.give" => id::approve_challenge(intent).unwrap(),
            _ => id::uv_challenge(&cid),
        };
        match &self.proof {
            Proof::None => {}
            Proof::SeP256(k) => draft["uv"] = se_proof(k, self.uv_id, &challenge),
            Proof::Webauthn(k) => draft["uv"] = webauthn_proof(k, self.uv_id, &challenge),
        }
        self.prev = Some(cid);
        id::seal(draft, &self.key, &format!("dk_{}", self.device)).unwrap()
    }

    pub fn op(&mut self, hub: &Hub, op: &str, obj: &str, body: Value, heads: &[(&str, &str)], extra: Value) -> Value {
        let d = self.draft(hub, op, obj, body, heads, extra);
        self.seal(d)
    }

    pub fn send(&mut self, hub: &mut Hub, op: &str, obj: &str, body: Value, heads: &[(&str, &str)]) -> Stamp {
        let sub = self.op(hub, op, obj, body, heads, json!({}));
        hub.submit(&sub).unwrap()
    }
}

/// A space whose uv keys are real: ana's phone holds an `se-p256` key, mia's phone a `webauthn` credential.
pub struct Space {
    pub hub: Hub,
    pub ana: Author,
    pub ana_laptop: Author,
    pub kaze: Author,
    pub mia: Author,
    pub vetter: Author,
}

impl Space {
    pub fn new() -> Space {
        let mut hub = Hub::new(SPACE, t0(), loom::weft::hub::no_model_uv);
        let se = p256::ecdsa::SigningKey::from_slice(&Sha256::digest(b"weft test se-p256 key")).unwrap();
        let wa = p256::ecdsa::SigningKey::from_slice(&Sha256::digest(b"weft test webauthn key")).unwrap();
        let mut ana = Author::new(ANA, ANA_PHONE, 1);
        (ana.uv_id, ana.proof) = ("uk_ana_phone", Proof::SeP256(se.clone()));
        let ana_laptop = Author::new(ANA, ANA_LAPTOP, 2);
        let kaze = Author::new(KAZE, ANA_LAPTOP, 2);
        let mut mia = Author::new(MIA, MIA_PHONE, 3);
        (mia.uv_id, mia.proof) = ("uk_mia_phone", Proof::Webauthn(wa.clone()));
        let vetter = Author::new(VETTER, VETTER_DEV, 4);
        for (dev, owner, a) in
            [(ANA_PHONE, "ana", &ana), (ANA_LAPTOP, "ana", &ana_laptop), (MIA_PHONE, "mia", &mia), (VETTER_DEV, VETTER, &vetter)]
        {
            hub.enroll(dev, owner, a.key.verifying_key());
        }
        hub.enroll_uv_key("uk_ana_phone", "ana", ANA_PHONE, Enrolled::SeP256 { key: *se.verifying_key() });
        let credential =
            uv::webauthn::EnrolledCredential { rp_id: RP.into(), origin: ORIGIN.into(), key: *wa.verifying_key() };
        hub.enroll_uv_key("uk_mia_phone", "mia", MIA_PHONE, Enrolled::Webauthn(credential));
        hub.set_admin("ana");
        let mut s = Space { hub, ana, ana_laptop, kaze, mia, vetter };
        let p = s.ana.send(&mut s.hub, "policy.set", "policy", json!({"authorities": {"ci:*": VETTER}}), &[]);
        assert_eq!(p.verdict, Verdict::Accepted);
        s
    }

    pub fn tick(&mut self, ms: i64) {
        self.hub.clock = self.hub.clock.max(self.hub.hub_at()) + ms;
    }

    pub fn head(&self, obj: &str) -> String {
        self.hub.head(obj).unwrap_or_default().to_string()
    }

    pub fn ask(&self, id: &str) -> loom::weft::fold::Ask {
        match self.hub.obj(id) {
            Some(Obj::Ask(a)) => a.clone(),
            other => panic!("{id}: {other:?}"),
        }
    }

    pub fn open_ask(&mut self, id: &str, extra: Value) -> Stamp {
        let mut body = json!({"addressee": ANA, "kind": "choice",
            "options": [{"id": "ship", "class": 1}, {"id": "wait", "class": 0}, {"id": "delete-prod", "class": 3}]});
        if let Value::Object(m) = extra {
            for (k, v) in m {
                body[k] = v;
            }
        }
        let st = self.kaze.send(&mut self.hub, "ask.open", id, body, &[]);
        assert_eq!(st.verdict, Verdict::Accepted, "{id}");
        st
    }

    pub fn vet(&mut self, id: &str) -> Stamp {
        let (rev, head) = (self.ask(id).revision, self.head(id));
        self.vetter.send(&mut self.hub, "ask.vet", id, json!({"revision": rev}), &[(id, &head)])
    }

    pub fn claim_holder(&self, c: &str) -> String {
        match self.hub.obj(c) {
            Some(Obj::Claim(cl)) => cl.holder.clone(),
            other => panic!("{c}: {other:?}"),
        }
    }
}

