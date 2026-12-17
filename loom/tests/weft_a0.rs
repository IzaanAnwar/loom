//! CER-859 A0: the contract fixtures of `week1-contracts.md` §2.5 (A0-F1 to A0-F13; A0-F0's byte vectors are unit
//! tests in `weft::jcs` and `weft::id`), run against the in-process hub model. Every listed outcome must hold.

use std::collections::HashMap;

use ed25519_dalek::SigningKey;
use loom::weft::cache::Cache;
use loom::weft::fold::{self, AskState, Obj};
use loom::weft::hlc::{format_ts, parse_ts};
use loom::weft::hub::{Frame, Hub, UNSEEN_WINNER};
use loom::weft::id;
use loom::weft::verdict::{Reject, Stamp, Verdict};
use serde_json::{Value, json};

const SPACE: &str = "space:acme";
const T0: &str = "2026-12-17T09:00:00.000Z";
const IZ_PHONE: &str = "device:01JD9M2T7K3S4V5W6X7Y8Z9A0B";
const IZ_LAPTOP: &str = "device:01JD9M2T7K3S4V5W6X7Y8Z9A0C";
const MIA_PHONE: &str = "device:01JD9M2T7K3S4V5W6X7Y8Z9A0D";
const VETTER_DEV: &str = "device:01JD9M2T7K3S4V5W6X7Y8Z9A0E";
const BROKER_DEV: &str = "device:01JD9M2T7K3S4V5W6X7Y8Z9A0F";
const ANA: &str = "person:ana";
const MIA: &str = "person:mia";
const KAZE: &str = "session:ana/Kaze#01JFB2C4";
const VETTER: &str = "service:vetter";
const BROKER: &str = "service:broker";

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// The model's uv check: the proof is the challenge itself, under the `model` format.
fn model_uv(alg: &str, _key: &str, challenge: &[u8; 32], value: &str) -> bool {
    alg == "model" && value == hex(challenge)
}

fn t0() -> i64 {
    parse_ts(T0).unwrap()
}

/// One author on one device, with its key and its own `author_seq`.
struct Author {
    principal: &'static str,
    device: &'static str,
    key: SigningKey,
    seq: u64,
    uv_key: Option<&'static str>,
}

impl Author {
    fn new(principal: &'static str, device: &'static str, seed: u8) -> Author {
        Author { principal, device, key: SigningKey::from_bytes(&[seed; 32]), seq: 0, uv_key: None }
    }

    /// A short tag of this author on this device, so op ids never collide between authors.
    fn tag(&self) -> String {
        id::hash_id(format!("{}|{}", self.principal, self.device).as_bytes())[7..15].to_string()
    }

    /// A sealed submission. `heads` is the `expect_head` map; `extra` sets other top-level fields.
    fn op(&mut self, hub: &Hub, op: &str, obj: &str, body: Value, heads: &[(&str, &str)], extra: Value) -> Value {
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
        if let Value::Object(more) = extra {
            for (k, v) in more {
                draft[k] = v;
            }
        }
        if let Some(uk) = self.uv_key {
            let cid = id::cid(&draft).unwrap();
            let challenge = match draft.pointer("/body/intent") {
                Some(intent) if op == "approval.give" => id::approve_challenge(intent).unwrap(),
                _ => id::uv_challenge(&cid),
            };
            draft["uv"] = json!({"alg": "model", "key": uk, "value": hex(&challenge)});
        }
        id::seal(draft, &self.key, &format!("dk_{}", self.device)).unwrap()
    }

    fn send(&mut self, hub: &mut Hub, op: &str, obj: &str, body: Value, heads: &[(&str, &str)]) -> Stamp {
        let sub = self.op(hub, op, obj, body, heads, json!({}));
        hub.submit(&sub).unwrap()
    }
}

struct Space {
    hub: Hub,
    ana: Author,
    ana_laptop: Author,
    kaze: Author,
    mia: Author,
    vetter: Author,
    broker: Author,
}

impl Space {
    fn new() -> Space {
        let mut hub = Hub::new(SPACE, t0(), model_uv);
        let mut ana = Author::new(ANA, IZ_PHONE, 1);
        ana.uv_key = Some("uk_ana_phone");
        let ana_laptop = Author::new(ANA, IZ_LAPTOP, 2);
        let kaze = Author::new(KAZE, IZ_LAPTOP, 2);
        let mut mia = Author::new(MIA, MIA_PHONE, 3);
        mia.uv_key = Some("uk_mia_phone");
        let vetter = Author::new(VETTER, VETTER_DEV, 4);
        let broker = Author::new(BROKER, BROKER_DEV, 5);
        for (dev, owner, a) in [
            (IZ_PHONE, "ana", &ana),
            (IZ_LAPTOP, "ana", &ana_laptop),
            (MIA_PHONE, "mia", &mia),
            (VETTER_DEV, VETTER, &vetter),
            (BROKER_DEV, BROKER, &broker),
        ] {
            hub.enroll(dev, owner, a.key.verifying_key());
        }
        hub.enroll_uv("uk_ana_phone", "ana", IZ_PHONE);
        hub.enroll_uv("uk_mia_phone", "mia", MIA_PHONE);
        hub.set_admin("ana");
        let mut s = Space { hub, ana, ana_laptop, kaze, mia, vetter, broker };
        // The space's policy: the vetter service is the authority for CI facts (F1, one authority per key).
        let policy = s.ana.send(&mut s.hub, "policy.set", "policy", json!({"authorities": {"ci:*": VETTER}}), &[]);
        assert_eq!(policy.verdict, Verdict::Accepted);
        s
    }

    fn tick(&mut self, ms: i64) {
        self.hub.clock = self.hub.clock.max(self.hub.hub_at()) + ms;
    }

    fn head(&self, obj: &str) -> String {
        self.hub.head(obj).unwrap_or_default().to_string()
    }

    fn ask(&self, id: &str) -> fold::Ask {
        match self.hub.obj(id) {
            Some(Obj::Ask(a)) => a.clone(),
            other => panic!("{id}: {other:?}"),
        }
    }

    /// Kaze opens an ask to ana; options with their classes.
    fn open_ask(&mut self, id: &str, extra: Value) -> Stamp {
        let mut body = json!({"addressee": ANA, "kind": "choice",
            "options": [{"id": "ship", "class": 1}, {"id": "wait", "class": 0}, {"id": "delete-prod", "class": 3}]});
        if let Value::Object(m) = extra {
            for (k, v) in m {
                body[k] = v;
            }
        }
        let s = self.kaze.send(&mut self.hub, "ask.open", id, body, &[]);
        assert_eq!(s.verdict, Verdict::Accepted, "{id}");
        s
    }

    fn vet(&mut self, id: &str) -> Stamp {
        let (rev, head) = (self.ask(id).revision, self.head(id));
        self.vetter.send(&mut self.hub, "ask.vet", id, json!({"revision": rev}), &[(id, &head)])
    }
}

fn rejected(r: Reject) -> Verdict {
    Verdict::Rejected(r)
}

/// A0-F1: same op id, different uv bytes: the second is `duplicate_id_conflict` and the first stays.
#[test]
fn a0_f1_one_submission_per_op_id() {
    let mut s = Space::new();
    let first = s.ana.op(
        &s.hub,
        "ask.open",
        "ask_f1",
        json!({"addressee": MIA, "kind": "choice", "options": []}),
        &[],
        json!({}),
    );
    let mut other = first.clone();
    other["uv"]["value"] = json!("00");
    assert_eq!(id::cid(&first).unwrap(), id::cid(&other).unwrap(), "same cid: uv is not in it");
    let a = s.hub.submit(&first).unwrap();
    let b = s.hub.submit(&other).unwrap();
    assert_eq!(a.verdict, Verdict::Accepted);
    assert_eq!(b.verdict, rejected(Reject::DuplicateIdConflict));
    let stored = s.hub.by_id(first["id"].as_str().unwrap()).unwrap();
    assert_eq!(stored.stamp.rid, a.rid, "the stored rid is the first");
    assert_ne!(a.rid, b.rid);
}

/// A0-F2: an identical retry of an accepted, a conflicting and a rejected submission returns its original stamp and
/// changes nothing.
#[test]
fn a0_f2_identical_retries_return_the_original_stamp() {
    let mut s = Space::new();
    let open = s.kaze.op(&s.hub, "ask.open", "ask_f2", json!({"addressee": ANA, "options": []}), &[], json!({}));
    let accepted = s.hub.submit(&open).unwrap();
    let h0 = s.head("ask_f2");
    s.vet("ask_f2");
    let stale = s.kaze.op(&s.hub, "ask.reword", "ask_f2", json!({}), &[("ask_f2", &h0)], json!({}));
    let conflict = s.hub.submit(&stale).unwrap();
    assert!(matches!(conflict.verdict, Verdict::Conflict { .. }), "{conflict:?}");
    let bad = s.mia.op(&s.hub, "ask.reword", "ask_f2", json!({}), &[("ask_f2", &s.head("ask_f2"))], json!({}));
    let refused = s.hub.submit(&bad).unwrap();
    assert_eq!(refused.verdict, rejected(Reject::NotAuthorised), "only the asker rewords");
    let (seq, ask) = (s.hub.hub_seq(), s.ask("ask_f2"));
    for (sub, stamp) in [(&open, &accepted), (&stale, &conflict), (&bad, &refused)] {
        assert_eq!(&s.hub.submit(sub).unwrap(), stamp, "the original stamp");
    }
    assert_eq!((s.hub.hub_seq(), s.ask("ask_f2")), (seq, ask), "nothing changed");
}

/// A0-F3: a late answer after a committed default is a conflict naming the default; `ask.supersede` from
/// `defaulted` is accepted.
#[test]
fn a0_f3_a_late_answer_loses_to_the_default_and_supersedes_it() {
    let mut s = Space::new();
    let deadline = format_ts(t0() + 3_600_000);
    s.open_ask("ask_f3", json!({"default": "wait", "deadline": deadline}));
    s.vet("ask_f3");
    let seen = s.head("ask_f3");
    let late = s.ana.op(&s.hub, "ask.answer", "ask_f3", json!({"option": "ship"}), &[("ask_f3", &seen)], json!({}));
    s.tick(3_600_000);
    let default = s.hub.author("ask.default", "ask_f3", json!({}));
    assert_eq!(default.verdict, Verdict::Accepted);
    assert_eq!(s.ask("ask_f3").state, AskState::Defaulted);
    let answer = s.hub.submit(&late).unwrap();
    assert_eq!(answer.verdict, Verdict::Conflict { winner: default.rid.clone() }, "names the default");
    let head = s.head("ask_f3");
    let sup = s.ana.send(&mut s.hub, "ask.supersede", "ask_f3", json!({"option": "ship"}), &[("ask_f3", &head)]);
    assert_eq!(sup.verdict, Verdict::Accepted);
    let ask = s.ask("ask_f3");
    assert_eq!((ask.state, ask.answer.as_deref(), ask.follow_up), (AskState::Superseded, Some("ship"), false));
}

/// A0-F4: after the ask was closed on its default, `ask.supersede` from `closed` is accepted; the effect is not
/// undone and a follow-up is opened.
#[test]
fn a0_f4_a_supersede_after_the_default_was_acted_on_opens_a_follow_up() {
    let mut s = Space::new();
    s.open_ask("ask_f4", json!({"default": "wait", "deadline": format_ts(t0() + 60_000)}));
    s.vet("ask_f4");
    s.tick(60_000);
    assert_eq!(s.hub.author("ask.default", "ask_f4", json!({})).verdict, Verdict::Accepted);
    let head = s.head("ask_f4");
    let close = s.kaze.send(&mut s.hub, "ask.close", "ask_f4", json!({"done": "waited"}), &[("ask_f4", &head)]);
    assert_eq!(close.verdict, Verdict::Accepted);
    let head = s.head("ask_f4");
    let sup = s.ana.send(&mut s.hub, "ask.supersede", "ask_f4", json!({"option": "ship"}), &[("ask_f4", &head)]);
    assert_eq!(sup.verdict, Verdict::Accepted);
    let ask = s.ask("ask_f4");
    assert!(ask.by_default && ask.follow_up, "the default's effect stands; a follow-up applies the new answer");
    assert_eq!(ask.answer.as_deref(), Some("ship"));

    // Closed on an answer (not a default): no supersede from closed.
    s.open_ask("ask_f4b", json!({}));
    s.vet("ask_f4b");
    let h = s.head("ask_f4b");
    s.ana.send(&mut s.hub, "ask.answer", "ask_f4b", json!({"option": "wait"}), &[("ask_f4b", &h)]);
    let h = s.head("ask_f4b");
    s.kaze.send(&mut s.hub, "ask.close", "ask_f4b", json!({}), &[("ask_f4b", &h)]);
    let h = s.head("ask_f4b");
    let no = s.ana.send(&mut s.hub, "ask.supersede", "ask_f4b", json!({"option": "ship"}), &[("ask_f4b", &h)]);
    assert_eq!(no.verdict, rejected(Reject::IllegalTransition));
}

/// A0-F5: a handoff moving two claims with one stale head is a conflict and moves nothing; with one claim unlisted
/// it is `missing_head` and moves nothing.
#[test]
fn a0_f5_a_multi_object_handoff_moves_all_claims_or_none() {
    let mut s = Space::new();
    for c in ["clm_a", "clm_b"] {
        assert_eq!(
            s.kaze.send(&mut s.hub, "claim.take", c, json!({"item": "itm_912"}), &[]).verdict,
            Verdict::Accepted
        );
    }
    let send = s.kaze.send(&mut s.hub, "msg.send", "msg_f5", json!({"to": MIA, "claims": ["clm_a", "clm_b"]}), &[]);
    assert_eq!(send.verdict, Verdict::Accepted);
    let (a0, b0, m0) = (s.head("clm_a"), s.head("clm_b"), s.head("msg_f5"));
    let ha = s.head("clm_a");
    s.kaze.send(&mut s.hub, "claim.renew", "clm_a", json!({}), &[("clm_a", &ha)]);
    let holder = |s: &Space, c: &str| match s.hub.obj(c) {
        Some(Obj::Claim(cl)) => cl.holder.clone(),
        _ => panic!(),
    };
    let stale =
        s.mia.send(&mut s.hub, "msg.accept", "msg_f5", json!({}), &[("msg_f5", &m0), ("clm_a", &a0), ("clm_b", &b0)]);
    assert_eq!(stale.verdict, Verdict::Conflict { winner: s.head("clm_a") });
    let ha = s.head("clm_a");
    let unlisted = s.mia.send(&mut s.hub, "msg.accept", "msg_f5", json!({}), &[("msg_f5", &m0), ("clm_a", &ha)]);
    assert_eq!(unlisted.verdict, rejected(Reject::MissingHead));
    assert_eq!((holder(&s, "clm_a"), holder(&s, "clm_b")), (KAZE.to_string(), KAZE.to_string()), "nothing moved");
    let all = [("msg_f5", m0.clone()), ("clm_a", s.head("clm_a")), ("clm_b", b0.clone())];
    let refs: Vec<(&str, &str)> = all.iter().map(|(o, h)| (*o, h.as_str())).collect();
    let ok = s.mia.send(&mut s.hub, "msg.accept", "msg_f5", json!({}), &refs);
    assert_eq!(ok.verdict, Verdict::Accepted);
    assert_eq!((holder(&s, "clm_a"), holder(&s, "clm_b")), (MIA.to_string(), MIA.to_string()), "both moved");
    assert_eq!((s.head("clm_a"), s.head("clm_b")), (ok.rid.clone(), ok.rid), "one op is both claims' head");
}

/// A0-F6: an offline `ask.reword` on an ask joined into another while the device was offline is
/// `prerequisite_joined` naming the live ask; an op on that ask committed before the join stands.
#[test]
fn a0_f6_an_op_on_a_joined_ask_names_the_live_one() {
    let mut s = Space::new();
    s.open_ask("ask_live", json!({}));
    s.open_ask("ask_dup", json!({}));
    let before = s.head("ask_dup");
    let offline = s.kaze.op(&s.hub, "ask.reword", "ask_dup", json!({}), &[("ask_dup", &before)], json!({}));
    let vet = s.vet("ask_dup");
    assert_eq!(vet.verdict, Verdict::Accepted, "committed before the join");
    let head = s.head("ask_dup");
    let join = s.kaze.send(&mut s.hub, "ask.join", "ask_dup", json!({"into": "ask_live"}), &[("ask_dup", &head)]);
    assert_eq!(join.verdict, Verdict::Accepted);
    let late = s.hub.submit(&offline).unwrap();
    assert_eq!(late.verdict, rejected(Reject::PrerequisiteJoined { live: "ask_live".into() }));
    assert_eq!(late.verdict.to_json(), json!({"rejected": "prerequisite_joined", "live": "ask_live"}));
    assert!(s.hub.record(vet.hub_seq).unwrap().stamp.verdict.is_accepted(), "the earlier op stands");
    assert_eq!(s.ask("ask_dup").state, AskState::Joined);
}

/// A0-F6b: an offline op that depends on an earlier tentative op that was rejected is `prerequisite_lost`.
#[test]
fn a0_f6b_a_dependent_op_of_a_lost_one_is_prerequisite_lost() {
    let mut s = Space::new();
    s.open_ask("ask_f6b", json!({}));
    let seen = s.head("ask_f6b");
    let mut cache = Cache::new(KAZE);
    let first = s.kaze.op(&s.hub, "ask.reword", "ask_f6b", json!({}), &[("ask_f6b", &seen)], json!({}));
    let dep = id::cid(&first).unwrap();
    let second = s.kaze.op(&s.hub, "ask.withdraw", "ask_f6b", json!({}), &[("ask_f6b", &seen)], json!({"deps": [dep]}));
    cache.queue(second.clone());
    cache.queue(first.clone());
    s.vet("ask_f6b");
    assert!(cache.flush(&mut s.hub).is_empty());
    let v = |sub: &Value| cache.verdicts[sub["id"].as_str().unwrap()].verdict.clone();
    assert!(matches!(v(&first), Verdict::Conflict { .. }), "sent first by author_seq; lost to the vet");
    assert_eq!(v(&second), rejected(Reject::PrerequisiteLost));
    assert_eq!(s.ask("ask_f6b").state, AskState::Open, "never applied");
}

/// A0-F7: an op from a device revoked before it arrived is `not_authorised`, whatever its backdated `hlc`.
#[test]
fn a0_f7_a_revoked_devices_backdated_op_is_not_authorised() {
    let mut s = Space::new();
    let backdated = s.ana_laptop.op(&s.hub, "claim.take", "clm_f7", json!({"item": "itm_1"}), &[], json!({}));
    s.tick(1000);
    let revoke = s.ana.send(&mut s.hub, "device.revoke", IZ_LAPTOP, json!({"device": IZ_LAPTOP}), &[]);
    assert_eq!(revoke.verdict, Verdict::Accepted);
    assert!(backdated["hlc"].as_str().unwrap() < format_ts(s.hub.hub_at()).as_str(), "its hlc is before the revoke");
    assert_eq!(s.hub.submit(&backdated).unwrap().verdict, rejected(Reject::NotAuthorised));
    assert!(s.hub.obj("clm_f7").is_none());
    // Revoking needs the person's uv on their own device: from the laptop without it, refused.
    let mut no_uv = Author::new(ANA, IZ_PHONE, 1);
    no_uv.seq = 50;
    let refused = no_uv.send(&mut s.hub, "device.revoke", IZ_PHONE, json!({"device": IZ_PHONE}), &[]);
    assert_eq!(refused.verdict, rejected(Reject::UvRequired));
}

/// A0-F8: a wait fire after `lease_until`, before a new lease, is rejected and plans no actions.
#[test]
fn a0_f8_an_expired_lease_holder_cannot_fire() {
    let mut s = Space::new();
    let deadline = format_ts(t0() + 86_400_000);
    let arm = s.kaze.send(
        &mut s.hub,
        "wait.arm",
        "wt_f8",
        json!({"bound_to": "weft:work/itm_912", "deadline": deadline}),
        &[],
    );
    assert_eq!(arm.verdict, Verdict::Accepted);
    let in_time = s.kaze.op(
        &s.hub,
        "wait.fire",
        "wt_f8",
        json!({"epoch": 1, "actions": ["notify"]}),
        &[("wt_f8", &s.head("wt_f8"))],
        json!({}),
    );
    s.tick(fold::LEASE_MS + 1);
    let head = s.head("wt_f8");
    let late =
        s.kaze.send(&mut s.hub, "wait.fire", "wt_f8", json!({"epoch": 1, "actions": ["notify"]}), &[("wt_f8", &head)]);
    assert_eq!(late.verdict, rejected(Reject::NotAuthorised));
    assert_eq!(s.hub.submit(&in_time).unwrap().verdict, rejected(Reject::NotAuthorised), "made in time, arrived late");
    let Some(Obj::Wait(w)) = s.hub.obj("wt_f8") else { panic!() };
    assert!(w.planned.is_empty(), "no actions planned");
    // A new lease to another device: its holder fires; a node can't issue leases (writer only).
    let lease_until = s.hub.clock + fold::LEASE_MS;
    let leased =
        s.hub.author("wait.lease", "wt_f8", json!({"device": IZ_PHONE, "epoch": 2, "lease_until": lease_until}));
    assert_eq!(leased.verdict, Verdict::Accepted);
    let head = s.head("wt_f8");
    let fired =
        s.ana.send(&mut s.hub, "wait.fire", "wt_f8", json!({"epoch": 2, "actions": ["notify"]}), &[("wt_f8", &head)]);
    assert_eq!(fired.verdict, Verdict::Accepted);
}

/// A0-F9: a reword after vetting is not deliverable until vetted again; a fact retracted after drafting is
/// `stale_fact`; an unvetted ask (urgent gate, vetting timeout) delivers marked unvetted and its R3 effect waits.
#[test]
fn a0_f9_delivery_needs_current_facts_and_vetting_of_this_revision() {
    let mut s = Space::new();
    let fact = s.vetter.send(&mut s.hub, "fact.assert", "ci:github/acme/api", json!({"version": 1}), &[]);
    assert_eq!(fact.verdict, Verdict::Accepted);
    s.open_ask("ask_f9", json!({"facts": ["weft:fact/ci:github/acme/api@1"]}));
    s.vet("ask_f9");
    let w = |s: &Space, id: &str| match s.hub.obj(id) {
        Some(Obj::Ask(a)) => a.clone(),
        _ => panic!(),
    };
    let world_ok = |s: &Space, id: &str| {
        let a = w(s, id);
        a.vetted == Some(a.revision) && a.state == AskState::Open
    };
    assert!(world_ok(&s, "ask_f9"), "vetted: delivered");
    let head = s.head("ask_f9");
    s.kaze.send(
        &mut s.hub,
        "ask.reword",
        "ask_f9",
        json!({"facts": ["weft:fact/ci:github/acme/api@1"]}),
        &[("ask_f9", &head)],
    );
    assert!(!world_ok(&s, "ask_f9"), "a reword is not deliverable until re-vetted");
    let head = s.head("ask_f9");
    let old = s.vetter.send(&mut s.hub, "ask.vet", "ask_f9", json!({"revision": 1}), &[("ask_f9", &head)]);
    assert_eq!(old.verdict, rejected(Reject::invariant("vet_revision")), "a vetting of the old revision");
    s.vet("ask_f9");
    assert!(world_ok(&s, "ask_f9"));

    // Retracted between drafting and arrival.
    let draft = s.kaze.op(
        &s.hub,
        "ask.open",
        "ask_f9b",
        json!({"addressee": ANA, "options": [],
        "facts": ["weft:fact/ci:github/acme/api@1"]}),
        &[],
        json!({}),
    );
    let head = s.head("ci:github/acme/api");
    s.vetter.send(&mut s.hub, "fact.retract", "ci:github/acme/api", json!({}), &[("ci:github/acme/api", &head)]);
    assert_eq!(s.hub.submit(&draft).unwrap().verdict, rejected(Reject::StaleFact));

    // An urgent gate goes out unvetted; its R3 answer waits for vetting.
    let gate = json!({"addressee": ANA, "kind": "gate", "deadline": format_ts(s.hub.clock + 10 * 60_000),
        "options": [{"id": "approve", "class": 3}, {"id": "hold", "class": 0}]});
    assert_eq!(s.kaze.send(&mut s.hub, "ask.open", "ask_gate", gate, &[]).verdict, Verdict::Accepted);
    let g = w(&s, "ask_gate");
    assert!(g.state == AskState::Open && g.unvetted, "delivered, marked unvetted");
    let head = s.head("ask_gate");
    let ans = s.ana.send(&mut s.hub, "ask.answer", "ask_gate", json!({"option": "approve"}), &[("ask_gate", &head)]);
    assert_eq!(ans.verdict, Verdict::Accepted);
    assert!(w(&s, "ask_gate").effect_waits, "the R3 effect waits for vetting");
    s.vet("ask_gate");
    assert!(!w(&s, "ask_gate").effect_waits, "vetted: it may run");

    // The vetting timeout: before 30 minutes nothing; after, out unvetted; an R3 answer waits.
    s.open_ask("ask_slow", json!({}));
    assert_eq!(
        s.hub.author("ask.vet", "ask_slow", json!({"timeout": true})).verdict,
        rejected(Reject::IllegalTransition)
    );
    s.tick(fold::VETTING_TIMEOUT_MS);
    assert_eq!(s.hub.author("ask.vet", "ask_slow", json!({"timeout": true})).verdict, Verdict::Accepted);
    assert!(w(&s, "ask_slow").unvetted);
    let head = s.head("ask_slow");
    s.ana.send(&mut s.hub, "ask.answer", "ask_slow", json!({"option": "delete-prod"}), &[("ask_slow", &head)]);
    assert!(w(&s, "ask_slow").effect_waits);
}

/// A0-F10: an op type outside the pinned fold version, a newer fold version, or an unknown field is
/// `not_in_fold_version`.
#[test]
fn a0_f10_ops_outside_the_pinned_fold_version() {
    let mut s = Space::new();
    let unknown = s.kaze.send(&mut s.hub, "ask.reopen", "ask_x", json!({}), &[]);
    assert_eq!(unknown.verdict, rejected(Reject::NotInFoldVersion));
    let body = json!({"addressee": ANA, "options": []});
    let newer = s.kaze.op(&s.hub, "ask.open", "ask_y", body.clone(), &[], json!({"fold_version": 2}));
    assert_eq!(s.hub.submit(&newer).unwrap().verdict, rejected(Reject::NotInFoldVersion));
    let field = s.kaze.op(&s.hub, "ask.open", "ask_z", body, &[], json!({"colour": "blue"}));
    assert_eq!(s.hub.submit(&field).unwrap().verdict, rejected(Reject::NotInFoldVersion));
}

/// A0-F11: a device offline across a `scope.add` and a `scope.remove` replays `scope_refresh` then `forget` in
/// order; a conflict whose winner it can't read is shown as "lost to a change you cannot see"; a blob it learned of
/// elsewhere is refused as missing.
#[test]
fn a0_f11_access_changes_replay_in_order_and_fetches_are_read_checked() {
    let mut s = Space::new();
    let mut mia = Cache::new(MIA);
    mia.sync(&s.hub);
    let cursor = mia.through_seq;
    let blob = id::hash_id(b"deploy log");
    let scope = s.ana.send(&mut s.hub, "scope.create", "scp_1", json!({"objects": ["fact_secret", "msg_priv"]}), &[]);
    assert_eq!(scope.verdict, Verdict::Accepted);
    let refs = json!({"refs": [format!("blob:{blob}")]});
    let secret = s.ana.op(&s.hub, "fact.assert", "fact_secret", json!({"version": 1}), &[], refs);
    assert_eq!(s.hub.submit(&secret).unwrap().verdict, Verdict::Accepted);
    let h = s.head("scp_1");
    let add = s.ana.send(&mut s.hub, "scope.add", "scp_1", json!({"principal": MIA}), &[("scp_1", &h)]);
    let h = s.head("scp_1");
    let remove = s.ana.send(&mut s.hub, "scope.remove", "scp_1", json!({"principal": MIA}), &[("scp_1", &h)]);
    assert_eq!((add.verdict, remove.verdict), (Verdict::Accepted, Verdict::Accepted));
    let d = s.hub.deliver(MIA, cursor);
    let access: Vec<&Frame> = d.frames.iter().filter(|f| !matches!(f, Frame::Record { .. })).collect();
    assert_eq!(access.len(), 2, "{:?}", d.frames);
    assert!(
        matches!(access[0], Frame::ScopeRefresh { objects, .. } if objects.contains_key("fact_secret")),
        "{access:?}"
    );
    assert!(matches!(access[1], Frame::Forget { ids, .. } if ids == &vec!["fact_secret".to_string()]), "{access:?}");
    let refresh_seq = match access[0] {
        Frame::ScopeRefresh { hub_seq, .. } => *hub_seq,
        _ => 0,
    };
    let forget_seq = match access[1] {
        Frame::Forget { hub_seq, .. } => *hub_seq,
        _ => 0,
    };
    assert!(refresh_seq < forget_seq, "in order");
    mia.apply(&d);
    assert!(!mia.heads.contains_key("fact_secret"), "forgotten after the removal");
    assert_eq!(mia.through_seq, s.hub.hub_seq(), "the cursor is the watermark");

    // A conflict whose winner is in a scope mia can't read.
    let take = s.mia.send(&mut s.hub, "claim.take", "clm_f11", json!({"item": "itm_1"}), &[]);
    assert_eq!(take.verdict, Verdict::Accepted);
    let seen = s.head("clm_f11");
    s.mia.send(&mut s.hub, "msg.send", "msg_priv", json!({"to": ANA, "claims": ["clm_f11"]}), &[]);
    let (m, c) = (s.head("msg_priv"), s.head("clm_f11"));
    let accept = s.ana.send(&mut s.hub, "msg.accept", "msg_priv", json!({}), &[("msg_priv", &m), ("clm_f11", &c)]);
    assert_eq!(accept.verdict, Verdict::Accepted);
    let mv = s.mia.op(&s.hub, "claim.move", "clm_f11", json!({"to": MIA}), &[("clm_f11", &seen)], json!({}));
    mia.queue(mv.clone());
    mia.flush(&mut s.hub);
    let op_id = mv["id"].as_str().unwrap();
    assert_eq!(
        mia.verdicts[op_id].verdict,
        Verdict::Conflict { winner: accept.rid.clone() },
        "the hub knows the winner"
    );
    assert!(mia.lost_unseen(op_id), "mia is shown {UNSEEN_WINNER:?}: {:?}", mia.conflicts);

    // get_blob: readable only through an object the reader may read now; refused looks like missing.
    let store: HashMap<String, Vec<u8>> = [(blob.clone(), b"deploy log".to_vec())].into();
    assert_eq!(s.hub.get_blob(ANA, &blob, &store), None, "ana isn't a reader of the scope either");
    let h = s.head("scp_1");
    s.ana.send(&mut s.hub, "scope.add", "scp_1", json!({"principal": ANA}), &[("scp_1", &h)]);
    assert_eq!(s.hub.get_blob(ANA, &blob, &store), Some(b"deploy log".to_vec()));
    assert_eq!(s.hub.get_blob(MIA, &blob, &store), None, "mia knows the hash; it grants nothing");
    assert_eq!(s.hub.get_blob(MIA, &id::hash_id(b"nothing"), &store), None, "the same answer as a missing blob");
}

/// A0-F12: the attempt state machine: one of two racing `authorize` calls wins; an unstarted claim lapses at
/// `start_by`, releasing the budget with the approval still consumed; a second `start`, a `start` after a committed
/// revocation, are refused; a revocation after `action.started` does not stop the act.
#[test]
fn a0_f12_authorize_start_lapse_and_the_revocation_boundary() {
    let mut s = Space::new();
    let g = s.ana.send(&mut s.hub, "grant.activate", "grt_1", json!({"budget": 2}), &[]);
    assert_eq!(g.verdict, Verdict::Accepted);
    let digest = id::action_digest(&json!({"verb": "dns.apply"})).unwrap();
    let approve = |s: &mut Space, n: u32| {
        let apr = format!("apr_01KCTD0TESTVECT0R00000000{n}");
        let intent = json!({"approval_id": apr, "ask": "ask_01KCTD0TESTVECT0R000000002", "channel_device": IZ_PHONE,
            "digest": digest, "expires_at": format_ts(t0() + 86_400_000), "requester": KAZE, "space": SPACE});
        let st = s.ana.send(&mut s.hub, "approval.give", &apr, json!({"grant": "grt_1", "intent": intent}), &[]);
        assert_eq!(st.verdict, Verdict::Accepted, "{apr}");
        apr
    };
    let a1 = approve(&mut s, 1);
    let first = s.hub.authorize("int_1", &a1, BROKER);
    let second = s.hub.authorize("int_1b", &a1, BROKER);
    assert_eq!(first.verdict, Verdict::Accepted);
    assert_eq!(second.verdict, rejected(Reject::invariant("approval_consumed")), "one authorize wins");
    assert_eq!(
        s.hub.start("int_1", "service:other").verdict,
        rejected(Reject::NotAuthorised),
        "the claim executor only"
    );
    assert_eq!(s.hub.start("int_1", BROKER).verdict, Verdict::Accepted);
    assert_eq!(s.hub.start("int_1", BROKER).verdict, rejected(Reject::invariant("already_started")), "once");

    let a2 = approve(&mut s, 2);
    assert_eq!(s.hub.authorize("int_2", &a2, BROKER).verdict, Verdict::Accepted);
    let reserved = |s: &Space| match s.hub.obj("grt_1") {
        Some(Obj::Grant(g)) => g.reserved,
        _ => panic!(),
    };
    assert_eq!(reserved(&s), 2);
    s.tick(fold::START_WINDOW_MS);
    assert_eq!(s.hub.start("int_2", BROKER).verdict, rejected(Reject::invariant("start_by_passed")));
    assert_eq!(s.hub.author("action.lapsed", "int_2", json!({})).verdict, Verdict::Accepted);
    assert_eq!(reserved(&s), 1, "the budget is released");
    assert!(matches!(s.hub.obj(&a2), Some(Obj::Approval(a)) if a.consumed), "the approval stays consumed");

    let a3 = approve(&mut s, 3);
    assert_eq!(s.hub.authorize("int_3", &a3, BROKER).verdict, Verdict::Accepted);
    let h = s.head("grt_1");
    let revoke = s.ana.send(&mut s.hub, "grant.revoke", "grt_1", json!({}), &[("grt_1", &h)]);
    assert_eq!(revoke.verdict, Verdict::Accepted);
    assert_eq!(s.hub.start("int_3", BROKER).verdict, rejected(Reject::invariant("revoked")), "after a revocation");
    let h = s.head("int_1");
    let result = s.broker.send(&mut s.hub, "action.result", "int_1", json!({"ok": true}), &[("int_1", &h)]);
    assert_eq!(result.verdict, Verdict::Accepted, "a revocation after the start does not stop the act");
}

/// A0-F13: every timer is the writer's: one authored by a node, a lease holder or a broker is `not_authorised`.
#[test]
fn a0_f13_timers_are_the_writers_alone() {
    let mut s = Space::new();
    s.open_ask("ask_f13", json!({"default": "wait", "deadline": format_ts(t0() + 1000)}));
    s.tick(2000);
    let h = s.head("ask_f13");
    let cases = [
        ("kaze", "ask.default", "ask_f13"),
        ("broker", "action.lapsed", "int_x"),
        ("vetter", "grant.expire", "grt_x"),
        ("ana", "wait.timeout", "wt_x"),
        ("broker", "approval.expire", "apr_x"),
        ("kaze", "wait.lease", "wt_x"),
    ];
    for (who, op, obj) in cases {
        let author = match who {
            "kaze" => &mut s.kaze,
            "broker" => &mut s.broker,
            "vetter" => &mut s.vetter,
            _ => &mut s.ana,
        };
        let st = author.send(&mut s.hub, op, obj, json!({}), &[(obj, &h)]);
        assert_eq!(st.verdict, rejected(Reject::NotAuthorised), "{op} by {}", author.principal);
    }
    assert_eq!(s.ask("ask_f13").state, AskState::Vetting, "nothing a non-writer authored ran");
}
