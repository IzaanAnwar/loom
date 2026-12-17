//! CER-859 A0: the Core conformance profile (spec §11.3, CORE-001 to CORE-023) against the in-process hub, the
//! device cache and the production uv verifier. Each test is named by its case; every listed outcome must hold.
//! The byte vectors are `conformance/weft-1/vectors/`, computed by an independent implementation.

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use ed25519_dalek::{Signer as _, SigningKey};
use loom::uv::{self, Enrolled};
use loom::weft::cache::Cache;
use loom::weft::chain::{self, ChainError};
use loom::weft::fold::{AskState, Obj};
use loom::weft::hlc::{Hlc, format_ts, parse_ts};
use loom::weft::hub::{Frame, Hub, UNSEEN_WINNER};
use loom::weft::refs::{Ref, RefError};
use loom::weft::verdict::{Refused, Reject, Stamp, Verdict};
use loom::weft::{id, jcs};
use p256::ecdsa::signature::Signer as _;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const SPACE: &str = "space:acme";
const T0: &str = "2026-12-17T09:00:00.000Z";
const ANA_PHONE: &str = "device:01JD9M2T7K3S4V5W6X7Y8Z9A0B";
const ANA_LAPTOP: &str = "device:01JD9M2T7K3S4V5W6X7Y8Z9A0C";
const MIA_PHONE: &str = "device:01JD9M2T7K3S4V5W6X7Y8Z9A0D";
const VETTER_DEV: &str = "device:01JD9M2T7K3S4V5W6X7Y8Z9A0E";
const RESTORED: &str = "device:01JD9M2T7K3S4V5W6X7Y8Z9A0G";
const ANA: &str = "person:ana";
const MIA: &str = "person:mia";
const KAZE: &str = "session:ana/Kaze#01JFB2C4";
const VETTER: &str = "service:vetter";
const RP: &str = "weft.example.org";
const ORIGIN: &str = "https://weft.example.org";

fn t0() -> i64 {
    parse_ts(T0).unwrap()
}

fn vectors(name: &str) -> Value {
    let path = format!("{}/conformance/weft-1/vectors/{name}", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_slice(&std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"))).unwrap()
}

fn rejected(r: Reject) -> Verdict {
    Verdict::Rejected(r)
}

/// How an author proves user verification.
#[derive(Clone)]
enum Proof {
    None,
    SeP256(p256::ecdsa::SigningKey),
    Webauthn(p256::ecdsa::SigningKey),
}

fn se_proof(key: &p256::ecdsa::SigningKey, key_id: &str, challenge: &[u8; 32]) -> Value {
    let sig: p256::ecdsa::Signature = key.sign(challenge);
    json!({"alg": "se-p256", "key": key_id, "value": STANDARD.encode(sig.normalize_s().to_der().as_bytes())})
}

fn webauthn_proof(key: &p256::ecdsa::SigningKey, key_id: &str, challenge: &[u8; 32]) -> Value {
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
struct Author {
    principal: &'static str,
    device: &'static str,
    key: SigningKey,
    seq: u64,
    prev: Option<String>,
    uv_id: &'static str,
    proof: Proof,
}

impl Author {
    fn new(principal: &'static str, device: &'static str, seed: u8) -> Author {
        Author { principal, device, key: SigningKey::from_bytes(&[seed; 32]), seq: 0, prev: None, uv_id: "", proof: Proof::None }
    }

    fn tag(&self) -> String {
        id::hash_id(format!("{}|{}", self.principal, self.device).as_bytes())[7..15].to_string()
    }

    fn draft(&mut self, hub: &Hub, op: &str, obj: &str, body: Value, heads: &[(&str, &str)], extra: Value) -> Value {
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
    fn seal(&mut self, mut draft: Value) -> Value {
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

    fn op(&mut self, hub: &Hub, op: &str, obj: &str, body: Value, heads: &[(&str, &str)], extra: Value) -> Value {
        let d = self.draft(hub, op, obj, body, heads, extra);
        self.seal(d)
    }

    fn send(&mut self, hub: &mut Hub, op: &str, obj: &str, body: Value, heads: &[(&str, &str)]) -> Stamp {
        let sub = self.op(hub, op, obj, body, heads, json!({}));
        hub.submit(&sub).unwrap()
    }
}

/// A space whose uv keys are real: ana's phone holds an `se-p256` key, mia's phone a `webauthn` credential.
struct Space {
    hub: Hub,
    ana: Author,
    ana_laptop: Author,
    kaze: Author,
    mia: Author,
    vetter: Author,
}

impl Space {
    fn new() -> Space {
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

    fn tick(&mut self, ms: i64) {
        self.hub.clock = self.hub.clock.max(self.hub.hub_at()) + ms;
    }

    fn head(&self, obj: &str) -> String {
        self.hub.head(obj).unwrap_or_default().to_string()
    }

    fn ask(&self, id: &str) -> loom::weft::fold::Ask {
        match self.hub.obj(id) {
            Some(Obj::Ask(a)) => a.clone(),
            other => panic!("{id}: {other:?}"),
        }
    }

    fn open_ask(&mut self, id: &str, extra: Value) -> Stamp {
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

    fn vet(&mut self, id: &str) -> Stamp {
        let (rev, head) = (self.ask(id).revision, self.head(id));
        self.vetter.send(&mut self.hub, "ask.vet", id, json!({"revision": rev}), &[(id, &head)])
    }

    fn claim_holder(&self, c: &str) -> String {
        match self.hub.obj(c) {
            Some(Obj::Claim(cl)) => cl.holder.clone(),
            other => panic!("{c}: {other:?}"),
        }
    }
}

/// CORE-001: JCS bytes for 40 vectors (Unicode, number forms, key order) from an independent implementation, and the
/// fixed-width `hlc` encoding.
#[test]
fn core_001_canonical_bytes_and_the_hlc_form() {
    let v = vectors("jcs.json");
    let cases = v.as_array().unwrap();
    assert_eq!(cases.len(), 40);
    for c in cases {
        let input: Value = serde_json::from_str(c["input"].as_str().unwrap()).unwrap();
        assert_eq!(jcs::canonical_string(&input).unwrap(), c["canonical"].as_str().unwrap(), "{}", c["input"]);
    }
    let h = Hlc { millis: parse_ts("2026-12-17T09:14:03.120Z").unwrap(), counter: 3 };
    assert_eq!(h.format(), "2026-12-17T09:14:03.120Z.000003");
    assert_eq!(Hlc::parse("2026-12-17T09:14:03.120Z.000003"), Some(h));
    for bad in ["2026-12-17T09:14:03.120Z.3", "2026-12-17T09:14:03.12Z.000003", "2026-12-17T09:14:03.120Z"] {
        assert_eq!(Hlc::parse(bad), None, "{bad}");
    }
}

/// CORE-002: `cid` over the submission without its proofs, `rid` over all of it, both `sha256-` + 52 base32
/// characters; vectors from the independent implementation.
#[test]
fn core_002_cid_and_rid() {
    let v = vectors("ids.json");
    for c in v.as_array().unwrap() {
        let sub = &c["submission"];
        assert_eq!(id::cid(sub).unwrap(), c["cid"].as_str().unwrap(), "{}", c["name"]);
        assert_eq!(id::rid(sub).unwrap(), c["rid"].as_str().unwrap(), "{}", c["name"]);
        assert_eq!(jcs::canonical_string(sub).unwrap(), c["jcs"].as_str().unwrap(), "{}", c["name"]);
    }
    let pair = v.as_array().unwrap();
    assert_eq!(pair[0]["cid"], pair[1]["cid"], "the uv differs: the cid doesn't");
    assert_ne!(pair[0]["rid"], pair[1]["rid"], "the rid does");
}

/// CORE-003: the device signature is Ed25519 over `"weft/1 op\n" + cid`; a valid one verifies, and a tampered body or
/// signature is refused before judging and never stored.
#[test]
fn core_003_signature_valid_and_tampered() {
    // RFC 8032 §7.1 test 1: the primitive.
    let sk: [u8; 32] = hex32("9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60");
    let key = SigningKey::from_bytes(&sk);
    let sig = key.sign(b"");
    assert_eq!(
        hex(&sig.to_bytes()),
        "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b"
    );
    let mut s = Space::new();
    let sub = s.kaze.op(&s.hub, "claim.take", "clm_3", json!({"item": "itm_1"}), &[], json!({}));
    let cid = id::cid(&sub).unwrap();
    let mut message = b"weft/1 op\n".to_vec();
    message.extend_from_slice(cid.as_bytes());
    assert_eq!(sub["sig"]["value"], json!(STANDARD.encode(s.kaze.key.sign(&message).to_bytes())), "over the cid");
    let seq = s.hub.hub_seq();
    let mut body = sub.clone();
    body["body"]["item"] = json!("itm_2");
    assert_eq!(s.hub.submit(&body), Err(Refused::BadSig), "the body changed: the cid no longer matches");
    let mut forged = sub.clone();
    forged["sig"]["value"] = json!(STANDARD.encode([7u8; 64]));
    assert_eq!(s.hub.submit(&forged), Err(Refused::BadSig));
    let other = Author::new(KAZE, ANA_LAPTOP, 9);
    let mut wrong_key = sub.clone();
    wrong_key["sig"]["value"] = json!(id::sign(&other.key, &cid));
    assert_eq!(s.hub.submit(&wrong_key), Err(Refused::BadSig), "signed by a key the device doesn't hold");
    assert_eq!(s.hub.hub_seq(), seq, "refused, never stored");
    assert_eq!(s.hub.submit(&sub).unwrap().verdict, Verdict::Accepted);
}

/// CORE-004: uv proofs in both formats, `se-p256` and `webauthn`, each bound to one cid; the same proof on another
/// cid is refused.
#[test]
fn core_004_uv_proofs_in_both_formats_bind_one_cid() {
    let mut s = Space::new();
    for (who, grant) in [("ana", "grt_se"), ("mia", "grt_wa")] {
        let author = if who == "ana" { &mut s.ana } else { &mut s.mia };
        let sub = author.op(&s.hub, "grant.activate", grant, json!({"budget": 1}), &[], json!({}));
        assert_eq!(s.hub.submit(&sub).unwrap().verdict, Verdict::Accepted, "{who}: a fresh proof over this cid");
        let mut reused = author.draft(&s.hub, "grant.activate", &format!("{grant}_2"), json!({"budget": 1}), &[], json!({}));
        reused["uv"] = sub["uv"].clone();
        let reused = id::seal(reused, &author.key, "dk").unwrap();
        assert_eq!(s.hub.submit(&reused).unwrap().verdict, rejected(Reject::UvRequired), "{who}: reused on another cid");
        let mut stripped = author.draft(&s.hub, "grant.activate", &format!("{grant}_3"), json!({"budget": 1}), &[], json!({}));
        stripped.as_object_mut().unwrap().remove("uv");
        let stripped = id::seal(stripped, &author.key, "dk").unwrap();
        assert_eq!(s.hub.submit(&stripped).unwrap().verdict, rejected(Reject::UvRequired), "{who}: no proof");
    }
    // A proof in the other format than the key's, and the key used from a device it isn't bound to.
    let mut swapped = s.ana.draft(&s.hub, "grant.activate", "grt_x", json!({"budget": 1}), &[], json!({}));
    let cid = id::cid(&swapped).unwrap();
    let Proof::SeP256(k) = s.ana.proof.clone() else { panic!() };
    swapped["uv"] = webauthn_proof(&k, "uk_ana_phone", &id::uv_challenge(&cid));
    let swapped = id::seal(swapped, &s.ana.key, "dk").unwrap();
    assert_eq!(s.hub.submit(&swapped).unwrap().verdict, rejected(Reject::UvRequired), "format mismatch");
    let mut laptop = Author::new(ANA, ANA_LAPTOP, 2);
    (laptop.uv_id, laptop.proof) = ("uk_ana_phone", Proof::SeP256(k));
    laptop.seq = 100;
    let st = laptop.send(&mut s.hub, "grant.activate", "grt_y", json!({"budget": 1}), &[]);
    assert_eq!(st.verdict, rejected(Reject::UvRequired), "the phone's key from the laptop");
}

/// CORE-005: three devices syncing from one hub, at different times and one through a snapshot, reach identical
/// caches, equal to what the hub serves the reader now.
#[test]
fn core_005_three_devices_reach_identical_caches() {
    let mut s = Space::new();
    let mut every = Cache::new(ANA);
    let mut half = Cache::new(ANA);
    let mut late = Cache::new(ANA);
    for n in 0..6 {
        s.open_ask(&format!("ask_5_{n}"), json!({}));
        let c = format!("clm_5_{n}");
        s.kaze.send(&mut s.hub, "claim.take", &c, json!({"item": "itm_5"}), &[]);
        if n % 2 == 0 {
            s.vet(&format!("ask_5_{n}"));
            let h = s.head(&c);
            s.kaze.send(&mut s.hub, "claim.release", &c, json!({}), &[(&c, &h)]);
        }
        every.sync(&s.hub);
        if n == 2 {
            half.sync(&s.hub);
        }
    }
    s.hub.retain_from(s.hub.hub_seq() - 2);
    half.sync(&s.hub);
    late.sync(&s.hub);
    assert_eq!(every.objects.len(), 12);
    for c in [&half, &late] {
        assert_eq!((&c.heads, &c.objects, c.through_seq), (&every.heads, &every.objects, every.through_seq));
    }
    let ids: Vec<&str> = every.objects.keys().map(String::as_str).collect();
    let (served, missing) = s.hub.want(ANA, &ids);
    assert!(missing.is_empty());
    for (o, (head, state)) in served {
        assert_eq!((&every.heads[&o], &every.objects[&o]), (&head, &state), "{o}");
    }
}

/// CORE-006: a rejected op never changes state, and it is visible to its author (the person behind the address)
/// and to nobody else.
#[test]
fn core_006_rejected_ops_change_nothing_and_their_author_sees_them() {
    let mut s = Space::new();
    s.open_ask("ask_6", json!({}));
    let (before, seq) = (s.hub.world().objs.clone(), s.hub.hub_seq());
    let h = s.head("ask_6");
    let bad = s.mia.send(&mut s.hub, "ask.withdraw", "ask_6", json!({}), &[("ask_6", &h)]);
    assert_eq!(bad.verdict, rejected(Reject::NotAuthorised));
    assert_eq!(s.hub.world().objs, before, "no object changed");
    assert_eq!(s.head("ask_6"), h, "no head moved");
    let mut mia = Cache::new(MIA);
    mia.sync(&s.hub);
    let id = s.hub.record(bad.hub_seq).unwrap().submission["id"].as_str().unwrap().to_string();
    assert_eq!(mia.rejected.get(&id), Some(&json!("not_authorised")), "its author is shown the rejection");
    let mut ana = Cache::new(ANA);
    ana.sync(&s.hub);
    assert!(ana.rejected.is_empty(), "nobody else is");
    assert_eq!(s.hub.hub_seq(), seq + 1, "stored with its verdict");
}

/// CORE-007: an op whose `expect_head` no longer matches is a `conflict` naming the winner; a multi-object op with
/// one stale head changes nothing.
#[test]
fn core_007_stale_heads_are_conflicts_and_change_nothing() {
    let mut s = Space::new();
    s.open_ask("ask_7", json!({}));
    let h0 = s.head("ask_7");
    let vet = s.vet("ask_7");
    let stale = s.kaze.send(&mut s.hub, "ask.reword", "ask_7", json!({}), &[("ask_7", &h0)]);
    assert_eq!(stale.verdict, Verdict::Conflict { winner: vet.rid.clone() });
    assert_eq!(s.ask("ask_7").revision, 1);
    for c in ["clm_7a", "clm_7b"] {
        s.kaze.send(&mut s.hub, "claim.take", c, json!({"item": "itm_7"}), &[]);
    }
    s.kaze.send(&mut s.hub, "msg.send", "msg_7", json!({"to": MIA, "claims": ["clm_7a", "clm_7b"]}), &[]);
    let (m, a, b) = (s.head("msg_7"), s.head("clm_7a"), s.head("clm_7b"));
    s.kaze.send(&mut s.hub, "claim.renew", "clm_7b", json!({}), &[("clm_7b", &b)]);
    let before = s.hub.world().objs.clone();
    let st = s.mia.send(&mut s.hub, "msg.accept", "msg_7", json!({}), &[("msg_7", &m), ("clm_7a", &a), ("clm_7b", &b)]);
    assert!(matches!(st.verdict, Verdict::Conflict { .. }));
    assert_eq!(s.hub.world().objs, before, "neither claim moved, the message isn't accepted");
}

/// CORE-008: the device detects gaps and forks in the hub's log of its own ops from its hash chain; a device restored
/// from a backup re-enrolls with a new key and a fresh chain, which is not a fork.
#[test]
fn core_008_device_hash_chain_gaps_and_a_restored_device() {
    let mut s = Space::new();
    for n in 0..4 {
        s.kaze.send(&mut s.hub, "claim.take", &format!("clm_8_{n}"), json!({"item": "itm_8"}), &[]);
    }
    let log: Vec<Value> = s.hub.records().iter().map(|r| r.submission.clone()).collect();
    assert_eq!(chain::check(&log, ANA_LAPTOP), Ok(4));
    let mut gap = log.clone();
    gap.retain(|sub| !(sub["author"]["device"] == ANA_LAPTOP && sub["author_seq"] == 2));
    assert_eq!(chain::check(&gap, ANA_LAPTOP), Err(ChainError::Gap { after: 1, next: 3 }));
    let mut tail_cut = log.clone();
    tail_cut.retain(|sub| !(sub["author"]["device"] == ANA_LAPTOP && sub["author_seq"] == 1));
    assert_eq!(chain::check(&tail_cut, ANA_LAPTOP), Err(ChainError::Gap { after: 0, next: 2 }));
    // A second op at position 2 (the device's state rolled back and reused the number).
    let mut forked_author = Author::new(KAZE, ANA_LAPTOP, 2);
    forked_author.seq = 1;
    forked_author.prev = log.iter().find(|x| x["author"]["device"] == ANA_LAPTOP).map(|x| id::cid(x).unwrap());
    let fork = forked_author.op(&s.hub, "claim.take", "clm_8_fork", json!({"item": "itm_8"}), &[], json!({}));
    let mut forked = log.clone();
    forked.push(fork);
    assert_eq!(chain::check(&forked, ANA_LAPTOP), Err(ChainError::Fork { author_seq: 2 }));
    // Restored from a backup: a new device id and key, its chain starts at 1 and stands alone.
    let mut restored = Author::new(KAZE, RESTORED, 12);
    s.hub.enroll(RESTORED, "ana", restored.key.verifying_key());
    for n in 0..2 {
        let st = restored.send(&mut s.hub, "claim.take", &format!("clm_8r_{n}"), json!({"item": "itm_8"}), &[]);
        assert_eq!(st.verdict, Verdict::Accepted);
    }
    let log: Vec<Value> = s.hub.records().iter().map(|r| r.submission.clone()).collect();
    assert_eq!((chain::check(&log, ANA_LAPTOP), chain::check(&log, RESTORED)), (Ok(4), Ok(2)), "two chains, no fork");
}

/// CORE-009: the ref grammar round-trips; pinned (`#rid`, or a fact's `@version`) versus unpinned; malformed refs.
#[test]
fn core_009_ref_grammar() {
    let rid = id::hash_id(b"op");
    for (text, pinned) in [
        ("weft:work/itm_01JF0A", false),
        ("weft:fact/ci:github/acme/api/9f3c2e1/test@3", true),
        (&format!("weft:ask/ask_01JFB3#{rid}") as &str, true),
        (&format!("weft:fact/pr:github/acme/api/412/head@12#{rid}?field=value") as &str, true),
        ("weft:message/msg_1?part=summary", false),
    ] {
        let r = Ref::parse(text).unwrap_or_else(|e| panic!("{text}: {e:?}"));
        assert_eq!(r.to_string(), text, "round trip");
        assert_eq!(r.pinned(), pinned, "{text}");
    }
    let r = Ref::parse("weft:fact/ci:github/acme/api@3").unwrap();
    assert_eq!((r.ty.as_str(), r.id.as_str(), r.version), ("fact", "ci:github/acme/api", Some(3)));
    for (bad, e) in [
        ("work/itm_1", RefError::Scheme),
        ("weft:Work/itm_1", RefError::Type),
        ("weft:work", RefError::Type),
        ("weft:work/", RefError::Id),
        ("weft:ask/ask_1@3", RefError::Version),
        ("weft:fact/k@03", RefError::Version),
        ("weft:fact/k@", RefError::Version),
        ("weft:ask/ask_1#sha256-short", RefError::Rid),
    ] {
        assert_eq!(Ref::parse(bad), Err(e), "{bad}");
    }
    let cid_ref = format!("weft:ask/ask_1#{}", "c".repeat(10));
    assert!(Ref::parse(&cid_ref).is_err(), "only a rid pins");
}

/// CORE-010: fetch-missing with partial availability: readable objects come back with head and state; an unknown one
/// and one the reader may not read are both just missing.
#[test]
fn core_010_fetch_missing_with_partial_availability() {
    let mut s = Space::new();
    s.ana.send(&mut s.hub, "scope.create", "scp_10", json!({"objects": ["clm_private"]}), &[]);
    s.kaze.send(&mut s.hub, "claim.take", "clm_public", json!({"item": "itm_10"}), &[]);
    s.kaze.send(&mut s.hub, "claim.take", "clm_private", json!({"item": "itm_10"}), &[]);
    let (found, missing) = s.hub.want(MIA, &["clm_public", "clm_private", "clm_nowhere"]);
    assert_eq!(found.keys().collect::<Vec<_>>(), ["clm_public"]);
    assert_eq!(found["clm_public"].0, s.head("clm_public"));
    assert_eq!(found["clm_public"].1["holder"], json!(KAZE));
    assert_eq!(missing, ["clm_private", "clm_nowhere"], "unreadable and unknown look the same");
    let h = s.head("scp_10");
    s.ana.send(&mut s.hub, "scope.add", "scp_10", json!({"principal": MIA}), &[("scp_10", &h)]);
    assert!(s.hub.want(MIA, &["clm_private"]).1.is_empty(), "readable once granted");
}

/// CORE-011: a diff since a cursor returns only what changed after it, each object once at its latest state, honours
/// the byte budget with `more`, and is a snapshot when the cursor is older than retention.
#[test]
fn core_011_diffs_since_a_cursor() {
    let mut s = Space::new();
    s.kaze.send(&mut s.hub, "claim.take", "clm_old", json!({"item": "itm_11"}), &[]);
    let cursor = s.hub.hub_seq();
    for n in 0..5 {
        s.kaze.send(&mut s.hub, "claim.take", &format!("clm_11_{n}"), json!({"item": "itm_11"}), &[]);
    }
    let h = s.head("clm_11_0");
    s.kaze.send(&mut s.hub, "claim.release", "clm_11_0", json!({}), &[("clm_11_0", &h)]);
    let full = s.hub.diff(ANA, cursor, usize::MAX);
    assert!(!full.more && !full.snapshot);
    assert_eq!(full.changes.len(), 5, "only what changed after the cursor, each once");
    assert!(!full.changes.contains_key("clm_old"));
    assert_eq!(full.changes["clm_11_0"].as_ref().unwrap()["released"], json!(true), "its latest state");
    assert_eq!(full.through_seq, s.hub.hub_seq());
    // A small budget: pages, each within it (at least one frame each), that add up to the full diff.
    let mut at = cursor;
    let mut pages = 0;
    let mut merged = std::collections::BTreeMap::new();
    loop {
        let page = s.hub.diff(ANA, at, 120);
        pages += 1;
        merged.extend(page.changes.clone());
        at = page.through_seq;
        if !page.more {
            break;
        }
        assert!(pages < 20);
    }
    assert!(pages > 2, "the budget split it");
    assert_eq!((merged, at), (full.changes.clone(), full.through_seq));
    s.hub.retain_from(cursor + 3);
    let snap = s.hub.diff(ANA, cursor, 50);
    assert!(snap.snapshot, "the cursor is older than retention");
    assert!(snap.changes.contains_key("clm_old"), "a snapshot is everything readable");
    assert!(s.hub.diff(ANA, cursor + 2, usize::MAX).snapshot == false, "a cursor at the horizon is served op by op");
}

/// CORE-012: a second submission with a recorded `id` and a different `rid` is `duplicate_id_conflict`; an identical
/// resend returns the original verdict and position, whether it was accepted, a conflict or a rejection.
#[test]
fn core_012_one_submission_per_op_id() {
    let mut s = Space::new();
    let open = s.kaze.op(&s.hub, "ask.open", "ask_12", json!({"addressee": ANA, "options": []}), &[], json!({}));
    let accepted = s.hub.submit(&open).unwrap();
    let h0 = s.head("ask_12");
    s.vet("ask_12");
    let stale = s.kaze.op(&s.hub, "ask.reword", "ask_12", json!({}), &[("ask_12", &h0)], json!({}));
    let conflict = s.hub.submit(&stale).unwrap();
    let bad = s.mia.op(&s.hub, "ask.withdraw", "ask_12", json!({}), &[("ask_12", &s.head("ask_12"))], json!({}));
    let refused = s.hub.submit(&bad).unwrap();
    assert!(matches!(conflict.verdict, Verdict::Conflict { .. }) && !refused.verdict.is_accepted());
    let seq = s.hub.hub_seq();
    for (sub, stamp) in [(&open, &accepted), (&stale, &conflict), (&bad, &refused)] {
        assert_eq!(&s.hub.submit(sub).unwrap(), stamp);
    }
    assert_eq!(s.hub.hub_seq(), seq, "resends add nothing");
    let mut other = open.clone();
    other["body"]["addressee"] = json!(MIA);
    let other = id::seal(other, &s.kaze.key, "dk").unwrap();
    assert_eq!(s.hub.submit(&other).unwrap().verdict, rejected(Reject::DuplicateIdConflict));
    assert_eq!(s.hub.by_id(open["id"].as_str().unwrap()).unwrap().stamp, accepted, "the first stays recorded");
}

/// CORE-013: an op from a device revoked before it arrives is rejected whatever its `hlc` or `at`.
#[test]
fn core_013_a_revoked_devices_op_is_rejected_whatever_its_clock() {
    let mut s = Space::new();
    let early = s.ana_laptop.op(&s.hub, "claim.take", "clm_13", json!({"item": "itm_1"}), &[], json!({}));
    let mut backdated = s.ana_laptop.draft(&s.hub, "claim.take", "clm_13b", json!({"item": "itm_1"}), &[], json!({}));
    backdated["at"] = json!("2020-01-01T00:00:00.000Z");
    backdated["hlc"] = json!("2020-01-01T00:00:00.000Z.000000");
    let backdated = s.ana_laptop.seal(backdated);
    s.tick(1000);
    let revoke = s.ana.send(&mut s.hub, "device.revoke", ANA_LAPTOP, json!({"device": ANA_LAPTOP}), &[]);
    assert_eq!(revoke.verdict, Verdict::Accepted);
    for sub in [&early, &backdated] {
        assert_eq!(s.hub.submit(sub).unwrap().verdict, rejected(Reject::NotAuthorised));
    }
    assert!(s.hub.obj("clm_13").is_none() && s.hub.obj("clm_13b").is_none());
}

/// CORE-014: the phone-offline case: the late answer is a `conflict` naming the default; the default's effect is
/// neither repeated nor undone; answering again supersedes.
#[test]
fn core_014_the_late_answer_after_a_default() {
    let mut s = Space::new();
    s.open_ask("ask_14", json!({"default": "wait", "deadline": format_ts(t0() + 60_000)}));
    s.vet("ask_14");
    let seen = s.head("ask_14");
    let offline = s.ana.op(&s.hub, "ask.answer", "ask_14", json!({"option": "ship"}), &[("ask_14", &seen)], json!({}));
    s.tick(60_000);
    let ran = s.hub.run_timers();
    assert_eq!(ran.len(), 1);
    let late = s.hub.submit(&offline).unwrap();
    assert_eq!(late.verdict, Verdict::Conflict { winner: ran[0].rid.clone() });
    assert!(s.hub.run_timers().is_empty(), "the default doesn't run again");
    let ask = s.ask("ask_14");
    assert_eq!((ask.state, ask.answer.as_deref(), ask.by_default), (AskState::Defaulted, Some("wait"), true));
    let h = s.head("ask_14");
    let again = s.ana.send(&mut s.hub, "ask.supersede", "ask_14", json!({"option": "ship"}), &[("ask_14", &h)]);
    assert_eq!(again.verdict, Verdict::Accepted);
    let ask = s.ask("ask_14");
    assert_eq!((ask.state, ask.answer.as_deref()), (AskState::Superseded, Some("ship")));
    assert!(ask.by_default, "the default that ran is still recorded as having run");
}

/// CORE-015: an op type or field outside the pinned fold version is rejected; a device whose binary doesn't know the
/// pinned version shows ops as opaque and can't push until it updates.
#[test]
fn core_015_the_pinned_fold_version() {
    let mut s = Space::new();
    let unknown = s.kaze.send(&mut s.hub, "ask.reopen", "ask_15", json!({}), &[]);
    assert_eq!(unknown.verdict, rejected(Reject::NotInFoldVersion));
    let field = s.kaze.op(&s.hub, "claim.take", "clm_15", json!({"item": "i"}), &[], json!({"priority": 1}));
    assert_eq!(s.hub.submit(&field).unwrap().verdict, rejected(Reject::NotInFoldVersion));
    let pending = s.kaze.send(&mut s.hub, "ruling.propose", "rul_15", json!({}), &[]);
    assert_eq!(pending.verdict, rejected(Reject::NotInFoldVersion), "this hub's fold doesn't judge it yet");
    let h = s.head("policy");
    let raise = s.ana.send(&mut s.hub, "policy.set", "policy", json!({"fold_version": 2}), &[("policy", &h)]);
    assert_eq!(raise.verdict, rejected(Reject::invariant("fold_version")), "a version this implementation lacks");
    s.kaze.send(&mut s.hub, "claim.take", "clm_15b", json!({"item": "i"}), &[]);
    let mut old = Cache::knowing(KAZE, 0);
    old.sync(&s.hub);
    assert!(old.update_needed, "update needed");
    assert!(old.objects.is_empty() && old.opaque.iter().any(|(_, op)| op == "claim.take"), "shown by type name");
    let queued = s.kaze.op(&s.hub, "claim.take", "clm_15c", json!({"item": "i"}), &[], json!({}));
    old.queue(queued);
    let seq = s.hub.hub_seq();
    old.flush(&mut s.hub);
    assert_eq!((s.hub.hub_seq(), old.outbox.len()), (seq, 1), "nothing pushed; the outbox waits");
}

/// CORE-016: side effects run only on committed ops: a rejected fire plans nothing; while the commit ledger is out
/// the hub is closed (nothing judged, no timers); once committed the effect exists exactly once.
#[test]
fn core_016_side_effects_only_on_committed_ops() {
    let mut s = Space::new();
    let deadline = format_ts(t0() + 3_600_000);
    s.kaze.send(&mut s.hub, "wait.arm", "wt_16", json!({"bound_to": "weft:work/itm_16", "deadline": deadline}), &[]);
    let h = s.head("wt_16");
    let wrong_epoch = s.kaze.send(&mut s.hub, "wait.fire", "wt_16", json!({"epoch": 7, "actions": ["merge"]}), &[("wt_16", &h)]);
    assert_eq!(wrong_epoch.verdict, rejected(Reject::NotAuthorised));
    assert!(s.hub.effects().is_empty());
    s.open_ask("ask_16", json!({"default": "wait", "deadline": format_ts(t0() + 1000)}));
    s.vet("ask_16");
    s.tick(2000);
    s.hub.ledger_up = false;
    let fire = s.kaze.op(&s.hub, "wait.fire", "wt_16", json!({"epoch": 1, "actions": ["merge"]}), &[("wt_16", &h)], json!({}));
    let seq = s.hub.hub_seq();
    assert_eq!(s.hub.submit(&fire), Err(Refused::HubClosed));
    assert_eq!(s.hub.due().len(), 1, "the default is due");
    assert!(s.hub.run_timers().is_empty(), "no timers while closed");
    assert_eq!((s.hub.hub_seq(), s.hub.effects().len()), (seq, 0));
    s.hub.ledger_up = true;
    let mut cache = Cache::new(KAZE);
    cache.queue(fire.clone());
    cache.flush(&mut s.hub);
    let fire_id = fire["id"].as_str().unwrap();
    assert_eq!(cache.verdicts[fire_id].verdict, Verdict::Accepted);
    assert_eq!(s.hub.submit(&fire).unwrap(), cache.verdicts[fire_id], "a retry is the same record");
    assert_eq!(s.hub.effects(), vec![(cache.verdicts[fire_id].hub_seq, json!(["merge"]))], "once");
    assert_eq!(s.hub.run_timers().len(), 1, "the held-back default runs once the hub is open");
}

/// CORE-017: the hub re-runs the gating checks at acceptance: a fact that went stale or was retracted between
/// drafting and arrival fails A8 (`stale_fact`); a vetting of an earlier revision fails A14.
#[test]
fn core_017_gating_checks_run_again_at_acceptance() {
    let mut s = Space::new();
    let key = "ci:github/acme/api/9f3c2e1";
    let f = s.vetter.send(&mut s.hub, "fact.assert", key, json!({"version": 1, "valid_for_ms": 60_000}), &[]);
    assert_eq!(f.verdict, Verdict::Accepted);
    let facts = json!({"facts": [format!("weft:fact/{key}@1")]});
    let fresh = s.kaze.op(&s.hub, "ask.open", "ask_17a", json!({"addressee": ANA, "options": [], "facts": facts["facts"]}), &[], json!({}));
    s.tick(60_000);
    assert_eq!(s.hub.submit(&fresh).unwrap().verdict, rejected(Reject::StaleFact), "stale by arrival");
    let h = s.head(key);
    s.vetter.send(&mut s.hub, "fact.assert", key, json!({"version": 1, "valid_for_ms": 60_000}), &[(key, &h)]);
    let drafted = s.kaze.op(&s.hub, "ask.open", "ask_17b", json!({"addressee": ANA, "options": [], "facts": facts["facts"]}), &[], json!({}));
    let h = s.head(key);
    s.vetter.send(&mut s.hub, "fact.retract", key, json!({}), &[(key, &h)]);
    assert_eq!(s.hub.submit(&drafted).unwrap().verdict, rejected(Reject::StaleFact), "retracted by arrival");
    s.open_ask("ask_17c", json!({}));
    let h = s.head("ask_17c");
    s.kaze.send(&mut s.hub, "ask.reword", "ask_17c", json!({}), &[("ask_17c", &h)]);
    let h = s.head("ask_17c");
    let old = s.vetter.send(&mut s.hub, "ask.vet", "ask_17c", json!({"revision": 1}), &[("ask_17c", &h)]);
    assert_eq!(old.verdict, rejected(Reject::invariant("vet_revision")));
    assert!(!loom::weft::fold::deliverable(s.hub.world(), &s.ask("ask_17c"), s.hub.hub_at()));
}

/// CORE-018: every time comparison uses `hub_at`: a hub clock stepping back doesn't make `hub_at` go back, and an
/// author's `at` decides nothing.
#[test]
fn core_018_hub_at_is_the_only_clock() {
    let mut s = Space::new();
    let deadline = t0() + 60_000;
    s.open_ask("ask_18", json!({"default": "wait", "deadline": format_ts(deadline)}));
    s.vet("ask_18");
    assert!(s.hub.run_timers().is_empty(), "not due at hub_at");
    s.hub.clock = deadline + 5_000;
    s.kaze.send(&mut s.hub, "claim.take", "clm_18", json!({"item": "i"}), &[]);
    let after_step = s.hub.hub_at();
    s.hub.clock = t0() - 3_600_000;
    let mut last = after_step;
    for n in 0..3 {
        let st = s.kaze.send(&mut s.hub, "claim.take", &format!("clm_18_{n}"), json!({"item": "i"}), &[]);
        assert!(st.hub_at > last, "strictly increasing after the clock stepped back");
        last = st.hub_at;
    }
    let ran = s.hub.run_timers();
    assert_eq!(ran.len(), 1, "due by hub_at, though the system clock is an hour before the deadline");
    assert_eq!(s.ask("ask_18").state, AskState::Defaulted);
    // A device claiming a late `at` doesn't make another ask's default due.
    let mut s = Space::new();
    s.open_ask("ask_18b", json!({"default": "wait", "deadline": format_ts(deadline)}));
    s.vet("ask_18b");
    let mut future = s.kaze.draft(&s.hub, "claim.take", "clm_18f", json!({"item": "i"}), &[], json!({}));
    future["at"] = json!(format_ts(deadline + 86_400_000));
    let future = s.kaze.seal(future);
    s.hub.submit(&future).unwrap();
    assert!(s.hub.due().is_empty());
}

/// CORE-019: after an outage the writer commits `recovery.window_open`; work timers that fell due are held and run at
/// `recovery.window_close` in due order, judged against the state then (an answer that arrived inside the window
/// wins); security expiries (grant, approval, execution cutoff) fire on time; `hub_at` strictly increases across the
/// restart.
#[test]
fn core_019_the_reconnect_window() {
    let mut s = Space::new();
    s.open_ask("ask_19a", json!({"default": "wait", "deadline": format_ts(t0() + 60_000)}));
    s.open_ask("ask_19b", json!({"default": "wait", "deadline": format_ts(t0() + 120_000)}));
    s.vet("ask_19a");
    s.vet("ask_19b");
    let g = s.ana.send(&mut s.hub, "grant.activate", "grt_19", json!({"budget": 2, "expires_at": format_ts(t0() + 90_000)}), &[]);
    assert_eq!(g.verdict, Verdict::Accepted);
    let seen = s.head("ask_19a");
    let answer = s.ana.op(&s.hub, "ask.answer", "ask_19a", json!({"option": "ship"}), &[("ask_19a", &seen)], json!({}));
    let before = s.hub.hub_at();
    // Down across both deadlines and the grant's expiry; up with the system clock behind the last hub_at.
    let open = s.hub.restart(before - 10_000, 15 * 60_000);
    assert!(open.hub_at > before, "hub_at strictly increases across the restart");
    s.hub.clock = t0() + 200_000;
    let ran = s.hub.run_timers();
    let ops: Vec<String> =
        ran.iter().map(|st| s.hub.record(st.hub_seq).unwrap().submission["op"].as_str().unwrap().to_string()).collect();
    assert_eq!(ops, ["grant.expire"], "only the security expiry ran; both defaults are held");
    assert_eq!(s.hub.submit(&answer).unwrap().verdict, Verdict::Accepted, "the queued answer is judged first");
    let early = s.hub.close_window();
    assert_eq!(early.len(), 1, "too early: nothing held runs");
    assert_eq!(early[0].verdict, rejected(Reject::IllegalTransition), "the window hasn't run its length");
    s.hub.clock = s.hub.hub_at() + 15 * 60_000;
    let closed = s.hub.close_window();
    let ops: Vec<(String, String)> = closed
        .iter()
        .map(|st| {
            let sub = &s.hub.record(st.hub_seq).unwrap().submission;
            (sub["op"].as_str().unwrap().to_string(), sub["obj"].as_str().unwrap().to_string())
        })
        .collect();
    assert_eq!(ops, [("recovery.window_close".into(), "window".into()), ("ask.default".into(), "ask_19b".into())]);
    assert_eq!(s.ask("ask_19a").state, AskState::Confirmed, "the answer beat its default");
    assert_eq!(s.ask("ask_19b").state, AskState::Defaulted, "held, then run; its deadline wasn't extended");
}

/// CORE-020: a uv proof over one approval intent can't be used for another approval id, requester, expiry or
/// device; the challenge encoding is one for every format.
#[test]
fn core_020_approval_uv_binds_the_whole_intent() {
    let mut s = Space::new();
    s.ana.send(&mut s.hub, "grant.activate", "grt_20", json!({"budget": 3}), &[]);
    let digest = id::action_digest(&json!({"verb": "dns.apply", "resource": "dns:example.org/zone"})).unwrap();
    let intent = |apr: &str, requester: &str, expires: i64, device: &str| {
        json!({"approval_id": apr, "ask": "ask_01KCTD0TESTVECT0R000000002", "channel_device": device,
               "digest": digest, "expires_at": format_ts(expires), "requester": requester, "space": SPACE})
    };
    let apr1 = "apr_01KCTD0TESTVECT0R000000001";
    let base = intent(apr1, KAZE, t0() + 86_400_000, ANA_PHONE);
    let challenge = id::approve_challenge(&base).unwrap();
    let Proof::SeP256(se) = s.ana.proof.clone() else { panic!() };
    let proof = se_proof(&se, "uk_ana_phone", &challenge);
    // The verifier side: the proof verifies over its own intent only.
    let enrolled = Enrolled::SeP256 { key: *se.verifying_key() };
    assert_eq!(uv::verify(&enrolled, &challenge, &proof), Ok(()));
    let variants = [
        intent("apr_01KCTD0TESTVECT0R000000009", KAZE, t0() + 86_400_000, ANA_PHONE),
        intent(apr1, "session:ana/Other#01", t0() + 86_400_000, ANA_PHONE),
        intent(apr1, KAZE, t0() + 86_400_001, ANA_PHONE),
        intent(apr1, KAZE, t0() + 86_400_000, MIA_PHONE),
    ];
    for v in &variants {
        let c = id::approve_challenge(v).unwrap();
        assert_ne!(c, challenge);
        assert!(uv::verify(&enrolled, &c, &proof).is_err(), "{v}");
    }
    // The hub side: the same proof carried in an approval for another id is refused.
    let mut carried = s.ana.draft(&s.hub, "approval.give", "apr_01KCTD0TESTVECT0R000000009",
        json!({"grant": "grt_20", "intent": variants[0]}), &[], json!({}));
    carried["uv"] = proof.clone();
    let carried = id::seal(carried, &s.ana.key, "dk").unwrap();
    assert_eq!(s.hub.submit(&carried).unwrap().verdict, rejected(Reject::UvRequired));
    // An intent naming another approval than the op's object, and one whose channel device isn't the signer.
    let wrong_obj = s.ana.send(&mut s.hub, "approval.give", "apr_01KCTD0TESTVECT0R00000000A", json!({"grant": "grt_20", "intent": base}), &[]);
    assert_eq!(wrong_obj.verdict, rejected(Reject::invariant("intent")));
    let other_device = intent("apr_01KCTD0TESTVECT0R00000000B", KAZE, t0() + 86_400_000, MIA_PHONE);
    let st = s.ana.send(&mut s.hub, "approval.give", "apr_01KCTD0TESTVECT0R00000000B", json!({"grant": "grt_20", "intent": other_device}), &[]);
    assert_eq!(st.verdict, rejected(Reject::invariant("channel_device")));
    let ok = s.ana.send(&mut s.hub, "approval.give", apr1, json!({"grant": "grt_20", "intent": base}), &[]);
    assert_eq!(ok.verdict, Verdict::Accepted);
    // One challenge encoding for both formats: a webauthn assertion over the same 32 bytes verifies too.
    let Proof::Webauthn(wa) = s.mia.proof.clone() else { panic!() };
    let credential = uv::webauthn::EnrolledCredential { rp_id: RP.into(), origin: ORIGIN.into(), key: *wa.verifying_key() };
    let w = webauthn_proof(&wa, "uk_mia_phone", &challenge);
    assert_eq!(uv::verify(&Enrolled::Webauthn(credential.clone()), &challenge, &w), Ok(()));
    let c = id::approve_challenge(&variants[2]).unwrap();
    assert!(uv::verify(&Enrolled::Webauthn(credential), &c, &w).is_err());
    // The challenge vectors in the single encoding.
    let v = vectors("uv.json");
    for case in v.as_array().unwrap() {
        let got = match case["kind"].as_str().unwrap() {
            "op" => id::uv_challenge(case["cid"].as_str().unwrap()),
            _ => id::approve_challenge(&case["intent"]).unwrap(),
        };
        assert_eq!(hex(&got), case["challenge"].as_str().unwrap(), "{}", case["name"]);
    }
}

/// CORE-021: a multi-object op that changes an object it didn't list is `missing_head`; one stale head changes
/// nothing.
#[test]
fn core_021_every_changed_object_is_listed() {
    let mut s = Space::new();
    for c in ["clm_21a", "clm_21b"] {
        s.kaze.send(&mut s.hub, "claim.take", c, json!({"item": "itm_21"}), &[]);
    }
    s.kaze.send(&mut s.hub, "msg.send", "msg_21", json!({"to": MIA, "claims": ["clm_21a", "clm_21b"]}), &[]);
    let (m, a, b) = (s.head("msg_21"), s.head("clm_21a"), s.head("clm_21b"));
    let unlisted = s.mia.send(&mut s.hub, "msg.accept", "msg_21", json!({}), &[("msg_21", &m), ("clm_21a", &a)]);
    assert_eq!(unlisted.verdict, rejected(Reject::MissingHead));
    assert_eq!((s.claim_holder("clm_21a"), s.claim_holder("clm_21b")), (KAZE.into(), KAZE.into()));
    let stale = s.mia.send(&mut s.hub, "msg.accept", "msg_21", json!({}), &[("msg_21", &m), ("clm_21a", &a), ("clm_21b", &m)]);
    assert_eq!(stale.verdict, Verdict::Conflict { winner: b.clone() });
    assert_eq!((s.claim_holder("clm_21a"), s.claim_holder("clm_21b")), (KAZE.into(), KAZE.into()));
}

/// CORE-022: a dependent offline op whose prerequisite lost is `prerequisite_lost`; resubmitting it is a new op
/// (a new id) against the current heads, judged on its own.
#[test]
fn core_022_a_lost_prerequisite_and_its_resubmission() {
    let mut s = Space::new();
    s.open_ask("ask_22", json!({}));
    let seen = s.head("ask_22");
    let first = s.kaze.op(&s.hub, "ask.reword", "ask_22", json!({}), &[("ask_22", &seen)], json!({}));
    let dep = id::cid(&first).unwrap();
    let second = s.kaze.op(&s.hub, "ask.withdraw", "ask_22", json!({}), &[("ask_22", &seen)], json!({"deps": [dep]}));
    s.vet("ask_22");
    assert!(matches!(s.hub.submit(&first).unwrap().verdict, Verdict::Conflict { .. }));
    assert_eq!(s.hub.submit(&second).unwrap().verdict, rejected(Reject::PrerequisiteLost));
    assert_eq!(s.ask("ask_22").state, AskState::Open, "never applied");
    let h = s.head("ask_22");
    let again = s.kaze.send(&mut s.hub, "ask.withdraw", "ask_22", json!({}), &[("ask_22", &h)]);
    assert_ne!(s.hub.record(again.hub_seq).unwrap().submission["id"], second["id"], "a new op id");
    assert_eq!(again.verdict, Verdict::Accepted);
    assert_eq!(s.ask("ask_22").state, AskState::Withdrawn);
}

/// CORE-023: the delivery watermark: filtered positions are not re-requested; a scope grant sends a refresh and a
/// removal a `forget`; a conflict whose winner the reader can't see is shown as such; a multi-object op is delivered
/// with only the objects the reader may read.
#[test]
fn core_023_per_reader_delivery() {
    const ZOE: &str = "person:zoe";
    let mut s = Space::new();
    // msg_23 and clm_23p are ana's and zoe's to read; clm_23 is ana's and mia's.
    s.ana.send(&mut s.hub, "scope.create", "scp_23", json!({"objects": ["msg_23", "clm_23p"]}), &[]);
    s.ana.send(&mut s.hub, "scope.create", "scp_23b", json!({"objects": ["clm_23"]}), &[]);
    for (scope, who) in [("scp_23", ANA), ("scp_23", ZOE), ("scp_23b", ANA), ("scp_23b", MIA)] {
        let h = s.head(scope);
        let st = s.ana.send(&mut s.hub, "scope.add", scope, json!({"principal": who}), &[(scope, &h)]);
        assert_eq!(st.verdict, Verdict::Accepted);
    }
    let mut mia = Cache::new(MIA);
    mia.sync(&s.hub);
    for c in ["clm_23", "clm_23p"] {
        s.kaze.send(&mut s.hub, "claim.take", c, json!({"item": "itm_23"}), &[]);
    }
    s.kaze.send(&mut s.hub, "msg.send", "msg_23", json!({"to": ANA, "claims": ["clm_23", "clm_23p"]}), &[]);
    let (m, c, p) = (s.head("msg_23"), s.head("clm_23"), s.head("clm_23p"));
    let accept = s.ana.send(&mut s.hub, "msg.accept", "msg_23", json!({}), &[("msg_23", &m), ("clm_23", &c), ("clm_23p", &p)]);
    assert_eq!(accept.verdict, Verdict::Accepted);
    let record = |reader: &str| {
        s.hub.deliver(reader, 0).frames.into_iter().find_map(|f| match f {
            Frame::Record { rid, submission, moved, objects, .. } if rid == accept.rid => Some((submission, moved, objects)),
            _ => None,
        })
    };
    // Mia reads clm_23 only: the handoff reaches her reduced to that claim.
    let (sub, moved, objects) = record(MIA).expect("the record reaches mia");
    assert_eq!(sub, json!({"weft": "1", "op": "msg.accept", "id": sub["id"], "redacted": true}));
    assert_eq!(moved, vec!["clm_23".to_string()]);
    assert_eq!(objects.keys().collect::<Vec<_>>(), ["clm_23"]);
    assert_eq!(objects["clm_23"]["holder"], json!(ANA));
    // Zoe reads the message but not clm_23: she gets the op without it.
    let (sub, moved, objects) = record(ZOE).expect("the record reaches zoe");
    assert!(sub["expect_head"].get("clm_23").is_none() && sub["expect_head"].get("clm_23p").is_some());
    assert!(!moved.contains(&"clm_23".to_string()) && !objects.contains_key("clm_23"));
    assert!(objects.contains_key("msg_23") && objects.contains_key("clm_23p"));
    // Ana reads everything.
    let (_, moved, _) = record(ANA).unwrap();
    assert_eq!(moved.len(), 3);
    // The watermark: positions mia can't read count as considered; asking again from it brings nothing.
    mia.sync(&s.hub);
    assert_eq!(mia.through_seq, s.hub.hub_seq());
    assert!(s.hub.deliver(MIA, mia.through_seq).frames.is_empty(), "filtered positions are not re-requested");
    // A grant and a removal, in order.
    let h = s.head("scp_23");
    s.ana.send(&mut s.hub, "scope.add", "scp_23", json!({"principal": MIA}), &[("scp_23", &h)]);
    let h = s.head("scp_23");
    s.ana.send(&mut s.hub, "scope.remove", "scp_23", json!({"principal": MIA}), &[("scp_23", &h)]);
    let d = s.hub.deliver(MIA, mia.through_seq);
    let kinds: Vec<&str> = d
        .frames
        .iter()
        .map(|f| match f {
            Frame::ScopeRefresh { .. } => "refresh",
            Frame::Forget { .. } => "forget",
            Frame::Record { .. } => "record",
            Frame::Snapshot { .. } => "snapshot",
        })
        .collect();
    assert_eq!(kinds, ["refresh", "forget"]);
    assert!(matches!(&d.frames[0], Frame::ScopeRefresh { objects, .. } if objects.contains_key("msg_23")));
    mia.apply(&d);
    assert!(!mia.objects.contains_key("msg_23") && mia.objects.contains_key("clm_23"));
    // A conflict whose winner mia can't read.
    s.mia.send(&mut s.hub, "claim.take", "clm_23m", json!({"item": "itm_23"}), &[]);
    let seen = s.head("clm_23m");
    s.ana.send(&mut s.hub, "scope.create", "scp_23m", json!({"objects": ["msg_23m"]}), &[]);
    s.mia.send(&mut s.hub, "msg.send", "msg_23m", json!({"to": ANA, "claims": ["clm_23m"]}), &[]);
    let (m, c) = (s.head("msg_23m"), s.head("clm_23m"));
    let win = s.ana.send(&mut s.hub, "msg.accept", "msg_23m", json!({}), &[("msg_23m", &m), ("clm_23m", &c)]);
    assert_eq!(win.verdict, Verdict::Accepted);
    let lost = s.mia.op(&s.hub, "claim.move", "clm_23m", json!({"to": MIA}), &[("clm_23m", &seen)], json!({}));
    mia.queue(lost.clone());
    mia.flush(&mut s.hub);
    let id = lost["id"].as_str().unwrap();
    assert_eq!(mia.verdicts[id].verdict, Verdict::Conflict { winner: win.rid.clone() }, "the hub knows the winner");
    assert!(mia.lost_unseen(id), "{UNSEEN_WINNER}: {:?}", mia.conflicts);
}

/// A0 (spec §6.4 F1, F3): a fact assert by someone other than the key's authority folds as a claim: accepted, kept
/// apart, no version, no head moved; a claimed fact satisfies nothing; only the authority versions and retracts.
#[test]
fn fact_asserts_by_others_fold_as_claims() {
    let mut s = Space::new();
    let key = "ci:github/acme/api/1a2b3c4";
    let claim = s.kaze.send(&mut s.hub, "fact.assert", key, json!({"version": 9, "value": {"conclusion": "success"}}), &[]);
    assert_eq!(claim.verdict, Verdict::Accepted, "a claim is accepted");
    let Some(Obj::Fact(f)) = s.hub.obj(key) else { panic!() };
    assert_eq!((f.version, f.authority.as_deref(), f.claims.len()), (0, Some(VETTER), 1));
    assert_eq!(f.claims[0].by, KAZE);
    assert!(s.hub.head(key).is_none(), "a claim moves no head");
    let ask = s.kaze.send(&mut s.hub, "ask.open", "ask_fc", json!({"addressee": ANA, "options": [], "facts": [format!("weft:fact/{key}@9")]}), &[]);
    assert_eq!(ask.verdict, rejected(Reject::StaleFact), "claims never satisfy");
    // The authority asserts with no expect_head (no head yet), then versions it.
    let v1 = s.vetter.send(&mut s.hub, "fact.assert", key, json!({"version": 1, "value": {"conclusion": "failure"}}), &[]);
    assert_eq!(v1.verdict, Verdict::Accepted);
    let again = s.mia.send(&mut s.hub, "fact.assert", key, json!({"version": 2}), &[]);
    assert_eq!(again.verdict, Verdict::Accepted, "another claim needs no head");
    assert_eq!(s.head(key), v1.rid, "the authority's head stands");
    let Some(Obj::Fact(f)) = s.hub.obj(key) else { panic!() };
    assert_eq!((f.version, &f.value, f.claims.len()), (1, &json!({"conclusion": "failure"}), 2));
    let retract = s.mia.send(&mut s.hub, "fact.retract", key, json!({}), &[(key, &v1.rid)]);
    assert_eq!(retract.verdict, rejected(Reject::NotAuthorised), "only the authority retracts");
    let lower = s.vetter.send(&mut s.hub, "fact.assert", key, json!({"version": 0}), &[(key, &v1.rid)]);
    assert_eq!(lower.verdict, rejected(Reject::invariant("version")));
    // A person declares a key no policy names: they are its authority.
    let declared = s.ana.send(&mut s.hub, "fact.assert", "env:qa/registrar", json!({"value": "sandbox"}), &[]);
    assert_eq!(declared.verdict, Verdict::Accepted);
    let Some(Obj::Fact(f)) = s.hub.obj("env:qa/registrar") else { panic!() };
    assert_eq!((f.authority.as_deref(), f.basis), (Some(ANA), loom::weft::fold::Basis::Declared));
    // A service asserting a key no policy names is only a claim.
    let unnamed = s.vetter.send(&mut s.hub, "fact.assert", "price:tld/xyz", json!({"version": 1}), &[]);
    assert_eq!(unnamed.verdict, Verdict::Accepted);
    let Some(Obj::Fact(f)) = s.hub.obj("price:tld/xyz") else { panic!() };
    assert_eq!((f.authority.as_deref(), f.version), (None, 0));
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn hex32(s: &str) -> [u8; 32] {
    let v: Vec<u8> = (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect();
    v.try_into().unwrap()
}

/// A0 (build plan §0 "Done for a package"): the fixtures validate against the schemas. A scenario that has every op
/// the folds judge accepted at least once; every stored record, op body, delivery and projection it produced is
/// checked against `conformance/weft-1/schemas/`, and malformed ones are refused.
#[test]
fn fixtures_validate_against_the_schemas() {
    use loom::weft::{fold, registry, schema};
    let mut s = Space::new();
    let t = |s: &Space, ms: i64| format_ts(s.hub.hub_at() + ms);
    // Asks.
    s.open_ask("ask_s1", json!({"default": "wait", "deadline": t(&s, 60_000)}));
    s.vet("ask_s1");
    let h = s.head("ask_s1");
    s.ana.send(&mut s.hub, "ask.explain", "ask_s1", json!({"note": "what does wait cost?"}), &[("ask_s1", &h)]);
    let h = s.head("ask_s1");
    s.kaze.send(&mut s.hub, "ask.reword", "ask_s1", json!({}), &[("ask_s1", &h)]);
    s.vet("ask_s1");
    s.open_ask("ask_s2", json!({"deadline": t(&s, 60_000)}));
    s.vet("ask_s2");
    s.open_ask("ask_s3", json!({}));
    s.vet("ask_s3");
    let h = s.head("ask_s3");
    s.ana.send(&mut s.hub, "ask.hold", "ask_s3", json!({}), &[("ask_s3", &h)]);
    let h = s.head("ask_s3");
    s.kaze.send(&mut s.hub, "ask.withdraw", "ask_s3", json!({}), &[("ask_s3", &h)]);
    s.open_ask("ask_s4", json!({}));
    s.open_ask("ask_s5", json!({}));
    let h = s.head("ask_s5");
    s.kaze.send(&mut s.hub, "ask.join", "ask_s5", json!({"into": "ask_s4"}), &[("ask_s5", &h)]);
    s.vet("ask_s4");
    let h = s.head("ask_s4");
    s.ana.send(&mut s.hub, "ask.answer", "ask_s4", json!({"option": "ship"}), &[("ask_s4", &h)]);
    let h = s.head("ask_s4");
    s.ana.send(&mut s.hub, "ask.supersede", "ask_s4", json!({"option": "wait"}), &[("ask_s4", &h)]);
    let h = s.head("ask_s4");
    s.kaze.send(&mut s.hub, "ask.close", "ask_s4", json!({}), &[("ask_s4", &h)]);
    s.open_ask("ask_s6", json!({}));
    s.tick(fold::VETTING_TIMEOUT_MS);
    s.hub.author("ask.vet", "ask_s6", json!({"timeout": true}));
    // Facts, claims and a handoff.
    let key = "ci:github/acme/api/5d6e7f8";
    s.vetter.send(&mut s.hub, "fact.assert", key, json!({"version": 1, "value": {"ok": true}, "basis": "observed"}), &[]);
    let h = s.head(key);
    s.vetter.send(&mut s.hub, "fact.retract", key, json!({}), &[(key, &h)]);
    for c in ["clm_s1", "clm_s2", "clm_s3"] {
        s.kaze.send(&mut s.hub, "claim.take", c, json!({"item": "itm_s"}), &[]);
    }
    let h = s.head("clm_s1");
    s.kaze.send(&mut s.hub, "claim.renew", "clm_s1", json!({}), &[("clm_s1", &h)]);
    let h = s.head("clm_s1");
    s.kaze.send(&mut s.hub, "claim.release", "clm_s1", json!({}), &[("clm_s1", &h)]);
    let h = s.head("clm_s2");
    s.ana.send(&mut s.hub, "claim.move", "clm_s2", json!({"to": MIA}), &[("clm_s2", &h)]);
    s.hub.author("claim.lapse", "clm_s2", json!({}));
    s.kaze.send(&mut s.hub, "msg.send", "msg_s", json!({"to": MIA, "claims": ["clm_s3"]}), &[]);
    let (m, c) = (s.head("msg_s"), s.head("clm_s3"));
    s.mia.send(&mut s.hub, "msg.accept", "msg_s", json!({}), &[("msg_s", &m), ("clm_s3", &c)]);
    // Waits.
    let deadline = t(&s, 3_600_000);
    for w in ["wt_s1", "wt_s2", "wt_s3"] {
        s.kaze.send(&mut s.hub, "wait.arm", w, json!({"bound_to": "weft:work/itm_s", "deadline": deadline}), &[]);
    }
    let lease_until = s.hub.hub_at() + fold::LEASE_MS;
    s.hub.author("wait.lease", "wt_s1", json!({"device": ANA_LAPTOP, "epoch": 2, "lease_until": lease_until}));
    let h = s.head("wt_s1");
    s.kaze.send(&mut s.hub, "wait.fire", "wt_s1", json!({"epoch": 2, "actions": ["notify"]}), &[("wt_s1", &h)]);
    let h = s.head("wt_s1");
    s.kaze.send(&mut s.hub, "wait.done", "wt_s1", json!({"epoch": 2}), &[("wt_s1", &h)]);
    let h = s.head("wt_s2");
    s.kaze.send(&mut s.hub, "wait.cancel", "wt_s2", json!({}), &[("wt_s2", &h)]);
    // Grants, approvals and attempts.
    let expires = t(&s, 7_200_000);
    s.ana.send(&mut s.hub, "grant.activate", "grt_s", json!({"budget": 3, "expires_at": expires}), &[]);
    s.ana.send(&mut s.hub, "grant.activate", "grt_s2", json!({"budget": 1}), &[]);
    let digest = id::action_digest(&json!({"verb": "dns.apply"})).unwrap();
    let mut approvals = Vec::new();
    for n in 1..=4 {
        let apr = format!("apr_01KCTD0TESTVECT0R0000000S{n}");
        let intent = json!({"approval_id": apr, "ask": "ask_01KCTD0TESTVECT0R000000002", "channel_device": ANA_PHONE,
            "digest": digest, "expires_at": t(&s, 600_000), "requester": KAZE, "space": SPACE});
        let st = s.ana.send(&mut s.hub, "approval.give", &apr, json!({"grant": "grt_s", "intent": intent}), &[]);
        assert_eq!(st.verdict, Verdict::Accepted, "{apr}");
        approvals.push(apr);
    }
    let h = s.head(&approvals[3]);
    s.ana.send(&mut s.hub, "approval.void", &approvals[3], json!({}), &[(&approvals[3], &h)]);
    s.hub.authorize("int_s1", &approvals[0], "service:broker");
    s.hub.start("int_s1", "service:broker");
    s.hub.authorize("int_s2", &approvals[1], "service:broker");
    let h = s.head("grt_s2");
    s.ana.send(&mut s.hub, "grant.revoke", "grt_s2", json!({}), &[("grt_s2", &h)]);
    // Time passes: the timers, a revocation, the reconnect window.
    s.tick(4_000_000);
    s.hub.run_timers();
    s.ana.send(&mut s.hub, "scope.create", "scp_s", json!({"objects": ["msg_s"]}), &[]);
    let h = s.head("scp_s");
    s.ana.send(&mut s.hub, "scope.add", "scp_s", json!({"principal": MIA}), &[("scp_s", &h)]);
    let h = s.head("scp_s");
    s.ana.send(&mut s.hub, "scope.remove", "scp_s", json!({"principal": MIA}), &[("scp_s", &h)]);
    let at = s.hub.hub_at();
    s.hub.restart(at, 1000);
    s.tick(2000);
    s.hub.close_window();
    s.tick(10_000_000);
    s.hub.run_timers();
    let mut broker_dev = Author::new("service:broker", "device:01JD9M2T7K3S4V5W6X7Y8Z9A0H", 21);
    s.hub.enroll(broker_dev.device, "service:broker", broker_dev.key.verifying_key());
    let h = s.head("int_s1");
    broker_dev.send(&mut s.hub, "action.result", "int_s1", json!({"ok": true}), &[("int_s1", &h)]);
    s.ana.send(&mut s.hub, "device.revoke", ANA_LAPTOP, json!({"device": ANA_LAPTOP}), &[]);
    // Every op the folds judge was accepted at least once.
    let accepted: std::collections::BTreeSet<String> = s
        .hub
        .records()
        .iter()
        .filter(|r| r.stamp.verdict.is_accepted())
        .map(|r| r.submission["op"].as_str().unwrap().to_string())
        .collect();
    let missing: Vec<&str> =
        registry::REGISTRY.iter().map(|e| e.op).filter(|op| fold::judges(op) && !accepted.contains(*op)).collect();
    assert!(missing.is_empty(), "never accepted: {missing:?}");
    // Every record, body, delivery and projection validates.
    for r in s.hub.records() {
        let record = json!({"submission": r.submission, "stamp": r.stamp.to_json()});
        assert_eq!(schema::validate("record", &record), Ok(()), "{}", r.submission["op"]);
        let op = r.submission["op"].as_str().unwrap();
        if let Some(body) = schema::body_schema(op) {
            assert_eq!(schema::validate(&body, &r.submission["body"]), Ok(()), "{op} body");
        }
    }
    for reader in [ANA, MIA, KAZE, VETTER] {
        let d = s.hub.deliver(reader, 0);
        assert_eq!(schema::validate("deliver", &d.to_json()), Ok(()), "deliver to {reader}");
    }
    s.hub.retain_from(s.hub.hub_seq());
    assert_eq!(schema::validate("deliver", &s.hub.deliver(ANA, 1).to_json()), Ok(()), "a snapshot");
    for o in s.hub.world().objs.values() {
        assert_eq!(schema::validate("object", &loom::weft::hub::state_json(o)), Ok(()), "{o:?}");
    }
    // Malformed fixtures are refused.
    let good = s.hub.records()[0].submission.clone();
    let mut extra = good.clone();
    extra["colour"] = json!("blue");
    let mut no_cid = good.clone();
    no_cid.as_object_mut().unwrap().remove("cid");
    let mut short_hash = good.clone();
    short_hash["cid"] = json!("sha256-short");
    let mut stamped = good.clone();
    stamped["hub_seq"] = json!(1);
    for (bad, why) in [(extra, "colour"), (no_cid, "cid is required"), (short_hash, "weft-hash"), (stamped, "hub_seq")] {
        let errs = schema::validate("submission", &bad).unwrap_err();
        assert!(errs.iter().any(|e| e.contains(why)), "{why}: {errs:?}");
    }
}
