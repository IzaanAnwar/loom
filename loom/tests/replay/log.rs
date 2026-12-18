//! A made-up log, written into a scratch store as the event log holds it and measured through the production reader.

use serde_json::{Value, json};

use crate::common::Env;
use loom::clock::Ts;
use loom::domain::event::{NewEvent, ty};
use loom::domain::model::{Event, Source};
use loom::replay::{self, Report, Row, Window};
use loom::store::{Db, Store};

const START: &str = "2026-12-01T09:00:00.000Z";

pub fn at(minutes: f64) -> Ts {
    Ts::from_unix_ms(START.parse::<Ts>().unwrap().unix_ms() + (minutes * 60_000.0) as i64)
}

/// Writes events into a store as the log holds them: in order, at their times, delivered when they were.
pub fn load(db: &mut Db, events: &[Event]) {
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
pub struct Log {
    pub events: Vec<Event>,
}

impl Log {
    pub fn push(&mut self, minutes: f64, kind: &str, actor: &str, edit: impl FnOnce(&mut Event)) {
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

    /// A Bash call of run `run`, started in `/w/app`.
    pub fn bash(&mut self, minutes: f64, run: &str, command: &str) {
        self.bash_in(minutes, run, "/w/app", command);
    }

    /// A Bash call of run `run`, started in `cwd`.
    pub fn bash_in(&mut self, minutes: f64, run: &str, cwd: &str, command: &str) {
        self.push(minutes, ty::TOOL_BASH, "agent:main", |e| {
            e.run_id = Some(run.into());
            e.session_id = Some(format!("s-{run}"));
            e.subject = Some(command.into());
            e.data = json!({"cwd": cwd});
        });
    }

    /// A push of run `run` to `repo` as the post-tool hook records it.
    pub fn pushed(&mut self, minutes: f64, run: &str, repo: &str, changed: bool) {
        self.push(minutes, ty::GIT_PUSH, "agent:main", |e| {
            e.run_id = Some(run.into());
            e.subject = Some("cer-1".into());
            e.data = json!({"repo": repo, "changed": changed, "refs": ["cer-1"]});
        });
    }

    pub fn sent(&mut self, minutes: f64, actor: &str, data: Value) {
        self.push(minutes, ty::MSG_SENT, actor, |e| e.data = data);
    }

    pub fn received(&mut self, minutes: f64, to: &str, data: Value, delivered: Option<f64>) {
        self.push(minutes, ty::MSG_RECEIVED, "agent:main", |e| {
            e.to_session = Some(to.into());
            e.notify = true;
            e.delivered_at = delivered.map(at);
            e.data = data;
        });
    }

    /// An ask of decision `id` worded `key`: in question-box call `call`, or from the command line.
    pub fn asked(&mut self, minutes: f64, id: &str, key: &str, call: Option<&str>) {
        self.push(minutes, ty::DECISION_ASKED, "agent:main", |e| {
            e.decision_id = Some(id.into());
            e.data = json!({"question_key": key, "call": call});
        });
    }

    /// An ask of decision `id` from the command line that set an end, `ends` minutes after the log's start.
    pub fn asked_ending(&mut self, minutes: f64, id: &str, ends: f64) {
        self.push(minutes, ty::DECISION_ASKED, "agent:main", |e| {
            e.decision_id = Some(id.into());
            e.data = json!({"question_key": id, "ends": at(ends), "call": null});
        });
    }

    /// Decision `id`, worded `key` then, shown again in question-box call `call` (`decision.joined`).
    pub fn joined(&mut self, minutes: f64, id: &str, key: &str, call: &str) {
        self.push(minutes, ty::DECISION_JOINED, "agent:main", |e| {
            e.decision_id = Some(id.into());
            e.data = json!({"question_key": key, "call": call});
        });
    }

    /// An inbox copy of message `msg` for session `to` (subagent `to_agent`), from session `s-sender`'s subagent
    /// `from_agent`, worded `words`, delivered at `delivered` if ever.
    pub fn copy(&mut self, minutes: f64, to: &str, msg: &str, words: &str, delivered: Option<f64>) {
        self.copy_between(minutes, ("", to, ""), msg, words, delivered);
    }

    /// `copy` with the sending subagent, the recipient session and its subagent named: `(from_agent, to, to_agent)`.
    pub fn copy_between(
        &mut self,
        minutes: f64,
        who: (&str, &str, &str),
        msg: &str,
        words: &str,
        delivered: Option<f64>,
    ) {
        let (from_agent, to, to_agent) = who;
        let mut data = json!({"msg": msg, "from_session": "s-sender", "text_key": words});
        if !from_agent.is_empty() {
            data["from_agent"] = json!(from_agent);
        }
        if !to_agent.is_empty() {
            data["to_agent"] = json!(to_agent);
        }
        self.received(minutes, to, data, delivered);
    }

    pub fn decision(&mut self, minutes: f64, kind: &str, actor: &str, id: &str) {
        self.push(minutes, kind, actor, |e| e.decision_id = Some(id.into()));
    }

    pub fn measured(&self, env: &mut Env, to: f64) -> Report {
        load(&mut env.db, &self.events);
        env.db.read(|r| replay::measure(r, Window { from: at(0.0), to: at(to) })).unwrap()
    }
}

pub fn row<'a>(r: &'a Report, id: &str) -> &'a Row {
    r.measures.iter().find(|m| m.id == id).unwrap_or_else(|| panic!("no {id}"))
}

pub fn part(r: &Report, id: &str, name: &str) -> u64 {
    row(r, id).parts.get(name).copied().unwrap_or_else(|| panic!("{id} has no part {name}"))
}

pub fn fixture(rel: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/replay").join(rel)
}

pub fn report_at(rel: &str) -> Report {
    serde_json::from_str(&std::fs::read_to_string(fixture(rel)).unwrap()).unwrap()
}
