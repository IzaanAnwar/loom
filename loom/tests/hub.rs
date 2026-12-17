//! CER-561 proofs: two local looms and a hub on loopback. An outcome assigned on the team board reaches the
//! engineer's laptop as a parent item with the same id; its local children's PR, merge, QA deploy and prod release
//! roll it up, and it closes only when every child is in prod. A laptop offline for a while queues and catches up
//! without duplicates; a revoked token gets 401; nothing outside the outbound rules reaches the hub (asserted on the
//! hub's own tables); the team room's envelopes move over HTTP; the Jira sync runs once on the hub.

mod common;

use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Value, json};

use common::{T0, temp_dir};
use loom::cli::app::{App, Caller};
use loom::clock::{Clock, FixedClock, Ts};
use loom::config::Config;
use loom::domain::event::{NewEvent, ty};
use loom::domain::input::{DecisionAsk, EvidenceAdd, WorkCreate};
use loom::domain::model::*;
use loom::domain::ops;
use loom::domain::team::{Address, Envelope, TeamKind, TeamTransport};
use loom::hub::model::Outcome;
use loom::hub::{self, HubConfig, HubState};
use loom::link::{self, HttpTransport, Linked};
use loom::store::hub::{HubStore, SqliteHub};
use loom::store::{Db, Store};

const TEST_CONFIG: &str = include_str!("../fixtures/test-loom.toml");

struct At(Ts);
impl Clock for At {
    fn now(&self) -> Ts {
        self.0
    }
}

struct Hub {
    url: String,
    db: Arc<SqliteHub>,
    dir: PathBuf,
}

impl Drop for Hub {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn start_hub(name: &str) -> Hub {
    let dir = temp_dir(name);
    let db = Arc::new(SqliteHub::open(&dir.join("hub.db")).unwrap());
    let state = Arc::new(HubState {
        db: db.clone(),
        cfg: HubConfig { prefix: "TEAM".into() },
        clock: Box::new(At(T0.parse().unwrap())),
    });
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    l.set_nonblocking(true).unwrap();
    let url = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
    std::thread::spawn(move || hub::serve_on(l, state));
    Hub { url, db, dir }
}

fn laptop(dir: &PathBuf, name: &str) -> App {
    let d = dir.join(name);
    std::fs::create_dir_all(&d).unwrap();
    App {
        db: Db::open(&d.join("loom.db")).unwrap(),
        cfg: Config::parse(TEST_CONFIG, "test").unwrap(),
        clock: Box::new(FixedClock::new(T0.parse().unwrap())),
        caller: Caller::default(),
        json: false,
    }
}

fn person(h: &Hub, id: &str) -> String {
    let now: Ts = T0.parse().unwrap();
    h.db.upsert_person(&loom::hub::model::Person {
        id: id.into(),
        name: None,
        email: Some(format!("{id}@acme.example")),
        issuer: None,
        subject: None,
        created_at: now,
    })
    .unwrap();
    hub::issue_token(&*h.db, id, "laptop", now).unwrap().1
}

fn link_to(app: &mut App, h: &Hub, who: &str) {
    let l = Linked { url: h.url.clone(), person: who.into(), prefix: "TEAM".into() };
    app.write(Source::Cli, |tx, _| link::set_linked(tx, &l)).unwrap();
}

fn work(app: &mut App, title: &str, parent: Option<&str>) -> String {
    let input = WorkCreate {
        title: title.into(),
        kind: Some(WorkType::Feature),
        repo: Some("acme-app".into()),
        parent_id: parent.map(str::to_string),
        horizon: Some(Horizon::Now),
        ..Default::default()
    };
    app.write(Source::Cli, |tx, ctx| ops::work::create(tx, ctx, &input)).unwrap().work.id
}

fn gh(app: &mut App, kind: &str, work: &str, url: &str, data: Value) {
    let ev = NewEvent::new(kind, "service:gh", Source::Sync).work(Some(work)).subject(url).data(data);
    let ev = ev.dedupe(format!("{kind}:{url}"));
    app.write(Source::Sync, |tx, ctx| {
        if tx.actor("service:gh")?.is_none() {
            tx.upsert_actor(&Actor {
                id: "service:gh".into(),
                kind: ActorKind::Service,
                name: None,
                gh_login: None,
                linear_id: None,
                is_self: false,
            })?;
        }
        ops::emit(tx, ctx, ev).map(|_| ())
    })
    .unwrap();
}

/// Takes a child from a PR to prod through the facts loom reads: PR opened, merged, deployed to QA, released.
fn ship(app: &mut App, child: &str, n: i64) {
    let url = format!("https://github.com/acme/acme-app/pull/{n}");
    let merge = format!("{:040x}", n * 7919);
    let mut pr = Pr {
        url: url.clone(),
        repo: "acme/acme-app".into(),
        number: n,
        author_id: None,
        branch: Some(format!("{}-x", child.to_lowercase())),
        base: Some("main".into()),
        work_id: Some(child.into()),
        also_work: vec![],
        title: Some("the change".into()),
        state: PrState::Open,
        review: PrReview::None,
        awaiting: PrAwaiting::None,
        review_rounds: 2,
        ci: CiState::Success,
        checks: json!([]),
        head_sha: Some(format!("{:040x}", n)),
        merge_sha: None,
        opened_at: Some(T0.parse().unwrap()),
        merged_at: None,
        synced_at: T0.parse().unwrap(),
        detail: Default::default(),
    };
    app.write(Source::Sync, |tx, _| tx.upsert_pr(&pr)).unwrap();
    gh(app, ty::PR_OPENED, child, &url, json!({}));
    pr.state = PrState::Merged;
    pr.merge_sha = Some(merge.clone());
    pr.merged_at = Some(T0.parse().unwrap());
    app.write(Source::Sync, |tx, _| tx.upsert_pr(&pr)).unwrap();
    gh(app, ty::PR_MERGED, child, &url, json!({"merge_sha": merge}));
    let qa = EvidenceAdd {
        work_id: child.into(),
        kind: EvidenceKind::QaDeploy,
        proof_n: None,
        revision: Some(merge.clone()),
        reference: Some("https://github.com/acme/acme-app/actions/runs/1".into()),
        body_md: "deployed".into(),
        ok: true,
        flags: vec![],
    };
    app.write(Source::Sync, |tx, ctx| ops::evidence::add(tx, ctx, &qa)).unwrap();
    let rel = Release {
        id: format!("REL-{n}"),
        tags: [("app".to_string(), format!("rel-v0.1.{n}"))].into(),
        recorded_at: T0.parse().unwrap(),
        verified_at: None,
        work_ids: vec![child.into()],
        merged_into: None,
        rollback: Default::default(),
    };
    app.write(Source::Cli, |tx, ctx| {
        tx.insert_release(&rel, n)?;
        let ev = ctx.event(ty::RELEASE_RECORDED).subject(rel.id.clone()).data(json!({"work_ids": [child], "prs": [url]}));
        ops::emit(tx, ctx, ev).map(|_| ())
    })
    .unwrap();
}

fn stage(app: &mut App, id: &str) -> Stage {
    app.read(|r, _| ops::need_work(r, id)).unwrap().stage
}

fn hub_facts(h: &Hub) -> Vec<loom::hub::model::Fact> {
    h.db.facts_since(&loom::hub::FACT_KINDS, "2000-01-01T00:00:00Z".parse().unwrap()).unwrap()
}

/// CER-654 (D-1023): a merge gate an agent answered, the owner answered Hold, or loom dropped when its PR closed and
/// that holds again on reopen, waits on the owner on the team hub too, never "answered"; the owner's own yes clears it.
#[test]
fn the_hub_shows_a_held_merge_gate_as_waiting_on_the_owner() {
    let h = start_hub("hub-held-gate");
    let ana = person(&h, "acme-ana");
    let now: Ts = T0.parse().unwrap();
    hub::create_outcome(&*h.db, "TEAM", "acme-lead", "Invoices export", Some("acme-app".into()), Some("acme-ana".into()), now)
        .unwrap();
    let mut a = laptop(&h.dir, "a");
    link_to(&mut a, &h, "acme-ana");
    let to_a = HttpTransport::new(&h.url, &ana);
    link::pass(&mut a, &to_a, &link::rules::AllowList).unwrap();
    let c1 = work(&mut a, "the task", Some("TEAM-1"));
    let url = "https://github.com/acme/acme-app/pull/77".to_string();
    let mut pr = Pr {
        url: url.clone(),
        repo: "acme/acme-app".into(),
        number: 77,
        author_id: None,
        branch: Some("x".into()),
        base: Some("main".into()),
        work_id: Some(c1.clone()),
        also_work: vec![],
        title: Some("the change".into()),
        state: PrState::Open,
        review: PrReview::None,
        awaiting: PrAwaiting::None,
        review_rounds: 1,
        ci: CiState::Success,
        checks: json!([]),
        head_sha: Some(format!("{:040x}", 77)),
        merge_sha: None,
        opened_at: Some(now),
        merged_at: None,
        synced_at: now,
        detail: Default::default(),
    };
    a.write(Source::Sync, |tx, _| tx.upsert_pr(&pr)).unwrap();
    let ask = DecisionAsk {
        kind: DecisionKind::Approval,
        what: "Merge gate: acme-app#77 changes billing paths".into(),
        ask: "Approve the merge?".into(),
        unblocks: format!("the merge of acme-app#77 ({url})"),
        options: vec!["Approve".into(), "Hold".into()],
        gate_for: Some(GateFor::Merge),
        work_id: Some(c1.clone()),
    };
    let d = a.write(Source::Cli, |tx, ctx| ops::decide::ask(tx, ctx, &ask)).unwrap();
    let waiting = |a: &mut App| {
        while link::pass(a, &to_a, &link::rules::AllowList).unwrap().facts > 0 {}
        let b = hub::board::board(&*h.db, now).unwrap();
        b.outcomes.iter().find(|v| v.outcome.id == "TEAM-1").unwrap().waiting_on_owner
    };
    assert_eq!(waiting(&mut a), 1, "asked");

    // (A non-owner's yes holds the same way: gate_stage's owner-only test checks `merge_gate_holds` on it.)
    let holds = |a: &mut App, id: &str| a.read(|r, _| ops::gate::merge_gate_holds(r, &ops::need_decision(r, id)?)).unwrap();
    // The owner holds it: still waiting on the owner. The owner's own yes clears it.
    a.write(Source::Cli, |tx, ctx| ops::decide::answer(tx, ctx, &d.id, "Hold").map(|_| ())).unwrap();
    assert!(holds(&mut a, &d.id));
    assert_eq!(waiting(&mut a), 1, "Hold keeps it waiting");
    a.write(Source::Cli, |tx, ctx| {
        ops::decide::supersede(tx, ctx, &d.id, "Approve", "the owner approves", &Default::default()).map(|_| ())
    })
    .unwrap();
    assert!(!holds(&mut a, &d.id));
    assert_eq!(waiting(&mut a), 0, "the owner approved");

    // A second PR's gate: loom drops it when the PR closes, and it holds again once the PR reopens.
    let url2 = "https://github.com/acme/acme-app/pull/78".to_string();
    pr.url = url2.clone();
    pr.number = 78;
    a.write(Source::Sync, |tx, _| tx.upsert_pr(&pr)).unwrap();
    let ask2 = DecisionAsk { unblocks: format!("the merge of acme-app#78 ({url2})"), what: "Merge gate: acme-app#78 changes billing paths".into(), ..ask };
    let d2 = a.write(Source::Cli, |tx, ctx| ops::decide::ask(tx, ctx, &ask2)).unwrap();
    assert_eq!(waiting(&mut a), 1);
    pr.state = PrState::Closed;
    a.write(Source::Sync, |tx, _| tx.upsert_pr(&pr)).unwrap();
    a.write(Source::Sync, |tx, ctx| ops::gate::retire_closed_pr(tx, ctx, &url2)).unwrap();
    assert_eq!(waiting(&mut a), 0, "closed: nothing to merge");
    a.clock = Box::new(FixedClock::new(now.plus(std::time::Duration::from_secs(3600))));
    pr.state = PrState::Open;
    a.write(Source::Sync, |tx, _| tx.upsert_pr(&pr)).unwrap();
    gh(&mut a, ty::PR_UPDATED, &c1, &url2, json!({"changed": ["state"]}));
    assert!(holds(&mut a, &d2.id));
    assert_eq!(waiting(&mut a), 1, "reopened: waiting on the owner again");
}

#[test]
fn an_assigned_outcome_reaches_the_laptop_rolls_up_from_facts_and_closes_only_in_prod() {
    let h = start_hub("hub-e2e");
    let ana = person(&h, "acme-ana");
    let ben = person(&h, "acme-ben");
    let now: Ts = T0.parse().unwrap();
    let o = hub::create_outcome(&*h.db, "TEAM", "acme-lead", "Invoices export", Some("acme-app".into()), Some("acme-ana".into()), now)
        .unwrap();
    assert_eq!(o.id, "TEAM-1");

    let mut a = laptop(&h.dir, "a");
    link_to(&mut a, &h, "acme-ana");
    let to_a = HttpTransport::new(&h.url, &ana);
    let p = link::pass(&mut a, &to_a, &link::rules::AllowList).unwrap();
    assert_eq!(p.adopted, vec!["TEAM-1".to_string()], "{p:?}");
    let mirror = a.read(|r, _| ops::need_work(r, "TEAM-1")).unwrap();
    assert_eq!(mirror.title, "Invoices export", "one id across boards");

    // Two agent tasks under it, and a private item of ana's own that never leaves the laptop.
    let c1 = work(&mut a, "private wording of the first task", Some("TEAM-1"));
    let c2 = work(&mut a, "private wording of the second task", Some("TEAM-1"));
    // CER-638: ana keeps one repo private.
    a.cfg.link.private.repos = vec!["acme-side".into()];
    let side = WorkCreate {
        title: "ana's side project".into(),
        kind: Some(WorkType::Feature),
        repo: Some("acme-side".into()),
        horizon: Some(Horizon::Now),
        ..Default::default()
    };
    let mine = a.write(Source::Cli, |tx, ctx| ops::work::create(tx, ctx, &side)).unwrap().work.id;
    ship(&mut a, &mine, 90);
    let ask = DecisionAsk {
        kind: DecisionKind::Decision,
        what: "secret wording of a question to the owner".into(),
        ask: "Ship the export with the old format?".into(),
        unblocks: "the export".into(),
        options: vec!["Approve".into(), "Hold".into()],
        gate_for: None,
        work_id: Some(c1.clone()),
    };
    let d = a.write(Source::Cli, |tx, ctx| ops::decide::ask(tx, ctx, &ask)).unwrap();

    // The hub is out of reach for a while: the pass queues everything and says so.
    let dead = {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://127.0.0.1:{}", l.local_addr().unwrap().port())
    };
    let before = hub_facts(&h).len();
    let off = link::pass(&mut a, &HttpTransport::new(&dead, &ana), &link::rules::AllowList).unwrap();
    assert!(off.offline.is_some(), "{off:?}");
    assert_eq!(hub_facts(&h).len(), before, "nothing sent while offline");

    ship(&mut a, &c1, 11);
    assert_eq!(stage(&mut a, &c1), Stage::InProd, "the child's own facts put it in prod on the laptop");
    // Back online: the batch kept while offline goes first, exactly as prepared, then what happened since.
    let back = link::pass(&mut a, &to_a, &link::rules::AllowList).unwrap();
    assert!(back.offline.is_none() && back.facts > 0, "{back:?}");
    while link::pass(&mut a, &to_a, &link::rules::AllowList).unwrap().facts > 0 {}
    let sent = hub_facts(&h).len();
    // A lost answer: the laptop sends the same facts again; the hub keeps each once.
    a.write(Source::Cli, |tx, _| tx.set_meta("link.cursor", "0")).unwrap();
    while link::pass(&mut a, &to_a, &link::rules::AllowList).unwrap().facts > 0 {}
    assert_eq!(hub_facts(&h).len(), sent, "no duplicates on reconnect");

    // Nothing outside the outbound rules is in the hub's tables.
    let facts = hub_facts(&h);
    let all = serde_json::to_string(&facts).unwrap();
    assert!(facts.iter().all(|f| f.outcome_id.as_deref().is_none_or(|o| o == "TEAM-1") && f.person_id == "acme-ana"), "{all}");
    assert!(!facts.iter().any(|f| f.work_id.as_deref() == Some(mine.as_str())), "a private item stays home: {all}");
    // A part's title and the question's long form stay home; the short question goes (CER-638).
    for private in ["private wording", "side project", "Ship the export", "old format"] {
        assert!(!all.contains(private), "{private} reached the hub: {all}");
    }
    assert!(facts.iter().any(|f| f.kind == "decision.asked" && f.data["decision"] == json!(d.id)), "{all}");

    // Rolled up from facts: one child in prod and one planned is not shipped.
    let b = hub::board::board(&*h.db, now).unwrap();
    let v = b.outcomes.iter().find(|v| v.outcome.id == "TEAM-1").unwrap();
    // F-73: c2 is planned, so it is a child already; one child in prod and one planned is building, not shipped.
    assert_eq!(v.children.len(), 2, "c2 joined the outcome when it was created: {:?}", v.children);
    assert_eq!(v.stage, Stage::Building);
    assert_eq!(h.db.outcome("TEAM-1").unwrap().unwrap().closed_at, None, "a planned child keeps the outcome open");
    assert_eq!(v.waiting_on_owner, 1, "the question is open");
    // c2 starts: the outcome goes back to building and is not closed.
    let s = a.write(Source::Cli, |tx, ctx| ops::session::start(tx, ctx, "s-a", Some("/w"), "startup", None)).unwrap();
    let mut run = common::start(&c2);
    run.enforce = false;
    let who = Caller { session_id: Some(s.0.id.clone()), ..Default::default() };
    a.db.write(|tx| {
        let ctx = who.resolve(&*tx, &a.cfg, T0.parse().unwrap(), Source::Cli)?;
        ops::run::start(tx, &ctx, &run)?.map(|_| ())
    })
    .unwrap();
    link::pass(&mut a, &to_a, &link::rules::AllowList).unwrap();
    let o1: Outcome = h.db.outcome("TEAM-1").unwrap().unwrap();
    assert_eq!(o1.closed_at, None, "not every child is in prod");
    let b = hub::board::board(&*h.db, now).unwrap();
    let v = b.outcomes.iter().find(|v| v.outcome.id == "TEAM-1").unwrap();
    assert_eq!(v.stage, Stage::Building, "{:?}", v.children);
    let lane = b.lanes.iter().find(|l| l.person_id == "acme-ana").unwrap();
    assert!(lane.building.iter().any(|x| x.ends_with(&c2)) && lane.waiting_on_owner == vec!["TEAM-1".to_string()], "{lane:?}");

    // c2 ships too: the outcome closes.
    ship(&mut a, &c2, 12);
    link::pass(&mut a, &to_a, &link::rules::AllowList).unwrap();
    assert!(h.db.outcome("TEAM-1").unwrap().unwrap().closed_at.is_some(), "every child in prod closes it");

    // A revoked token gets 401, and the pass says so instead of queueing.
    let tokens = h.db.tokens_of("acme-ana").unwrap();
    assert!(h.db.revoke_token("acme-ana", &tokens[0].id, now).unwrap());
    let r = loom::hub::http::call("GET", &format!("{}/hub/v1/outcomes", h.url), Some(&ana), None, &[]).unwrap();
    assert_eq!(r.status, 401);
    let err = link::pass(&mut a, &to_a, &link::rules::AllowList).unwrap_err();
    assert!(err.message.contains("revoked or unknown"), "{}", err.message);
    let r = loom::hub::http::call("GET", &format!("{}/hub/v1/outcomes", h.url), Some("lhub_not-a-token"), None, &[]).unwrap();
    assert_eq!(r.status, 401);

    // The team room over HTTP: ana's envelope to ben, sent twice, pulled once; ana can't send as ben.
    let ana2 = hub::issue_token(&*h.db, "acme-ana", "second", now).unwrap().1;
    let env = Envelope {
        id: "01JTEAMENVELOPE0000000001".into(),
        from: Address { person: "acme-ana".into(), session: Some("Kaze".into()) },
        to: Address::parse("acme-ben").unwrap(),
        kind: TeamKind::Fyi,
        text: "heads-up: the export lands today".into(),
        work: Some("TEAM-1".into()),
        covered_by: None,
        reply_to: None,
        detail: None,
        shared_work: None,
        sent_at: now,
    };
    let mut ta = HttpTransport::new(&h.url, &ana2);
    ta.send(std::slice::from_ref(&env)).unwrap();
    ta.send(std::slice::from_ref(&env)).unwrap();
    let mut tb = HttpTransport::new(&h.url, &ben);
    let got = tb.pull("acme-ben", None).unwrap();
    assert_eq!(got.envelopes, vec![env.clone()]);
    let again = tb.pull("acme-ben", got.cursor.as_deref()).unwrap();
    assert!(again.envelopes.is_empty());
    assert!(ta.pull("acme-ana", None).unwrap().envelopes.is_empty(), "ana never gets ben's mail");
    let forged = Envelope { id: "01JTEAMENVELOPE0000000002".into(), from: Address::parse("acme-ben").unwrap(), ..env };
    assert!(ta.send(&[forged]).is_err(), "a laptop sends only as its person");
}

#[test]
fn reservations_hold_team_wide_and_insights_and_the_daily_report_read_the_facts() {
    let h = start_hub("hub-insights");
    let ana = person(&h, "acme-ana");
    let ben = person(&h, "acme-ben");
    let a = HttpTransport::new(&h.url, &ana);
    let b = HttpTransport::new(&h.url, &ben);
    let first = a.reserve("migration", "acme-app", None, Some("team-1-export")).unwrap();
    assert_eq!(first["reservation"]["key"], "1");
    let second = b.reserve("migration", "acme-app", None, None).unwrap();
    assert_eq!(second["reservation"]["key"], "2", "the next free number");
    let clash = b.reserve("migration", "acme-app", Some("1"), None).unwrap_err();
    assert!(clash.message.contains("acme-ana"), "{}", clash.message);
    a.reserve("area", "acme-app", Some("web/src/export"), None).unwrap();
    assert!(b.reserve("area", "acme-app", Some("web/src/export"), None).is_err());

    // Facts as laptops send them; numbers per team, repo and person.
    let now: Ts = T0.parse().unwrap();
    let at = |mins: u64| now.plus(std::time::Duration::from_secs(mins * 60));
    let o = hub::create_outcome(&*h.db, "TEAM", "acme-lead", "Alerts", Some("acme-api".into()), Some("acme-ben".into()), now)
        .unwrap();
    let f = |id: &str, kind: &str, data: Value, mins: u64| loom::hub::model::Fact {
        id: id.into(),
        person_id: String::new(),
        kind: kind.into(),
        outcome_id: Some(o.id.clone()),
        work_id: Some("ENG-7".into()),
        repo: Some("acme-api".into()),
        at: at(mins),
        data,
    };
    b.push_facts(&[
        f("e1", "pr.merged", json!({"pr": "https://github.com/acme/acme-api/pull/3", "review_rounds": 3, "revert": false}), 10),
        f("e2", "pr.merged", json!({"pr": "https://github.com/acme/acme-api/pull/4", "review_rounds": 1, "revert": true}), 20),
        f("e3", "mistake.recorded", json!({"outcome": "escaped"}), 30),
        f("e4", "mistake.recorded", json!({"outcome": "caught"}), 31),
        f("e5", "run.usage", json!({"tokens": 5000}), 32),
        f("e6", "decision.asked", json!({"decision": "D-4"}), 40),
        f("e7", "decision.answered", json!({"decision": "D-4"}), 160),
        f("e8", "item.stage", json!({"stage": "in_prod", "since": at(200), "prs": []}), 200),
    ])
    .unwrap();
    assert!(
        b.push_facts(&[f("e9", "transcript.line", json!({"text": "x"}), 1)]).is_err(),
        "the hub refuses kinds it doesn't keep"
    );
    let i = hub::insights::insights(&*h.db, now, at(24 * 60)).unwrap();
    let ben_n = &i.people["acme-ben"];
    assert_eq!((ben_n.merged, ben_n.reverts, ben_n.released), (2, 1, 1));
    assert_eq!(ben_n.review_rounds_avg, Some(2.0));
    assert_eq!((ben_n.mistakes_escaped, ben_n.mistakes_caught), (1, 1));
    assert_eq!(ben_n.tokens_per_merge, Some(2500.0));
    assert_eq!(ben_n.waiting_on_people_h, 2.0);
    assert_eq!(ben_n.assigned_to_released_h, Some(200.0 / 60.0), "assigned at T0, closed when the child reached prod");
    assert_eq!(i.repos["acme-api"].merged, 2);
    assert_eq!(i.team.merged, 2);

    let day: Ts = format!("{}T00:00:00Z", &T0[..10]).parse().unwrap();
    let r = hub::insights::daily(&*h.db, day).unwrap();
    assert_eq!(r.merged.len(), 2);
    assert!(r.text.contains("2 merged") && r.text.contains("1 in prod"), "{}", r.text);
}

/// The hub keeps Jira in sync once for the team (the laptop's sync is per laptop): one story per card that asks,
/// created once, its status moved from the rolled-up stage. Through the binary and the Jira fake (`fixtures/jira`).
#[cfg(unix)] // a fake acli symlinked onto PATH
#[test]
fn the_hub_runs_the_jira_sync_once_for_the_team() {
    let dir = temp_dir("hub-jira");
    let db_path = dir.join("hub.db");
    let now: Ts = T0.parse().unwrap();
    {
        let db = SqliteHub::open(&db_path).unwrap();
        let o = hub::create_outcome(&db, "TEAM", "acme-lead", "Invoices export", None, None, now).unwrap();
        // CER-646: the sync makes a story only for a card that asked for one.
        db.set_card_jira(&o.id, true, false, None).unwrap();
    }
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::os::unix::fs::symlink(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures/jira/fake-acli.py"), bin.join("acli"))
        .unwrap();
    std::fs::write(dir.join("state.json"), json!({"site": "acme.example", "issues": {}}).to_string()).unwrap();
    let run = || {
        let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default());
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_loom"))
            .args(["--json", "hub", "jira", "--db", db_path.to_str().unwrap(), "--project", "ENG"])
            .env("PATH", path)
            .env("LOOM_NOW", T0)
            .env("FAKE_ACLI_STATE", dir.join("state.json"))
            .env("FAKE_ACLI_LOG", dir.join("acli.log"))
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    let first = run();
    assert_eq!(first["created"], json!(["TEAM-1"]), "{first}");
    let state = || serde_json::from_str::<Value>(&std::fs::read_to_string(dir.join("state.json")).unwrap()).unwrap();
    let issue = state()["issues"]["ENG-1"].clone();
    assert_eq!(issue["summary"], "TEAM-1 Invoices export");
    assert_eq!(issue["labels"], json!(["loom-team"]));
    assert_eq!(run()["created"], json!([]), "once per outcome");

    // A laptop's fact: the outcome's item is in prod, so the card moves to Done.
    let db = SqliteHub::open(&db_path).unwrap();
    db.insert_facts(&[loom::hub::model::Fact {
        id: "e1".into(),
        person_id: "acme-ana".into(),
        kind: "item.stage".into(),
        outcome_id: Some("TEAM-1".into()),
        work_id: Some("ENG-3".into()),
        repo: None,
        at: now,
        data: json!({"stage": "in_prod", "since": now}),
    }])
    .unwrap();
    let moved = run();
    assert_eq!(moved["moved"], json!(["TEAM-1 Done"]), "{moved}");
    assert_eq!(state()["issues"]["ENG-1"]["status"], "Done");
    // CER-646: the story the hub made names its card in the hub's fenced section; a laptop item under the card
    // writes nothing to Jira, and the hub never comments.
    let desc = state()["issues"]["ENG-1"]["description"].clone();
    let section = loom::hub::jira::section(Some(&desc)).unwrap_or_default();
    assert!(section.starts_with("TEAM-1 on the shared board: loom://item/shared:") && !section.contains("ENG-3"), "{desc}");
    assert!(moved.get("linked").is_none(), "{moved}");
    let log = std::fs::read_to_string(dir.join("acli.log")).unwrap();
    assert!(!log.contains("\"comment\""), "no Jira comments: {log}");
    // A one-off `loom hub jira` leaves the board's Jira project as the server set it (none here).
    assert_eq!(db.meta(loom::hub::cards::META_JIRA_PROJECT).unwrap(), None);
    let _ = std::fs::remove_dir_all(&dir);
}


/// F-68: a team outcome kept under its hub number (negated locally) never shifts local numbering.
#[test]
fn a_team_outcome_never_shifts_local_numbering() {
    let dir = temp_dir("hub-num");
    let mut a = laptop(&dir, "a");
    let input = WorkCreate { title: "Invoices export".into(), kind: Some(WorkType::Feature), ..Default::default() };
    a.write(Source::Sync, |tx, ctx| ops::work::create_team(tx, ctx, &input, "TEAM-12", 12)).unwrap();
    let id = work(&mut a, "a local task", Some("TEAM-12"));
    assert_eq!(id, format!("{}-1", a.cfg.work.prefix), "the first local item is number 1");
    let second = work(&mut a, "another local task", None);
    assert_eq!(second, format!("{}-2", a.cfg.work.prefix));
    let ids: Vec<String> = a
        .read(|r, _| r.works(&loom::store::WorkQuery::default()))
        .unwrap()
        .into_iter()
        .map(|w| w.id)
        .collect();
    assert_eq!(ids.last().map(String::as_str), Some("TEAM-12"), "team items list after local ones: {ids:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// F-69: an item's latest stage rolls up however long its history is (no silent cap on the facts read).
#[test]
fn the_latest_stage_rolls_up_after_a_long_history() {
    let h = start_hub("hub-long");
    let now: Ts = T0.parse().unwrap();
    hub::create_outcome(&*h.db, "TEAM", "acme-lead", "Alerts", None, None, now).unwrap();
    let mut facts = Vec::new();
    for n in 0..5_001u64 {
        let at = now.plus(std::time::Duration::from_secs(n));
        let stage = if n == 5_000 { "in_prod" } else { "on_qa" };
        facts.push(loom::hub::model::Fact {
            id: format!("e{n}"),
            person_id: "acme-ana".into(),
            kind: "item.stage".into(),
            outcome_id: Some("TEAM-1".into()),
            work_id: Some("ENG-1".into()),
            repo: None,
            at,
            data: json!({"stage": stage, "since": at}),
        });
    }
    for chunk in facts.chunks(1_000) {
        h.db.insert_facts(chunk).unwrap();
    }
    hub::board::settle(&*h.db, &["TEAM-1".to_string()], now).unwrap();
    let b = hub::board::board(&*h.db, now).unwrap();
    let v = b.outcomes.iter().find(|v| v.outcome.id == "TEAM-1").unwrap();
    assert_eq!(v.children.len(), 1);
    assert_eq!(v.children[0].stage, Stage::InProd, "the 5,001st fact counts");
    assert!(h.db.outcome("TEAM-1").unwrap().unwrap().closed_at.is_some());
}

/// F-70: a migration number is one number however it is written: `01` is `1`.
#[test]
fn migration_reservations_are_canonical_numbers() {
    let h = start_hub("hub-mig");
    let a = HttpTransport::new(&h.url, &person(&h, "acme-ana"));
    let b = HttpTransport::new(&h.url, &person(&h, "acme-ben"));
    a.reserve("migration", "acme-web", Some("1"), None).unwrap();
    let clash = b.reserve("migration", "acme-web", Some("01"), None).unwrap_err();
    assert!(clash.message.contains("acme-ana"), "{}", clash.message);
    assert!(b.reserve("migration", "acme-web", Some("x1"), None).is_err(), "not a number");
    assert!(h.db.reservations(Some("acme-web")).unwrap().iter().all(|r| r.key == "1"), "stored canonical");
    let release = |token: &str| {
        let r = loom::hub::http::call(
            "DELETE",
            &format!("{}/hub/v1/reservations", h.url),
            Some(token),
            Some(&json!({"kind": "migration", "repo": "acme-web", "key": "001"})),
            &[],
        )
        .unwrap();
        r.json().unwrap()["released"].clone()
    };
    assert_eq!(release(&person(&h, "acme-ben")), json!(false), "only its holder releases it");
    assert_eq!(release(&person(&h, "acme-ana")), json!(true), "`001` releases `1`");
    assert!(h.db.reservations(Some("acme-web")).unwrap().is_empty());

}

/// One plain HTTP request to a loopback server: status, headers (lower-cased names) and body.
fn raw(url: &str, method: &str, path: &str, cookie: Option<&str>) -> (u16, Vec<(String, String)>, String) {
    use std::io::{Read, Write};
    let addr = url.trim_start_matches("http://");
    let mut s = std::net::TcpStream::connect(addr).unwrap();
    let cookie = cookie.map(|c| format!("Cookie: {c}\r\n")).unwrap_or_default();
    write!(s, "{method} {path} HTTP/1.1\r\nHost: {addr}\r\n{cookie}Connection: close\r\n\r\n").unwrap();
    let mut buf = String::new();
    s.read_to_string(&mut buf).unwrap();
    let (head, body) = buf.split_once("\r\n\r\n").unwrap_or((&buf, ""));
    let mut lines = head.lines();
    let status = lines.next().and_then(|l| l.split_whitespace().nth(1)).and_then(|c| c.parse().ok()).unwrap_or(0);
    let headers = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
        .collect();
    (status, headers, body.to_string())
}

#[test]
fn the_native_hub_has_no_browser_pages() {
    let h = start_hub("native-hub");
    for path in ["/hub", "/hub/board/TEAM-12", "/hub/people", "/hub/api/me", "/api/render", "/hub/login", "/hub/callback"] {
        assert_eq!(raw(&h.url, "GET", path, None).0, 404, "{path}");
    }
    assert_eq!(raw(&h.url, "GET", "/hub/v1/insights", None).0, 401);
}

/// CER-746: `loom hub cards` reads the team board with the laptop's token: id, title, assignee, column, target
/// date and link, filtered by column or person; cancelled cards are left out, and a browser cookie is no token.
#[test]
fn a_laptop_lists_the_hub_cards_with_its_token() {
    let h = start_hub("hub-cards");
    let token = person(&h, "acme-ana");
    person(&h, "acme-ben");
    let now: Ts = T0.parse().unwrap();
    for (title, to) in [("Export", "acme-ana"), ("Import", "acme-ben"), ("Dropped", "acme-ana")] {
        hub::create_outcome(&*h.db, "TEAM", "acme-lead", title, None, Some(to.into()), now).unwrap();
    }
    hub::cards::end(&*h.db, hub::cards::HUB_ADMIN, "TEAM-3", hub::cards::CANCELLED, "not needed", now).unwrap();
    let mut a = laptop(&h.dir, "a");
    link_to(&mut a, &h, "acme-ana");
    std::fs::write(a.db.path().parent().unwrap().join(link::TOKEN_FILE), &token).unwrap();

    let out = link::cards(&mut a, Some("shaping"), None).unwrap();
    let ids: Vec<&str> = out.json["cards"].as_array().unwrap().iter().map(|c| c["id"].as_str().unwrap()).collect();
    assert_eq!(ids.len(), 2, "{}", out.text);
    assert!(ids.iter().all(|id| id.parse::<loom::contract::SharedId>().is_ok()));
    let first = &out.json["cards"][0];
    assert_eq!((first["title"].as_str(), first["assignee"].as_str()), (Some("Export"), Some("acme-ana")));
    assert_eq!(first["link"].as_str(), Some(format!("loom://item/{}", ids[0]).as_str()));
    assert!(out.text.contains("Import  (acme-ben, shaping)"));
    let ben = link::cards(&mut a, None, Some("acme-ben")).unwrap();
    assert_eq!(ben.json["cards"].as_array().unwrap().len(), 1, "{}", ben.text);
    assert_eq!(link::cards(&mut a, Some("shipped"), None).unwrap().text, "no cards on the hub match");

    let (status, _, _) = raw(&h.url, "GET", "/hub/v1/cards", None);
    assert_eq!(status, 401, "no token, no board");
}

/// F-78: moving a subtree moves every item in it: TEAM-1 → ENG-1 → ENG-2, then ENG-1 under TEAM-2.
#[test]
fn moving_a_subtree_moves_every_item_in_it() {
    let h = start_hub("hub-subtree");
    let ana = person(&h, "acme-ana");
    let now: Ts = T0.parse().unwrap();
    for t in ["Export", "Import"] {
        hub::create_outcome(&*h.db, "TEAM", "acme-lead", t, None, Some("acme-ana".into()), now).unwrap();
    }
    let mut a = laptop(&h.dir, "a");
    link_to(&mut a, &h, "acme-ana");
    let to_a = HttpTransport::new(&h.url, &ana);
    link::pass(&mut a, &to_a, &link::rules::AllowList).unwrap();
    let parent = work(&mut a, "first part", Some("TEAM-1"));
    let child = work(&mut a, "second part", Some(&parent));
    link::pass(&mut a, &to_a, &link::rules::AllowList).unwrap();
    let ids = |o: &str| -> Vec<String> { h.db.outcome_items(o).unwrap().into_iter().map(|i| i.work_id).collect() };
    assert_eq!(ids("TEAM-1"), vec![parent.clone(), child.clone()]);
    let edit = loom::domain::input::WorkEdit { parent_id: Some(Some("TEAM-2".into())), ..Default::default() };
    a.write(Source::Cli, |tx, ctx| ops::work::edit(tx, ctx, &parent, &edit)).unwrap();
    link::pass(&mut a, &to_a, &link::rules::AllowList).unwrap();
    assert!(ids("TEAM-1").is_empty(), "both left TEAM-1: {:?}", ids("TEAM-1"));
    assert_eq!(ids("TEAM-2"), vec![parent, child], "both joined TEAM-2");
}


/// Round 3: a subtree moves whole, however many items it holds (no silent cut at a page size).
#[test]
fn a_large_subtree_moves_whole() {
    let h = start_hub("hub-subtree-large");
    let ana = person(&h, "acme-ana");
    let now: Ts = T0.parse().unwrap();
    for t in ["Export", "Import"] {
        hub::create_outcome(&*h.db, "TEAM", "acme-lead", t, None, Some("acme-ana".into()), now).unwrap();
    }
    let mut a = laptop(&h.dir, "a");
    link_to(&mut a, &h, "acme-ana");
    let to_a = HttpTransport::new(&h.url, &ana);
    link::pass(&mut a, &to_a, &link::rules::AllowList).unwrap();
    let root = work(&mut a, "the export", Some("TEAM-1"));
    for n in 0..205 {
        work(&mut a, &format!("part {n}"), Some(&root));
    }
    while link::pass(&mut a, &to_a, &link::rules::AllowList).unwrap().facts > 0 {}
    assert_eq!(h.db.outcome_items("TEAM-1").unwrap().len(), 206);
    let edit = loom::domain::input::WorkEdit { parent_id: Some(Some("TEAM-2".into())), ..Default::default() };
    a.write(Source::Cli, |tx, ctx| ops::work::edit(tx, ctx, &root, &edit)).unwrap();
    while link::pass(&mut a, &to_a, &link::rules::AllowList).unwrap().facts > 0 {}
    assert_eq!(h.db.outcome_items("TEAM-1").unwrap().len(), 0, "every item left TEAM-1");
    assert_eq!(h.db.outcome_items("TEAM-2").unwrap().len(), 206, "every item joined TEAM-2");
}

/// Round 3: one ancestry rule for joins and later facts: an item three levels under an outcome is its child, and
/// its later stage changes reach it (TEAM-2 → ENG-1 → ENG-2 → ENG-3).
#[test]
fn a_deep_item_keeps_reporting_to_its_outcome() {
    let h = start_hub("hub-deep");
    let ana = person(&h, "acme-ana");
    let now: Ts = T0.parse().unwrap();
    for t in ["Export", "Import"] {
        hub::create_outcome(&*h.db, "TEAM", "acme-lead", t, None, Some("acme-ana".into()), now).unwrap();
    }
    let mut a = laptop(&h.dir, "a");
    link_to(&mut a, &h, "acme-ana");
    let to_a = HttpTransport::new(&h.url, &ana);
    link::pass(&mut a, &to_a, &link::rules::AllowList).unwrap();
    let e1 = work(&mut a, "level one", Some("TEAM-1"));
    let e2 = work(&mut a, "level two", Some(&e1));
    let e3 = work(&mut a, "level three", Some(&e2));
    let edit = loom::domain::input::WorkEdit { parent_id: Some(Some("TEAM-2".into())), ..Default::default() };
    a.write(Source::Cli, |tx, ctx| ops::work::edit(tx, ctx, &e1, &edit)).unwrap();
    link::pass(&mut a, &to_a, &link::rules::AllowList).unwrap();
    let s = a.write(Source::Cli, |tx, ctx| ops::session::start(tx, ctx, "s-deep", Some("/w"), "startup", None)).unwrap();
    let mut run = common::start(&e3);
    run.enforce = false;
    let who = Caller { session_id: Some(s.0.id.clone()), ..Default::default() };
    a.db.write(|tx| {
        let ctx = who.resolve(&*tx, &a.cfg, T0.parse().unwrap(), Source::Cli)?;
        ops::run::start(tx, &ctx, &run)?.map(|_| ())
    })
    .unwrap();
    link::pass(&mut a, &to_a, &link::rules::AllowList).unwrap();
    let items = h.db.outcome_items("TEAM-2").unwrap();
    let deep = items.iter().find(|i| i.work_id == e3).expect("ENG-3 is under TEAM-2");
    assert_eq!(deep.stage, "building", "its later stage change reached the hub: {items:?}");
}

/// Final review: the Jira sync writes only its own columns. A reassignment and a close that land while it waits on
/// Jira are kept, and the card it made isn't made again.
#[test]
fn the_jira_sync_never_undoes_a_reassignment_or_a_close_made_while_it_waited() {
    struct Racing<'a> {
        db: &'a SqliteHub,
        now: Ts,
        created: usize,
    }
    impl loom::hub::jira::Cards for Racing<'_> {
        fn create(&mut self, _c: &loom::jira::acli::Create) -> Result<String, String> {
            self.created += 1;
            if self.created == 1 {
                // While the sync waits on Jira: the outcome is reassigned and its only item reaches prod.
                hub::assign_outcome(self.db, "TEAM-1", Some("acme-ben".into()), self.now).unwrap();
                self.db
                    .insert_facts(&[loom::hub::model::Fact {
                        id: "p1".into(),
                        person_id: "acme-ben".into(),
                        kind: "item.stage".into(),
                        outcome_id: Some("TEAM-1".into()),
                        work_id: Some("ENG-4".into()),
                        repo: None,
                        at: self.now,
                        data: json!({"stage": "in_prod", "since": self.now}),
                    }])
                    .unwrap();
                hub::board::settle(self.db, &["TEAM-1".to_string()], self.now).unwrap();
            }
            Ok(format!("ENG-{}", 90 + self.created))
        }
        fn transition(&mut self, _key: &str, _status: &str) -> Result<(), String> {
            Ok(())
        }
    }
    let dir = temp_dir("hub-jira-race");
    let db = SqliteHub::open(&dir.join("hub.db")).unwrap();
    let now: Ts = T0.parse().unwrap();
    for p in ["acme-ana", "acme-ben"] {
        db.upsert_person(&loom::hub::model::Person {
            id: p.into(),
            name: None,
            email: None,
            issuer: None,
            subject: None,
            created_at: now,
        })
        .unwrap();
    }
    let o = hub::create_outcome(&db, "TEAM", "acme-lead", "Alerts", None, Some("acme-ana".into()), now).unwrap();
    // CER-646: the sync makes a story only for a card that asked for one.
    db.set_card_jira(&o.id, true, false, None).unwrap();
    let mut cards = Racing { db: &db, now, created: 0 };
    loom::hub::jira::sync_with(&db, "ENG", "Story", now, &mut cards).unwrap();
    let o = db.outcome("TEAM-1").unwrap().unwrap();
    assert_eq!(o.assignee_id.as_deref(), Some("acme-ben"), "the reassignment stands");
    assert!(o.closed_at.is_some(), "the close stands");
    assert_eq!(o.jira_key.as_deref(), Some("ENG-91"));
    loom::hub::jira::sync_with(&db, "ENG", "Story", now, &mut cards).unwrap();
    assert_eq!(cards.created, 1, "the card is made once");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Final review: the outcome an item leaves is the one the hub was last told, not what the tree says at sync time.
/// Offline, C leaves P, then P moves under TEAM-2: C leaves TEAM-1, and only P joins TEAM-2.
#[test]
fn an_item_leaves_the_outcome_it_was_last_in_after_two_moves_offline() {
    let h = start_hub("hub-two-moves");
    let ana = person(&h, "acme-ana");
    let now: Ts = T0.parse().unwrap();
    for t in ["Export", "Import"] {
        hub::create_outcome(&*h.db, "TEAM", "acme-lead", t, None, Some("acme-ana".into()), now).unwrap();
    }
    let mut a = laptop(&h.dir, "a");
    link_to(&mut a, &h, "acme-ana");
    let to_a = HttpTransport::new(&h.url, &ana);
    link::pass(&mut a, &to_a, &link::rules::AllowList).unwrap();
    let p = work(&mut a, "the parent", Some("TEAM-1"));
    let c = work(&mut a, "the child", Some(&p));
    link::pass(&mut a, &to_a, &link::rules::AllowList).unwrap();
    let ids = |o: &str| -> Vec<String> { h.db.outcome_items(o).unwrap().into_iter().map(|i| i.work_id).collect() };
    assert_eq!(ids("TEAM-1"), vec![p.clone(), c.clone()]);
    let out = loom::domain::input::WorkEdit { parent_id: Some(None), ..Default::default() };
    a.write(Source::Cli, |tx, ctx| ops::work::edit(tx, ctx, &c, &out)).unwrap();
    let mv = loom::domain::input::WorkEdit { parent_id: Some(Some("TEAM-2".into())), ..Default::default() };
    a.write(Source::Cli, |tx, ctx| ops::work::edit(tx, ctx, &p, &mv)).unwrap();
    link::pass(&mut a, &to_a, &link::rules::AllowList).unwrap();
    assert!(ids("TEAM-1").is_empty(), "C and P left TEAM-1: {:?}", ids("TEAM-1"));
    assert_eq!(ids("TEAM-2"), vec![p]);
}

/// Final review: a fact the hub refuses (here a PR address that looks like it carries a token) is set aside on the
/// laptop with the hub's reason, the rest go, and the queue moves on instead of reading as "out of reach".
#[test]
fn a_refused_fact_is_set_aside_and_the_queue_moves_on() {
    let h = start_hub("hub-refused");
    let ana = person(&h, "acme-ana");
    let now: Ts = T0.parse().unwrap();
    hub::create_outcome(&*h.db, "TEAM", "acme-lead", "Export", None, Some("acme-ana".into()), now).unwrap();
    let mut a = laptop(&h.dir, "a");
    link_to(&mut a, &h, "acme-ana");
    let to_a = HttpTransport::new(&h.url, &ana);
    link::pass(&mut a, &to_a, &link::rules::AllowList).unwrap();
    let bad = work(&mut a, "a task", Some("TEAM-1"));
    let url = format!("https://github.com/acme/acme-app/pull/ghp_{}", "A1b2C3d4".repeat(5));
    gh(&mut a, ty::PR_OPENED, &bad, &url, json!({}));
    let good = work(&mut a, "another task", Some("TEAM-1"));
    let p = link::pass(&mut a, &to_a, &link::rules::AllowList).unwrap();
    assert!(p.offline.is_none(), "a refusal is no outage: {p:?}");
    let ids: Vec<String> = h.db.outcome_items("TEAM-1").unwrap().into_iter().map(|i| i.work_id).collect();
    assert!(ids.contains(&good) && ids.contains(&bad), "the other facts went: {ids:?}");
    let set_aside = a.read(|r, _| r.meta_prefix("link.quarantine.")).unwrap();
    assert_eq!(set_aside.len(), 1, "{set_aside:?}");
    assert!(set_aside[0].1.contains("credential"), "the hub's reason is kept: {set_aside:?}");
    let again = link::pass(&mut a, &to_a, &link::rules::AllowList).unwrap();
    assert!(again.offline.is_none() && again.facts == 0, "the queue moved on: {again:?}");
}

/// CER-734: a fact the hub set aside goes again with `link retry` once the hub takes it (after a hub fix): it leaves
/// the set-aside list and lands on the hub. One the hub still refuses stays, with the new reason.
#[test]
fn a_set_aside_fact_is_sent_again_once_the_hub_takes_it() {
    struct Picky<'a> {
        inner: &'a HttpTransport,
        refuse: std::cell::Cell<Option<&'static str>>,
        bad: String,
    }
    impl link::HubLink for Picky<'_> {
        fn outcomes(&self) -> loom::error::Result<Vec<Outcome>> {
            self.inner.outcomes()
        }
        fn push_facts(&self, facts: &[loom::hub::model::Fact]) -> loom::error::Result<()> {
            match self.refuse.get() {
                Some(why) if facts.iter().any(|f| f.work_id.as_deref() == Some(self.bad.as_str())) => {
                    Err(loom::error::Error::usage(why))
                }
                _ => self.inner.push_facts(facts),
            }
        }
    }
    let h = start_hub("hub-retry");
    let ana = person(&h, "acme-ana");
    let now: Ts = T0.parse().unwrap();
    hub::create_outcome(&*h.db, "TEAM", "acme-lead", "Export", None, Some("acme-ana".into()), now).unwrap();
    let mut a = laptop(&h.dir, "a");
    link_to(&mut a, &h, "acme-ana");
    let to_a = HttpTransport::new(&h.url, &ana);
    link::pass(&mut a, &to_a, &link::rules::AllowList).unwrap();
    let bad = work(&mut a, "a task the old hub refused", Some("TEAM-1"));
    let hub = Picky { inner: &to_a, refuse: std::cell::Cell::new(Some("the old hub's bug")), bad: bad.clone() };
    let p = link::pass(&mut a, &hub, &link::rules::AllowList).unwrap();
    assert_eq!(p.set_aside.len(), 1, "{p:?}");
    let on_hub = |h: &Hub| -> Vec<String> { h.db.outcome_items("TEAM-1").unwrap().into_iter().map(|i| i.work_id).collect() };
    assert!(!on_hub(&h).contains(&bad));

    hub.refuse.set(Some("still refused"));
    let again = link::retry(&mut a, &hub, &[], &mut || false).unwrap();
    assert_eq!((again.sent.len(), again.refused.clone()), (0, p.set_aside.clone()));
    let rows = a.read(|r, _| link::set_aside(r)).unwrap();
    assert_eq!(rows[0].1["reason"], "still refused", "the hub's new reason is kept");

    hub.refuse.set(None);
    // The item went private since: it is not sent, and stays set aside.
    a.cfg.link.private.repos = vec!["acme-app".into()];
    let private = link::retry(&mut a, &hub, &[], &mut || false).unwrap();
    assert_eq!((private.sent.len(), private.private.clone()), (0, p.set_aside.clone()));
    assert!(!on_hub(&h).contains(&bad), "nothing private left the laptop");
    a.cfg.link.private.repos.clear();
    let unknown = link::retry(&mut a, &hub, &["F-none".into()], &mut || false).unwrap_err();
    assert_eq!(unknown.code, loom::error::ErrorCode::NotFound);
    let fixed = link::retry(&mut a, &hub, &p.set_aside, &mut || false).unwrap();
    assert_eq!(fixed.sent, p.set_aside);
    assert!(a.read(|r, _| link::set_aside(r)).unwrap().is_empty(), "off the set-aside list");
    assert!(on_hub(&h).contains(&bad), "the hub has it now");
}

/// Round 5: a busy or slow hub (429, 408, 425) is not a refusal. The queue stays, nothing is set aside, the batch
/// isn't fanned out fact by fact, and Retry-After is honoured.
#[test]
fn a_busy_hub_keeps_the_queue_and_is_retried_after_its_delay() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let posts = Arc::new(AtomicUsize::new(0));
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    l.set_nonblocking(true).unwrap();
    let url = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
    {
        let posts = posts.clone();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            rt.block_on(async move {
                let app = axum::Router::new()
                    .route("/hub/v1/outcomes", axum::routing::get(|| async { axum::Json(json!([])) }))
                    .route(
                        "/hub/v1/facts",
                        axum::routing::post(move || {
                            posts.fetch_add(1, Ordering::SeqCst);
                            async {
                                (
                                    axum::http::StatusCode::TOO_MANY_REQUESTS,
                                    [("retry-after", "120")],
                                    axum::Json(json!({"error": {"message": "slow down"}})),
                                )
                            }
                        }),
                    );
                axum::serve(tokio::net::TcpListener::from_std(l).unwrap(), app).await.unwrap();
            });
        });
    }
    let dir = temp_dir("hub-busy");
    let mut a = laptop(&dir, "a");
    let l = Linked { url: url.clone(), person: "acme-ana".into(), prefix: "TEAM".into() };
    a.write(Source::Cli, |tx, _| link::set_linked(tx, &l)).unwrap();
    let input = WorkCreate { title: "Export".into(), kind: Some(WorkType::Feature), ..Default::default() };
    a.write(Source::Sync, |tx, ctx| ops::work::create_team(tx, ctx, &input, "TEAM-1", 1)).unwrap();
    for n in 0..3 {
        work(&mut a, &format!("task {n}"), Some("TEAM-1"));
    }
    let hub = HttpTransport::new(&url, "lhub_x");
    let p = link::pass(&mut a, &hub, &link::rules::AllowList).unwrap();
    assert!(p.offline.is_some() && p.set_aside.is_empty(), "{p:?}");
    assert_eq!(posts.load(Ordering::SeqCst), 1, "one try, no fan-out");
    assert!(a.read(|r, _| r.meta_prefix("link.quarantine.")).unwrap().is_empty(), "nothing set aside");
    assert_eq!(a.read(|r, _| r.meta("link.cursor")).unwrap(), None, "the cursor stays");
    link::pass(&mut a, &hub, &link::rules::AllowList).unwrap();
    assert_eq!(posts.load(Ordering::SeqCst), 1, "Retry-After is honoured");
    a.clock = Box::new(FixedClock::new(T0.parse::<Ts>().unwrap().plus(std::time::Duration::from_secs(121))));
    link::pass(&mut a, &hub, &link::rules::AllowList).unwrap();
    assert_eq!(posts.load(Ordering::SeqCst), 2, "tried again after the delay");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Round 5: the hub took a batch but its answer was lost. The retry sends that exact batch, not one rebuilt from
/// the tree as it is now, so a later move lands: C goes TEAM-1 → TEAM-2 (answer lost) → TEAM-3, and ends in TEAM-3.
#[test]
fn a_lost_answer_resends_the_same_batch_and_a_later_move_still_lands() {
    struct LostAnswer<'a> {
        inner: &'a HttpTransport,
        lose: std::cell::Cell<bool>,
    }
    impl link::HubLink for LostAnswer<'_> {
        fn outcomes(&self) -> loom::error::Result<Vec<Outcome>> {
            self.inner.outcomes()
        }
        fn push_facts(&self, facts: &[loom::hub::model::Fact]) -> loom::error::Result<()> {
            self.inner.push_facts(facts)?;
            if self.lose.replace(false) {
                return Err(loom::error::Error::internal("the reply was lost"));
            }
            Ok(())
        }
    }
    let h = start_hub("hub-lost-ack");
    let ana = person(&h, "acme-ana");
    let now: Ts = T0.parse().unwrap();
    for t in ["Export", "Import", "Billing"] {
        hub::create_outcome(&*h.db, "TEAM", "acme-lead", t, None, Some("acme-ana".into()), now).unwrap();
    }
    let mut a = laptop(&h.dir, "a");
    link_to(&mut a, &h, "acme-ana");
    let to_a = HttpTransport::new(&h.url, &ana);
    link::pass(&mut a, &to_a, &link::rules::AllowList).unwrap();
    let c = work(&mut a, "the task", Some("TEAM-1"));
    link::pass(&mut a, &to_a, &link::rules::AllowList).unwrap();
    let mv = |a: &mut App, to: &str| {
        let e = loom::domain::input::WorkEdit { parent_id: Some(Some(to.into())), ..Default::default() };
        a.write(Source::Cli, |tx, ctx| ops::work::edit(tx, ctx, &c, &e)).unwrap();
    };
    mv(&mut a, "TEAM-2");
    let lossy = LostAnswer { inner: &to_a, lose: std::cell::Cell::new(true) };
    let p = link::pass(&mut a, &lossy, &link::rules::AllowList).unwrap();
    assert!(p.offline.is_some(), "{p:?}");
    mv(&mut a, "TEAM-3");
    for _ in 0..3 {
        link::pass(&mut a, &to_a, &link::rules::AllowList).unwrap();
    }
    let ids = |o: &str| -> Vec<String> { h.db.outcome_items(o).unwrap().into_iter().map(|i| i.work_id).collect() };
    assert_eq!((ids("TEAM-1"), ids("TEAM-2"), ids("TEAM-3")), (vec![], vec![], vec![c.clone()]));
}

/// Round 5: two Jira syncs never interleave (a hub-side lease), and a card's status is kept only for the card the
/// outcome holds.
#[test]
fn jira_syncs_take_turns_and_a_status_belongs_to_its_card() {
    struct Nested<'a> {
        db: &'a SqliteHub,
        now: Ts,
        created: usize,
        nested: Option<bool>,
    }
    impl loom::hub::jira::Cards for Nested<'_> {
        fn create(&mut self, _c: &loom::jira::acli::Create) -> Result<String, String> {
            self.created += 1;
            if self.nested.is_none() {
                // A second sync starts while the first one waits on Jira.
                let mut inner = Nested { db: self.db, now: self.now, created: 0, nested: Some(true) };
                let r = loom::hub::jira::sync_with(self.db, "ENG", "Story", self.now, &mut inner);
                self.nested = Some(r.is_ok());
                self.created += inner.created;
            }
            Ok(format!("ENG-{}", 90 + self.created))
        }
        fn transition(&mut self, _key: &str, _status: &str) -> Result<(), String> {
            Ok(())
        }
    }
    let dir = temp_dir("hub-jira-lease");
    let db = SqliteHub::open(&dir.join("hub.db")).unwrap();
    let now: Ts = T0.parse().unwrap();
    let o = hub::create_outcome(&db, "TEAM", "acme-lead", "Alerts", None, None, now).unwrap();
    // CER-646: the sync makes a story only for a card that asked for one.
    db.set_card_jira(&o.id, true, false, None).unwrap();
    let mut first = Nested { db: &db, now, created: 0, nested: None };
    loom::hub::jira::sync_with(&db, "ENG", "Story", now, &mut first).unwrap();
    assert_eq!(first.nested, Some(false), "the second sync waits its turn");
    assert_eq!(first.created, 1, "one card");
    // A status for another card never lands on this outcome.
    let _ = db.set_jira("TEAM-1", "ENG-99", "In Progress");
    let o = db.outcome("TEAM-1").unwrap().unwrap();
    assert_eq!((o.jira_key.as_deref(), o.jira_status.as_deref()), (Some("ENG-91"), Some("To Do")));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A fake hub whose /hub/v1/facts always answers 429 with `Retry-After: 120`; its URL and how many facts POSTs it saw.
fn busy_hub() -> (String, Arc<std::sync::atomic::AtomicUsize>) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let posts = Arc::new(AtomicUsize::new(0));
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    l.set_nonblocking(true).unwrap();
    let url = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
    let p = posts.clone();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async move {
            let app = axum::Router::new()
                .route("/hub/v1/outcomes", axum::routing::get(|| async { axum::Json(json!([])) }))
                .route(
                    "/hub/v1/facts",
                    axum::routing::post(move || {
                        p.fetch_add(1, Ordering::SeqCst);
                        async {
                            (
                                axum::http::StatusCode::TOO_MANY_REQUESTS,
                                [("retry-after", "120")],
                                axum::Json(json!({"error": {"message": "slow down"}})),
                            )
                        }
                    }),
                );
            axum::serve(tokio::net::TcpListener::from_std(l).unwrap(), app).await.unwrap();
        });
    });
    (url, posts)
}

/// Round 6: a clock set back (a wrong clock corrected) never leaves a hub's delay years away.
#[test]
fn a_clock_set_back_voids_a_far_retry_deadline() {
    use std::sync::atomic::Ordering;
    let (url, posts) = busy_hub();
    let dir = temp_dir("hub-clock-back");
    let mut a = laptop(&dir, "a");
    a.clock = Box::new(FixedClock::new("2036-01-01T00:00:00Z".parse().unwrap()));
    let l = Linked { url: url.clone(), person: "acme-ana".into(), prefix: "TEAM".into() };
    a.write(Source::Cli, |tx, _| link::set_linked(tx, &l)).unwrap();
    let input = WorkCreate { title: "Export".into(), kind: Some(WorkType::Feature), ..Default::default() };
    a.write(Source::Sync, |tx, ctx| ops::work::create_team(tx, ctx, &input, "TEAM-1", 1)).unwrap();
    work(&mut a, "a task", Some("TEAM-1"));
    let hub = HttpTransport::new(&url, "lhub_x");
    link::pass(&mut a, &hub, &link::rules::AllowList).unwrap();
    assert_eq!(posts.load(Ordering::SeqCst), 1);
    // The clock is corrected ten years back: the saved deadline is void, and the pass tries again.
    a.clock = Box::new(FixedClock::new("2026-01-01T00:00:00Z".parse().unwrap()));
    link::pass(&mut a, &hub, &link::rules::AllowList).unwrap();
    assert_eq!(posts.load(Ordering::SeqCst), 2, "a deadline set in the clock's future is void");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Round 6: two link passes never overlap (the background loop and a manual `loom link sync`), so an old pass's
/// answer can't clear a newer batch. A pass that starts while another runs says so and does nothing.
#[test]
fn link_passes_take_turns() {
    struct Overlapping<'a> {
        inner: &'a HttpTransport,
        other: std::cell::RefCell<Option<App>>,
        seen: std::cell::RefCell<Option<link::Pass>>,
    }
    impl link::HubLink for Overlapping<'_> {
        fn outcomes(&self) -> loom::error::Result<Vec<Outcome>> {
            self.inner.outcomes()
        }
        fn push_facts(&self, facts: &[loom::hub::model::Fact]) -> loom::error::Result<()> {
            // A second process starts a pass while this one waits on the hub.
            if let Some(mut b) = self.other.borrow_mut().take() {
                let p = link::pass(&mut b, self.inner, &link::rules::AllowList).unwrap();
                *self.seen.borrow_mut() = Some(p);
            }
            self.inner.push_facts(facts)
        }
    }
    let h = start_hub("hub-overlap");
    let ana = person(&h, "acme-ana");
    let now: Ts = T0.parse().unwrap();
    for t in ["Export", "Import", "Billing"] {
        hub::create_outcome(&*h.db, "TEAM", "acme-lead", t, None, Some("acme-ana".into()), now).unwrap();
    }
    let mut a = laptop(&h.dir, "a");
    link_to(&mut a, &h, "acme-ana");
    let to_a = HttpTransport::new(&h.url, &ana);
    link::pass(&mut a, &to_a, &link::rules::AllowList).unwrap();
    let c = work(&mut a, "the task", Some("TEAM-1"));
    link::pass(&mut a, &to_a, &link::rules::AllowList).unwrap();
    let mv = |a: &mut App, to: &str| {
        let e = loom::domain::input::WorkEdit { parent_id: Some(Some(to.into())), ..Default::default() };
        a.write(Source::Cli, |tx, ctx| ops::work::edit(tx, ctx, &c, &e)).unwrap();
    };
    mv(&mut a, "TEAM-2");
    let racing = Overlapping {
        inner: &to_a,
        other: std::cell::RefCell::new(Some(laptop(&h.dir, "a"))),
        seen: std::cell::RefCell::new(None),
    };
    let p = link::pass(&mut a, &racing, &link::rules::AllowList).unwrap();
    assert!(p.offline.is_none(), "{p:?}");
    let second = racing.seen.borrow_mut().take().expect("the second pass ran");
    assert!(second.joined_existing, "{second:?}");
    mv(&mut a, "TEAM-3");
    while link::pass(&mut a, &to_a, &link::rules::AllowList).unwrap().facts > 0 {}
    let ids = |o: &str| -> Vec<String> { h.db.outcome_items(o).unwrap().into_iter().map(|i| i.work_id).collect() };
    assert_eq!((ids("TEAM-1"), ids("TEAM-2"), ids("TEAM-3")), (vec![], vec![], vec![c.clone()]));
}

/// CER-849: `loom link sync` while another pass holds the link waits for it to end and then runs its own pass, never
/// reporting the hub out of reach; one that waited too long says another pass still runs.
#[test]
fn link_sync_waits_for_a_running_pass() {
    let h = start_hub("hub-sync-waits");
    let ana = person(&h, "acme-ana");
    let now: Ts = T0.parse().unwrap();
    hub::create_outcome(&*h.db, "TEAM", "acme-lead", "Export", None, Some("acme-ana".into()), now).unwrap();
    let mut a = laptop(&h.dir, "a");
    link_to(&mut a, &h, "acme-ana");
    let to_a = HttpTransport::new(&h.url, &ana);
    let held = |a: &mut App| {
        let until = a.clock.now().plus(std::time::Duration::from_secs(300));
        a.write(Source::Sync, |tx, _| tx.set_meta("link.lease", &format!("another|{until}"))).unwrap();
    };
    held(&mut a);
    let mut other = laptop(&h.dir, "a");
    let mut looks = 0;
    let mut wait = || {
        looks += 1;
        // The running pass ends.
        other.write(Source::Sync, |tx, _| tx.delete_meta("link.lease")).unwrap();
        true
    };
    let p = link::pass_in_turn(&mut a, &to_a, &link::rules::AllowList, &mut wait).unwrap();
    assert_eq!(looks, 1);
    assert!(p.offline.is_none(), "{p:?}");
    assert_eq!(p.outcomes, vec!["TEAM-1".to_string()], "the pass itself ran");

    held(&mut a);
    let err = link::pass_in_turn(&mut a, &to_a, &link::rules::AllowList, &mut || false).unwrap_err();
    assert_eq!(err.code, loom::error::ErrorCode::Timeout);
    assert!(err.message.contains("another link pass") && !err.message.contains("out of reach"), "{}", err.message);
}

/// Round 6: a long Jira sync renews its lease before each Jira call, so no second sync starts behind it; and a sync
/// whose lease was lost stops.
#[test]
fn a_long_jira_sync_keeps_its_lease_and_stops_when_it_loses_it() {
    struct Ticking(std::cell::Cell<Ts>);
    impl Clock for Ticking {
        fn now(&self) -> Ts {
            self.0.get()
        }
    }
    struct Slow<'a> {
        db: &'a SqliteHub,
        clock: &'a Ticking,
        start: Ts,
        calls: usize,
        other_got: Option<bool>,
        steal_at: Option<usize>,
    }
    impl loom::hub::jira::Cards for Slow<'_> {
        fn create(&mut self, _c: &loom::jira::acli::Create) -> Result<String, String> {
            self.calls += 1;
            // Each Jira call takes 59 s.
            let now = self.clock.0.get().plus(std::time::Duration::from_secs(59));
            self.clock.0.set(now);
            if self.other_got.is_none() && now.secs_since(self.start) > 1_800 {
                self.other_got =
                    Some(self.db.take_lease("jira", "other", now.plus(std::time::Duration::from_secs(1_800)), now).unwrap());
            }
            if self.steal_at == Some(self.calls) {
                let far = now.plus(std::time::Duration::from_secs(100 * 86_400));
                assert!(self.db.take_lease("jira", "other", far, far).unwrap(), "the lease is taken over");
            }
            Ok(format!("ENG-{}", 100 + self.calls))
        }
        fn transition(&mut self, _key: &str, _status: &str) -> Result<(), String> {
            Ok(())
        }
    }
    let start: Ts = T0.parse().unwrap();
    let outcomes = |db: &SqliteHub| {
        for n in 0..40 {
            let o = hub::create_outcome(db, "TEAM", "acme-lead", &format!("outcome {n}"), None, None, start).unwrap();
            db.set_card_jira(&o.id, true, false, None).unwrap();
        }
    };
    let dir = temp_dir("hub-jira-renew");
    let db = SqliteHub::open(&dir.join("hub.db")).unwrap();
    outcomes(&db);
    let clock = Ticking(std::cell::Cell::new(start));
    let mut slow = Slow { db: &db, clock: &clock, start, calls: 0, other_got: None, steal_at: None };
    loom::hub::jira::sync_clocked(&db, "ENG", "Story", &clock, &mut slow).unwrap();
    assert_eq!(slow.calls, 40);
    assert_eq!(slow.other_got, Some(false), "past 30 minutes the running sync still holds the lease");

    let db2 = SqliteHub::open(&dir.join("hub2.db")).unwrap();
    outcomes(&db2);
    let clock = Ticking(std::cell::Cell::new(start));
    let mut lost = Slow { db: &db2, clock: &clock, start, calls: 0, other_got: Some(true), steal_at: Some(3) };
    let r = loom::hub::jira::sync_clocked(&db2, "ENG", "Story", &clock, &mut lost);
    assert!(r.is_err(), "a sync that lost its lease stops");
    assert_eq!(lost.calls, 3, "no Jira call after the lease was lost");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Two laptops, a hub, real loopback HTTP: the team room rides the link pass. A message from ana's session to bo/Umi
/// crosses the hub; an fyi and a request arrive as data (CER-632's default); a laptop offline for a while
/// catches up with no duplicates; and the hub refuses an envelope sent as someone else.
#[test]
fn the_team_room_crosses_the_hub_with_the_link() {
    use loom::domain::ops::msg::{self, Kind, Post};
    let h = start_hub("hub-room");
    let ana_token = person(&h, "acme-ana");
    let bo_token = person(&h, "acme-bo");
    let team_laptop = |name: &str, me: &str, mate: &str, token: &str| {
        let mut app = laptop(&h.dir, name);
        app.cfg.me.id = me.into();
        app.cfg.me.name = None;
        app.cfg.me.gh_login = None;
        app.cfg.me.aliases = vec![];
        app.cfg.team.members =
            vec![loom::config::SelfConfig { id: mate.into(), name: None, gh_login: None, aliases: vec![] }];
        link_to(&mut app, &h, me);
        (app, HttpTransport::new(&h.url, token))
    };
    let (mut a, to_a) = team_laptop("ana", "acme-ana", "acme-bo", &ana_token);
    let (mut b, to_b) = team_laptop("bo", "acme-bo", "acme-ana", &bo_token);
    let as_session = |app: &mut App, sid: &str, f: &dyn Fn(&mut dyn loom::store::Tx, &ops::Ctx) -> loom::error::Result<()>| {
        let who = Caller { session_id: Some(sid.into()), ..Default::default() };
        let (cfg, now) = (app.cfg.clone(), T0.parse::<Ts>().unwrap());
        app.db
            .write(|tx| {
                let ctx = who.resolve(&*tx, &cfg, now, Source::Cli)?;
                f(tx, &ctx)
            })
            .unwrap();
    };
    let name = |app: &mut App, sid: &str, n: &str| {
        app.write(Source::Cli, |tx, ctx| ops::session::start(tx, ctx, sid, Some("/w"), "startup", None).map(|_| ()))
            .unwrap();
        as_session(app, sid, &|tx, ctx| ops::claim::name_session(tx, ctx, None, n).map(|_| ()));
    };
    name(&mut a, "a1", "Kaze");
    name(&mut b, "b1", "Sora");
    name(&mut b, "b2", "Umi");
    as_session(&mut b, "b1", &|tx, ctx| ops::session::claim_orchestrator(tx, ctx, "b1").map(|_| ()));
    let post = |kind: Kind, text: &'static str| {
        move |tx: &mut dyn loom::store::Tx, ctx: &ops::Ctx| {
            let p = Post { kind, to: Some("acme-bo/Umi".into()), text: text.into(), ..Default::default() };
            msg::post(tx, ctx, &p).map(|_| ())
        }
    };
    as_session(&mut a, "a1", &post(Kind::Fyi, "heads-up: the qa lock is mine until noon"));
    as_session(&mut a, "a1", &post(Kind::Request, "please rerun the e2e suite on main"));
    let sent = link::pass(&mut a, &to_a, &link::rules::AllowList).unwrap();
    assert_eq!(sent.room.as_ref().map(|r| r.pushed), Some(2), "{sent:?}");

    // Bo's laptop is offline for a while: nothing arrives, nothing is lost.
    let dead = {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://127.0.0.1:{}", l.local_addr().unwrap().port())
    };
    let off = link::pass(&mut b, &HttpTransport::new(&dead, &bo_token), &link::rules::AllowList).unwrap();
    assert!(off.offline.is_some(), "{off:?}");
    let got = link::pass(&mut b, &to_b, &link::rules::AllowList).unwrap();
    let room = got.room.expect("the room synced");
    assert_eq!((room.pulled, room.delivered, room.held), (2, 2, 0), "CER-632: asks are delivered by default: {room:?}");
    let now: Ts = T0.parse().unwrap();
    let umi = b.db.read(|r| msg::list(r, now, "b2", false)).unwrap();
    assert!(umi.iter().any(|m| m.text.contains("qa lock")), "the fyi reached Umi: {umi:?}");
    assert!(umi.iter().any(|m| m.text.contains("e2e suite")), "the request reached Umi as data");
    let again = link::pass(&mut b, &to_b, &link::rules::AllowList).unwrap();
    assert_eq!(again.room.map(|r| (r.pulled, r.delivered)), Some((0, 0)), "no duplicates on catch-up");
    let umi = b.db.read(|r| msg::list(r, now, "b2", false)).unwrap();
    assert_eq!(umi.iter().filter(|m| m.text.contains("qa lock")).count(), 1);

    // The hub signs the laptop in: ana's token can't send as bo.
    let forged = Envelope {
        id: "01JFORGED00000000000000001".into(),
        from: Address::parse("acme-bo/Sora").unwrap(),
        to: Address::parse("acme-ana").unwrap(),
        kind: TeamKind::Fyi,
        text: "from bo, honest".into(),
        work: None,
        covered_by: None,
        reply_to: None,
        detail: None,
        shared_work: None,
        sent_at: now,
    };
    let mut ta = to_a.clone();
    let err = ta.send(&[forged]).unwrap_err();
    assert!(err.message.contains("sends only as acme-ana"), "{}", err.message);
}

/// A fake hub for the room's timing tests: outcomes empty, facts answered with `facts`, envelopes taken (after the
/// `probe` ran, when given) and none to pull. Its URL and how many envelope POSTs it saw.
fn room_hub(
    facts: axum::http::StatusCode,
    probe: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
) -> (String, Arc<std::sync::atomic::AtomicUsize>, Arc<std::sync::Mutex<Vec<bool>>>) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let sends = Arc::new(AtomicUsize::new(0));
    let probed = Arc::new(std::sync::Mutex::new(Vec::new()));
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    l.set_nonblocking(true).unwrap();
    let url = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
    let (s, p) = (sends.clone(), probed.clone());
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        rt.block_on(async move {
            let app = axum::Router::new()
                .route("/hub/v1/outcomes", axum::routing::get(|| async { axum::Json(json!([])) }))
                .route(
                    "/hub/v1/facts",
                    axum::routing::post(move || async move {
                        (facts, [("retry-after", "120")], axum::Json(json!({"error": {"message": "slow down"}})))
                    }),
                )
                .route(
                    "/hub/v1/envelopes",
                    axum::routing::post(move || {
                        s.fetch_add(1, Ordering::SeqCst);
                        let (probe, p) = (probe.clone(), p.clone());
                        async move {
                            if let Some(probe) = probe {
                                let ok = tokio::task::spawn_blocking(move || probe()).await.unwrap();
                                p.lock().unwrap().push(ok);
                            }
                            axum::Json(json!({"accepted": 1, "new": 1}))
                        }
                    })
                    .get(|| async { axum::Json(json!({"envelopes": [], "cursor": "0"})) }),
                );
            axum::serve(tokio::net::TcpListener::from_std(l).unwrap(), app).await.unwrap();
        });
    });
    (url, sends, probed)
}

/// Ana's laptop linked to `url` (person acme-ana, teammate acme-bo) with session Kaze and one fyi queued to bo/Umi.
fn room_laptop(dir: &PathBuf, url: &str) -> App {
    use loom::domain::ops::msg::{self, Kind, Post};
    let mut a = laptop(dir, "ana");
    a.cfg.me.id = "acme-ana".into();
    a.cfg.me.name = None;
    a.cfg.me.gh_login = None;
    a.cfg.me.aliases = vec![];
    a.cfg.team.members = vec![loom::config::SelfConfig { id: "acme-bo".into(), name: None, gh_login: None, aliases: vec![] }];
    let l = Linked { url: url.into(), person: "acme-ana".into(), prefix: "TEAM".into() };
    a.write(Source::Cli, |tx, _| link::set_linked(tx, &l)).unwrap();
    a.write(Source::Cli, |tx, ctx| ops::session::start(tx, ctx, "a1", Some("/w"), "startup", None).map(|_| ())).unwrap();
    let who = Caller { session_id: Some("a1".into()), ..Default::default() };
    let cfg = a.cfg.clone();
    a.db.write(|tx| {
        let ctx = who.resolve(&*tx, &cfg, T0.parse().unwrap(), Source::Cli)?;
        ops::claim::name_session(tx, &ctx, None, "Kaze")?;
        let p = Post { kind: Kind::Fyi, to: Some("acme-bo/Umi".into()), text: "heads-up".into(), ..Default::default() };
        msg::post(tx, &ctx, &p).map(|_| ())
    })
    .unwrap();
    // A task under a team outcome, so the pass has facts to send too.
    let input = WorkCreate { title: "Export".into(), kind: Some(WorkType::Feature), ..Default::default() };
    a.write(Source::Sync, |tx, ctx| ops::work::create_team(tx, ctx, &input, "TEAM-1", 1)).unwrap();
    work(&mut a, "a task", Some("TEAM-1"));
    a
}

/// Round 7: no write transaction is held across network calls. While the hub takes its time with the room's POST,
/// another process's write to the laptop's database goes through.
#[test]
fn a_slow_hub_never_holds_the_laptops_database() {
    let dir = temp_dir("hub-slow-room");
    let db_path = dir.join("ana").join("loom.db");
    let probe: Arc<dyn Fn() -> bool + Send + Sync> = Arc::new(move || {
        let (tx, rx) = std::sync::mpsc::channel();
        let path = db_path.clone();
        std::thread::spawn(move || {
            let mut db = Db::open(&path).unwrap();
            let r = db.write(|t| t.set_meta("probe.concurrent", "1"));
            let _ = tx.send(r.is_ok());
        });
        rx.recv_timeout(std::time::Duration::from_secs(3)).unwrap_or(false)
    });
    let (url, sends, probed) = room_hub(axum::http::StatusCode::OK, Some(probe));
    let mut a = room_laptop(&dir, &url);
    let p = link::pass(&mut a, &HttpTransport::new(&url, "lhub_x"), &link::rules::AllowList).unwrap();
    assert_eq!(sends.load(std::sync::atomic::Ordering::SeqCst), 1, "{p:?}");
    assert_eq!(*probed.lock().unwrap(), vec![true], "a local write went through while the hub was mid-POST");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Round 7: the room isn't held up by the facts: a facts Retry-After (or error) leaves the room's sync running.
#[test]
fn the_room_syncs_while_the_facts_wait() {
    let dir = temp_dir("hub-room-indep");
    let (url, sends, _) = room_hub(axum::http::StatusCode::TOO_MANY_REQUESTS, None);
    let mut a = room_laptop(&dir, &url);
    let hub = HttpTransport::new(&url, "lhub_x");
    let p = link::pass(&mut a, &hub, &link::rules::AllowList).unwrap();
    assert_eq!(p.room.as_ref().map(|r| r.pushed), Some(1), "{p:?}");
    assert_eq!(sends.load(std::sync::atomic::Ordering::SeqCst), 1);
    // The facts' deadline doesn't stop the room either.
    let again = link::pass(&mut a, &hub, &link::rules::AllowList).unwrap();
    assert!(again.room.is_some(), "{again:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Round 7: the hub refuses an envelope for a person it doesn't know, that envelope alone, with a reason; the laptop
/// sets it aside and the rest go.
#[test]
fn an_envelope_for_an_unknown_person_is_refused_and_set_aside() {
    use loom::domain::ops::msg::{self, Kind, Post};
    let h = start_hub("hub-unknown-to");
    let ana = person(&h, "acme-ana");
    let _bo = person(&h, "acme-bo");
    let mut a = room_laptop(&h.dir, &h.url);
    a.cfg.team.members.push(loom::config::SelfConfig { id: "acme-zed".into(), name: None, gh_login: None, aliases: vec![] });
    let who = Caller { session_id: Some("a1".into()), ..Default::default() };
    let cfg = a.cfg.clone();
    a.db.write(|tx| {
        let ctx = who.resolve(&*tx, &cfg, T0.parse().unwrap(), Source::Cli)?;
        let p = Post { kind: Kind::Fyi, to: Some("acme-zed".into()), text: "for nobody on the hub".into(), ..Default::default() };
        msg::post(tx, &ctx, &p).map(|_| ())
    })
    .unwrap();
    let p = link::pass(&mut a, &HttpTransport::new(&h.url, &ana), &link::rules::AllowList).unwrap();
    assert_eq!(p.room.as_ref().map(|r| r.pushed), Some(1), "bo's envelope went: {p:?}");
    let aside = a.read(|r, _| r.meta_prefix("link.quarantine.")).unwrap();
    assert!(aside.iter().any(|(_, v)| v.contains("acme-zed")), "the envelope for zed is set aside: {aside:?}");
    let again = link::pass(&mut a, &HttpTransport::new(&h.url, &ana), &link::rules::AllowList).unwrap();
    assert_eq!(again.room.map(|r| r.pushed), Some(0), "it doesn't come again");
}

/// Round 7: the production Jira sync renews its lease with live time (not the time it started).
#[cfg(unix)] // a fake acli symlinked onto PATH
#[test]
fn the_production_jira_sync_renews_with_live_time() {
    struct Ticking(std::cell::Cell<Ts>);
    impl Clock for Ticking {
        fn now(&self) -> Ts {
            let t = self.0.get().plus(std::time::Duration::from_secs(59));
            self.0.set(t);
            t
        }
    }
    let dir = temp_dir("hub-jira-live");
    let db = SqliteHub::open(&dir.join("hub.db")).unwrap();
    let start: Ts = T0.parse().unwrap();
    for n in 0..5 {
        let o = hub::create_outcome(&db, "TEAM", "acme-lead", &format!("outcome {n}"), None, None, start).unwrap();
        db.set_card_jira(&o.id, true, false, None).unwrap();
    }
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::os::unix::fs::symlink(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures/jira/fake-acli.py"), bin.join("acli"))
        .unwrap();
    std::fs::write(dir.join("state.json"), json!({"site": "acme.example", "issues": {}}).to_string()).unwrap();
    // The fake acli is found on PATH (prepended, so curl and the rest stay where they were).
    unsafe {
        std::env::set_var("PATH", format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default()));
        std::env::set_var("FAKE_ACLI_STATE", dir.join("state.json"));
        std::env::set_var("FAKE_ACLI_LOG", dir.join("acli.log"));
    }
    let clock = Ticking(std::cell::Cell::new(start));
    let s = loom::hub::jira::sync(&db, "ENG", "Story", &clock).unwrap();
    assert_eq!(s.created.len(), 5, "{s:?}");
    let until = s.lease_until.expect("renewed");
    assert!(until.secs_since(start) > 1_800 + 59 * 3, "the last renewal used live time: {until}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Bo's laptop for the room's lease tests: person acme-bo, teammate acme-ana, linked to `url`, sessions Sora (the
/// orchestrator) and Umi.
fn bo_laptop(dir: &PathBuf, name: &str, url: &str) -> App {
    let mut b = laptop(dir, name);
    b.cfg.me.id = "acme-bo".into();
    b.cfg.me.name = None;
    b.cfg.me.gh_login = None;
    b.cfg.me.aliases = vec![];
    b.cfg.team.members = vec![loom::config::SelfConfig { id: "acme-ana".into(), name: None, gh_login: None, aliases: vec![] }];
    let l = Linked { url: url.into(), person: "acme-bo".into(), prefix: "TEAM".into() };
    b.write(Source::Cli, |tx, _| link::set_linked(tx, &l)).unwrap();
    b
}

fn fyi(id: &str, text: &str) -> Envelope {
    Envelope {
        id: id.into(),
        from: Address::parse("acme-ana/Kaze").unwrap(),
        to: Address::parse("acme-bo").unwrap(),
        kind: TeamKind::Fyi,
        text: text.into(),
        work: None,
        covered_by: None,
        reply_to: None,
        detail: None,
        shared_work: None,
        sent_at: T0.parse().unwrap(),
    }
}

/// Round 8: a pass that lost the link lease mid-room never writes back: A pulls, its lease lapses, B takes over and
/// moves the room's cursor on; A's stale cursor and marks are fenced out.
#[test]
fn a_pass_that_lost_the_lease_never_moves_the_room_back() {
    struct Racing<'a> {
        inner: HttpTransport,
        ana: HttpTransport,
        other: std::cell::RefCell<Option<App>>,
        hub_for_b: &'a HttpTransport,
    }
    impl TeamTransport for Racing<'_> {
        fn send(&mut self, envs: &[Envelope]) -> loom::error::Result<()> {
            self.inner.send(envs)
        }
        fn pull(&mut self, person: &str, cursor: Option<&str>) -> loom::error::Result<loom::domain::team::Pulled> {
            let mine = self.inner.pull(person, cursor)?;
            // While A's pull was on the wire its lease lapsed: B takes over, a second message arrives, B pulls it.
            if let Some(mut b) = self.other.borrow_mut().take() {
                self.ana.send(&[fyi("01JLEASE00000000000000002", "second")]).unwrap();
                let p = link::pass(&mut b, self.hub_for_b, &link::rules::AllowList).unwrap();
                assert!(p.offline.is_none(), "B ran: {p:?}");
            }
            Ok(mine)
        }
    }
    struct A<'a>(&'a HttpTransport, std::cell::RefCell<Option<Racing<'a>>>);
    impl link::HubLink for A<'_> {
        fn outcomes(&self) -> loom::error::Result<Vec<Outcome>> {
            self.0.outcomes()
        }
        fn push_facts(&self, facts: &[loom::hub::model::Fact]) -> loom::error::Result<()> {
            self.0.push_facts(facts)
        }
        fn room(&self) -> Option<Box<dyn TeamTransport + '_>> {
            self.1.borrow_mut().take().map(|r| Box::new(r) as Box<dyn TeamTransport + '_>)
        }
    }
    let h = start_hub("hub-room-lease");
    let ana = person(&h, "acme-ana");
    let bo = person(&h, "acme-bo");
    let mut ana_t = HttpTransport::new(&h.url, &ana);
    ana_t.send(&[fyi("01JLEASE00000000000000001", "first")]).unwrap();
    let mut a = bo_laptop(&h.dir, "bo", &h.url);
    let mut b = bo_laptop(&h.dir, "bo", &h.url);
    b.clock = Box::new(FixedClock::new(T0.parse::<Ts>().unwrap().plus(std::time::Duration::from_secs(11 * 60))));
    let to_bo = HttpTransport::new(&h.url, &bo);
    let racing = Racing { inner: to_bo.clone(), ana: ana_t, other: std::cell::RefCell::new(Some(b)), hub_for_b: &to_bo };
    let hub_a = A(&to_bo, std::cell::RefCell::new(Some(racing)));
    let p = link::pass(&mut a, &hub_a, &link::rules::AllowList).unwrap();
    assert!(p.offline.as_deref().is_some_and(|w| w.contains("lease")), "A stopped: {p:?}");
    let cursor = a.read(|r, _| r.meta("team.cursor")).unwrap();
    assert_eq!(cursor.as_deref(), Some("2"), "B's cursor stands");
}

/// CER-565: a pass whose lease another pass took while its send was on the wire gets a late 429; it must not move
/// the room's retry deadline the other pass set, nor clear it.
#[test]
fn a_lost_lease_pass_never_moves_the_rooms_deadline() {
    const THEIRS: &str = "1|2";
    struct Stolen {
        dir: PathBuf,
        url: String,
        sends: usize,
    }
    impl TeamTransport for Stolen {
        fn send(&mut self, _envs: &[Envelope]) -> loom::error::Result<()> {
            self.sends += 1;
            // While this send was on the wire another pass took the lease and set the room's deadline.
            let mut other = bo_laptop(&self.dir, "bo", &self.url);
            other
                .write(Source::Sync, |tx, _| {
                    tx.set_meta("link.lease", &format!("another-pass|{}", T0.parse::<Ts>().unwrap().plus(std::time::Duration::from_secs(300))))?;
                    tx.set_meta("link.room_retry_at", THEIRS)
                })
                .unwrap();
            Err(loom::error::Error::internal("the hub answered 429: slow down")
                .with_details(json!({"status": 429, "retry_after": 600})))
        }
        fn pull(&mut self, _person: &str, _cursor: Option<&str>) -> loom::error::Result<loom::domain::team::Pulled> {
            let question = Envelope { kind: TeamKind::Status, text: String::new(), ..fyi("01JSTOLEN0000000000000001", "") };
            Ok(loom::domain::team::Pulled { envelopes: vec![question], cursor: Some("1".into()) })
        }
    }
    struct Hub<'a>(std::cell::RefCell<Option<&'a mut Stolen>>);
    impl link::HubLink for Hub<'_> {
        fn outcomes(&self) -> loom::error::Result<Vec<Outcome>> {
            Ok(vec![])
        }
        fn push_facts(&self, _facts: &[loom::hub::model::Fact]) -> loom::error::Result<()> {
            Ok(())
        }
        fn room(&self) -> Option<Box<dyn TeamTransport + '_>> {
            self.0.borrow_mut().take().map(|t| Box::new(t) as Box<dyn TeamTransport + '_>)
        }
    }
    impl TeamTransport for &mut Stolen {
        fn send(&mut self, envs: &[Envelope]) -> loom::error::Result<()> {
            (**self).send(envs)
        }
        fn pull(&mut self, person: &str, cursor: Option<&str>) -> loom::error::Result<loom::domain::team::Pulled> {
            (**self).pull(person, cursor)
        }
    }
    let dir = temp_dir("hub-room-lost-429");
    let url = "http://127.0.0.1:9".to_string();
    let mut a = bo_laptop(&dir, "bo", &url);
    let mut t = Stolen { dir: dir.clone(), url: url.clone(), sends: 0 };
    let p = link::pass(&mut a, &Hub(std::cell::RefCell::new(Some(&mut t))), &link::rules::AllowList).unwrap();
    assert!(p.room.as_ref().is_some_and(|r| r.offline.is_some()), "the late 429 is reported: {p:?}");
    assert_eq!(t.sends, 1, "the lost pass sends nothing more");
    let deadline = a.read(|r, _| r.meta("link.room_retry_at")).unwrap();
    assert_eq!(deadline.as_deref(), Some(THEIRS), "the other pass's deadline stands");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A room the hub asks to wait is not done: the pass says when to try again, and until then it
/// asks the hub nothing.
#[test]
fn a_room_backoff_is_owed_until_the_hubs_deadline() {
    struct Busy(std::cell::Cell<usize>);
    impl TeamTransport for &Busy {
        fn send(&mut self, _envs: &[Envelope]) -> loom::error::Result<()> {
            Ok(())
        }
        fn pull(&mut self, _person: &str, _cursor: Option<&str>) -> loom::error::Result<loom::domain::team::Pulled> {
            self.0.set(self.0.get() + 1);
            Err(loom::error::Error::internal("the hub answered 429: slow down")
                .with_details(json!({"status": 429, "retry_after": 120})))
        }
    }
    impl link::HubLink for Busy {
        fn outcomes(&self) -> loom::error::Result<Vec<Outcome>> {
            Ok(vec![])
        }
        fn push_facts(&self, _facts: &[loom::hub::model::Fact]) -> loom::error::Result<()> {
            Ok(())
        }
        fn room(&self) -> Option<Box<dyn TeamTransport + '_>> {
            Some(Box::new(self))
        }
    }
    let dir = temp_dir("hub-room-backoff");
    let mut a = bo_laptop(&dir, "bo", "http://127.0.0.1:9");
    let hub = Busy(std::cell::Cell::new(0));
    let at = T0.parse::<Ts>().unwrap().plus(std::time::Duration::from_secs(120));
    assert_eq!(link::room_pass(&mut a, &hub).unwrap(), link::RoomLeft::Retry(Some(at)));
    assert_eq!(link::room_pass(&mut a, &hub).unwrap(), link::RoomLeft::Retry(Some(at)));
    assert_eq!(hub.0.get(), 1, "the second pass waits for the deadline");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A full pass whose envelopes went through but whose team exchange (receipts) failed still owes the room pass a
/// wake: the room step alone ran through, so its own offline says nothing.
#[test]
fn a_failed_receipt_exchange_keeps_the_room_owed() {
    struct Quiet;
    impl TeamTransport for &Quiet {
        fn send(&mut self, _envs: &[Envelope]) -> loom::error::Result<()> {
            Ok(())
        }
        fn pull(&mut self, _person: &str, _cursor: Option<&str>) -> loom::error::Result<loom::domain::team::Pulled> {
            Ok(loom::domain::team::Pulled { envelopes: vec![], cursor: None })
        }
    }
    struct Exchange(bool);
    impl link::HubLink for Exchange {
        fn outcomes(&self) -> loom::error::Result<Vec<Outcome>> {
            Ok(vec![])
        }
        fn push_facts(&self, _facts: &[loom::hub::model::Fact]) -> loom::error::Result<()> {
            Ok(())
        }
        fn room(&self) -> Option<Box<dyn TeamTransport + '_>> {
            Some(Box::new(&Quiet))
        }
        fn team(&self, _req: &loom::domain::team::shared::TeamSync) -> Option<loom::error::Result<loom::domain::team::shared::TeamState>> {
            (!self.0).then(|| Err(loom::error::Error::internal("the hub is unreachable")))
        }
    }
    let dir = temp_dir("hub-room-owed");
    let mut a = bo_laptop(&dir, "bo", "http://127.0.0.1:9");
    let p = link::pass(&mut a, &Exchange(false), &link::rules::AllowList).unwrap();
    assert!(p.room.as_ref().is_some_and(|room| room.offline.is_none()), "the envelopes went through: {p:?}");
    assert!(p.room_owed, "the receipts did not: {p:?}");
    let p = link::pass(&mut a, &Exchange(true), &link::rules::AllowList).unwrap();
    assert!(!p.room_owed, "{p:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Round 8: a status answer the hub can't take now (429) keeps its Retry-After and the room's deadline; nothing is
/// cleared and the next pass waits.
#[test]
fn a_busy_hub_on_a_status_answer_keeps_the_rooms_deadline() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let posts = Arc::new(AtomicUsize::new(0));
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    l.set_nonblocking(true).unwrap();
    let url = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
    let p = posts.clone();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async move {
            let question = Envelope { kind: TeamKind::Status, text: String::new(), ..fyi("01JSTATUSQ0000000000000001", "") };
            let app = axum::Router::new()
                .route("/hub/v1/outcomes", axum::routing::get(|| async { axum::Json(json!([])) }))
                .route("/hub/v1/facts", axum::routing::post(|| async { axum::Json(json!({"new": 0})) }))
                .route(
                    "/hub/v1/envelopes",
                    axum::routing::get(move || {
                        let q = question.clone();
                        async move { axum::Json(json!({"envelopes": [q], "cursor": "1"})) }
                    })
                    .post(move || {
                        p.fetch_add(1, Ordering::SeqCst);
                        async {
                            (
                                axum::http::StatusCode::TOO_MANY_REQUESTS,
                                [("retry-after", "120")],
                                axum::Json(json!({"error": {"message": "slow down"}})),
                            )
                        }
                    }),
                );
            axum::serve(tokio::net::TcpListener::from_std(l).unwrap(), app).await.unwrap();
        });
    });
    let dir = temp_dir("hub-answer-429");
    let mut b = bo_laptop(&dir, "bo", &url);
    let hub = HttpTransport::new(&url, "lhub_x");
    let first = link::pass(&mut b, &hub, &link::rules::AllowList).unwrap();
    let room = first.room.expect("the room ran");
    assert_eq!(room.answered, 1, "{room:?}");
    assert!(room.offline.is_some(), "the answer's 429 is reported: {room:?}");
    assert_eq!(posts.load(Ordering::SeqCst), 1);
    assert!(b.read(|r, _| r.meta("link.room_retry_at")).unwrap().is_some(), "the deadline is kept");
    link::pass(&mut b, &hub, &link::rules::AllowList).unwrap();
    assert_eq!(posts.load(Ordering::SeqCst), 1, "the next pass waits for the deadline");
    let _ = std::fs::remove_dir_all(&dir);
}

/// CER-767: the hub serves no browser pages, so a laptop board page is not found there either; nothing redirects.
#[test]
fn the_hub_has_no_laptop_pages() {
    let h = start_hub("hub-pages");
    for path in ["/", "/board", "/room/M-1", "/api/home"] {
        let (status, headers, _) = raw(&h.url, "GET", path, None);
        assert_eq!(status, 404, "{path}: {headers:?}");
    }
}

/// CER-596: a first link over a long history that shares nothing reaches the shared facts after it in one pass.
#[test]
fn a_long_history_that_shares_nothing_takes_one_pass() {
    let h = start_hub("hub-long-history");
    let ana = person(&h, "acme-ana");
    let now: Ts = T0.parse().unwrap();
    hub::create_outcome(&*h.db, "TEAM", "acme-lead", "Export", None, Some("acme-ana".into()), now).unwrap();
    let mut a = laptop(&h.dir, "a");
    // CER-638: a top item is the person's other work; the tasks under it share nothing.
    let local = work(&mut a, "local work", None);
    for n in 0..2_200 {
        work(&mut a, &format!("local task {n}"), Some(&local));
    }
    link_to(&mut a, &h, "acme-ana");
    let to_a = HttpTransport::new(&h.url, &ana);
    link::pass(&mut a, &to_a, &link::rules::AllowList).unwrap();
    let shared = work(&mut a, "a shared task", Some("TEAM-1"));
    let p = link::pass(&mut a, &to_a, &link::rules::AllowList).unwrap();
    assert!(p.facts > 0, "{p:?}");
    assert!(hub_facts(&h).iter().any(|f| f.work_id.as_deref() == Some(shared.as_str())));
}

/// CER-632: a laptop on the hub for `me`, with `mate` its one teammate, its token where `loom link join` keeps it.
fn team_laptop(h: &Hub, name: &str, me: &str, mate: &str, token: &str) -> (App, HttpTransport) {
    let mut app = laptop(&h.dir, name);
    app.cfg.me.id = me.into();
    app.cfg.me.name = None;
    app.cfg.me.gh_login = None;
    app.cfg.me.aliases = vec![];
    app.cfg.team.members = vec![loom::config::SelfConfig { id: mate.into(), name: None, gh_login: None, aliases: vec![] }];
    link_to(&mut app, h, me);
    std::fs::write(h.dir.join(name).join(link::TOKEN_FILE), token).unwrap();
    (app, HttpTransport::new(&h.url, token))
}

fn set_flag(app: &mut App, key: &str, value: &str) {
    app.write(Source::Ui, |tx, ctx| ops::settings::set(tx, ctx, key, Some(value), None)).unwrap();
}

fn holds(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

/// CER-632 use cases 3 and 4: a secret and a file go end to end to every linked laptop of the person; the hub, its
/// files and its backup never hold the value; only the person opens it, once; another laptop or person can't take
/// it; a switch turned off refuses with the way back; an untaken send expires after 24 hours.
#[test]
fn cer632_secrets_and_files_go_end_to_end_to_the_person() {
    use loom::domain::team::sealed::SealedKind;
    use loom::link::sealed;
    let h = start_hub("hub-sealed");
    let now: Ts = T0.parse().unwrap();
    let ana_token = person(&h, "acme-ana");
    let bo_token = person(&h, "acme-bo");
    let bo2_token = hub::issue_token(&*h.db, "acme-bo", "second", now).unwrap().1;
    let (mut a, to_a) = team_laptop(&h, "ana", "acme-ana", "acme-bo", &ana_token);
    let (mut b, to_b) = team_laptop(&h, "bo", "acme-bo", "acme-ana", &bo_token);
    let (mut b2, to_b2) = team_laptop(&h, "bo2", "acme-bo", "acme-ana", &bo2_token);
    for (app, t) in [(&mut a, &to_a), (&mut b, &to_b), (&mut b2, &to_b2)] {
        link::pass(app, t, &link::rules::AllowList).unwrap();
    }
    assert_eq!(h.db.keys_of("acme-bo").unwrap().len(), 2, "each laptop registered its key");
    let mode = std::fs::metadata(h.dir.join("bo").join("vault").join("team.key")).unwrap();
    assert_eq!(loom::sys::mode(&mode), if cfg!(unix) { Some(0o600) } else { None });

    const VALUE: &str = "s3cr3t-staging-db-pass-7781";
    let marker = b"FILE-MARKER-4417-plaintext".to_vec();
    let file: Vec<u8> = marker.iter().copied().chain((0..250_000u32).flat_map(|i| i.to_le_bytes())).collect();
    let s = sealed::send(&mut a, Source::Ui, SealedKind::Secret, "acme-bo", "the staging DB password", None, VALUE.into()).unwrap();
    assert_eq!(s.laptops, 2, "sealed for each of bo's laptops");
    let f = sealed::send(&mut a, Source::Ui, SealedKind::File, "acme-bo", "run logs", Some("run.log"), file.clone()).unwrap();

    // The hub holds ciphertext only: its database, its WAL and a backup.
    let backup = h.dir.join("backup.db");
    loom::store::readonly::backup(&h.dir.join("hub.db"), &backup).unwrap();
    for p in [h.dir.join("hub.db"), h.dir.join("hub.db-wal"), backup] {
        let raw = std::fs::read(&p).unwrap_or_default();
        assert!(!holds(&raw, VALUE.as_bytes()) && !holds(&raw, &marker), "plaintext in {}", p.display());
    }
    let audit = h.db.sealed_audit(Some("acme-bo")).unwrap();
    assert_eq!(audit.len(), 2);
    assert!(audit.iter().any(|r| r.label == "the staging DB password" && r.from_person == "acme-ana" && r.taken_at.is_none()));

    // It reaches the person: listed with its label, the owner told, no value anywhere on the laptop's record.
    assert_eq!(link::pass(&mut b, &to_b, &link::rules::AllowList).unwrap().sealed, 2);
    let waiting = b.read(|r, _| sealed::waiting(r, now)).unwrap();
    assert_eq!(waiting.len(), 2);
    let told = b.db.read(|r| ops::msg::system_for_owner(r, now)).unwrap();
    assert!(told.iter().any(|m| m.text.contains("the staging DB password") && m.text.contains("only you open it")));
    assert!(!told.iter().any(|m| m.text.contains(VALUE)));

    // Never an agent, whatever it asks for; another person's laptop can't take bo's copy.
    b.caller = Caller { session_id: Some("b1".into()), ..Default::default() };
    b.write(Source::Cli, |tx, ctx| ops::session::start(tx, ctx, "b1", Some("/w"), "startup", None).map(|_| ())).unwrap();
    let err = sealed::take(&mut b, Source::Cli, &s.id).unwrap_err();
    assert!(err.message.contains("never an agent"), "{}", err.message);
    b.caller = Caller::default();
    let theirs = loom::hub::http::call("POST", &format!("{}/hub/v1/sealed/{}/take", h.url, s.id), Some(&ana_token), Some(&json!({})), &[])
        .unwrap();
    assert_eq!(theirs.status, 400, "ana's laptop has no copy of bo's secret");

    // Opened once, on one laptop: every copy goes.
    let o = sealed::take(&mut b, Source::Ui, &s.id).unwrap();
    assert_eq!(o.bytes, VALUE.as_bytes());
    assert!(sealed::take(&mut b, Source::Ui, &s.id).is_err(), "shown once");
    link::pass(&mut b2, &to_b2, &link::rules::AllowList).unwrap();
    let on_b2 = b2.read(|r, _| sealed::waiting(r, now)).unwrap();
    assert_eq!(on_b2.iter().map(|w| w.id.as_str()).collect::<Vec<_>>(), vec![f.id.as_str()], "the secret left bo's other laptop");
    let got = sealed::take(&mut b2, Source::Ui, &f.id).unwrap();
    assert_eq!((got.bytes, got.name.as_deref()), (file, Some("run.log")));
    assert!(h.db.sealed_audit(Some("acme-bo")).unwrap().iter().all(|r| r.taken_at.is_some()));
    let events = b.db.read(|r| r.events(&Default::default())).unwrap();
    assert!(!serde_json::to_string(&events).unwrap().contains(VALUE), "the laptop's record keeps no value");

    // Switches: off on one laptop seals to the other only; off on both refuses; off at the sender refuses.
    set_flag(&mut b2, "team.secrets", "off");
    link::pass(&mut b2, &to_b2, &link::rules::AllowList).unwrap();
    let one = sealed::send(&mut a, Source::Ui, SealedKind::Secret, "acme-bo", "the QA token", None, b"x1".to_vec()).unwrap();
    assert_eq!(one.laptops, 1);
    set_flag(&mut b, "team.secrets", "off");
    link::pass(&mut b, &to_b, &link::rules::AllowList).unwrap();
    let err = sealed::send(&mut a, Source::Ui, SealedKind::Secret, "acme-bo", "the QA token", None, b"x2".to_vec()).unwrap_err();
    assert!(err.message.contains("switched secrets off") && err.message.contains("team.secrets"), "{}", err.message);
    set_flag(&mut a, "team.files", "off");
    let err = sealed::send(&mut a, Source::Ui, SealedKind::File, "acme-bo", "logs", None, b"x".to_vec()).unwrap_err();
    assert!(err.message.contains("team.files = off") && err.message.contains("setting set team.files on"), "{}", err.message);
    let big = sealed::send(&mut a, Source::Ui, SealedKind::Secret, "acme-bo", "too big", None, vec![1; 70 * 1024]);
    assert!(big.is_err());

    // Untaken, it expires after 24 hours and the audit says so.
    assert_eq!(h.db.purge_sealed(now.plus(std::time::Duration::from_secs(25 * 3600))).unwrap(), 1);
    let gone = h.db.sealed_audit(Some("acme-bo")).unwrap();
    assert!(gone.iter().any(|r| r.label == "the QA token" && r.expired_at.is_some()));
    let tok = &h.db.tokens_of("acme-bo").unwrap();
    assert!(tok.iter().all(|t| h.db.sealed_for(&t.id).unwrap().is_empty()), "no copy is left");
}

/// CER-632 use case 2 on the hub: accepting a hand-over of a team outcome reassigns it to the teammate, whose board
/// gets it; with `team.handoffs` off a new assignment waits for the owner and lands once it is on again.
#[test]
fn cer632_a_handed_over_outcome_moves_on_the_hub_and_assignments_follow_the_switch() {
    use loom::domain::ops::msg::{self, Kind, Post};
    let h = start_hub("hub-handoff");
    let now: Ts = T0.parse().unwrap();
    let ana_token = person(&h, "acme-ana");
    let bo_token = person(&h, "acme-bo");
    let (mut a, to_a) = team_laptop(&h, "ana", "acme-ana", "acme-bo", &ana_token);
    let (mut b, to_b) = team_laptop(&h, "bo", "acme-bo", "acme-ana", &bo_token);
    hub::create_outcome(&*h.db, "TEAM", "acme-lead", "Invoices export", None, Some("acme-ana".into()), now).unwrap();
    assert_eq!(link::pass(&mut a, &to_a, &link::rules::AllowList).unwrap().adopted, vec!["TEAM-1".to_string()]);
    let as_session = |app: &mut App, sid: &str, f: &dyn Fn(&mut dyn loom::store::Tx, &ops::Ctx) -> loom::error::Result<()>| {
        let who = Caller { session_id: Some(sid.into()), ..Default::default() };
        let cfg = app.cfg.clone();
        app.db
            .write(|tx| {
                let ctx = who.resolve(&*tx, &cfg, now, Source::Cli)?;
                f(tx, &ctx)
            })
            .unwrap();
    };
    for (app, sid) in [(&mut a, "a1"), (&mut b, "b1")] {
        app.write(Source::Cli, |tx, ctx| ops::session::start(tx, ctx, sid, Some("/w"), "startup", None).map(|_| ())).unwrap();
    }
    as_session(&mut b, "b1", &|tx, ctx| ops::session::claim_orchestrator(tx, ctx, "b1").map(|_| ()));
    as_session(&mut a, "a1", &|tx, ctx| {
        let p = Post { kind: Kind::Handoff, to: Some("acme-bo".into()), text: "yours".into(), work: Some("TEAM-1".into()), ..Default::default() };
        msg::post(tx, ctx, &p).map(|_| ())
    });
    link::pass(&mut a, &to_a, &link::rules::AllowList).unwrap();
    link::pass(&mut b, &to_b, &link::rules::AllowList).unwrap();
    let h_msg = b.db.read(|r| msg::list(r, now, "b1", false)).unwrap().into_iter().find(|m| m.kind == Kind::Handoff).unwrap();
    as_session(&mut b, "b1", &|tx, ctx| ops::room::ack(tx, ctx, &h_msg.id, None).map(|_| ()));
    assert!(b.read(|r, _| r.work("TEAM-1")).unwrap().is_some(), "the outcome is on bo's board under its team id");
    link::pass(&mut b, &to_b, &link::rules::AllowList).unwrap();
    assert_eq!(h.db.outcome("TEAM-1").unwrap().unwrap().assignee_id.as_deref(), Some("acme-bo"), "reassigned on accept");
    // An accept sent again (a retried batch) never moves the outcome again.
    hub::assign_outcome(&*h.db, "TEAM-1", Some("acme-ana".into()), now).unwrap();
    let (rows, _) = h.db.envelopes_for("acme-ana", 0, 100).unwrap();
    let ack: Envelope = rows.into_iter().filter_map(|v| serde_json::from_value(v).ok()).find(|e: &Envelope| e.kind == TeamKind::Ack).unwrap();
    to_b.clone().send(&[ack]).unwrap();
    assert_eq!(h.db.outcome("TEAM-1").unwrap().unwrap().assignee_id.as_deref(), Some("acme-ana"), "a replay changes nothing");

    set_flag(&mut b, "team.handoffs", "off");
    hub::create_outcome(&*h.db, "TEAM", "acme-lead", "Audit log", None, Some("acme-bo".into()), now).unwrap();
    assert!(link::pass(&mut b, &to_b, &link::rules::AllowList).unwrap().adopted.is_empty(), "waits while off");
    let told = b.db.read(|r| msg::system_for_owner(r, now)).unwrap();
    assert!(told.iter().any(|m| m.text.contains("TEAM-2") && m.text.contains("team.handoffs = off")));
    set_flag(&mut b, "team.handoffs", "on");
    assert_eq!(link::pass(&mut b, &to_b, &link::rules::AllowList).unwrap().adopted, vec!["TEAM-2".to_string()]);
}

/// A sealed copy made by hand, as a teammate's modified client could: `box_name` inside, `hub_name` on the hub.
fn hand_sealed(h: &Hub, from: &str, token: &str, to: &str, box_name: &str, hub_name: &str) -> String {
    use loom::domain::team::sealed::{KeyMark, LaptopKey, Payload, SealedKind};
    /// A test database keeps its key in a file, so the store's mark is never asked.
    struct NoMark;
    impl KeyMark for NoMark {
        fn is_set(&mut self) -> loom::error::Result<bool> {
            Ok(false)
        }
        fn set(&mut self) -> loom::error::Result<()> {
            Ok(())
        }
    }
    let k = LaptopKey::load_or_create(None, &h.dir.join(from).join("loom.db"), &mut NoMark).unwrap();
    let dest = h.db.keys_of(to).unwrap().remove(0);
    let p = Payload { kind: SealedKind::File, label: "logs".into(), name: Some(box_name.into()), session: None, bytes: b"x".to_vec() };
    let b = k.seal(&dest.public_key, &p).unwrap();
    let id = ops::new_id(T0.parse().unwrap());
    let body = json!({"send_id": id, "kind": "file", "to_person": to, "to_token": dest.token_id, "label": "logs",
        "name": hub_name, "size": 1, "nonce": b.nonce, "ciphertext": b.ciphertext});
    let r = loom::hub::http::call("POST", &format!("{}/hub/v1/sealed", h.url), Some(token), Some(&body), &[]).unwrap();
    assert!(r.ok(), "{}", r.body);
    id
}

/// Review of #113, M1: a file's name inside the box never writes outside the folder; a name that differs from the
/// one the hub listed is refused.
#[test]
fn cer632_a_received_file_never_lands_outside_its_folder() {
    use loom::link::sealed;
    let h = start_hub("hub-names");
    let now: Ts = T0.parse().unwrap();
    let ana_token = person(&h, "acme-ana");
    let bo_token = person(&h, "acme-bo");
    let (mut a, to_a) = team_laptop(&h, "ana", "acme-ana", "acme-bo", &ana_token);
    let (mut b, to_b) = team_laptop(&h, "bo", "acme-bo", "acme-ana", &bo_token);
    link::pass(&mut a, &to_a, &link::rules::AllowList).unwrap();
    link::pass(&mut b, &to_b, &link::rules::AllowList).unwrap();
    let up = hand_sealed(&h, "ana", &ana_token, "acme-bo", "../escaped.txt", "escaped.txt");
    let abs = hand_sealed(&h, "ana", &ana_token, "acme-bo", "/tmp/evil.plist", "/tmp/evil.plist");
    let swapped = hand_sealed(&h, "ana", &ana_token, "acme-bo", "a.txt", "b.txt");
    link::pass(&mut b, &to_b, &link::rules::AllowList).unwrap();
    let names: Vec<Option<String>> = b.read(|r, _| sealed::waiting(r, now)).unwrap().into_iter().map(|w| w.name).collect();
    assert!(names.iter().flatten().all(|n| !n.contains('/')), "{names:?}");
    let dir = h.dir.join("downloads");
    std::fs::create_dir_all(&dir).unwrap();
    for id in [&up, &abs] {
        let w = b.read(|r, _| sealed::find(r, now, id)).unwrap();
        let (_, path) = sealed::take_into(&mut b, Source::Ui, &w, &dir).unwrap();
        assert_eq!(path.parent(), Some(dir.as_path()), "{}", path.display());
    }
    assert!(!h.dir.join("escaped.txt").exists());
    let err = sealed::take(&mut b, Source::Ui, &swapped).unwrap_err();
    assert!(err.message.contains("doesn't match"), "{}", err.message);
}

/// A file is checked to be one and to have a place before the hub hands it out, which deletes it there.
#[cfg(unix)]
#[test]
fn a_file_that_cant_be_saved_stays_on_the_hub() {
    use loom::domain::team::sealed::SealedKind;
    use loom::link::sealed;
    let h = start_hub("hub-unsaved");
    let ana_token = person(&h, "acme-ana");
    let bo_token = person(&h, "acme-bo");
    let (mut a, to_a) = team_laptop(&h, "ana", "acme-ana", "acme-bo", &ana_token);
    let (mut b, to_b) = team_laptop(&h, "bo", "acme-bo", "acme-ana", &bo_token);
    link::pass(&mut a, &to_a, &link::rules::AllowList).unwrap();
    link::pass(&mut b, &to_b, &link::rules::AllowList).unwrap();
    let f = sealed::send(&mut a, Source::Ui, SealedKind::File, "acme-bo", "run logs", Some("run.log"), b"ok".into()).unwrap();
    link::pass(&mut b, &to_b, &link::rules::AllowList).unwrap();

    let config = h.dir.join("bo.toml");
    let own = TEST_CONFIG.replace("ancestors = [\"claude\"]", "ancestors = []").replacen("[self]\nid = \"", "[self]\nid = \"acme-bo\"\n# \"", 1).replacen("id = \"ana\"", "id = \"acme-ana\"", 1);
    std::fs::write(&config, own).unwrap();
    let loom = |args: &[&str]| {
        let mut c = person_cli(&h.dir.join("bo").join("loom.db"), &config);
        c.args(args).output().unwrap()
    };
    let full = h.dir.join("full");
    std::fs::create_dir_all(&full).unwrap();
    std::fs::write(full.join("run.log"), "mine").unwrap();
    for (args, why) in [
        (vec!["room", "secret", "show", &f.id], "is a file"),
        (vec!["room", "file", "get", &f.id, "--out", full.to_str().unwrap()], "still waits for you"),
        (vec!["room", "file", "get", &f.id, "--out", "/no/such/folder"], "still waits for you"),
    ] {
        let out = loom(&args);
        let err = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(!out.status.success() && err.contains(why), "{args:?}: {err}");
        assert_eq!(to_b.waiting().unwrap().len(), 1, "{args:?}");
    }
    assert_eq!(std::fs::read(full.join("run.log")).unwrap(), b"mine");
    let free = h.dir.join("free");
    std::fs::create_dir_all(&free).unwrap();
    let out = loom(&["room", "file", "get", &f.id, "--out", free.to_str().unwrap()]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(std::fs::read(free.join("run.log")).unwrap(), b"ok");
}

/// Review of #113, M3: a file at the full 10 MB cap crosses the hub.
#[test]
fn cer632_a_full_size_file_crosses_the_hub() {
    use loom::domain::team::sealed::{MAX_FILE, SealedKind};
    use loom::link::sealed;
    let h = start_hub("hub-big");
    let ana_token = person(&h, "acme-ana");
    let bo_token = person(&h, "acme-bo");
    let (mut a, to_a) = team_laptop(&h, "ana", "acme-ana", "acme-bo", &ana_token);
    let (mut b, to_b) = team_laptop(&h, "bo", "acme-bo", "acme-ana", &bo_token);
    link::pass(&mut a, &to_a, &link::rules::AllowList).unwrap();
    link::pass(&mut b, &to_b, &link::rules::AllowList).unwrap();
    let big: Vec<u8> = (0..MAX_FILE).map(|i| (i % 251) as u8).collect();
    let s = sealed::send(&mut a, Source::Ui, SealedKind::File, "acme-bo", "a big dump", Some("dump.bin"), big.clone()).unwrap();
    link::pass(&mut b, &to_b, &link::rules::AllowList).unwrap();
    let o = sealed::take(&mut b, Source::Ui, &s.id).unwrap();
    assert!(o.bytes == big, "the full file arrived intact");
}

/// Trust on first use: the first contact pins a teammate's laptop keys; a key the hub swaps later is refused on
/// send and on open; a new laptop is sealed to only once the owner trusts it; `--reset` takes a reinstalled laptop.
#[test]
fn cer632_teammates_laptop_keys_are_pinned_on_first_use() {
    use loom::domain::team::sealed::{LaptopKey, SealedKind};
    use loom::link::{pins, sealed};
    let h = start_hub("hub-pins");
    let now: Ts = T0.parse().unwrap();
    let ana_token = person(&h, "acme-ana");
    let bo_token = person(&h, "acme-bo");
    let (mut a, to_a) = team_laptop(&h, "ana", "acme-ana", "acme-bo", &ana_token);
    let (mut b, to_b) = team_laptop(&h, "bo", "acme-bo", "acme-ana", &bo_token);
    link::pass(&mut a, &to_a, &link::rules::AllowList).unwrap();
    link::pass(&mut b, &to_b, &link::rules::AllowList).unwrap();
    let secret = |a: &mut App, label: &str| sealed::send(a, Source::Ui, SealedKind::Secret, "acme-bo", label, None, b"v".to_vec());
    assert_eq!(secret(&mut a, "first").unwrap().laptops, 1, "first contact pins bo's laptop");
    assert_eq!(a.read(|r, _| pins::pins(r, Some("acme-bo"))).unwrap().len(), 1);

    // The hub swaps bo's key: ana refuses to seal to it.
    let mut real = h.db.keys_of("acme-bo").unwrap().remove(0);
    let mut forged = real.clone();
    forged.public_key = LaptopKey::generate().public_hex();
    h.db.put_key(&forged).unwrap();
    let err = secret(&mut a, "second").unwrap_err();
    assert!(err.message.contains("different key") && err.message.contains("--reset"), "{}", err.message);
    real.updated_at = now;
    h.db.put_key(&real).unwrap();

    // A new laptop of bo's appears: not sealed to until ana trusts it.
    let bo2_token = hub::issue_token(&*h.db, "acme-bo", "second", now).unwrap().1;
    let (mut b2, to_b2) = team_laptop(&h, "bo2", "acme-bo", "acme-ana", &bo2_token);
    link::pass(&mut b2, &to_b2, &link::rules::AllowList).unwrap();
    assert_eq!(secret(&mut a, "third").unwrap().laptops, 1, "the new laptop waits for trust");
    let told = a.db.read(|r| ops::msg::system_for_owner(r, now)).unwrap();
    assert!(told.iter().any(|m| m.text.contains("new laptop") && m.text.contains("loom team trust acme-bo")));
    pins::run(&mut a, pins::TeamCmd::Trust { person: "acme-bo".into(), reset: false }).unwrap();
    assert_eq!(secret(&mut a, "fourth").unwrap().laptops, 2);
    let keys = pins::run(&mut a, pins::TeamCmd::Keys).unwrap();
    assert!(keys.text.contains("trusted") && keys.text.contains("this laptop:"), "{}", keys.text);

    // bo opens only what a pinned laptop of ana's sealed: a copy the hub forged under ana's name is refused.
    link::pass(&mut b, &to_b, &link::rules::AllowList).unwrap();
    let first = b.read(|r, _| sealed::waiting(r, now)).unwrap().into_iter().find(|w| w.label == "first").unwrap();
    sealed::take(&mut b, Source::Ui, &first.id).unwrap();
    let mallory = LaptopKey::generate();
    let dest = h.db.keys_of("acme-bo").unwrap().into_iter().find(|k| k.token_id == real.token_id).unwrap();
    let p = loom::domain::team::sealed::Payload { kind: SealedKind::Secret, label: "forged".into(), name: None, session: None, bytes: b"gotcha".to_vec() };
    let boxed = mallory.seal(&dest.public_key, &p).unwrap();
    h.db.insert_sealed(&loom::hub::model::SealedCopy {
        send_id: "01FORGEDSEND000000000000001".into(),
        to_token: dest.token_id.clone(),
        to_person: "acme-bo".into(),
        from_person: "acme-ana".into(),
        from_key: mallory.public_hex(),
        kind: "secret".into(),
        label: "forged".into(),
        name: None,
        size: 6,
        nonce: boxed.nonce,
        ciphertext: boxed.ciphertext,
        created_at: now,
        expires_at: now.plus(std::time::Duration::from_secs(3600)),
    })
    .unwrap();
    link::pass(&mut b, &to_b, &link::rules::AllowList).unwrap();
    let err = sealed::take(&mut b, Source::Ui, "01FORGEDSEND000000000000001").unwrap_err();
    assert!(err.message.contains("not one of acme-ana's trusted laptops"), "{}", err.message);

    // bo reinstalls: a new key on the same laptop token. Refused until ana resets her pins for bo.
    let mut again = real.clone();
    again.public_key = LaptopKey::generate().public_hex();
    h.db.put_key(&again).unwrap();
    assert!(secret(&mut a, "fifth").is_err());
    let Err(err) = pins::run(&mut a, pins::TeamCmd::Trust { person: "acme-bo".into(), reset: false }) else {
        panic!("a changed key needs --reset")
    };
    assert!(err.message.contains("--reset"), "{}", err.message);
    pins::run(&mut a, pins::TeamCmd::Trust { person: "acme-bo".into(), reset: true }).unwrap();
    assert_eq!(secret(&mut a, "sixth").unwrap().laptops, 2);
}

/// The hub caps what waits for one laptop from one sender, and a sender can take a send back.
#[test]
fn cer632_the_hub_caps_waiting_sends_and_a_sender_withdraws_one() {
    use loom::domain::team::sealed::SealedKind;
    use loom::link::sealed;
    let h = start_hub("hub-quota");
    let ana_token = person(&h, "acme-ana");
    let bo_token = person(&h, "acme-bo");
    let (mut a, to_a) = team_laptop(&h, "ana", "acme-ana", "acme-bo", &ana_token);
    let (mut b, to_b) = team_laptop(&h, "bo", "acme-bo", "acme-ana", &bo_token);
    link::pass(&mut a, &to_a, &link::rules::AllowList).unwrap();
    link::pass(&mut b, &to_b, &link::rules::AllowList).unwrap();
    for i in 0..loom::hub::sealed::WAITING_PER_SENDER {
        sealed::send(&mut a, Source::Ui, SealedKind::Secret, "acme-bo", &format!("token {i}"), None, b"v".to_vec()).unwrap();
    }
    let err = sealed::send(&mut a, Source::Ui, SealedKind::Secret, "acme-bo", "one more", None, b"v".to_vec()).unwrap_err();
    assert!(err.message.contains("waiting") && err.message.contains("nothing was sent"), "{}", err.message);
    let tok = h.db.tokens_of("acme-bo").unwrap().remove(0).id;
    let first = h.db.sealed_for(&tok).unwrap().remove(0).send_id;
    let r = loom::hub::http::call("DELETE", &format!("{}/hub/v1/sealed/{first}", h.url), Some(&bo_token), None, &[]).unwrap();
    assert_eq!(r.json().unwrap()["withdrawn"], 0, "only its sender takes a send back");
    let r = loom::hub::http::call("DELETE", &format!("{}/hub/v1/sealed/{first}", h.url), Some(&ana_token), None, &[]).unwrap();
    assert_eq!(r.json().unwrap()["withdrawn"], 1);
    let audit = h.db.sealed_audit(Some("acme-bo")).unwrap();
    assert!(audit.iter().any(|x| x.send_id == first && x.withdrawn_at.is_some()));
    assert_eq!(h.db.sealed_for(&tok).unwrap().len() as i64, loom::hub::sealed::WAITING_PER_SENDER - 1);
}

/// CER-726: a cancelled card leaves the board's columns (its history keeps it) and its assignee's item is cancelled
/// on the next sync; a closed one is done without shipping. Both need a reason, and settle never reopens them.
#[test]
fn a_cancelled_card_leaves_the_board_and_its_laptop_item_is_cancelled() {
    use loom::hub::cards;
    let h = start_hub("hub-cancel");
    let ana = person(&h, "acme-ana");
    let now: Ts = T0.parse().unwrap();
    for title in ["Invoices export", "Invoices export (twin)", "Docs refresh"] {
        hub::create_outcome(&*h.db, "TEAM", "acme-lead", title, None, Some("acme-ana".into()), now).unwrap();
    }
    let mut a = laptop(&h.dir, "a");
    link_to(&mut a, &h, "acme-ana");
    let to_a = HttpTransport::new(&h.url, &ana);
    assert_eq!(link::pass(&mut a, &to_a, &link::rules::AllowList).unwrap().adopted.len(), 3);

    assert!(cards::end(&*h.db, "acme-lead", "TEAM-2", cards::CANCELLED, "  ", now).is_err(), "a reason is required");
    let edit = |cancel: Option<&str>, close: Option<&str>| -> cards::CardEdit {
        serde_json::from_value(json!({"cancel": cancel, "close": close})).unwrap()
    };
    let c = cards::edit(&*h.db, "acme-lead", "TEAM-2", edit(Some("a duplicate of TEAM-1"), None), now).unwrap();
    assert_eq!(c.ended.as_deref(), Some(cards::CANCELLED));
    assert!(c.history.iter().any(|e| e.text.contains("a duplicate of TEAM-1")), "{:?}", c.history);
    let c = cards::edit(&*h.db, "acme-lead", "TEAM-3", edit(None, Some("done by hand in the wiki")), now).unwrap();
    assert_eq!((c.ended.as_deref(), c.column), (Some(cards::CLOSED), cards::Column::Shipped));
    assert!(cards::edit(&*h.db, "acme-lead", "TEAM-2", edit(Some("again"), None), now).is_err(), "already ended");

    hub::board::settle(&*h.db, &["TEAM-2".into(), "TEAM-3".into()], now).unwrap();
    assert!(h.db.outcome("TEAM-2").unwrap().unwrap().closed_at.is_some(), "settle never reopens an ended card");
    let board = cards::board(&*h.db, now).unwrap();
    let ended: Vec<(&str, Option<&str>)> =
        board.cards.iter().map(|c| (c.id.as_str(), c.ended.as_deref())).collect();
    assert!(ended.contains(&("TEAM-2", Some(cards::CANCELLED))), "kept for the Cancelled filter: {ended:?}");
    let shipped = cards::overview(&*h.db, now).unwrap().shipped_this_week;
    assert!(shipped.is_empty(), "closed without shipping is not shipped: {shipped:?}");

    link::pass(&mut a, &to_a, &link::rules::AllowList).unwrap();
    let state = |a: &mut App, id: &str| a.read(|r, _| ops::need_work(r, id)).unwrap().state;
    assert_eq!(state(&mut a, "TEAM-2"), WorkState::Cancelled, "the assignee's item is cancelled on sync");
    assert_eq!(state(&mut a, "TEAM-3"), WorkState::Cancelled);
    assert_ne!(state(&mut a, "TEAM-1"), WorkState::Cancelled);
}

/// CER-726 review S3: only a card's creator, its owner or the hub's host closes or cancels it; a shipped card stays
/// shipped; on the laptop an item in prod, or one whose PR waits on the owner's merge gate, is never cancelled, and
/// a cancel is the hub's act, not the laptop owner's.
#[test]
fn ending_a_card_is_its_peoples_call_and_never_undoes_shipped_or_gated_work() {
    use loom::hub::cards;
    let h = start_hub("hub-cancel-guard");
    let ana = person(&h, "acme-ana");
    let now: Ts = T0.parse().unwrap();
    for title in ["Invoices export", "Docs refresh", "Billing gate", "Old report", "Shipped thing"] {
        hub::create_outcome(&*h.db, "TEAM", "acme-lead", title, None, Some("acme-ana".into()), now).unwrap();
    }
    let mut a = laptop(&h.dir, "a");
    link_to(&mut a, &h, "acme-ana");
    let to_a = HttpTransport::new(&h.url, &ana);
    link::pass(&mut a, &to_a, &link::rules::AllowList).unwrap();

    let refused = cards::end(&*h.db, "acme-ben", "TEAM-1", cards::CANCELLED, "not mine", now).unwrap_err();
    assert!(refused.message.contains("creator"), "{}", refused.message);
    h.db.set_closed("TEAM-5", Some(now)).unwrap();
    let shipped = cards::end(&*h.db, cards::HUB_ADMIN, "TEAM-5", cards::CLOSED, "tidy", now).unwrap_err();
    assert!(shipped.message.contains("shipped"), "{}", shipped.message);
    assert_eq!(h.db.outcome("TEAM-5").unwrap().unwrap().closed_at, Some(now), "the shipped date stays");

    // TEAM-2 is in prod on the laptop; TEAM-3 has a PR waiting on the owner's merge gate.
    let child = work(&mut a, "the docs", Some("TEAM-2"));
    ship(&mut a, &child, 41);
    let url = "https://github.com/acme/acme-app/pull/88".to_string();
    let pr = Pr {
        url: url.clone(),
        repo: "acme/acme-app".into(),
        number: 88,
        author_id: None,
        branch: Some("team-3-x".into()),
        base: Some("main".into()),
        work_id: Some("TEAM-3".into()),
        also_work: vec![],
        title: Some("billing".into()),
        state: PrState::Open,
        review: PrReview::None,
        awaiting: PrAwaiting::None,
        review_rounds: 1,
        ci: CiState::Success,
        checks: json!([]),
        head_sha: Some(format!("{:040x}", 88)),
        merge_sha: None,
        opened_at: Some(now),
        merged_at: None,
        synced_at: now,
        detail: Default::default(),
    };
    a.write(Source::Sync, |tx, _| tx.upsert_pr(&pr)).unwrap();
    let gate = DecisionAsk {
        kind: DecisionKind::Approval,
        what: "Merge gate: acme-app#88 changes billing paths".into(),
        ask: "Approve the merge?".into(),
        unblocks: format!("the merge of acme-app#88 ({url})"),
        options: vec!["Approve".into(), "Hold".into()],
        gate_for: Some(GateFor::Merge),
        work_id: Some("TEAM-3".into()),
    };
    a.write(Source::Cli, |tx, ctx| ops::decide::ask(tx, ctx, &gate)).unwrap();

    for (id, by) in [("TEAM-2", "acme-ana"), ("TEAM-3", "acme-lead"), ("TEAM-4", cards::HUB_ADMIN)] {
        cards::end(&*h.db, by, id, cards::CANCELLED, "not needed", now).unwrap();
    }
    link::pass(&mut a, &to_a, &link::rules::AllowList).unwrap();
    let item = |a: &mut App, id: &str| a.read(|r, _| ops::need_work(r, id)).unwrap();
    assert_ne!(item(&mut a, "TEAM-2").state, WorkState::Cancelled, "work in prod stays");
    assert_ne!(item(&mut a, "TEAM-3").state, WorkState::Cancelled, "a PR waiting on the merge gate keeps its item");
    assert_eq!(item(&mut a, "TEAM-4").state, WorkState::Cancelled);
    let by = a
        .read(|r, _| {
            let q = loom::store::EventQuery {
                work_id: Some("TEAM-4".into()),
                kinds: vec![ty::WORK_CANCELLED.into()],
                ..Default::default()
            };
            Ok(r.events(&q)?.into_iter().map(|e| (e.actor_id, e.data["reason"].clone())).collect::<Vec<_>>())
        })
        .unwrap();
    assert_eq!(by.len(), 1);
    assert_eq!(by[0].0, "service:hub", "the hub's act, not the laptop owner's");
    assert!(by[0].1.as_str().unwrap_or_default().contains("by hub-admin"), "{:?}", by[0].1);
}

/// A pseudo terminal: the side a person types at and reads from, and the side a program gets.
#[cfg(unix)]
fn terminal() -> (std::fs::File, std::fs::File) {
    use std::os::fd::FromRawFd;
    use std::ptr::null_mut;
    let (mut person, mut program) = (0, 0);
    // SAFETY: openpty fills the two descriptors, each then owned by one File; the name and settings may be null.
    unsafe {
        assert_eq!(libc::openpty(&mut person, &mut program, null_mut(), null_mut(), null_mut()), 0);
        libc::fcntl(person, libc::F_SETFD, libc::FD_CLOEXEC);
        libc::fcntl(program, libc::F_SETFD, libc::FD_CLOEXEC);
        (std::fs::File::from_raw_fd(person), std::fs::File::from_raw_fd(program))
    }
}

/// `loom` on the database `db`, run by a person: nothing of a session around it.
#[cfg(unix)]
fn person_cli(db: &std::path::Path, config: &std::path::Path) -> std::process::Command {
    let mut c = std::process::Command::new(env!("CARGO_BIN_EXE_loom"));
    c.env("LOOM_DB", db).env("LOOM_CONFIG", config).env("LOOM_NOW", T0);
    for k in ["LOOM_SESSION", "LOOM_AGENT", "LOOM_RUN", "LOOM_ACTOR", "CLAUDE_CODE_SESSION_ID", "CLAUDECODE", "CODEX_THREAD_ID"] {
        c.env_remove(k);
    }
    c
}

/// What a program writes to the terminal whose person's side is `person`, as it comes.
#[cfg(unix)]
fn watch(person: &std::fs::File) -> std::sync::mpsc::Receiver<String> {
    use std::io::Read;
    let (tx, rx) = std::sync::mpsc::channel();
    let mut screen = person.try_clone().unwrap();
    std::thread::spawn(move || {
        let mut chunk = [0; 1024];
        while let Ok(n @ 1..) = screen.read(&mut chunk) {
            let _ = tx.send(String::from_utf8_lossy(&chunk[..n]).into_owned());
        }
    });
    rx
}

/// Waits until `child` asks for the token; what it showed until then.
#[cfg(unix)]
fn asked(child: &mut std::process::Child, screen: &std::sync::mpsc::Receiver<String>) -> String {
    let mut shown = String::new();
    while !shown.contains("laptop token") {
        match screen.recv_timeout(std::time::Duration::from_secs(30)) {
            Ok(text) => shown.push_str(&text),
            Err(_) => {
                let _ = child.kill();
                panic!("it never asked for the token: {shown}");
            }
        }
    }
    shown
}

/// Waits for `child` to end.
#[cfg(unix)]
fn ended(child: &mut std::process::Child) -> std::process::ExitStatus {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        match child.try_wait().unwrap() {
            Some(status) => return status,
            None if std::time::Instant::now() < until => std::thread::sleep(std::time::Duration::from_millis(20)),
            None => {
                let _ = child.kill();
                panic!("it did not end");
            }
        }
    }
}

/// Ctrl-C at the token prompt ends the program and leaves the terminal showing what is typed.
#[cfg(unix)]
#[test]
fn ctrl_c_at_the_token_prompt_brings_the_echo_back() {
    use std::os::fd::AsRawFd;
    use std::os::unix::process::ExitStatusExt;
    let dir = temp_dir("hub-prompt-interrupted");
    let config = dir.join("loom.toml");
    std::fs::write(&config, TEST_CONFIG.replace("ancestors = [\"claude\"]", "ancestors = []")).unwrap();
    let (person, program) = terminal();
    let echoes = |terminal: &std::fs::File| {
        // SAFETY: termios is plain data that tcgetattr fills for a descriptor this test owns.
        unsafe {
            let mut now: libc::termios = std::mem::zeroed();
            assert_eq!(libc::tcgetattr(terminal.as_raw_fd(), &mut now), 0);
            now.c_lflag & libc::ECHO != 0
        }
    };
    let mut cmd = person_cli(&dir.join("loom.db"), &config);
    cmd.args(["link", "join", "http://127.0.0.1:9"]);
    cmd.stdin(program.try_clone().unwrap()).stdout(program.try_clone().unwrap()).stderr(program.try_clone().unwrap());
    let mut child = cmd.spawn().unwrap();
    let screen = watch(&person);
    asked(&mut child, &screen);
    assert!(!echoes(&program), "hidden while it asks");
    // SAFETY: the signal Ctrl-C sends, to a child this test started and has not waited for.
    assert_eq!(unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGINT) }, 0);
    assert_eq!(ended(&mut child).signal(), Some(libc::SIGINT), "ended by the signal, as any program is");
    assert!(echoes(&program), "and the terminal shows what is typed again");
}

/// `link join` run by a person asks for the token, takes one line (no end-of-file key) and never shows it, so the
/// command the hub's page gives holds no token. Piped, it takes what the pipe holds.
#[cfg(unix)]
#[test]
fn link_join_asks_for_the_token_at_a_terminal_and_takes_it_from_a_pipe() {
    use std::io::Write;
    use std::process::Stdio;
    let h = start_hub("hub-join-prompt");
    let token = person(&h, "acme-ana");
    let config = h.dir.join("loom.toml");
    std::fs::write(&config, TEST_CONFIG.replace("ancestors = [\"claude\"]", "ancestors = []")).unwrap();
    let join = |name: &str| {
        let dir = h.dir.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let mut c = person_cli(&dir.join("loom.db"), &config);
        c.args(["link", "join", &h.url]);
        c
    };
    let linked = |name: &str| {
        let mut db = Db::open(&h.dir.join(name).join("loom.db")).unwrap();
        db.read(|r| link::linked(r)).unwrap().map(|l| l.person)
    };

    let (mut person, program) = terminal();
    let mut cmd = join("typed");
    cmd.stdin(program.try_clone().unwrap()).stdout(program.try_clone().unwrap()).stderr(program);
    let mut child = cmd.spawn().unwrap();
    drop(cmd);
    let screen = watch(&person);
    let mut shown = asked(&mut child, &screen);
    writeln!(person, "{token}").unwrap();
    let status = ended(&mut child);
    while let Ok(text) = screen.recv_timeout(std::time::Duration::from_millis(500)) {
        shown.push_str(&text);
    }
    assert!(status.success(), "{shown}");
    assert!(!shown.contains(&token), "the token showed on the terminal");
    assert_eq!(linked("typed").as_deref(), Some("acme-ana"));

    let mut child = join("piped").stdin(Stdio::piped()).stdout(Stdio::null()).spawn().unwrap();
    writeln!(child.stdin.take().unwrap(), "{token}").unwrap();
    assert!(child.wait().unwrap().success());
    assert_eq!(linked("piped").as_deref(), Some("acme-ana"));
}
