//! `loom replay measure`. `fixtures/replay/synthetic.jsonl` is made-up events in the shape `replay::sanitize` gives,
//! covering each measure's rules and edge cases: they are loaded into a scratch store and measured through the
//! production reader, against hand-worked numbers and the pinned report. `fixtures/replay/report.json` holds the
//! measures of loom's own log (checked against a local snapshot, never committed); here it must be whole and carry
//! the definitions the code has. The other tests pin each measure's definition on one shape each.

mod common;

use serde_json::{Value, json};

use common::Env;
use loom::clock::Ts;
use loom::domain::event::{NewEvent, ty};
use loom::domain::input::DecisionAsk;
use loom::domain::model::{DecisionKind, Event, Source};
use loom::domain::ops;
use loom::replay::{self, Goal, Report, Window};
use loom::store::{Db, Store};

const START: &str = "2026-12-01T09:00:00.000Z";

fn at(minutes: f64) -> Ts {
    Ts::from_unix_ms(START.parse::<Ts>().unwrap().unix_ms() + (minutes * 60_000.0) as i64)
}

/// Writes events into a store as the log holds them: in order, at their times, delivered when they were.
fn load(db: &mut Db, events: &[Event]) {
    db.write(|tx| {
        for (n, e) in events.iter().enumerate() {
            let mut ev = NewEvent::new(&e.kind, &e.actor_id, e.source).data(e.data.clone());
            ev.session_id = e.session_id.clone();
            ev.run_id = e.run_id.clone();
            ev.decision_id = e.decision_id.clone();
            ev.subject = e.subject.clone();
            ev.notify = e.notify;
            ev.to_session = e.to_session.clone();
            let written = tx.insert_event(&ev, &format!("01JREPLAY{n:017}"), e.ts)?.expect("each event once");
            if let (Some(at), Some(s)) = (e.delivered_at, &e.to_session) {
                tx.set_delivered(&[written.seq], s, at)?;
            }
        }
        Ok(())
    })
    .unwrap();
}

/// Builds a log one event at a time, minutes after `START`.
#[derive(Default)]
struct Log {
    events: Vec<Event>,
}

impl Log {
    fn push(&mut self, minutes: f64, kind: &str, actor: &str, edit: impl FnOnce(&mut Event)) {
        let n = self.events.len();
        let mut e = Event {
            seq: n as i64 + 1,
            id: format!("01JREPLAY{n:017}"),
            ts: at(minutes),
            kind: kind.into(),
            actor_id: actor.into(),
            session_id: None,
            run_id: None,
            work_id: None,
            decision_id: None,
            subject: None,
            outcome: None,
            data: json!({}),
            source: Source::Hook,
            notify: false,
            to_session: None,
            delivered_at: None,
            dedupe: None,
        };
        edit(&mut e);
        self.events.push(e);
    }

    fn bash(&mut self, minutes: f64, run: &str, command: &str) {
        self.push(minutes, ty::TOOL_BASH, "agent:main", |e| {
            e.run_id = Some(run.into());
            e.session_id = Some(format!("s-{run}"));
            e.subject = Some(command.into());
        });
    }

    fn sent(&mut self, minutes: f64, actor: &str, data: Value) {
        self.push(minutes, ty::MSG_SENT, actor, |e| e.data = data);
    }

    fn received(&mut self, minutes: f64, to: &str, data: Value, delivered: Option<f64>) {
        self.push(minutes, ty::MSG_RECEIVED, "agent:main", |e| {
            e.to_session = Some(to.into());
            e.notify = true;
            e.delivered_at = delivered.map(at);
            e.data = data;
        });
    }

    fn measured(&self, env: &mut Env, to: f64) -> Report {
        load(&mut env.db, &self.events);
        env.db.read(|r| replay::measure(r, Window { from: at(0.0), to: at(to) })).unwrap()
    }
}

fn row<'a>(r: &'a Report, id: &str) -> &'a replay::Row {
    r.measures.iter().find(|m| m.id == id).unwrap_or_else(|| panic!("no {id}"))
}

fn part(r: &Report, id: &str, name: &str) -> u64 {
    row(r, id).parts.get(name).copied().unwrap_or_else(|| panic!("{id} has no part {name}"))
}

fn fixture(rel: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/replay").join(rel)
}

fn report_at(rel: &str) -> Report {
    serde_json::from_str(&std::fs::read_to_string(fixture(rel)).unwrap()).unwrap()
}

/// The synthetic log's measures, worked out by hand from the comments in the fixture's generator (each event says
/// which rule it exercises), and the whole report pinned in `synthetic-report.json` (`LOOM_BLESS=1` rewrites it).
#[test]
fn the_synthetic_log_gives_the_hand_worked_report() {
    let events: Vec<Event> = std::fs::read_to_string(fixture("synthetic.jsonl"))
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let mut env = Env::new("replay-synthetic");
    load(&mut env.db, &events);
    let w = Window { from: "2026-01-05T00:00:00Z".parse().unwrap(), to: "2026-01-08T00:00:00Z".parse().unwrap() };
    let mut again = Vec::new();
    env.db
        .read(|r| {
            replay::sanitized(r, w, |e| {
                again.push(e);
                Ok(())
            })
        })
        .unwrap();
    assert!(again == events, "the fixture is in the sanitized shape: sanitizing it changes nothing");

    let r = env.db.read(|r| replay::measure(r, w)).unwrap();
    let seen = |id: &str| row(&r, id).seen;
    assert_eq!((seen("M1"), part(&r, "M1", "reread")), (4, 2));
    assert_eq!(
        (seen("M2"), part(&r, "M2", "loom_notices_not_counted"), part(&r, "M2", "people_not_counted")),
        (2, 2, 1)
    );
    assert_eq!((seen("M4"), part(&r, "M4", "while_waiting"), part(&r, "M4", "refused_copies_not_counted")), (2, 1, 1));
    assert_eq!((seen("M5"), part(&r, "M5", "without_an_end")), (1, 9));
    assert_eq!((seen("M5.age"), part(&r, "M5.age", "open_at_end")), (5, 4));
    assert_eq!((seen("M6"), part(&r, "M6", "unmarked_not_counted")), (3, 1));
    let m7 = (part(&r, "M7", "owner_told"), part(&r, "M7", "escalated"), part(&r, "M7", "still_waiting"));
    assert_eq!((seen("M7"), m7), (2, (1, 1, 1)));
    assert_eq!((seen("M8"), seen("M8.resend")), (1, 4));
    assert_eq!((seen("M9"), seen("M10")), (2, 25 + 780 + 1480 + 30 + 20));

    if std::env::var_os("LOOM_BLESS").is_some() {
        std::fs::write(fixture("synthetic-report.json"), serde_json::to_string_pretty(&r).unwrap() + "\n").unwrap();
    }
    let differences = replay::differences(&report_at("synthetic-report.json"), &r);
    assert!(differences.is_empty(), "rerun with LOOM_BLESS=1 only for a stated reason:\n{}", differences.join("\n"));
}

/// The real log's report is whole, its targets follow its goals, no rule misses its goal on it, and it carries the
/// definitions the code has: a changed definition needs the report measured again from a snapshot.
#[test]
fn the_recorded_report_is_whole_and_defined_as_the_code_defines() {
    let recorded = report_at("report.json");
    let code = report_at("synthetic-report.json");
    let ids = |r: &Report| r.measures.iter().map(|m| (m.id.clone(), m.definition.clone(), m.basis)).collect::<Vec<_>>();
    assert_eq!(ids(&recorded), ids(&code), "measure again: `loom replay measure --db <snapshot> --check ...`");
    for m in &recorded.measures {
        assert_ne!(m.met(), Some(false), "{}: its rule leaves {:?}, more than {}", m.id, m.with_rules, m.target);
        let goal = if m.goal == Goal::Thousandfold { m.seen / 1000 } else { 0 };
        assert_eq!(m.target, goal, "{}", m.id);
    }
}

#[test]
fn a_check_refuses_a_missing_a_doubled_or_a_changed_row() {
    let recorded = report_at("report.json");
    assert!(replay::differences(&recorded, &recorded).is_empty());
    let mut missing = recorded.clone();
    missing.measures.pop();
    assert_eq!(replay::differences(&missing, &recorded).len(), 1);
    let mut doubled = recorded.clone();
    doubled.measures.push(recorded.measures[0].clone());
    assert!(replay::differences(&doubled, &recorded).iter().any(|d| d.contains("twice")));
    let mut part_moved = recorded.clone();
    let first = part_moved.measures[0].parts.values_mut().next().unwrap();
    *first += 1;
    assert_eq!(replay::differences(&part_moved, &recorded).len(), 1, "a part counts");
    let empty = Report { measures: vec![], ..recorded.clone() };
    assert_eq!(replay::differences(&empty, &recorded).len(), recorded.measures.len(), "an empty report is no pass");
}

/// A sleep, a CI watch, and a state read the same agent already made with nothing pushed since are polls; a first
/// read, another agent's read, a read after a push and a read of a PR's words are not.
#[test]
fn polling_is_counted_by_what_each_call_reads() {
    let mut log = Log::default();
    log.bash(1.0, "r1", "until gh pr checks 12 | grep -q pass; do sleep 10; done");
    log.bash(2.0, "r1", "gh run watch 99");
    log.bash(3.0, "r1", "gh pr checks 12 --repo o/r");
    log.bash(4.0, "r1", "gh pr view 12 --repo o/r --json statusCheckRollup");
    log.bash(4.5, "r2", "gh pr checks 12 --repo o/r");
    log.bash(5.0, "r1", "git push origin HEAD");
    log.bash(6.0, "r1", "gh pr checks 12 --repo o/r");
    log.bash(7.0, "r1", "gh pr view 12 --json title,body");
    log.bash(8.0, "r1", "gh pr view 12 --json title,body");
    let r = log.measured(&mut Env::new("replay-polls"), 60.0);
    let parts = (part(&r, "M1", "sleep"), part(&r, "M1", "watch"), part(&r, "M1", "reread"));
    assert_eq!((row(&r, "M1").seen, parts), (3, (1, 1, 1)));
}

#[test]
fn status_messages_are_fyis_agents_wrote() {
    let mut log = Log::default();
    log.sent(1.0, "agent:main", json!({"kind": "fyi"}));
    log.sent(2.0, "agent:builder", json!({"kind": "fyi", "subagent": true}));
    log.sent(3.0, "service:loom", json!({"kind": "fyi"}));
    log.sent(4.0, "izaan", json!({"kind": "fyi"}));
    log.sent(5.0, "agent:main", json!({"kind": "request"}));
    let r = log.measured(&mut Env::new("replay-fyi"), 60.0);
    assert_eq!(row(&r, "M2").seen, 2);
    let apart = (part(&r, "M2", "loom_notices_not_counted"), part(&r, "M2", "people_not_counted"));
    assert_eq!(apart, (1, 1));
}

/// A copy is lost when its session goes away before it is read and nobody is told; an owner notice posted as loom
/// marks the session unreachable, or an escalation of the message, is someone knowing.
#[test]
fn a_message_is_lost_only_when_nobody_was_told() {
    let mut log = Log::default();
    let copy = |m: &str| json!({"msg": m, "from_session": "s-x", "text": m});
    log.received(1.0, "s-a", copy("M-1"), None);
    log.push(2.0, ty::SESSION_ENDED, "agent:main", |e| e.session_id = Some("s-a".into()));
    log.received(3.0, "s-a", copy("M-2"), None);
    log.received(4.0, "s-b", copy("M-3"), None);
    log.sent(5.0, "service:loom", json!({"kind": "fyi", "to_owner": true}));
    log.push(5.0, ty::SESSION_UNREACHABLE, "service:loom", |e| e.subject = Some("s-b".into()));
    log.received(6.0, "s-c", copy("M-4"), None);
    log.push(7.0, ty::MSG_ESCALATED, "service:loom", |e| e.subject = Some("M-4".into()));
    log.push(8.0, ty::SESSION_ENDED, "agent:main", |e| e.session_id = Some("s-c".into()));
    log.received(9.0, "s-d", copy("M-5"), Some(10.0));
    log.received(11.0, "s-e", copy("M-6"), None);
    let r = log.measured(&mut Env::new("replay-lost"), 60.0);
    assert_eq!(row(&r, "M7").seen, 2, "M-1 and M-2");
    let parts = (part(&r, "M7", "owner_told"), part(&r, "M7", "escalated"), part(&r, "M7", "still_waiting"));
    assert_eq!(parts, (1, 1, 1));
}

/// Umi's handoff of 17 Dec reached Kaze four times in 0.2 s as four messages: three resends. Two builders of one
/// session saying the same words are two senders; one message delivered twice is a duplicate.
#[test]
fn duplicates_are_one_message_twice_and_resends_are_the_same_sender_and_words() {
    let mut log = Log::default();
    let from = |agent: &str, m: &str, text: &str| json!({"msg": m, "from_session": "s-umi", "from_agent": agent, "text": text});
    for (i, m) in ["M-1", "M-2", "M-3", "M-4"].iter().enumerate() {
        log.received(1.0 + i as f64 * 0.001, "s-kaze", from("", m, "PRs #7, #8 and #9 pushed"), Some(2.0));
    }
    log.received(3.0, "s-kaze", from("b1", "M-5", "Done"), Some(4.0));
    log.received(3.5, "s-kaze", from("b2", "M-6", "Done"), Some(4.0));
    log.received(5.0, "s-kaze", from("b2", "M-6", "Done"), Some(6.0));
    log.received(130.0, "s-kaze", from("", "M-7", "PRs #7, #8 and #9 pushed"), Some(131.0));
    let r = log.measured(&mut Env::new("replay-copies"), 200.0);
    assert_eq!((row(&r, "M8").seen, row(&r, "M8.resend").seen), (1, 4));
}

fn decision(what: &str) -> loom::domain::model::Decision {
    let mut env = Env::new("replay-question");
    let input = DecisionAsk {
        kind: DecisionKind::Decision,
        what: what.into(),
        ask: "yes or no".into(),
        unblocks: "the merge".into(),
        options: vec!["Yes".into(), "No".into()],
        gate_for: None,
        work_id: None,
    };
    env.as_(&common::human(), |tx, ctx| ops::decide::ask(tx, ctx, &input))
}

/// Questions match by their words, whatever their case, punctuation or D-n; a question asked again while the
/// first waits, or after its answer within a day, is presented again.
#[test]
fn the_same_question_is_matched_by_its_words_and_counted_when_presented_again() {
    let key = |what: &str| replay::question_key(&decision(what));
    assert_eq!(key("D-12: Ship the board change?"), key("ship the board change"));
    assert_ne!(key("Ship the board change?"), key("Ship the landing change?"));

    let mut log = Log::default();
    let asked = |log: &mut Log, m: f64, id: &str, k: &str| {
        log.push(m, ty::DECISION_ASKED, "agent:main", |e| {
            e.decision_id = Some(id.into());
            e.data = json!({"question_key": k});
        });
    };
    asked(&mut log, 0.0, "D-1", "k1");
    asked(&mut log, 3.0, "D-2", "k1");
    log.push(4.0, ty::DECISION_JOINED, "agent:main", |e| e.decision_id = Some("D-1".into()));
    log.push(5.0, ty::DECISION_ANSWERED, "izaan", |e| e.decision_id = Some("D-2".into()));
    asked(&mut log, 6.0, "D-3", "k1");
    asked(&mut log, 7.0, "D-4", "k2");
    asked(&mut log, 2.0 * 24.0 * 60.0, "D-5", "k1");
    let r = log.measured(&mut Env::new("replay-same"), 3.0 * 24.0 * 60.0);
    let parts = (part(&r, "M4", "while_waiting"), part(&r, "M4", "after_answer"));
    assert_eq!((parts, part(&r, "M4", "refused_copies_not_counted")), ((1, 1), 1), "D-5 comes a day later");
}

/// An ask answered by anyone stops ageing; one that recorded no end is never past it.
#[test]
fn asks_age_until_their_first_answer_and_only_a_recorded_end_is_missed() {
    let mut log = Log::default();
    let day = 24.0 * 60.0;
    let asked = |log: &mut Log, m: f64, id: &str, data: Value| {
        log.push(m, ty::DECISION_ASKED, "agent:main", |e| {
            e.decision_id = Some(id.into());
            e.data = data;
        });
    };
    asked(&mut log, 0.0, "D-1", json!({}));
    log.push(5.0, ty::DECISION_ANSWERED, "service:rules", |e| e.decision_id = Some("D-1".into()));
    asked(&mut log, 0.0, "D-2", json!({}));
    asked(&mut log, 0.0, "D-3", json!({"ends": at(60.0)}));
    log.push(day + 30.0, ty::DECISION_DROPPED, "agent:main", |e| e.decision_id = Some("D-3".into()));
    let r = log.measured(&mut Env::new("replay-age"), 2.0 * day);
    assert_eq!((row(&r, "M5").seen, part(&r, "M5", "without_an_end")), (1, 2));
    assert_eq!(row(&r, "M5.age").seen, 2, "D-2 open, D-3 closed after a day; D-1 answered in 5 minutes");
}

#[test]
fn answers_in_the_owners_name_carry_its_mark() {
    let mut log = Log::default();
    let answered = |log: &mut Log, kind: &str, actor: &str, data: Value| {
        log.push(1.0, kind, actor, |e| {
            e.decision_id = Some("D-1".into());
            e.data = data;
        });
    };
    answered(&mut log, ty::DECISION_ANSWERED, "agent:main", json!({"from": {"relayed": true}}));
    answered(&mut log, ty::DECISION_ANSWERED, "agent:main", json!({"on_behalf_of": "izaan", "grant": "G"}));
    answered(&mut log, ty::DECISION_SUPERSEDED, "agent:main", json!({"from": {"relayed": true}}));
    answered(&mut log, ty::DECISION_ANSWERED, "agent:main", json!({"from": {"via": "session"}}));
    answered(&mut log, ty::DECISION_ANSWERED, "izaan", json!({"from": {"via": "terminal"}}));
    let r = log.measured(&mut Env::new("replay-relay"), 60.0);
    assert_eq!((row(&r, "M6").seen, part(&r, "M6", "unmarked_not_counted")), (3, 1));
}

/// Two questions one agent waits on together count once, and its run ending stops the count.
#[test]
fn idle_time_merges_an_agents_waits_and_stops_at_its_end() {
    let mut log = Log::default();
    let asked = |log: &mut Log, m: f64, id: &str, run: &str| {
        log.push(m, ty::DECISION_ASKED, "agent:main", |e| {
            e.decision_id = Some(id.into());
            e.run_id = Some(run.into());
        });
    };
    asked(&mut log, 0.0, "D-1", "r1");
    asked(&mut log, 0.0, "D-2", "r1");
    log.bash(30.0, "r1", "ls");
    asked(&mut log, 40.0, "D-3", "r2");
    log.push(60.0, ty::RUN_ENDED, "agent:main", |e| e.run_id = Some("r2".into()));
    asked(&mut log, 70.0, "D-4", "r3");
    log.bash(75.0, "r3", "ls");
    let r = log.measured(&mut Env::new("replay-idle"), 120.0);
    assert_eq!(row(&r, "M10").seen, 30 + 20, "r1 once, r2 until its end, r3 a long turn");
}

#[test]
fn overlap_warnings_say_how_many_branches_sessions_held() {
    let mut log = Log::default();
    let both = json!({"a": {"session": "s1"}, "b": {"session": "s2"}});
    let one = json!({"a": {"session": null}, "b": {"session": "s2"}});
    log.push(1.0, ty::OVERLAP_FOUND, "service:loom", |e| e.data = both);
    log.push(2.0, ty::OVERLAP_FOUND, "service:loom", |e| e.data = one);
    let r = log.measured(&mut Env::new("replay-overlaps"), 60.0);
    assert_eq!((row(&r, "M9").seen, part(&r, "M9", "both_branches_held_by_sessions")), (2, 1));
}

/// A measure opens its database read-only and outside `App::open`: a write through it fails, a measured file is
/// left byte for byte, and a configured database that does not exist is not created.
#[test]
fn a_measure_never_writes_its_database() {
    let env = Env::new("replay-readonly");
    let path = env.dir.join("loom.db");
    let mut ro = Db::open_read_only(&path).unwrap();
    assert!(ro.write(|tx| tx.set_meta("x", "y")).is_err(), "the read-only store refuses a write");
    drop(ro);
    let before = std::fs::read(&path).unwrap();
    let run = |args: &[&str], db: &std::path::Path| {
        std::process::Command::new(env!("CARGO_BIN_EXE_loom"))
            .args(args)
            .env("LOOM_DB", db)
            .env("LOOM_CONFIG", env.dir.join("none.toml"))
            .env_remove("LOOM_SESSION")
            .output()
            .unwrap()
    };
    let out = run(&["replay", "measure", "--db", path.to_str().unwrap(), "--from", "2026-11-01"], &path);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(std::fs::read(&path).unwrap(), before, "the file is unchanged");
    let absent = env.dir.join("absent.db");
    let out = run(&["replay", "measure"], &absent);
    assert!(!out.status.success());
    assert!(!absent.exists(), "no database is created");
}
