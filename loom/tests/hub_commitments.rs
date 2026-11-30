//! CER-638 proofs: the commitment board on the hub. Cards are created, split and assigned on the hub and land on
//! the assignee's laptop; their column, rollup, rework, forecast and waits come only from the facts laptops send;
//! a paused card moves on its own; owner questions show once with their words; other work, usage and CI reach the
//! hub; nothing under `[link.private]` leaves the laptop; a rebuild from facts gives the same board; and the API
//! answers field for field what `web/src/lib/hub-fixture.json` shows.

mod common;

use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Value, json};

use common::{T0, temp_dir};
use loom::cli::app::{App, Caller};
use loom::clock::{Clock, FixedClock, Ts};
use loom::config::Config;
use loom::domain::input::{DecisionAsk, WorkCreate, WorkEdit};
use loom::domain::model::*;
use loom::domain::ops;
use loom::hub::cards::{self, CardEdit, CardInput, Column, PauseInput};
use loom::hub::model::{Fact, Person};
use loom::hub::{self, HubConfig, HubState};
use loom::link::{self, HttpTransport, Linked};
use loom::store::hub::{HubStore, SqliteHub};
use loom::store::{Db, Store};

const TEST_CONFIG: &str = include_str!("../fixtures/test-loom.toml");
const FIXTURE: &str = include_str!("../../web/src/lib/hub-fixture.json");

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

fn now() -> Ts {
    T0.parse().unwrap()
}

fn at(mins: u64) -> Ts {
    now().plus(std::time::Duration::from_secs(mins * 60))
}

fn start_hub(name: &str) -> Hub {
    let dir = temp_dir(name);
    let db = Arc::new(SqliteHub::open(&dir.join("hub.db")).unwrap());
    let state = Arc::new(HubState {
        db: db.clone(),
        cfg: HubConfig { prefix: "TEAM".into(), oidc: None },
        clock: Box::new(At(now())),
    });
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    l.set_nonblocking(true).unwrap();
    let url = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
    std::thread::spawn(move || hub::serve_on(l, state));
    Hub { url, db, dir }
}

fn person(h: &Hub, id: &str) -> String {
    h.db.upsert_person(&Person {
        id: id.into(),
        name: Some(id.to_uppercase()),
        email: Some(format!("{id}@acme.example")),
        issuer: None,
        subject: None,
        created_at: now(),
    })
    .unwrap();
    hub::issue_token(&*h.db, id, "laptop", now()).unwrap().1
}

fn laptop(h: &Hub, name: &str, who: &str, private: (&[&str], &[&str])) -> App {
    let d = h.dir.join(name);
    std::fs::create_dir_all(&d).unwrap();
    let mut cfg = Config::parse(TEST_CONFIG, "test").unwrap();
    cfg.link.private.repos = private.0.iter().map(|s| s.to_string()).collect();
    cfg.link.private.areas = private.1.iter().map(|s| s.to_string()).collect();
    let mut app = App {
        db: Db::open(&d.join("loom.db")).unwrap(),
        cfg,
        clock: Box::new(FixedClock::new(now())),
        caller: Caller::default(),
        json: false,
    };
    let l = Linked { url: h.url.clone(), person: who.into(), prefix: "TEAM".into() };
    app.write(Source::Cli, |tx, _| link::set_linked(tx, &l)).unwrap();
    app
}

fn work(app: &mut App, title: &str, parent: Option<&str>, repo: &str, areas: &[&str]) -> String {
    let input = WorkCreate {
        title: title.into(),
        kind: Some(WorkType::Feature),
        repo: Some(repo.into()),
        areas: areas.iter().map(|a| a.to_string()).collect(),
        parent_id: parent.map(str::to_string),
        horizon: Some(Horizon::Now),
        ..Default::default()
    };
    app.write(Source::Cli, |tx, ctx| ops::work::create(tx, ctx, &input)).unwrap().work.id
}

fn sync(app: &mut App, token: &str, h: &Hub) {
    let t = HttpTransport::new(&h.url, token);
    for _ in 0..20 {
        let p = link::pass(app, &t, &link::rules::AllowList).unwrap();
        assert!(p.offline.is_none() && p.set_aside.is_empty(), "{p:?}");
        if p.facts == 0 {
            return;
        }
    }
    panic!("the link never caught up");
}

fn all_facts(h: &Hub) -> Vec<Fact> {
    h.db.facts_since(&hub::FACT_KINDS, "2000-01-01T00:00:00Z".parse().unwrap()).unwrap()
}

fn fact(id: &str, who: &str, kind: &str, outcome: Option<&str>, work: Option<&str>, t: Ts, data: Value) -> Fact {
    Fact {
        id: id.into(),
        person_id: who.into(),
        kind: kind.into(),
        outcome_id: outcome.map(str::to_string),
        work_id: work.map(str::to_string),
        repo: Some("acme-app".into()),
        at: t,
        data,
    }
}

fn stage(id: &str, card: &str, work: &str, stage: &str, t: Ts) -> Fact {
    fact(id, "ana", "item.stage", Some(card), Some(work), t, json!({"stage": stage, "since": t}))
}

fn card(h: &Hub, id: &str) -> cards::Card {
    cards::card(&*h.db, id, at(600)).unwrap()
}

fn input(title: &str) -> CardInput {
    CardInput { title: title.into(), ..Default::default() }
}

#[test]
fn a_card_is_split_and_assigned_on_the_hub_lands_on_the_laptop_and_moves_only_by_facts() {
    let h = start_hub("cmt-flow");
    let ana = person(&h, "ana");
    person(&h, "lead");
    let feature = CardInput {
        title: "Renewal reminders".into(),
        description: Some("Customers get a reminder before a renewal.".into()),
        priority: Some("high".into()),
        target_date: Some("2026-12-12".into()),
        repo: Some("acme-app".into()),
        jira_key: Some("ACME-41".into()),
        release_notes: Some("Deploy acme-api first, then acme-app.".into()),
        ..Default::default()
    };
    let f = cards::create(&*h.db, "TEAM", "lead", feature, now()).unwrap();
    assert_eq!((f.id.as_str(), f.priority.as_str(), f.jira_key.as_deref()), ("TEAM-1", "high", Some("ACME-41")));
    assert_eq!(f.release_notes, "Deploy acme-api first, then acme-app.", "a card carries release notes");
    let mods = cards::split(
        &*h.db,
        "TEAM",
        "lead",
        "TEAM-1",
        vec![CardInput { assignee: Some("ana".into()), ..input("Reminder emails") }],
        false,
        now(),
    )
    .unwrap();
    assert_eq!(mods[0].parent.as_deref(), Some("TEAM-1"));
    assert_eq!(mods[0].repo.as_deref(), Some("acme-app"), "a module takes its feature's repo");
    assert!(cards::split(&*h.db, "TEAM", "lead", "TEAM-2", vec![input("deeper")], false, now()).is_err(), "two levels only");
    assert_eq!(card(&h, "TEAM-1").modules, vec!["TEAM-2".to_string()]);
    assert_eq!(card(&h, "TEAM-2").column, Column::Shaping, "no local breakdown yet");

    // Assigned: it lands on ana's laptop as an item she breaks down there.
    let mut a = laptop(&h, "a", "ana", (&[], &[]));
    sync(&mut a, &ana, &h);
    let mirror = a.read(|r, _| ops::need_work(r, "TEAM-2")).unwrap();
    assert_eq!(mirror.title, "Reminder emails");
    assert!(mirror.body_md.contains("A module of TEAM-1"), "{}", mirror.body_md);
    assert_eq!(mirror.priority, Priority::High, "the feature's priority came with it");
    let task = work(&mut a, "wording of the agent's task", Some("TEAM-2"), "acme-app", &[]);
    sync(&mut a, &ana, &h);
    assert_eq!(card(&h, "TEAM-2").column, Column::Building, "{:?}", card(&h, "TEAM-2"));
    assert_eq!(card(&h, "TEAM-1").column, Column::Building, "a feature rolls up from its modules");
    assert_eq!(card(&h, "TEAM-2").rollup.total, 1);
    assert!(
        !serde_json::to_string(&all_facts(&h)).unwrap().contains("wording of the agent"),
        "a part's title stays home"
    );

    // An agent saying its item is done moves nothing: no stage fact, the same column.
    a.caller = common::agent("s-1", "builder");
    let _ = a.write(Source::Cli, |tx, ctx| ops::work::move_to(tx, ctx, &task, WorkState::Done));
    a.caller = Caller::default();
    sync(&mut a, &ana, &h);
    assert_eq!(card(&h, "TEAM-2").column, Column::Building, "an agent's done never moves a card");

    // A question only ana answers: Waiting, on her, with its words and since when.
    let ask = DecisionAsk {
        kind: DecisionKind::Decision,
        what: "Send the 1-day reminder by SMS too?".into(),
        ask: "SMS costs extra".into(),
        unblocks: "the reminders".into(),
        options: vec!["Yes".into(), "No".into()],
        gate_for: None,
        work_id: Some(task.clone()),
    };
    a.write(Source::Cli, |tx, ctx| ops::decide::ask(tx, ctx, &ask)).unwrap();
    sync(&mut a, &ana, &h);
    let c = card(&h, "TEAM-2");
    assert_eq!(c.column, Column::Waiting, "{c:?}");
    assert_eq!((c.waiting[0].kind.as_str(), c.waiting[0].who.as_str()), ("owner", "ana"));
    assert_eq!(c.waiting[0].what, "Send the 1-day reminder by SMS too?");

    // Merged work is On QA whatever waits; then Verified; in prod with its checks failing stays Verified; Shipped.
    let open_pr = json!({"key": "TEAM-2", "prs": [{"url": "https://github.com/acme/acme-app/pull/7", "repo": "acme-app",
        "number": 7, "state": "open", "ci": "passing"}]});
    h.db.insert_facts(&[fact("s1", "ana", cards::SNAP_CARD, Some("TEAM-2"), None, at(30), open_pr)]).unwrap();
    assert_eq!(card(&h, "TEAM-2").prs[0].ci.as_deref(), Some("passing"), "an open PR shows its CI");
    h.db.insert_facts(&[
        stage("f1", "TEAM-2", &task, "merged", at(40)),
        fact(
            "f2",
            "ana",
            "pr.merged",
            Some("TEAM-2"),
            Some(&task),
            at(40),
            json!({"pr": "https://github.com/acme/acme-app/pull/7", "review_rounds": 2}),
        ),
    ])
    .unwrap();
    let c = card(&h, "TEAM-2");
    assert_eq!(c.column, Column::OnQa);
    assert_eq!((c.prs[0].state.as_str(), c.prs[0].ci.as_deref()), ("merged", None), "no PR CI after the merge");
    h.db.insert_facts(&[stage("f3", "TEAM-2", &task, "qa_verified", at(50))]).unwrap();
    assert_eq!(card(&h, "TEAM-2").column, Column::Verified);
    let unchecked = json!({"key": "TEAM-2", "prs": [], "unchecked": [task.clone()]});
    let prod = [
        stage("f4", "TEAM-2", &task, "in_prod", at(60)),
        fact("s2", "ana", cards::SNAP_CARD, Some("TEAM-2"), None, at(60), unchecked),
    ];
    h.db.insert_facts(&prod).unwrap();
    assert_eq!(card(&h, "TEAM-2").column, Column::Verified, "in prod, its prod checks not passing yet");
    let checked = json!({"key": "TEAM-2", "prs": [], "unchecked": []});
    h.db.insert_facts(&[fact("s3", "ana", cards::SNAP_CARD, Some("TEAM-2"), None, at(70), checked)]).unwrap();
    assert_eq!(card(&h, "TEAM-2").column, Column::Shipped);
    assert_eq!(card(&h, "TEAM-2").column_since, at(60), "when its last part reached prod");

    // Edits keep their history, each saying what changed.
    let e = CardEdit { release_notes: Some("api, then app".into()), ..Default::default() };
    let c = cards::edit(&*h.db, "lead", "TEAM-1", e, at(80)).unwrap();
    assert_eq!(c.release_notes, "api, then app");
    assert!(
        c.history.iter().any(|x| x.kind == "split") && c.history.iter().any(|x| x.kind == "edited"),
        "{:?}",
        c.history
    );
    assert!(c.history.iter().any(|x| x.text == "edited the release notes"), "{:?}", c.history);

    // The board read from the stored facts again is the same board.
    let before = serde_json::to_value(cards::board(&*h.db, at(600)).unwrap()).unwrap();
    assert_eq!(h.db.rebuild_projection().unwrap(), all_facts(&h).len());
    let after = serde_json::to_value(cards::board(&*h.db, at(600)).unwrap()).unwrap();
    assert_eq!(before, after, "hub rebuild from facts gives the same board");
}

#[test]
fn a_paused_card_moves_on_by_itself_when_what_it_waits_for_happens() {
    let h = start_hub("cmt-pause");
    person(&h, "ana");
    cards::create(&*h.db, "TEAM", "lead", input("API endpoint"), now()).unwrap();
    cards::create(&*h.db, "TEAM", "lead", input("App screen"), now()).unwrap();
    cards::create(&*h.db, "TEAM", "lead", input("Pricing copy"), now()).unwrap();
    let pause = |kind: &str, r: &str, until: &str| CardEdit {
        pause: Some(Some(PauseInput { kind: kind.into(), reference: r.into(), until: until.into() })),
        ..Default::default()
    };
    let c = cards::edit(&*h.db, "lead", "TEAM-2", pause("card", "TEAM-1", "merged"), at(1)).unwrap();
    assert_eq!(c.column, Column::Waiting);
    assert_eq!(c.paused.as_ref().unwrap().text, "TEAM-1 merged");
    assert!(cards::edit(&*h.db, "lead", "TEAM-2", pause("card", "TEAM-2", "merged"), at(1)).is_err(), "not on itself");
    cards::edit(&*h.db, "lead", "TEAM-3", pause("decision", "ana:D-4", "answered"), at(1)).unwrap();

    h.db.insert_facts(&[stage("p1", "TEAM-1", "ENG-1", "in_pr", at(5))]).unwrap();
    assert_eq!(card(&h, "TEAM-2").column, Column::Waiting, "TEAM-1 has not merged");
    h.db.insert_facts(&[stage("p2", "TEAM-1", "ENG-1", "merged", at(10))]).unwrap();
    let c = card(&h, "TEAM-2");
    assert_eq!(c.paused.as_ref().unwrap().met_at, Some(at(10)));
    assert_eq!(c.column, Column::Shaping, "moved on by itself once TEAM-1 merged");

    let asked =
        fact("d1", "ana", "decision.asked", None, None, at(2), json!({"decision": "D-4", "text": "Which tier?"}));
    h.db.insert_facts(&[asked]).unwrap();
    assert_eq!(card(&h, "TEAM-3").column, Column::Waiting);
    h.db.insert_facts(&[fact("d2", "ana", "decision.answered", None, None, at(20), json!({"decision": "D-4"}))])
        .unwrap();
    assert_eq!(card(&h, "TEAM-3").paused.as_ref().unwrap().met_at, Some(at(20)));
    assert_eq!(card(&h, "TEAM-3").column, Column::Shaping);
    let c =
        cards::edit(&*h.db, "lead", "TEAM-3", CardEdit { pause: Some(None), ..Default::default() }, at(30)).unwrap();
    assert!(c.paused.is_none() && c.history.iter().any(|x| x.kind == "resumed"));
}

#[test]
fn a_card_carries_its_rollup_rework_and_forecast_and_shows_at_risk() {
    let h = start_hub("cmt-rework");
    person(&h, "ana");
    let c = CardInput { target_date: Some("2026-11-10".into()), assignee: Some("ana".into()), ..input("Exports") };
    cards::create(&*h.db, "TEAM", "lead", c, now()).unwrap();
    let forecast = json!({"key": "TEAM-1", "forecast": {"p50": "2026-11-08", "p85": "2026-11-12", "sample_size": 4,
        "thin": true, "basis": "throughput of the last 8 weeks", "at": at(1)}, "waits": [
        {"kind": "external", "who": "outside", "what": "vendor raising a limit", "since": at(1)},
        {"kind": "person", "who": "bo", "what": "TEAM-9 merged", "since": at(1)}], "prs": []});
    h.db.insert_facts(&[
        stage("r1", "TEAM-1", "ENG-1", "in_pr", at(1)),
        stage("r2", "TEAM-1", "ENG-1", "building", at(2)),
        stage("r3", "TEAM-1", "ENG-2", "qa_verified", at(3)),
        stage("r4", "TEAM-1", "ENG-3", "planned", at(3)),
        fact(
            "r5",
            "ana",
            "pr.merged",
            Some("TEAM-1"),
            Some("ENG-2"),
            at(4),
            json!({"pr": "https://x/pull/1", "review_rounds": 3}),
        ),
        fact(
            "r6",
            "ana",
            "decision.answered",
            Some("TEAM-1"),
            None,
            at(4),
            json!({"decision": "D-1", "rejected": true, "reason": "no"}),
        ),
        fact("r7", "ana", "mistake.recorded", Some("TEAM-1"), Some("ENG-2"), at(4), json!({"outcome": "escaped"})),
        fact(
            "r8",
            "ana",
            cards::RED_AFTER_MERGE,
            Some("TEAM-1"),
            Some("ENG-2"),
            at(4),
            json!({"pr": "https://x/pull/1"}),
        ),
        fact("r9", "ana", cards::SNAP_CARD, Some("TEAM-1"), None, at(5), forecast),
    ])
    .unwrap();
    let c = cards::card(&*h.db, "TEAM-1", now()).unwrap();
    assert_eq!((c.rollup.building, c.rollup.qa_verified, c.rollup.planned, c.rollup.total), (1, 1, 1, 3));
    assert_eq!(
        (
            c.rework.reopened,
            c.rework.review_rounds,
            c.rework.rejected_rounds,
            c.rework.mistakes_escaped,
            c.rework.red_after_merge
        ),
        (1, 3, 1, 1, 1)
    );
    let f = c.forecast.clone().unwrap();
    assert!(f.thin && f.sample_size == 4, "{f:?}");
    assert!(c.at_risk && c.risk_reasons[0].contains("after the target 2026-11-10"), "{:?}", c.risk_reasons);
    assert_eq!(c.column, Column::Waiting, "a wait outside and on a teammate");
    let late = cards::card(&*h.db, "TEAM-1", "2026-11-11T00:00:00Z".parse().unwrap()).unwrap();
    assert_eq!(late.risk_reasons, vec!["past its target date 2026-11-10".to_string()]);
    let o = cards::overview(&*h.db, now()).unwrap();
    assert_eq!(o.external_waits.len(), 1);
    assert_eq!(o.person_waits[0].wait.who, "bo");
    assert_eq!(o.verified_not_released[0].waiting[0].work_id, "ENG-2");
    let bo = cards::people(&*h.db, now()).unwrap();
    assert!(bo.iter().all(|p| p.id != "bo"), "bo is not on this hub, his wait still shows on the card");
}

#[test]
fn owner_questions_reach_the_hub_once_with_their_words_and_never_an_answer() {
    let h = start_hub("cmt-decisions");
    let ana = person(&h, "ana");
    let mut a = laptop(&h, "a", "ana", (&[], &[]));
    let item = work(&mut a, "Billing cleanup", None, "acme-app", &[]);
    let ask = |what: &str| DecisionAsk {
        kind: DecisionKind::Approval,
        what: what.into(),
        ask: "the long form of the question".into(),
        unblocks: "billing".into(),
        options: vec!["Approve".into(), "Hold".into()],
        gate_for: None,
        work_id: Some(item.clone()),
    };
    let d1 =
        a.write(Source::Cli, |tx, ctx| ops::decide::ask(tx, ctx, &ask("Drop the legacy invoice format?"))).unwrap();
    let d2 = a.write(Source::Cli, |tx, ctx| ops::decide::ask(tx, ctx, &ask("Remove the CSV endpoint?"))).unwrap();
    sync(&mut a, &ana, &h);
    let o = cards::overview(&*h.db, at(90)).unwrap();
    let d = o.owner_decisions.iter().find(|d| d.id == format!("ana:{}", d1.id)).unwrap();
    assert_eq!(
        (d.text.as_str(), d.product.as_deref(), d.age_secs),
        ("Drop the legacy invoice format?", Some("acme-app"), 90 * 60)
    );

    a.write(Source::Cli, |tx, ctx| ops::decide::answer(tx, ctx, &d1.id, "Approve, use code 7731")).unwrap();
    a.write(Source::Cli, |tx, ctx| ops::decide::answer(tx, ctx, &d2.id, "Hold: the export still reads it")).unwrap();
    sync(&mut a, &ana, &h);
    assert!(cards::overview(&*h.db, at(90)).unwrap().owner_decisions.is_empty());
    let all = serde_json::to_string(&all_facts(&h)).unwrap();
    assert!(!all.contains("7731"), "an answer's value never leaves: {all}");
    assert!(!all.contains("long form"), "only the short question leaves");
    assert!(all.contains("\"rejected\":true") && all.contains("the export still reads it"), "a no keeps its reason");

    // The same question asked twice (two sessions, two ids) shows once, its other id beside it.
    h.db.insert_facts(&[
        fact("q1", "bo", "decision.asked", None, None, at(1), json!({"decision": "D-14", "text": "SMS too?"})),
        fact("q2", "bo", "decision.asked", None, None, at(2), json!({"decision": "D-15", "text": "sms  too"})),
        fact("q3", "ana", "decision.asked", None, None, at(2), json!({"decision": "D-16", "text": "sms too"})),
    ])
    .unwrap();
    let o = cards::overview(&*h.db, at(90)).unwrap();
    let bo: Vec<_> = o.owner_decisions.iter().filter(|d| d.person == "bo").collect();
    assert_eq!(bo.len(), 1, "{:?}", o.owner_decisions);
    assert_eq!((bo[0].id.as_str(), bo[0].also.clone()), ("bo:D-14", vec!["bo:D-15".to_string()]));
    assert_eq!(o.owner_decisions.len(), 2, "another person's same words are their own question");
}

#[test]
fn other_work_usage_and_ci_reach_the_hub_and_private_work_never_leaves() {
    let h = start_hub("cmt-private");
    let ana = person(&h, "ana");
    cards::create(&*h.db, "TEAM", "lead", CardInput { assignee: Some("ana".into()), ..input("Exports") }, now())
        .unwrap();
    let mut a = laptop(&h, "a", "ana", (&["acme/tools"], &["internal"]));
    sync(&mut a, &ana, &h);
    let public = work(&mut a, "Flaky date test in billing", None, "acme-app", &[]);
    let hidden_repo = work(&mut a, "hidden repo chore", None, "tools", &[]);
    let hidden_area = work(&mut a, "hidden area chore", None, "acme-app", &["internal/scripts"]);
    let hidden_child = work(&mut a, "hidden part of a card", Some("TEAM-1"), "tools", &[]);
    let hidden_below = work(&mut a, "below a hidden item", Some(&hidden_area), "acme-app", &[]);
    let shown_child = work(&mut a, "shown part of a card", Some("TEAM-1"), "acme-app", &[]);

    // A session with a run on each of a public and a private item; their tokens and models.
    let sess = a
        .write(Source::Cli, |tx, ctx| ops::session::start(tx, ctx, "sess-1", Some("/w/x"), "startup", None))
        .unwrap()
        .0;
    let who = Caller { session_id: Some(sess.id.clone()), ..Default::default() };
    for (w, model) in [(&public, "claude-opus-5-5"), (&hidden_repo, "claude-sonnet-5")] {
        let mut s = common::start(w);
        s.enforce = false;
        s.model = Some(model.into());
        s.transcript_path = Some("/home/ana/.claude/transcript-secret.jsonl".into());
        let cfg = a.cfg.clone();
        let run =
            a.db.write(|tx| {
                let ctx = who.resolve(&*tx, &cfg, now(), Source::Cli)?;
                Ok(ops::run::start(tx, &ctx, &s)?)
            })
            .unwrap()
            .unwrap();
        let u = TokenUsage {
            tokens_in: 1_000_000,
            tokens_out: 100_000,
            cache_read: 0,
            cache_write: 0,
            model: Some(model.into()),
        };
        a.write(Source::Hook, |tx, ctx| ops::run::add_tokens(tx, ctx, &run.id, &u, false)).unwrap();
    }

    // A merge whose CI went red on main, and a run still queued on it.
    let merge = "ab".repeat(20);
    let pr = Pr {
        url: "https://github.com/acme/acme-app/pull/5".into(),
        repo: "acme/acme-app".into(),
        number: 5,
        author_id: None,
        branch: Some("x".into()),
        base: Some("main".into()),
        work_id: Some(shown_child.clone()),
        also_work: vec![],
        title: Some("the change".into()),
        state: PrState::Merged,
        review: PrReview::None,
        awaiting: PrAwaiting::None,
        review_rounds: 1,
        ci: CiState::Success,
        checks: json!([]),
        head_sha: Some("cd".repeat(20)),
        merge_sha: Some(merge.clone()),
        opened_at: Some(now()),
        merged_at: Some(now()),
        synced_at: now(),
        detail: Default::default(),
    };
    let run = |id: &str, wf: &str, status: &str, conclusion: Option<&str>| Deploy {
        id: id.into(),
        repo: "acme/acme-app".into(),
        sha: merge.clone(),
        workflow: wf.into(),
        event: Some("push".into()),
        branch: Some("main".into()),
        status: status.into(),
        conclusion: conclusion.map(str::to_string),
        url: None,
        created_at: Some(now()),
        updated_at: Some(now()),
        synced_at: now(),
    };
    a.write(Source::Sync, |tx, _| {
        tx.upsert_pr(&pr)?;
        tx.upsert_deploy(&run("1", "Build", "completed", Some("failure")))?;
        tx.upsert_deploy(&run("2", "E2E", "queued", None))
    })
    .unwrap();
    sync(&mut a, &ana, &h);

    let facts = all_facts(&h);
    let text = serde_json::to_string(&facts).unwrap();
    for (id, what) in [
        (&hidden_repo, "hidden repo"),
        (&hidden_area, "hidden area"),
        (&hidden_child, "hidden part"),
        (&hidden_below, "below a hidden"),
    ] {
        assert!(!facts.iter().any(|f| f.work_id.as_deref() == Some(id.as_str())), "{id} left the laptop: {text}");
        assert!(!text.contains(what), "{what} left the laptop");
    }
    assert!(!facts.iter().any(|f| f.repo.as_deref() == Some("tools")), "a private repo never leaves");
    for never in ["transcript", "/home/ana", "/w/"] {
        assert!(!text.contains(never), "{never} reached the hub: {text}");
    }

    let live = a.read(|r, _| r.live_sessions()).unwrap();
    assert_eq!(live.len(), 1, "{live:?}");
    let p = cards::people(&*h.db, now()).unwrap().into_iter().find(|p| p.id == "ana").unwrap();
    let other: Vec<&str> = p.other_work.iter().map(|o| o.title.as_str()).collect();
    assert_eq!(other, vec!["Flaky date test in billing"], "only public work under no card");
    assert_eq!(p.commitments, vec!["TEAM-1".to_string()]);
    assert_eq!(p.live_sessions, 1);
    assert_eq!(p.usage_week.tokens, 1_100_000, "the private run's tokens stay home");
    assert_eq!(p.usage_week.cost_usd, 6.0, "1M in and 0.1M out at the model's list price");

    let o = cards::overview(&*h.db, now()).unwrap();
    let ci = &o.ci[0];
    assert_eq!((ci.repo.as_str(), ci.branch.as_deref(), ci.red_on_head), ("acme-app", Some("main"), true));
    assert_eq!(ci.failing, vec!["Build".to_string()]);
    assert_eq!(ci.oldest_running.as_ref().unwrap().workflow, "E2E");
    assert_eq!(card(&h, "TEAM-1").rework.red_after_merge, 1, "the red merge counts on its card");
    assert_eq!(o.cost_week.by_person[0].person, "ana");

    // Unchanged snapshots aren't sent again.
    let n = all_facts(&h).len();
    sync(&mut a, &ana, &h);
    assert_eq!(all_facts(&h).len(), n);
}

/// Review B1: a question closed without an answer (dropped, done, superseded) closes on the hub too, and the card
/// leaves Waiting.
#[test]
fn a_question_closed_without_an_answer_closes_on_the_hub() {
    let h = start_hub("cmt-closed");
    let ana = person(&h, "ana");
    cards::create(&*h.db, "TEAM", "lead", CardInput { assignee: Some("ana".into()), ..input("Exports") }, now())
        .unwrap();
    let mut a = laptop(&h, "a", "ana", (&[], &[]));
    sync(&mut a, &ana, &h);
    let part = work(&mut a, "export part", Some("TEAM-1"), "acme-app", &[]);
    let ask = |what: &str| DecisionAsk {
        kind: DecisionKind::Decision,
        what: what.into(),
        ask: "context".into(),
        unblocks: "exports".into(),
        options: vec!["Yes".into(), "No".into()],
        gate_for: None,
        work_id: Some(part.clone()),
    };
    let mut ids = Vec::new();
    for what in ["Export as CSV?", "Keep the old export page?", "Zip large exports?"] {
        ids.push(a.write(Source::Cli, |tx, ctx| ops::decide::ask(tx, ctx, &ask(what))).unwrap().id);
    }
    sync(&mut a, &ana, &h);
    assert_eq!(card(&h, "TEAM-1").column, Column::Waiting);
    assert_eq!(card(&h, "TEAM-1").waiting.len(), 3);

    a.write(Source::Cli, |tx, ctx| ops::decide::drop(tx, ctx, &ids[0], Some("not needed"))).unwrap();
    sync(&mut a, &ana, &h);
    assert_eq!(card(&h, "TEAM-1").waiting.len(), 2, "a dropped question closes on the hub");
    a.write(Source::Cli, |tx, ctx| ops::decide::done(tx, ctx, &ids[1])).unwrap();
    sync(&mut a, &ana, &h);
    assert_eq!(card(&h, "TEAM-1").waiting.len(), 1, "one marked done closes on the hub");
    a.write(Source::Cli, |tx, ctx| ops::decide::answer(tx, ctx, &ids[2], "Yes")).unwrap();
    let how = ops::decide::How::default();
    a.write(Source::Cli, |tx, ctx| ops::decide::supersede(tx, ctx, &ids[2], "No", "too slow", &how)).unwrap();
    sync(&mut a, &ana, &h);
    let c = card(&h, "TEAM-1");
    assert!(c.waiting.is_empty() && c.column == Column::Building, "{c:?}");
    assert!(cards::overview(&*h.db, at(600)).unwrap().owner_decisions.is_empty());
    let closed: Vec<String> = all_facts(&h)
        .iter()
        .filter_map(|f| f.data.get("closed").and_then(Value::as_str).map(str::to_string))
        .collect();
    assert_eq!(closed, vec!["dropped", "done", "superseded"], "ids and how it closed only");
    let text = serde_json::to_string(&all_facts(&h)).unwrap();
    assert!(!text.contains("too slow") && !text.contains("not needed"), "no reason or answer leaves: {text}");

    // A superseded close alone (its answer never heard) closes the question on the hub as well.
    h.db.insert_facts(&[
        fact("x1", "ana", "decision.asked", Some("TEAM-1"), None, at(1), json!({"decision": "D-90", "text": "Ship?"})),
        fact("x2", "ana", "decision.answered", Some("TEAM-1"), None, at(2), json!({"decision": "D-90", "closed": "superseded"})),
    ])
    .unwrap();
    assert!(card(&h, "TEAM-1").waiting.is_empty());
    h.db.rebuild_projection().unwrap();
    assert!(card(&h, "TEAM-1").waiting.is_empty(), "the same after a rebuild");
}

/// Review S3: an item moved under a private item, or into a repo made private, leaves its card on the hub.
#[test]
fn an_item_that_turns_private_leaves_its_card() {
    let h = start_hub("cmt-turns-private");
    let ana = person(&h, "ana");
    cards::create(&*h.db, "TEAM", "lead", CardInput { assignee: Some("ana".into()), ..input("Exports") }, now())
        .unwrap();
    let mut a = laptop(&h, "a", "ana", (&[], &["internal"]));
    sync(&mut a, &ana, &h);
    let part = work(&mut a, "export part", Some("TEAM-1"), "acme-app", &[]);
    let billing = work(&mut a, "billing part", Some("TEAM-1"), "acme-billing", &[]);
    sync(&mut a, &ana, &h);
    assert_eq!(card(&h, "TEAM-1").parts.len(), 2);

    let hidden = work(&mut a, "secret plan", None, "acme-app", &["internal/plans"]);
    let edit = WorkEdit { parent_id: Some(Some(hidden.clone())), ..Default::default() };
    a.write(Source::Cli, |tx, ctx| ops::work::edit(tx, ctx, &part, &edit)).unwrap();
    sync(&mut a, &ana, &h);
    let parts: Vec<String> = card(&h, "TEAM-1").parts.iter().map(|p| p.work_id.clone()).collect();
    assert_eq!(parts, vec![billing.clone()], "moved under private work, it left the card");

    a.cfg.link.private.repos.push("acme-billing".into());
    sync(&mut a, &ana, &h);
    assert!(card(&h, "TEAM-1").parts.is_empty(), "its repo made private, it left the card");
    let text = serde_json::to_string(&all_facts(&h)).unwrap();
    assert!(!text.contains("secret plan"), "{text}");
    let n = all_facts(&h).len();
    sync(&mut a, &ana, &h);
    assert_eq!(all_facts(&h).len(), n, "a leave goes once");
}

fn run_on(app: &mut App, session: &str, work: &str, model: &str) -> String {
    let sess = app.write(Source::Cli, |tx, ctx| ops::session::start(tx, ctx, session, Some("/w/x"), "startup", None));
    let who = Caller { session_id: Some(sess.unwrap().0.id), ..Default::default() };
    let mut s = common::start(work);
    s.enforce = false;
    s.model = Some(model.into());
    let (cfg, t) = (app.cfg.clone(), app.clock.now());
    app.db
        .write(|tx| {
            let ctx = who.resolve(&*tx, &cfg, t, Source::Cli)?;
            Ok(ops::run::start(tx, &ctx, &s)?)
        })
        .unwrap()
        .unwrap()
        .id
}

fn tokens(app: &mut App, run: &str, n: i64, exact: bool) {
    let u = TokenUsage { tokens_in: n, tokens_out: 0, cache_read: 0, cache_write: 0, model: Some("claude-sonnet-5".into()) };
    app.write(Source::Hook, |tx, ctx| ops::run::add_tokens(tx, ctx, run, &u, exact)).unwrap();
}

/// Review S1, S2: a person's two laptops add up, and a run across midnight counts each day's own tokens once.
#[test]
fn usage_adds_up_across_laptops_and_midnight() {
    let h = start_hub("cmt-usage");
    let ana = person(&h, "ana");
    let ana2 = hub::issue_token(&*h.db, "ana", "second laptop", now()).unwrap().1;
    let mut a = laptop(&h, "a", "ana", (&[], &[]));
    let mut b = laptop(&h, "b", "ana", (&[], &[]));
    let t = |s: &str| -> Ts { s.parse().unwrap() };
    a.clock = Box::new(FixedClock::new(t("2026-11-03T23:00:00Z")));
    let w = work(&mut a, "long job", None, "acme-app", &[]);
    let run = run_on(&mut a, "sess-a", &w, "claude-sonnet-5");
    tokens(&mut a, &run, 1_000, false);
    sync(&mut a, &ana, &h);
    a.clock = Box::new(FixedClock::new(t("2026-11-04T00:30:00Z")));
    tokens(&mut a, &run, 500, false);
    sync(&mut a, &ana, &h);
    a.clock = Box::new(FixedClock::new(t("2026-11-04T01:00:00Z")));
    tokens(&mut a, &run, 1_600, true);
    sync(&mut a, &ana, &h);

    b.clock = Box::new(FixedClock::new(t("2026-11-04T02:00:00Z")));
    let wb = work(&mut b, "other job", None, "acme-app", &[]);
    let rb = run_on(&mut b, "sess-b", &wb, "claude-sonnet-5");
    tokens(&mut b, &rb, 200, false);
    sync(&mut b, &ana2, &h);

    let usage = cards::usage_since(&*h.db, t("2026-11-01T00:00:00Z")).unwrap();
    assert_eq!(usage["ana"].tokens, 1_800, "1,600 from the run across midnight and 200 from the second laptop");
    let mut days: Vec<(String, i64)> = h
        .db
        .snapshots(cards::SNAP_USAGE)
        .unwrap()
        .iter()
        .map(|s| (s.data["day"].as_str().unwrap().to_string(), s.data["tokens"].as_i64().unwrap()))
        .collect();
    days.sort();
    assert_eq!(
        days,
        vec![("2026-11-03".into(), 1_000), ("2026-11-04".into(), 200), ("2026-11-04".into(), 600)],
        "each day its own share, each laptop its own row"
    );
}

/// Review S5: two laptops reporting different heads of one repo: the newest merge's CI shows, red or not.
#[test]
fn ci_shows_the_newest_head_whichever_laptop_reported_last() {
    let h = start_hub("cmt-ci");
    let ci = |head: &str, merged: Ts, red: bool| {
        json!({"key": "acme-app", "branch": "main", "head_sha": head, "merged_at": merged, "red_on_head": red,
            "failing": if red { json!(["Build"]) } else { json!([]) }, "oldest_running": null})
    };
    h.db.insert_facts(&[
        fact("c1", "ana", cards::SNAP_CI, None, None, at(20), ci("new", at(10), true)),
        fact("c2", "bo", cards::SNAP_CI, None, None, at(30), ci("old", at(5), false)),
    ])
    .unwrap();
    let health = cards::ci(&*h.db, at(40)).unwrap();
    assert_eq!((health[0].head_sha.as_deref(), health[0].red_on_head), (Some("new"), true), "{health:?}");
}

/// Review S4: a split with a bad module creates none of them.
#[test]
fn a_split_with_a_bad_module_creates_nothing() {
    let h = start_hub("cmt-split");
    cards::create(&*h.db, "TEAM", "lead", input("Renewals"), now()).unwrap();
    let bad = CardInput { priority: Some("whenever".into()), ..input("Third") };
    let e = cards::split(&*h.db, "TEAM", "lead", "TEAM-1", vec![input("First"), input("Second"), bad], false, now());
    assert!(e.unwrap_err().message.contains("module 3"), "the bad module is named");
    let bad = CardInput { repo: Some("../etc".into()), ..input("Second") };
    assert!(cards::split(&*h.db, "TEAM", "lead", "TEAM-1", vec![input("First"), bad], false, now()).is_err());
    assert_eq!(h.db.max_outcome_num().unwrap(), 1, "no module was made");
    assert!(card(&h, "TEAM-1").modules.is_empty());
    let made = cards::split(&*h.db, "TEAM", "lead", "TEAM-1", vec![input("First"), input("Second")], false, now()).unwrap();
    let ids: Vec<&str> = made.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids, vec!["TEAM-2", "TEAM-3"]);
}

/// Review B2 and nits: the hub refuses a PR link that isn't https://; a card's edits check like its creation; a
/// card snapshot older than two weeks no longer holds a card.
#[test]
fn the_hub_refuses_unsafe_links_and_checks_edits() {
    let h = start_hub("cmt-checks");
    let ana = person(&h, "ana");
    cards::create(&*h.db, "TEAM", "lead", input("Exports"), now()).unwrap();
    let t = HttpTransport::new(&h.url, &ana);
    let pr = |url: &str| fact("p1", "", "pr.opened", Some("TEAM-1"), None, at(1), json!({"pr": url}));
    let e = t.push_facts(&[pr("javascript:alert(1)")]).unwrap_err();
    assert_eq!(e.code, loom::error::ErrorCode::Usage, "{e:?}");
    let snap = json!({"key": "TEAM-1", "prs": [{"url": "javascript:alert(1)", "repo": "acme-app", "number": 1,
        "state": "open", "ci": null}]});
    assert!(t.push_facts(&[fact("p2", "", cards::SNAP_CARD, Some("TEAM-1"), None, at(1), snap)]).is_err());
    t.push_facts(&[pr("https://github.com/acme/acme-app/pull/1")]).unwrap();
    assert_eq!(card(&h, "TEAM-1").prs.len(), 1);

    let edit = |e: CardEdit| cards::edit(&*h.db, "lead", "TEAM-1", e, at(2));
    edit(CardEdit { jira_key: Some(None), ..Default::default() }).unwrap();
    let e = edit(CardEdit { title: Some(format!("key {}{}", "AKIA", "ABCDEFGHIJKLMNOP")), ..Default::default() }).unwrap_err();
    assert!(e.message.contains("credential"), "{e:?}");
    assert!(edit(CardEdit { repo: Some(Some("acme/app/../x".into())), ..Default::default() }).is_err());
    assert_eq!(edit(CardEdit { repo: Some(Some("acme/acme-app".into())), ..Default::default() }).unwrap().repo.as_deref(), Some("acme/acme-app"));
    let e = cards::create(&*h.db, "TEAM", "lead", input(&format!("token {}{}", "AKIA", "ABCDEFGHIJKLMNOP")), now()).unwrap_err();
    assert!(e.message.contains("credential"), "{e:?}");

    let waits = json!({"key": "TEAM-1", "waits": [{"kind": "external", "who": "outside", "what": "vendor", "since": at(1)}]});
    h.db.insert_facts(&[fact("w1", "ana", cards::SNAP_CARD, Some("TEAM-1"), None, at(1), waits)]).unwrap();
    assert_eq!(card(&h, "TEAM-1").column, Column::Waiting);
    let later = at(1).plus(std::time::Duration::from_secs(15 * 86_400));
    assert_eq!(cards::card(&*h.db, "TEAM-1", later).unwrap().column, Column::Shaping, "a stale snapshot holds nothing");
}

/// The same fields at every level as the fixture (a null in either is any value; lists compare their first rows).
fn same_shape(path: &str, api: &Value, fixture: &Value, out: &mut Vec<String>) {
    match (api, fixture) {
        (Value::Object(a), Value::Object(f)) => {
            let (ka, kf): (Vec<&String>, Vec<&String>) = (a.keys().collect(), f.keys().collect());
            if ka != kf {
                out.push(format!("{path}: the API has {ka:?}, the fixture {kf:?}"));
            }
            for (k, v) in a {
                if let Some(fv) = f.get(k) {
                    same_shape(&format!("{path}.{k}"), v, fv, out);
                }
            }
        }
        (Value::Array(a), Value::Array(f)) => {
            if let (Some(x), Some(y)) = (a.first(), f.first()) {
                same_shape(&format!("{path}[0]"), x, y, out);
            }
        }
        (Value::Null, _) | (_, Value::Null) => {}
        (Value::Number(_), Value::Number(_))
        | (Value::String(_), Value::String(_))
        | (Value::Bool(_), Value::Bool(_)) => {}
        _ => out.push(format!("{path}: the API sends {api}, the fixture {fixture}")),
    }
}

/// Every list the fixture fills, filled from facts, so the shapes compare all the way down.
fn rich_hub(name: &str) -> Hub {
    let h = start_hub(name);
    person(&h, "ana");
    person(&h, "bo");
    let c = CardInput { assignee: Some("ana".into()), target_date: Some("2026-11-04".into()), ..input("Renewals") };
    cards::create(&*h.db, "TEAM", "lead", c, now()).unwrap();
    cards::split(
        &*h.db,
        "TEAM",
        "lead",
        "TEAM-1",
        vec![CardInput { assignee: Some("bo".into()), ..input("Emails") }],
        false,
        now(),
    )
    .unwrap();
    let p = PauseInput { kind: "card".into(), reference: "TEAM-1".into(), until: "merged".into() };
    cards::edit(&*h.db, "lead", "TEAM-2", CardEdit { pause: Some(Some(p)), ..Default::default() }, now()).unwrap();
    // CER-646: labels, a size, a comment and a link, so the story's lists compare too.
    let e = CardEdit { labels: Some(vec!["email".into()]), estimate: Some(Some("s".into())), ..Default::default() };
    cards::edit(&*h.db, "lead", "TEAM-2", e, now()).unwrap();
    loom::hub::story::comment(&*h.db, "lead", "TEAM-2", "Waiting on the vendor.", now()).unwrap();
    loom::hub::story::link(&*h.db, "lead", "TEAM-2", loom::hub::story::LinkKind::BlockedBy, "TEAM-1", now()).unwrap();
    let snap_card = json!({"key": "TEAM-2", "forecast": {"p50": "2026-11-05", "p85": "2026-11-09", "sample_size": 4, "thin": true,
        "basis": "b", "at": at(1)}, "waits": [{"kind": "external", "who": "vendor", "what": "limit", "since": at(1)},
        {"kind": "person", "who": "ana", "what": "ENG-1 merged", "since": at(1)}],
        "prs": [{"url": "https://github.com/acme/acme-app/pull/9", "repo": "acme-app", "number": 9, "state": "open", "ci": "passing"}]});
    let ci = json!({"key": "acme-app", "branch": "main", "head_sha": "abc", "red_on_head": true, "failing": ["Build"],
        "oldest_running": {"workflow": "E2E", "status": "queued", "since": at(1)}});
    let mut facts = vec![
        fact(
            "a1",
            "bo",
            "item.stage",
            Some("TEAM-2"),
            Some("ENG-7"),
            at(2),
            json!({"stage": "building", "since": at(2)}),
        ),
        fact(
            "a2",
            "ana",
            "item.stage",
            Some("TEAM-1"),
            Some("ENG-1"),
            at(2),
            json!({"stage": "qa_verified", "since": at(2)}),
        ),
        fact(
            "a3",
            "ana",
            "item.stage",
            None,
            Some("ENG-40"),
            at(2),
            json!({"stage": "in_pr", "since": at(2), "title": "Flaky test", "root": true}),
        ),
        fact(
            "a4",
            "bo",
            "decision.asked",
            Some("TEAM-2"),
            None,
            at(3),
            json!({"decision": "D-14", "text": "SMS too?", "product": "acme-api"}),
        ),
        fact(
            "a5",
            "bo",
            "decision.asked",
            Some("TEAM-2"),
            None,
            at(3),
            json!({"decision": "D-15", "text": "sms too", "product": "acme-api"}),
        ),
        fact("a6", "bo", cards::SNAP_CARD, Some("TEAM-2"), None, at(3), snap_card),
        fact("a7", "ana", cards::SNAP_CI, None, None, at(3), ci),
        fact(
            "a8",
            "ana",
            cards::SNAP_PERSON,
            None,
            None,
            at(3),
            json!({"key": "l1", "live_sessions": 2, "reviews": 1, "oldest_review": at(1)}),
        ),
        fact(
            "a9",
            "ana",
            cards::SNAP_USAGE,
            None,
            None,
            at(3),
            json!({"key": "2026-11-03|opus", "day": "2026-11-03", "model": "opus", "tokens": 10, "cost_usd": 1.5}),
        ),
        fact(
            "b1",
            "ana",
            "pr.merged",
            Some("TEAM-1"),
            Some("ENG-1"),
            at(4),
            json!({"pr": "https://github.com/acme/acme-app/pull/8", "review_rounds": 2}),
        ),
        fact(
            "b2",
            "ana",
            "decision.answered",
            Some("TEAM-1"),
            None,
            at(4),
            json!({"decision": "D-2", "rejected": true, "reason": "copy is wrong"}),
        ),
        fact(
            "b3",
            "ana",
            "run.usage",
            Some("TEAM-1"),
            Some("ENG-1"),
            at(4),
            json!({"tokens": 100, "cost_usd": 0.5, "model": "opus"}),
        ),
        fact("b4", "bo", "decision.asked", None, None, at(1), json!({"decision": "D-1", "text": "Old?"})),
        fact("b5", "bo", "decision.answered", None, None, at(5), json!({"decision": "D-1"})),
        fact("b6", "ana", "flake.seen", None, None, at(4), json!({})),
        fact(
            "b7",
            "ana",
            "item.stage",
            Some("TEAM-1"),
            Some("ENG-1"),
            at(6),
            json!({"stage": "in_prod", "since": at(6)}),
        ),
        fact(
            "b8",
            "ana",
            "item.stage",
            Some("TEAM-1"),
            Some("ENG-3"),
            at(6),
            json!({"stage": "building", "since": at(6)}),
        ),
    ];
    facts.push(fact(
        "b9",
        "ana",
        "item.stage",
        Some("TEAM-1"),
        Some("ENG-3"),
        at(7),
        json!({"stage": "planned", "since": at(7)}),
    ));
    facts.push(fact(
        "c1",
        "bo",
        "item.stage",
        Some("TEAM-2"),
        Some("ENG-8"),
        at(7),
        json!({"stage": "qa_verified", "since": at(7)}),
    ));
    h.db.insert_facts(&facts).unwrap();
    h
}

#[test]
fn the_api_answers_the_contract_field_for_field() {
    let h = rich_hub("cmt-contract");
    let fixture: Value = serde_json::from_str(FIXTURE).unwrap();
    let t = at(60);
    let mut diffs = Vec::new();
    let board = serde_json::to_value(cards::board(&*h.db, t).unwrap()).unwrap();
    same_shape("board", &board, &fixture["board"], &mut diffs);
    let overview = serde_json::to_value(cards::overview(&*h.db, t).unwrap()).unwrap();
    same_shape("overview", &overview, &fixture["overview"], &mut diffs);
    let people = serde_json::to_value(cards::people(&*h.db, t).unwrap()).unwrap();
    same_shape("people", &people, &fixture["people"], &mut diffs);
    assert!(diffs.is_empty(), "{}", diffs.join("\n"));
    // Every list the fixture fills is filled here too, so nothing above compared an empty list.
    for (path, v) in [
        ("/cards/1/waiting", &board),
        ("/cards/1/prs", &board),
        ("/cards/1/history", &board),
        ("/cards/1/labels", &board),
        ("/cards/1/comments", &board),
        ("/cards/1/links", &board),
        ("/cards/1/blocked_by", &board),
        ("/labels", &board),
        ("/owner_decisions/0/also", &overview),
        ("/ci/0/failing", &overview),
        ("/external_waits", &overview),
        ("/person_waits", &overview),
        ("/verified_not_released", &overview),
        ("/cost_week/by_person", &overview),
        ("/0/other_work", &people),
        ("/0/waits_on_them", &people),
    ] {
        assert!(v.pointer(path).and_then(Value::as_array).is_some_and(|a| !a.is_empty()), "{path} is empty: {v}");
    }
}

/// CER-640: the Insights by week from the same facts: progress per person, time to verified and prod, waits,
/// stability, rework with reasons, and cost per card before tokens per person (alphabetical, never ranked).
#[test]
fn insights_chart_progress_waits_stability_rework_and_cost_by_week() {
    let h = rich_hub("cmt-charts");
    let fixture: Value = serde_json::from_str(FIXTURE).unwrap();
    let t = at(60);
    let c = loom::hub::charts::charts(&*h.db, t, 3).unwrap();
    let v = serde_json::to_value(&c).unwrap();
    let mut diffs = Vec::new();
    same_shape("charts", &v, &fixture["charts"], &mut diffs);
    assert!(diffs.is_empty(), "{}", diffs.join("\n"));
    assert_eq!(c.weeks.len(), 3);
    let last = 2;
    let people: Vec<&str> = c.flow.verified.iter().map(|p| p.person.as_str()).collect();
    assert_eq!(people, vec!["ana", "bo"], "alphabetical, everyone on the hub");
    assert_eq!(c.flow.verified[0].values[last], 1.0, "ENG-1 reached prod, so it passed QA");
    assert_eq!(c.flow.verified[1].values[last], 1.0, "bo's ENG-8 verified");
    assert_eq!(c.flow.shipped[0].values[last], 1.0);
    assert_eq!(c.flow.start_to_verified_h[last], Some(0.0), "first seen at qa_verified, no build fact before");
    assert_eq!(c.stability.merged[last], 1.0);
    assert_eq!(c.stability.flaky_tests[last], 1.0);
    assert_eq!(c.rework.review_rounds[last], Some(2.0));
    assert_eq!(c.rework.reopened[last], 1.0, "ENG-3 went from building back to planned");
    assert_eq!(c.rework.rejected_rounds[last], 1.0);
    assert_eq!(c.rework.reasons[0].text, "copy is wrong");
    assert_eq!(c.waits.agent_wait_h[last], round_h(4 * 60), "D-1 asked at +1m, answered at +5m");
    let bo = c.waits.queue.iter().find(|q| q.person == "bo").unwrap();
    assert_eq!(bo.decisions, 1, "D-14 and D-15 are one question");
    let ana = c.waits.queue.iter().find(|q| q.person == "ana").unwrap();
    assert_eq!(ana.reviews, 1);
    assert_eq!(c.cost.per_card[0].card, "TEAM-1");
    assert_eq!((c.cost.per_card[0].cost_usd, c.cost.per_card[0].merged), (0.5, 1));
    assert_eq!(c.cost.cost_usd_by_person[0].values[last], 1.5);
    assert_eq!(c.cost.per_merged_change_usd[last], Some(1.5));
    let text = v.to_string();
    for banned in ["story_point", "velocity", "lines_of_code", "loc"] {
        assert!(!text.contains(&format!("\"{banned}")), "{banned} in the insights");
    }
}

fn round_h(secs: i64) -> f64 {
    (secs as f64 / 3600.0 * 10.0).round() / 10.0
}

// ---- CER-646: a card's full story

fn texts(c: &cards::Card) -> Vec<String> {
    c.history.iter().map(|h| format!("{}: {}", h.kind, h.text)).collect()
}

/// Proof 1: description, labels, size and the Jira key are edited from the card; Jira is optional (a story is made
/// only when asked, and only on a hub with a Jira project); each edit is one history line saying what changed.
#[test]
fn a_cards_words_labels_size_and_jira_key_are_edited_and_each_edit_says_what_changed() {
    let h = start_hub("story-fields");
    person(&h, "lead");
    let c = CardInput {
        labels: Some(vec!["Billing".into(), " billing ".into()]),
        estimate: Some("M".into()),
        ..input("Renewal reminders")
    };
    let c = cards::create(&*h.db, "TEAM", "lead", c, now()).unwrap();
    assert_eq!((c.labels.clone(), c.estimate.as_deref(), c.jira_key.clone()), (vec!["billing".to_string()], Some("m"), None));
    assert!(!c.jira_wanted, "a card has no Jira story unless one is asked for");

    let edit = |e: CardEdit, t: u64| cards::edit(&*h.db, "lead", "TEAM-1", e, at(t));
    edit(CardEdit { description: Some("Remind **before** a renewal.".into()), ..Default::default() }, 1).unwrap();
    edit(CardEdit { description: Some("Remind **before** a renewal.".into()), ..Default::default() }, 2).unwrap();
    edit(CardEdit { labels: Some(vec!["email".into(), "billing".into()]), estimate: Some(Some("l".into())), ..Default::default() }, 3).unwrap();
    edit(CardEdit { priority: Some("urgent".into()), labels: Some(vec!["email".into()]), ..Default::default() }, 4).unwrap();
    assert!(edit(CardEdit { estimate: Some(Some("huge".into())), ..Default::default() }, 5).is_err());
    assert!(edit(CardEdit { labels: Some(vec!["<b>".into()]), ..Default::default() }, 5).is_err());

    // Jira: asking needs a project; a key linked by hand replaces the ask; it can change and go.
    let e = edit(CardEdit { jira_story: Some(true), ..Default::default() }, 6).unwrap_err();
    assert!(e.message.contains("--jira-project"), "{e:?}");
    h.db.set_meta(cards::META_JIRA_PROJECT, "ACME").unwrap();
    assert!(edit(CardEdit { jira_story: Some(true), ..Default::default() }, 7).unwrap().jira_wanted);
    let c = edit(CardEdit { jira_key: Some(Some("ACME-41".into())), ..Default::default() }, 8).unwrap();
    assert_eq!((c.jira_key.as_deref(), c.jira_wanted), (Some("ACME-41"), false));
    assert!(!h.db.card("TEAM-1").unwrap().unwrap().jira_want, "the ask is gone once a key is linked");
    edit(CardEdit { jira_key: Some(Some("ACME-42".into())), ..Default::default() }, 9).unwrap();
    let c = edit(CardEdit { jira_key: Some(None), ..Default::default() }, 10).unwrap();
    assert_eq!(c.jira_key, None, "a card may have no Jira story");
    assert!(edit(CardEdit { jira_key: Some(Some("not a key".into())), ..Default::default() }, 11).is_err());

    let c = card(&h, "TEAM-1");
    assert_eq!((c.description.as_str(), c.labels.clone(), c.estimate.as_deref()), ("Remind **before** a renewal.", vec!["email".to_string()], Some("l")));
    let lines = texts(&c);
    for want in [
        "edited: edited the description",
        "labels: added the label email",
        "estimate: set the size to L",
        "edited: changed the priority from none to urgent",
        "labels: removed the label billing",
        "jira: asked for a Jira story",
        "jira: linked Jira ACME-41",
        "jira: changed Jira from ACME-41 to ACME-42",
        "jira: unlinked Jira ACME-42",
    ] {
        assert!(lines.iter().any(|l| l == want), "{want:?} not in {lines:#?}");
    }
    assert_eq!(lines.iter().filter(|l| l.contains("description")).count(), 1, "saving the same words again adds nothing");
    assert!(c.history.windows(2).all(|w| w[0].at >= w[1].at), "newest first");
}

/// Proof 3: comments (who, when; only their author edits or deletes one) and links between cards shown on both;
/// a card blocked by one not yet shipped says so, and stops once the blocker ships.
#[test]
fn comments_thread_on_a_card_and_links_show_on_both_cards() {
    let h = start_hub("story-talk");
    for p in ["ana", "bo", "lead"] {
        person(&h, p);
    }
    cards::create(&*h.db, "TEAM", "lead", input("Send job"), now()).unwrap();
    cards::create(&*h.db, "TEAM", "lead", input("Email templates"), now()).unwrap();
    cards::create(&*h.db, "TEAM", "lead", input("Two-factor"), now()).unwrap();

    let c = loom::hub::story::comment(&*h.db, "ana", "TEAM-1", "Needs the **new** template.", at(1)).unwrap();
    let cid = c.comments[0].id.clone();
    assert_eq!((c.comments[0].by.as_str(), c.comments[0].at), ("ana", at(1)));
    assert!(loom::hub::story::comment(&*h.db, "ana", "TEAM-1", "   ", at(1)).is_err(), "no empty comment");
    let key = format!("{}{}", "AKIA", "ABCDEFGHIJKLMNOP");
    assert!(loom::hub::story::comment(&*h.db, "ana", "TEAM-1", &key, at(1)).is_err(), "no credential");
    let e = loom::hub::story::edit_comment(&*h.db, "bo", "TEAM-1", &cid, "mine now", at(2)).unwrap_err();
    assert_eq!(e.code, loom::error::ErrorCode::Refused, "only its author edits a comment");
    assert!(loom::hub::story::delete_comment(&*h.db, "bo", "TEAM-1", &cid, at(2)).is_err());
    let c = loom::hub::story::edit_comment(&*h.db, "ana", "TEAM-1", &cid, "Needs the new template.", at(3)).unwrap();
    assert_eq!((c.comments[0].body.as_str(), c.comments[0].edited_at), ("Needs the new template.", Some(at(3))));
    loom::hub::story::comment(&*h.db, "bo", "TEAM-1", "Template is in review.", at(4)).unwrap();
    let c = loom::hub::story::delete_comment(&*h.db, "ana", "TEAM-1", &cid, at(5)).unwrap();
    assert_eq!(c.comments.iter().map(|x| x.by.as_str()).collect::<Vec<_>>(), vec!["bo"], "a deleted comment is gone");
    assert!(texts(&c).contains(&"comment: deleted a comment".to_string()));

    use loom::hub::story::LinkKind;
    let c = loom::hub::story::link(&*h.db, "lead", "TEAM-2", LinkKind::BlockedBy, "TEAM-1", at(6)).unwrap();
    assert_eq!(c.blocked_by, vec!["TEAM-1".to_string()]);
    assert_eq!((c.links[0].kind, c.links[0].title.as_str()), (LinkKind::BlockedBy, "Send job"));
    let other = card(&h, "TEAM-1");
    assert_eq!((other.links[0].kind, other.links[0].card.as_str()), (LinkKind::Blocks, "TEAM-2"), "shown on both cards");
    assert!(texts(&other).contains(&"link: linked: blocks TEAM-2".to_string()));
    assert!(loom::hub::story::link(&*h.db, "lead", "TEAM-1", LinkKind::Relates, "TEAM-2", at(7)).is_err(), "one link a pair");
    assert!(loom::hub::story::link(&*h.db, "lead", "TEAM-1", LinkKind::Relates, "TEAM-1", at(7)).is_err());
    assert!(loom::hub::story::link(&*h.db, "lead", "TEAM-1", LinkKind::Relates, "TEAM-99", at(7)).is_err());
    loom::hub::story::link(&*h.db, "lead", "TEAM-3", LinkKind::Relates, "TEAM-1", at(7)).unwrap();
    assert_eq!(card(&h, "TEAM-1").links.len(), 2);

    // The blocker ships: the block no longer holds.
    h.db.insert_facts(&[stage("s1", "TEAM-1", "ENG-1", "in_prod", at(8))]).unwrap();
    let c = card(&h, "TEAM-2");
    assert!(c.blocked_by.is_empty() && c.links[0].done, "{:?}", c.links);
    let c = loom::hub::story::unlink(&*h.db, "lead", "TEAM-2", "TEAM-1", at(9)).unwrap();
    assert!(c.links.is_empty() && card(&h, "TEAM-1").links.len() == 1);
    assert!(loom::hub::story::unlink(&*h.db, "lead", "TEAM-2", "TEAM-1", at(9)).is_err());

    // Through the API: a write needs the hub's signed-in session.
    let r = loom::hub::http::call("POST", &format!("{}/hub/api/outcomes/TEAM-1/comments", h.url), None, Some(&json!({"body": "hi"})), &[]).unwrap();
    assert_eq!(r.status, 403, "a write from no origin is refused");
}

/// Proof 4 (with the laptop's outbound rules): a card's history holds what people did on the hub and what the
/// laptops' facts say: stage moves (whose laptop), PRs opened, reviewed, merged and closed, CI on a PR head, prod
/// releases of its repos, newest first; a review's words never leave the laptop. A rebuild gives the same board.
#[test]
fn a_card_has_its_full_history_from_the_hub_and_the_laptops() {
    let h = start_hub("story-history");
    let ana = person(&h, "ana");
    cards::create(&*h.db, "TEAM", "lead", CardInput { assignee: Some("ana".into()), ..input("Exports") }, now()).unwrap();
    let mut a = laptop(&h, "a", "ana", (&[], &[]));
    sync(&mut a, &ana, &h);
    let task = work(&mut a, "export button", Some("TEAM-1"), "acme-app", &[]);
    let url = "https://github.com/acme/acme-app/pull/7";
    let emit = |a: &mut App, kind: &str, outcome: Option<&str>, data: Value| {
        a.write(Source::Sync, |tx, ctx| {
            let mut ev = ctx.event(kind).work(Some(task.as_str())).subject(url).data(data.clone());
            if let Some(o) = outcome {
                ev = ev.outcome(o);
            }
            ops::emit(tx, ctx, ev).map(|_| ())
        })
        .unwrap();
    };
    emit(&mut a, "pr.opened", None, json!({}));
    emit(&mut a, "pr.reviewed", None, json!({"via": "github", "state": "CHANGES_REQUESTED", "body": "rename the private helper"}));
    emit(&mut a, "pr.ci", Some("fail"), json!({"head_sha": "4f2a9c1d0e", "state": "failure", "failed": ["unit"]}));
    emit(&mut a, "pr.closed", None, json!({}));
    sync(&mut a, &ana, &h);
    let facts = all_facts(&h);
    let text = serde_json::to_string(&facts).unwrap();
    assert!(!text.contains("rename the private helper") && !text.contains("\"unit\""), "words never leave: {text}");
    let review = facts.iter().find(|f| f.kind == "pr.reviewed").expect("the review reached the hub");
    assert_eq!(review.data, json!({"pr": url, "state": "changes_requested"}));

    // Merged elsewhere, then released.
    h.db.insert_facts(&[
        fact("m1", "ana", "pr.merged", Some("TEAM-1"), Some(&task), at(30), json!({"pr": "https://github.com/acme/acme-app/pull/8", "review_rounds": 2})),
        fact("r1", "ana", "release.prod", None, None, at(40), json!({"tag": "v1.4.0"})),
        fact("r0", "ana", "release.prod", None, None, at(20), json!({"tag": "v1.3.9"})),
    ])
    .unwrap();
    let c = card(&h, "TEAM-1");
    let lines = texts(&c);
    for want in [
        "created: created and assigned to ana".to_string(),
        format!("stage: {task} building"),
        "pr: opened acme-app#7".to_string(),
        "review: review on acme-app#7: changes requested".to_string(),
        "ci: CI failed on acme-app#7 at 4f2a9c1".to_string(),
        "pr: closed acme-app#7 without merging".to_string(),
        "pr: merged acme-app#8 after 2 review rounds".to_string(),
        "release: released acme-app v1.4.0 to prod".to_string(),
    ] {
        assert!(lines.contains(&want), "{want:?} not in {lines:#?}");
    }
    assert!(!lines.iter().any(|l| l.contains("v1.3.9")), "a release before any part merged isn't this card's");
    assert_eq!(c.history[0].text, "released acme-app v1.4.0 to prod", "newest first");
    assert!(c.history.iter().find(|x| x.kind == "pr").and_then(|x| x.link.as_deref()).is_some_and(|l| l.starts_with("https://")));
    assert_eq!(c.history.iter().find(|x| x.kind == "stage").and_then(|x| x.by.as_deref()), Some("ana"), "whose laptop said so");

    loom::hub::story::comment(&*h.db, "lead", "TEAM-1", "Ship it Friday.", at(50)).unwrap();
    cards::edit(&*h.db, "lead", "TEAM-1", CardEdit { labels: Some(vec!["export".into()]), ..Default::default() }, at(51)).unwrap();
    let before = serde_json::to_value(cards::board(&*h.db, at(600)).unwrap()).unwrap();
    h.db.rebuild_projection().unwrap();
    let after = serde_json::to_value(cards::board(&*h.db, at(600)).unwrap()).unwrap();
    assert_eq!(before, after, "hub rebuild from facts gives the same board, story included");
}

/// Proof 2: planning splits a feature into hub modules (on the board or by an agent's `loom link split`) and, when
/// asked, the hub's Jira sync makes one story per module. The card shows its key, the story's description names the
/// card, its link, its feature and the laptop items under it, a story linked by hand gets that as a comment, and
/// the laptop item carries the card's link and its Jira key.
#[test]
fn planning_splits_into_modules_with_a_jira_story_each_and_all_reference_each_other() {
    #[derive(Default)]
    struct Jira {
        made: Vec<(String, String)>,
        described: Vec<(String, String)>,
        commented: Vec<(String, String)>,
    }
    impl loom::hub::jira::Cards for Jira {
        fn create(&mut self, c: &loom::jira::acli::Create) -> Result<String, String> {
            let key = format!("ACME-{}", 50 + self.made.len());
            self.made.push((key.clone(), c.description.to_string()));
            Ok(key)
        }
        fn transition(&mut self, _key: &str, _status: &str) -> Result<(), String> {
            Ok(())
        }
        fn describe(&mut self, key: &str, d: &Value) -> Result<(), String> {
            self.described.push((key.into(), d.to_string()));
            Ok(())
        }
        fn comment(&mut self, key: &str, text: &str) -> Result<(), String> {
            self.commented.push((key.into(), text.into()));
            Ok(())
        }
        fn site(&mut self) -> Option<String> {
            Some("acme.atlassian.net".into())
        }
    }
    let h = start_hub("story-jira");
    let ana = person(&h, "ana");
    person(&h, "bo");
    h.db.set_meta(cards::META_JIRA_PROJECT, "ACME").unwrap();
    h.db.set_meta(loom::hub::jira::META_HUB_URL, "https://hub.acme.example").unwrap();
    let f = CardInput { jira_key: Some("ACME-41".into()), repo: Some("acme-app".into()), ..input("Renewal reminders") };
    cards::create(&*h.db, "TEAM", "lead", f, now()).unwrap();
    let plain = cards::split(&*h.db, "TEAM", "lead", "TEAM-1", vec![input("No story")], false, now()).unwrap();
    assert!(!plain[0].jira_wanted, "a module without the option has no story");

    // An agent on ana's laptop splits the feature it planned, asking for stories.
    let mut a = laptop(&h, "a", "ana", (&[], &[]));
    let mods = [json!({"title": "Send job", "assignee": "ana"}), json!({"title": "Templates", "assignee": "bo"})];
    HttpTransport::new(&h.url, &ana).split("TEAM-1", &mods, true).unwrap();
    assert!(HttpTransport::new(&h.url, "lhub_nope").split("TEAM-1", &mods, true).is_err(), "a laptop token is needed");
    let board = cards::board(&*h.db, now()).unwrap();
    let mods: Vec<&cards::Card> = board.cards.iter().filter(|c| ["TEAM-3", "TEAM-4"].contains(&c.id.as_str())).collect();
    assert_eq!(mods.len(), 2);
    assert!(mods.iter().all(|m| m.jira_wanted && m.parent.as_deref() == Some("TEAM-1")), "{mods:?}");
    assert_eq!(mods[0].assignee.as_deref(), Some("ana"));
    assert!(texts(&card(&h, "TEAM-1")).contains(&"split: split into TEAM-3 and TEAM-4, each with a Jira story".to_string()));

    // ana's laptop picks up her module; an agent item goes under it.
    sync(&mut a, &ana, &h);
    let task = work(&mut a, "send job worker", Some("TEAM-3"), "acme-app", &[]);
    sync(&mut a, &ana, &h);

    let mut jira = Jira::default();
    let s = loom::hub::jira::sync_with(&*h.db, "ACME", "Story", at(5), &mut jira).unwrap();
    let mut made = s.created.clone();
    made.sort();
    assert_eq!(made, vec!["TEAM-3".to_string(), "TEAM-4".to_string()], "one story per module asked for, none for TEAM-2");
    let k3 = card(&h, "TEAM-3").jira_key.expect("TEAM-3 has its story");
    let k4 = card(&h, "TEAM-4").jira_key.expect("TEAM-4 has its story");
    let d3 = jira.made.iter().find(|(k, _)| *k == k3).map(|(_, d)| d.clone()).unwrap();
    for want in ["TEAM-3 on the team board: https://hub.acme.example/hub/#board/TEAM-3", "Module of TEAM-1 (ACME-41)", &format!("{task} (ana)")] {
        assert!(d3.contains(want), "{want:?} not in {d3}");
    }
    let c3 = card(&h, "TEAM-3");
    assert_eq!((c3.jira_key.as_deref(), c3.jira_wanted), (Some(k3.as_str()), false), "the card shows its key");
    assert!(texts(&c3).contains(&format!("jira: created the Jira story {k3}")));
    assert_eq!(cards::board(&*h.db, at(5)).unwrap().jira_site.as_deref(), Some("acme.atlassian.net"));

    // The next pass names the modules' new keys; after that a settled card writes nothing to Jira.
    loom::hub::jira::sync_with(&*h.db, "ACME", "Story", at(6), &mut jira).unwrap();
    let settled = (jira.described.len(), jira.commented.len());
    loom::hub::jira::sync_with(&*h.db, "ACME", "Story", at(7), &mut jira).unwrap();
    assert_eq!((jira.described.len(), jira.commented.len()), settled, "a settled card writes nothing to Jira");
    // The feature's story was linked by hand: the hub comments on it, never rewrites its description.
    let feature_note = jira.commented.iter().rev().find(|(k, _)| k == "ACME-41").map(|(_, t)| t.clone()).expect("a comment on ACME-41");
    assert!(feature_note.contains(&format!("Modules: TEAM-2, TEAM-3 ({k3}), TEAM-4 ({k4}).")), "{feature_note}");
    assert!(jira.described.iter().all(|(k, _)| k != "ACME-41"));
    work(&mut a, "send job retries", Some("TEAM-3"), "acme-app", &[]);
    sync(&mut a, &ana, &h);
    loom::hub::jira::sync_with(&*h.db, "ACME", "Story", at(8), &mut jira).unwrap();
    let last = jira.described.iter().rev().find(|(k, _)| *k == k3).expect("TEAM-3's description kept current");
    assert!(last.1.contains(&task), "{}", last.1);

    // The laptop item carries the card's link and its Jira key.
    sync(&mut a, &ana, &h);
    let item = a.read(|r, _| ops::need_work(r, "TEAM-3")).unwrap();
    assert!(item.body_md.contains("/hub/#board/TEAM-3"), "{}", item.body_md);
    let notes = a.read(|r, _| r.comments("TEAM-3")).unwrap();
    assert!(notes.iter().any(|n| n.body_md.contains(&format!("Jira story {k3} linked to TEAM-3"))), "{notes:?}");
}
