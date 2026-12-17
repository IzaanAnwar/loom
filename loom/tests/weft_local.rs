//! CER-859 A0: the device-side cache applier in loom's database (`weft::local`), the other half of the
//! `project::apply` split. A hub's deliveries become events and a `weft_object` projection that matches the
//! in-memory cache and survives a rebuild; older decision events read as legacy asks through the read aliases; the
//! outbox and the device chain.

mod common;

use common::*;
use ed25519_dalek::SigningKey;
use loom::domain::input::DecisionAsk;
use loom::domain::model::*;
use loom::domain::ops;
use loom::store::Store;
use loom::weft::cache::Cache;
use loom::weft::hlc::{format_ts, parse_ts};
use loom::weft::hub::Hub;
use loom::weft::local::{self, WeftObject};
use loom::weft::verdict::Verdict;
use loom::weft::{fold, id};
use serde_json::{Value, json};

const SPACE: &str = "space:acme";
const PHONE: &str = "device:01JD9M2T7K3S4V5W6X7Y8Z9A0B";
const LAPTOP: &str = "device:01JD9M2T7K3S4V5W6X7Y8Z9A0C";
const MIA_PHONE: &str = "device:01JD9M2T7K3S4V5W6X7Y8Z9A0D";
const ANA: &str = "person:ana";
const MIA: &str = "person:mia";
const KAZE: &str = "session:ana/Kaze#01JFB2C4";

fn model_uv(alg: &str, _key: &str, challenge: &[u8; 32], value: &str) -> bool {
    alg == "model" && value == challenge.iter().map(|b| format!("{b:02x}")).collect::<String>()
}

struct Author {
    principal: &'static str,
    device: &'static str,
    key: SigningKey,
    seq: u64,
    prev: Option<String>,
    uv: bool,
}

impl Author {
    fn new(principal: &'static str, device: &'static str, seed: u8, uv: bool) -> Author {
        Author { principal, device, key: SigningKey::from_bytes(&[seed; 32]), seq: 0, prev: None, uv }
    }

    fn op(&mut self, hub: &Hub, op: &str, obj: &str, body: Value, heads: &[(&str, &str)]) -> Value {
        self.seq += 1;
        let expect: serde_json::Map<String, Value> = heads.iter().map(|(o, h)| (o.to_string(), json!(h))).collect();
        let mut d = json!({"weft": "1", "op": op, "id": format!("op_{}_{:04}", &self.device[self.device.len() - 6..], self.seq), "obj": obj,
            "space": SPACE, "author": {"principal": self.principal, "device": self.device}, "at": format_ts(hub.clock),
            "hlc": format!("{}.{:06}", format_ts(hub.clock), self.seq), "author_seq": self.seq, "seen_seq": hub.hub_seq(),
            "fold_version": 1, "expect_head": if expect.is_empty() { Value::Null } else { Value::Object(expect) },
            "body": body, "refs": [], "taint": []});
        if let Some(p) = &self.prev {
            d["prev_author"] = json!(p);
        }
        let cid = id::cid(&d).unwrap();
        if self.uv {
            let c = id::uv_challenge(&cid);
            d["uv"] = json!({"alg": "model", "key": "uk", "value": c.iter().map(|b| format!("{b:02x}")).collect::<String>()});
        }
        self.prev = Some(cid);
        id::seal(d, &self.key, "dk").unwrap()
    }

    fn send(&mut self, hub: &mut Hub, op: &str, obj: &str, body: Value, heads: &[(&str, &str)]) -> Verdict {
        let sub = self.op(hub, op, obj, body, heads);
        hub.submit(&sub).unwrap().verdict
    }
}

struct Space {
    hub: Hub,
    ana: Author,
    kaze: Author,
    mia: Author,
}

fn space() -> Space {
    let mut hub = Hub::new(SPACE, parse_ts("2026-12-17T09:00:00.000Z").unwrap(), model_uv);
    let ana = Author::new(ANA, PHONE, 1, true);
    let kaze = Author::new(KAZE, LAPTOP, 2, false);
    let mia = Author::new(MIA, MIA_PHONE, 3, false);
    for (d, o, a) in [(PHONE, "ana", &ana), (LAPTOP, "ana", &kaze), (MIA_PHONE, "mia", &mia)] {
        hub.enroll(d, o, a.key.verifying_key());
    }
    hub.enroll_uv("uk", "ana", PHONE);
    Space { hub, ana, kaze, mia }
}

fn head(s: &Space, o: &str) -> String {
    s.hub.head(o).unwrap_or_default().to_string()
}

fn objects(env: &mut Env) -> Vec<WeftObject> {
    env.db.read(|r| r.weft_objects(None)).unwrap()
}

fn receive(env: &mut Env, hub: &Hub, reader: &str) -> local::Received {
    let now = env.now();
    env.db
        .write(|tx| {
            let cursor = tx.weft_cursor(SPACE)?.map_or(0, |c| c.through_seq);
            local::receive(tx, SPACE, reader, &hub.deliver(reader, cursor), now)
        })
        .unwrap()
}

/// The cache the database holds equals the in-memory cache for the same reader, through records, a multi-object
/// op reduced to what the reader may see, a scope grant and removal, and a snapshot; a rebuild replays it onto the
/// same rows; a delivery received twice writes nothing twice.
#[test]
fn the_database_cache_matches_the_hub_and_survives_a_rebuild() {
    let mut env = Env::new("weft-local-cache");
    let mut s = space();
    s.ana.send(&mut s.hub, "scope.create", "scp_1", json!({"objects": ["msg_1"]}), &[]);
    for c in ["clm_1", "clm_2"] {
        assert_eq!(s.kaze.send(&mut s.hub, "claim.take", c, json!({"item": "itm_1"}), &[]), Verdict::Accepted);
    }
    let first = receive(&mut env, &s.hub, MIA);
    assert!(first.events > 0);
    s.kaze.send(&mut s.hub, "msg.send", "msg_1", json!({"to": ANA, "claims": ["clm_1", "clm_2"]}), &[]);
    let (m, a, b) = (head(&s, "msg_1"), head(&s, "clm_1"), head(&s, "clm_2"));
    assert_eq!(s.ana.send(&mut s.hub, "msg.accept", "msg_1", json!({}), &[("msg_1", &m), ("clm_1", &a), ("clm_2", &b)]), Verdict::Accepted);
    let h = head(&s, "scp_1");
    s.ana.send(&mut s.hub, "scope.add", "scp_1", json!({"principal": MIA}), &[("scp_1", &h)]);
    let h = head(&s, "clm_1");
    s.ana.send(&mut s.hub, "claim.release", "clm_1", json!({}), &[("clm_1", &h)]);
    let h = head(&s, "scp_1");
    s.ana.send(&mut s.hub, "scope.remove", "scp_1", json!({"principal": MIA}), &[("scp_1", &h)]);
    receive(&mut env, &s.hub, MIA);
    let mut cache = Cache::new(MIA);
    cache.sync(&s.hub);
    let same = |env: &mut Env, cache: &Cache| {
        let rows = objects(env);
        let db: Vec<(String, Option<String>, Value)> = rows.iter().map(|o| (o.obj.clone(), o.head.clone(), o.state.clone())).collect();
        let mem: Vec<(String, Option<String>, Value)> =
            cache.objects.iter().map(|(o, v)| (o.clone(), cache.heads.get(o).cloned(), v.clone())).collect();
        assert_eq!(db, mem);
    };
    same(&mut env, &cache);
    assert!(objects(&mut env).iter().all(|o| o.obj != "msg_1"), "forgotten after the removal");
    assert_eq!(env.db.read(|r| r.weft_cursor(SPACE)).unwrap().unwrap().through_seq, s.hub.hub_seq(), "the watermark");
    // Delivered again from an older cursor: nothing is written twice.
    let now = env.now();
    let again = env.db.write(|tx| local::receive(tx, SPACE, MIA, &s.hub.deliver(MIA, 0), now)).unwrap();
    assert_eq!(again.events, 0);
    // The weft columns are on the events.
    let acc = env.db.read(|r| r.events(&loom::store::EventQuery { kinds: vec!["msg.accept".into()], ..Default::default() })).unwrap();
    assert_eq!(acc.len(), 1);
    let hub_seq = env.db.read(|r| r.weft_event_hub_seq(acc[0].seq)).unwrap();
    assert!(hub_seq.is_some() && acc[0].source == Source::Sync);
    assert_eq!(acc[0].data["submission"]["redacted"], json!(true), "mia may not read the message it moved claims for");
    // A rebuild replays onto the same rows.
    let before = objects(&mut env);
    let report = env.as_(&human(), |tx, ctx| ops::rebuild::rebuild(tx, ctx));
    assert_eq!(report.changed, 0, "a replay lands on the same projection");
    assert_eq!(objects(&mut env), before);
    // A snapshot replaces everything.
    s.kaze.send(&mut s.hub, "claim.take", "clm_3", json!({"item": "itm_1"}), &[]);
    s.hub.retain_from(s.hub.hub_seq());
    let now = env.now();
    env.db.write(|tx| local::receive(tx, SPACE, MIA, &s.hub.deliver(MIA, 1), now)).unwrap();
    let mut fresh = Cache::new(MIA);
    fresh.sync(&s.hub);
    same(&mut env, &fresh);
}

/// Decisions written before Weft read as asks through the read aliases, on the live path and on replay; one read
/// model covers both.
#[test]
fn older_decisions_read_as_legacy_asks() {
    let mut env = Env::new("weft-local-alias");
    env.start_session("s1");
    let ask = DecisionAsk {
        kind: DecisionKind::Approval,
        what: "Ship the release today?".into(),
        ask: "yes or no".into(),
        unblocks: "the release".into(),
        options: vec![],
        gate_for: None,
        work_id: None,
    };
    let d = env.as_(&session("s1"), |tx, ctx| ops::decide::ask(tx, ctx, &ask));
    let obj = |env: &mut Env, id: &str| env.db.read(|r| r.weft_object(id)).unwrap();
    let o = obj(&mut env, &d.id).expect("a legacy ask");
    assert!(o.legacy && o.ty == "ask" && o.head.is_none());
    assert_eq!((o.state["state"].as_str(), o.state["kind"].as_str()), (Some("open"), Some("gate")));
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &d.id, "yes"));
    let o = obj(&mut env, &d.id).unwrap();
    assert_eq!((o.state["state"].as_str(), o.state["answer"].as_str()), (Some("confirmed"), Some("yes")));
    let as_ask: fold::Obj = serde_json::from_value(o.state.clone()).unwrap();
    assert!(matches!(as_ask, fold::Obj::Ask(a) if a.legacy), "the same type as a hub-judged ask");
    env.as_(&human(), |tx, ctx| ops::decide::done(tx, ctx, &d.id));
    assert_eq!(obj(&mut env, &d.id).unwrap().state["state"], "closed");
    let before = objects(&mut env);
    env.db.write(|tx| tx.weft_clear_objects()).unwrap();
    let report = env.as_(&human(), |tx, ctx| ops::rebuild::rebuild(tx, ctx));
    assert!(report.events > 0);
    assert_eq!(objects(&mut env), before, "the aliases fold the old events again on replay");
}

/// The outbox keeps ops made here in the device's chain order until the hub's verdict on each comes back.
#[test]
fn the_outbox_holds_ops_until_judged_and_follows_the_chain() {
    let mut env = Env::new("weft-local-outbox");
    let mut s = space();
    let next = env.db.read(|r| local::next_seq(r, LAPTOP)).unwrap();
    assert_eq!(next, (1, None));
    let one = s.kaze.op(&s.hub, "claim.take", "clm_o1", json!({"item": "itm_o"}), &[]);
    let two = s.kaze.op(&s.hub, "claim.take", "clm_o2", json!({"item": "itm_o"}), &[]);
    let now = env.now();
    env.db.write(|tx| local::queue(tx, SPACE, &one, now)).unwrap();
    let skipped = env.db.write(|tx| local::queue(tx, SPACE, &s.kaze.op(&s.hub, "claim.take", "clm_x", json!({"item": "i"}), &[]), now));
    assert!(skipped.is_err(), "author_seq 3 can't follow 1");
    env.db.write(|tx| local::queue(tx, SPACE, &two, now)).unwrap();
    assert_eq!(env.db.read(|r| local::next_seq(r, LAPTOP)).unwrap(), (3, Some(id::cid(&two).unwrap())));
    let outbox = env.db.read(|r| r.weft_outbox(SPACE)).unwrap();
    assert_eq!(outbox.iter().map(|o| o["author_seq"].as_u64().unwrap()).collect::<Vec<_>>(), [1, 2]);
    for sub in &outbox {
        s.hub.submit(sub).unwrap();
    }
    let got = receive(&mut env, &s.hub, ANA);
    assert_eq!(got.judged.len(), 2);
    assert!(got.judged.iter().all(|(_, st)| st == "accepted"));
    assert!(env.db.read(|r| r.weft_outbox(SPACE)).unwrap().is_empty(), "judged ops leave the outbox");
    let rejected = s.mia.op(&s.hub, "claim.release", "clm_o1", json!({}), &[("clm_o1", &head(&s, "clm_o1"))]);
    assert_eq!(s.hub.submit(&rejected).unwrap().verdict, Verdict::Rejected(loom::weft::verdict::Reject::NotAuthorised));
    receive(&mut env, &s.hub, MIA);
    let ev = env.db.read(|r| r.events(&loom::store::EventQuery { kinds: vec!["claim.release".into()], ..Default::default() })).unwrap();
    assert_eq!(ev.len(), 1, "mia sees her own rejection");
    assert_eq!(local::status_of(&ev[0].data["verdict"]), "rejected:not_authorised");
    assert_eq!(objects(&mut env).iter().find(|o| o.obj == "clm_o1").unwrap().state["released"], json!(false), "nothing changed");
}
