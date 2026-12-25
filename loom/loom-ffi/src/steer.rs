//! The owner's levers in the app: stop, rest, wake and resume agents; start, cancel, snooze, plan, block and finish
//! items; record his own QA check. Stopping an agent is critical (`owner::Act::of_stop`): `loom::steer` asks the
//! system check with loom's words and proves the process before signalling it. The rest are ordinary owner acts.

use loom::cli::app::App;
use loom::contract::*;
use loom::domain::input::{EvidenceAdd, MoveRequest, WorkCreate};
use loom::domain::model::{EvidenceKind, Source, WorkState};
use loom::domain::ops::{self, Ctx, need_work};
use loom::error::{Error, ErrorCode, Result};
use loom::steer::Machine;
use loom::store::Tx;
use serde_json::{Value, json};

use crate::pages::{owner_write, read, session_terminal};
use crate::runtime::{arguments, require_owner, value};

/// Whether `operation` is one of the owner's levers this module answers.
pub(crate) fn handles(operation: Operation) -> bool {
    use Operation::*;
    matches!(
        operation,
        SessionRest
            | SessionWake
            | SessionStop
            | RunStop
            | RunResume
            | WorkNew
            | WorkStart
            | WorkCancel
            | WorkSnooze
            | WorkHorizon
            | WorkBlock
            | WorkUnblock
            | WorkDone
            | WorkDoneCheck
            | EvidenceQa
            | SharedArchiveMany
    )
}

pub(crate) fn dispatch(app: &mut App, operation: Operation, args: Value) -> Result<Value> {
    use Operation::*;
    match operation {
        SessionRest => {
            let a: ItemArgs = arguments(args)?;
            owner_write(app, |tx, ctx| value(ops::session::rest(tx, ctx, &a.id)?))
        }
        SessionWake => {
            let a: ItemArgs = arguments(args)?;
            owner_write(app, |tx, ctx| value(ops::session::wake(tx, ctx, &a.id, "the owner woke it in the app")?))
        }
        SessionStop => {
            let a: ItemArgs = arguments(args)?;
            session_stop(app, &a.id, &Machine::here())
        }
        RunStop => {
            let a: ItemArgs = arguments(args)?;
            run_stop(app, &a.id, &Machine::here())
        }
        RunResume => {
            let a: ItemArgs = arguments(args)?;
            owner(app)?;
            let session = loom::steer::resume_run(app, Source::Ui, &a.id)?;
            Ok(json!({"id": a.id, "session": session}))
        }
        WorkNew => arguments::<NewWorkArgs>(args).and_then(|a| new_item(app, a)),
        WorkStart => {
            let a: ItemArgs = arguments(args)?;
            owner(app)?;
            let terminal = session_terminal(app)?;
            value(loom::steer::start_builder(app, &a.id, terminal)?)
        }
        WorkCancel => {
            let a: ItemsWhyArgs = arguments(args)?;
            let reason = needs_reason(&a.reason, "cancelled")?;
            bulk(app, &a.ids, |tx, ctx, id| ops::work::cancel(tx, ctx, id, &reason).map(drop))
        }
        WorkBlock => {
            let a: ItemsWhyArgs = arguments(args)?;
            let reason = needs_reason(&a.reason, "blocked")?;
            bulk(app, &a.ids, |tx, ctx, id| ops::work::block(tx, ctx, id, &reason).map(drop))
        }
        WorkSnooze => {
            let a: SnoozeArgs = arguments(args)?;
            bulk(app, &a.ids, |tx, ctx, id| ops::today_board::snooze(tx, ctx, id, a.until.trim()).map(drop))
        }
        WorkHorizon => {
            let a: HorizonArgs = arguments(args)?;
            bulk(app, &a.ids, |tx, ctx, id| ops::plan::plan(tx, ctx, id, a.horizon, None).map(drop))
        }
        WorkUnblock => {
            let a: ItemArgs = arguments(args)?;
            owner_write(app, |tx, ctx| value(ops::work::unblock(tx, ctx, &a.id, Some("the owner unblocked it"))?))
        }
        WorkDone => {
            let a: DoneArgs = arguments(args)?;
            let request = MoveRequest { to: WorkState::Done, reason: a.reason, accept: false };
            owner_write(app, |tx, ctx| value(ops::work::move_with(tx, ctx, &a.id, &request)?))
        }
        WorkDoneCheck => {
            let a: ItemArgs = arguments(args)?;
            owner(app)?;
            read(app, &|r, _| value(done_check(r, &a.id)?))
        }
        EvidenceQa => arguments::<QaArgs>(args).and_then(|a| qa_check(app, a)),
        SharedArchiveMany => {
            let a: SharedArchiveManyArgs = arguments(args)?;
            owner(app)?;
            archive_many(app, &a)
        }
        other => Err(Error::internal(format!("{} is not one of the owner's levers", other.name()))),
    }
}

/// Only the desktop's owner pulls a lever.
fn owner(app: &mut App) -> Result<()> {
    app.read(|_, ctx| require_owner(ctx))
}

fn needs_reason(reason: &str, what: &str) -> Result<String> {
    let reason = reason.trim();
    if reason.is_empty() {
        return Err(Error::usage(format!("say why it is {what}")));
    }
    Ok(reason.to_string())
}

/// The most items one bulk act takes: a ⇧-click can pick a whole list, and one write holds the database meanwhile.
pub(crate) const BULK_MAX: usize = 50;

/// A bulk act's ids: each once, in the order given, at most `BULK_MAX`.
pub(crate) fn bulk_ids(ids: &[String]) -> Result<Vec<String>> {
    let mut seen = std::collections::BTreeSet::new();
    let ids: Vec<String> =
        ids.iter().map(|id| id.trim().to_string()).filter(|id| !id.is_empty() && seen.insert(id.clone())).collect();
    match ids.len() {
        0 => Err(Error::usage("name at least one item")),
        n if n > BULK_MAX => Err(Error::usage(format!("{n} items at once is more than {BULK_MAX}: pick fewer"))),
        _ => Ok(ids),
    }
}

/// One item's changes in a bulk act, rolled back alone when it is refused.
const ITEM: &str = "bulk_item";

/// Runs `act` on each item in one write. An item it refuses is rolled back to before it and listed with why; the rest
/// still change. A store error fails the whole act, with nothing written.
fn bulk(app: &mut App, ids: &[String], act: impl Fn(&mut dyn Tx, &Ctx, &str) -> Result<()>) -> Result<Value> {
    let ids = bulk_ids(ids)?;
    owner_write(app, |tx, ctx| {
        let mut out = Bulk::default();
        for id in &ids {
            tx.savepoint(ITEM)?;
            match need_work(&*tx, id).and_then(|w| act(tx, ctx, &w.id).map(|()| w.id)) {
                Ok(done) => {
                    tx.release_savepoint(ITEM)?;
                    out.done.push(done);
                }
                Err(e) if e.code == ErrorCode::Internal => return Err(e),
                Err(e) => {
                    tx.rollback_to(ITEM)?;
                    tx.release_savepoint(ITEM)?;
                    out.failed.push(BulkFailure { id: id.clone(), why: e.message });
                }
            }
        }
        value(out)
    })
}

/// Archives or restores each picked shared item on the hub, in turn: the hub takes one at a time, so each is reported
/// as it went, and one the hub refuses never hides the others.
fn archive_many(app: &mut App, a: &SharedArchiveManyArgs) -> Result<Value> {
    let named: Vec<String> = a.ids.iter().map(ToString::to_string).collect();
    let ids = bulk_ids(&named)?;
    let hub =
        loom::link::linked_hub(app)?.ok_or_else(|| Error::refused("link this laptop to a hub with loom link join"))?;
    let out = archive_each(&ids, |id| {
        let item = hub.archive_shared(SharedArchive { id: id.parse()?, archived: a.archived })?;
        app.write(Source::Ui, |tx, _| loom::link::desktop::remember(tx, &hub, &item))
    });
    value(out)
}

/// Runs `act` on each id and lists each one done or refused, with why.
fn archive_each(ids: &[String], mut act: impl FnMut(&str) -> Result<()>) -> Bulk {
    let mut out = Bulk::default();
    for id in ids {
        match act(id) {
            Ok(()) => out.done.push(id.clone()),
            Err(e) => out.failed.push(BulkFailure { id: id.clone(), why: e.message }),
        }
    }
    out
}

/// Whether item `id` may be marked done now, and what it lacks when not.
fn done_check(r: &dyn loom::store::Reader, id: &str) -> Result<DoneCheck> {
    let w = need_work(r, id)?;
    let missing = match w.state {
        WorkState::Done => Some(format!("{} is done already", w.id)),
        WorkState::Cancelled => Some(format!("{} was cancelled", w.id)),
        _ => ops::work::done_missing(r, &w)?,
    };
    Ok(DoneCheck { ready: missing.is_none(), missing })
}

fn new_item(app: &mut App, a: NewWorkArgs) -> Result<Value> {
    let title = a.title.trim();
    if title.is_empty() {
        return Err(Error::usage("give the item a title"));
    }
    let input = WorkCreate {
        title: title.to_string(),
        body_md: a.body_md,
        kind: a.kind,
        repo: a.repo.filter(|r| !r.trim().is_empty()),
        priority: a.priority,
        horizon: a.horizon,
        ..Default::default()
    };
    owner_write(app, |tx, ctx| value(ops::work::create(tx, ctx, &input)?.work))
}

/// Stops a session; the core asks for the owner's proof and reads the machine again after it.
pub(crate) fn session_stop(app: &mut App, id: &str, machine: &Machine) -> Result<Value> {
    owner(app)?;
    value(loom::steer::stop_session(app, Source::Ui, id, machine)?)
}

/// Stops a helper run; the core asks for the owner's proof and signals only a process proven the helper's own.
pub(crate) fn run_stop(app: &mut App, id: &str, machine: &Machine) -> Result<Value> {
    owner(app)?;
    value(loom::steer::stop_run(app, Source::Ui, id, machine)?)
}

/// The owner's QA check, recorded as qa_verified evidence from the form's fields.
fn qa_check(app: &mut App, a: QaArgs) -> Result<Value> {
    for (field, text) in
        [("where you checked it", &a.environment), ("what you checked", &a.checks), ("what you saw", &a.result)]
    {
        if text.trim().is_empty() {
            return Err(Error::usage(format!("say {field}")));
        }
    }
    let input = app.read(|r, ctx| {
        require_owner(ctx)?;
        let by = ctx.cfg.me.name.clone().unwrap_or_else(|| ctx.actor.id.clone());
        let body_md = ops::evidence::owner_check(r, &a, &by)?;
        Ok(EvidenceAdd {
            work_id: need_work(r, &a.id)?.id,
            kind: EvidenceKind::QaVerified,
            proof_n: None,
            revision: None,
            reference: None,
            body_md,
            ok: a.ok,
            flags: vec![],
        })
    })?;
    value(app.record_evidence(Source::Ui, &input, None, require_owner)?)
}

#[cfg(test)]
pub(crate) mod tests {
    use std::cell::{Cell, RefCell};
    use std::collections::BTreeMap;

    use loom::cli::app::Caller;
    use loom::clock::{SystemClock, Ts};
    use loom::config::Config;
    use loom::domain::event::ty;
    use loom::domain::input::RunStart;
    use loom::domain::model::{Run, RunKind};
    use loom::host::ResumeFacts;
    use loom::host::idle::Row;

    use super::*;

    /// Tests that answer the owner's system check share its stand-in, one at a time.
    pub(crate) static PROOF_CHECK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn database(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("loom-ffi-steer-{name}-{}", std::process::id())).join("loom.db")
    }

    fn scratch(name: &str, config: &str) -> App {
        let path = database(name);
        let dir = path.parent().unwrap();
        let _ = std::fs::remove_dir_all(dir);
        std::fs::create_dir_all(dir).unwrap();
        let mut cfg = Config::layered(config, "test config").unwrap();
        cfg.search.transcripts.clear();
        cfg.search.docs.clear();
        cfg.search.accounts = Some(String::new());
        App::open_embedded(cfg, &path, Caller::default(), Box::new(SystemClock)).unwrap()
    }

    fn call(app: &mut App, op: Operation, args: Value) -> Result<Value> {
        crate::pages::dispatch(app, op, args).expect("dispatched")
    }

    fn item(app: &mut App, title: &str) -> String {
        call(app, Operation::WorkNew, json!({"title": title, "type": "feature", "horizon": "now"})).unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string()
    }

    pub(crate) const SID: &str = "6f1c2d3e-0000-4000-8000-0000000000aa";

    fn session(app: &mut App) {
        app.write(Source::Cli, |tx, ctx| {
            ops::session::start(tx, ctx, SID, Some("/tmp"), "startup", None)?;
            ops::claim::name_session(tx, ctx, Some(SID), "Kai")
        })
        .unwrap();
    }

    /// A helper run on `work`, in session `session` when given; each its own agent, since a known agent's run is
    /// its run again.
    fn helper(app: &mut App, work: &str, session: Option<&str>) -> Run {
        static AGENTS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let agent = format!("agent-{}", AGENTS.fetch_add(1, std::sync::atomic::Ordering::SeqCst));
        app.write(Source::Cli, |tx, ctx| {
            let input = RunStart {
                kind: RunKind::Builder,
                work_id: Some(work.into()),
                domains: vec![],
                queue: false,
                enforce: false,
                session_id: session.map(Into::into),
                agent_id: Some(agent.clone()),
                parent_run_id: None,
                model: None,
                cc_version: None,
                cwd: None,
                branch: None,
                transcript_path: None,
                promote: None,
            };
            ops::run::start(tx, ctx, &input)?
        })
        .unwrap()
    }

    /// A session named Kai, an item and a helper run on it: something for every lever to act on.
    pub(crate) fn seed(app: &mut App) -> (String, String) {
        session(app);
        let work = item(app, "Fix the cart");
        let run = helper(app, &work, Some(SID));
        (work, run.id)
    }

    /// Every lever, called with real ids from `seed`.
    pub(crate) fn lever_calls(work: &str, run: &str) -> Vec<(&'static str, Value)> {
        let ids = json!([work]);
        vec![
            ("session.rest", json!({"id": SID})),
            ("session.wake", json!({"id": SID})),
            ("session.stop", json!({"id": SID})),
            ("run.stop", json!({"id": run})),
            ("run.resume", json!({"id": run})),
            ("work.start", json!({"id": work})),
            ("work.new", json!({"title": "An agent's item", "type": "chore"})),
            ("work.cancel", json!({"ids": ids, "reason": "an agent wants it gone"})),
            ("work.snooze", json!({"ids": ids, "until": "2099-01-01"})),
            ("work.horizon", json!({"ids": ids, "horizon": "later"})),
            ("work.block", json!({"ids": ids, "reason": "an agent says so"})),
            ("work.unblock", json!({"id": work})),
            ("work.done", json!({"id": work})),
            ("work.done.check", json!({"id": work})),
            (
                "evidence.qa",
                json!({"id": work, "ok": true, "revision": "3f2a1c9e", "environment": "QA",
                       "checks": "Opened it", "result": "It works"}),
            ),
            ("shared.archive.many", json!({"ids": ["shared:01JAAAAAAAAAAAAAAAAAAAAAAA"], "archived": true})),
        ]
    }

    /// Process `pid` running `claude`, started at `started_at` (a start still ahead reads as just now).
    fn claude(pid: i64, started_at: Ts) -> Row {
        let now =
            Ts::from_unix_ms(loom::clock::file_now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64);
        let running =
            std::time::Duration::from_millis(now.unix_ms().saturating_sub(started_at.unix_ms()).max(0) as u64);
        Row { pid: pid as u32, ppid: 1, running, rss_bytes: 0, args: "claude".into() }
    }

    /// What the machine shows: Claude Code's registry (session id to pid) and the process table.
    #[derive(Clone)]
    struct Shows {
        live: BTreeMap<String, i64>,
        rows: Option<Vec<Row>>,
        /// When the registry says each session started.
        starts: BTreeMap<String, Ts>,
    }

    /// A machine that shows `before` on its first read of each kind and `after` from then on (the owner's check sits
    /// between them), and records each signal instead of sending it.
    struct Fake {
        before: Shows,
        after: Shows,
        refuse: Option<String>,
        facts_read: Cell<usize>,
        table_read: Cell<usize>,
        signalled: RefCell<Vec<i64>>,
    }

    impl Fake {
        fn steady(shows: Shows) -> Fake {
            Fake::changing(shows.clone(), shows)
        }

        fn changing(before: Shows, after: Shows) -> Fake {
            Fake {
                before,
                after,
                refuse: None,
                facts_read: Cell::default(),
                table_read: Cell::default(),
                signalled: RefCell::default(),
            }
        }

        fn shows(&self, read: &Cell<usize>) -> &Shows {
            read.set(read.get() + 1);
            if read.get() == 1 { &self.before } else { &self.after }
        }

        fn run<T>(&self, f: impl FnOnce(&Machine) -> T) -> T {
            let facts = || {
                let shows = self.shows(&self.facts_read);
                ResumeFacts::fixed(std::env::temp_dir(), shows.live.clone(), Box::new(|_, _| false))
                    .with_starts(shows.starts.clone())
            };
            let table = || self.shows(&self.table_read).rows.clone();
            let signal = |pid: i64| match &self.refuse {
                Some(why) => Err(why.clone()),
                None => {
                    self.signalled.borrow_mut().push(pid);
                    Ok(())
                }
            };
            f(&Machine { facts: &facts, table: &table, signal: &signal })
        }

        fn signalled(&self) -> Vec<i64> {
            self.signalled.borrow().clone()
        }
    }

    /// Kai runs in process 4242, which runs `claude`.
    fn kai_running() -> Shows {
        let started = Ts::from_unix_ms(0);
        Shows {
            live: BTreeMap::from([(SID.to_string(), 4242)]),
            rows: Some(vec![claude(4242, started)]),
            starts: BTreeMap::from([(SID.to_string(), started)]),
        }
    }

    fn ended(app: &mut App, id: &str) -> bool {
        app.read(|r, _| Ok(r.session(id)?.unwrap().ended_at)).unwrap().is_some()
    }

    /// Every lever is offered to the app and dispatched by this module.
    #[test]
    fn every_lever_is_dispatched_here() {
        let mut app = scratch("dispatch", "");
        let levers: Vec<Operation> = Operation::ALL.iter().copied().filter(|op| handles(*op)).collect();
        assert_eq!(levers.len(), 16);
        assert_eq!(lever_calls("ITEM-1", "run").len(), levers.len(), "the test list names every lever");
        for op in levers {
            assert!(crate::pages::handles(op), "{} reaches the page dispatcher", op.name());
            let answer = call(&mut app, op, json!({"unexpected": true}));
            assert!(answer.is_err(), "{} refuses unknown fields", op.name());
        }
    }

    /// An agent, and a person who is not the owner, pull no lever: each is refused, nothing is written and no
    /// process is signalled.
    #[test]
    fn only_the_owner_pulls_a_lever() {
        let mut owner = scratch("not-owner", "");
        let (work, run) = seed(&mut owner);
        let cfg = owner.cfg.clone();
        drop(owner);
        let agent = Caller { session_id: Some(SID.into()), ..Default::default() };
        let teammate = Caller { actor_id: Some("kai".into()), ..Default::default() };
        for (who, caller) in [("an agent", agent), ("a teammate", teammate)] {
            let mut app =
                App::open_embedded(cfg.clone(), &database("not-owner"), caller, Box::new(SystemClock)).unwrap();
            let seq = |app: &mut App| app.read(|r, _| r.last_seq()).unwrap();
            let before = seq(&mut app);
            for (name, args) in lever_calls(&work, &run) {
                let op = Operation::parse(name).unwrap();
                let refused = call(&mut app, op, args).unwrap_err();
                assert_eq!(refused.code, ErrorCode::Refused, "{who}: {name}: {}", refused.message);
            }
            let fake = Fake::steady(kai_running());
            assert!(fake.run(|m| session_stop(&mut app, SID, m)).is_err(), "{who}");
            assert!(fake.run(|m| run_stop(&mut app, &run, m)).is_err(), "{who}");
            let core = fake.run(|m| loom::steer::stop_session(&mut app, Source::Ui, SID, m));
            assert!(core.is_err(), "{who}: the core refuses too");
            assert!(fake.signalled().is_empty(), "{who}: nothing was signalled");
            assert_eq!(seq(&mut app), before, "{who}: nothing was written");
        }
    }

    /// Rest and wake put a session to rest and back; a missing session is named.
    #[test]
    fn the_owner_rests_and_wakes_a_session() {
        let mut app = scratch("rest", "");
        session(&mut app);
        let rested = call(&mut app, Operation::SessionRest, json!({"id": SID})).unwrap();
        assert!(rested["rest_since"].is_string(), "{rested}");
        let woke = call(&mut app, Operation::SessionWake, json!({"id": SID})).unwrap();
        assert!(woke.get("rest_since").is_none(), "{woke}");
        let missing = call(&mut app, Operation::SessionRest, json!({"id": "nobody"})).unwrap_err();
        assert!(missing.message.contains("nobody"), "{}", missing.message);
    }

    /// Stop signals the session's own process once, records it stopped with its runs ended, and a restore never
    /// reopens it, even after the process's own end arrives.
    #[test]
    fn stopping_a_session_signals_its_process_and_keeps_it_closed() {
        let mut app = scratch("stop", "");
        session(&mut app);
        let fake = Fake::steady(kai_running());
        let stopped = fake.run(|m| session_stop(&mut app, SID, m)).unwrap();
        assert_eq!(fake.signalled(), [4242]);
        assert_eq!((stopped["name"].as_str(), stopped["process"].as_i64()), (Some("Kai"), Some(4242)));
        assert_eq!(stopped["runs"].as_array().unwrap().len(), 1, "its session run ended: {stopped}");
        app.write(Source::Cli, |tx, ctx| ops::session::end(tx, ctx, SID, "other", None).map(drop)).unwrap();
        let s = app.read(|r, _| Ok(r.session(SID)?.unwrap())).unwrap();
        assert_eq!(s.end_reason.as_deref(), Some(ops::resume::STOPPED_BY_OWNER), "the owner's stop stays the reason");
        let home = std::env::temp_dir();
        let none = BTreeMap::new();
        let probe = ops::resume::Probe { home: &home, booted_at: None, runs: &|_, _| false, live: &none };
        let x = app.read(|r, ctx| ops::resume::find(r, ctx.now, SID, &probe)).unwrap();
        assert!(ops::resume::restore_reason(&x, x.last_seen_at.plus(std::time::Duration::from_secs(3600))).is_err());
        let gone = Fake::steady(Shows { live: BTreeMap::new(), rows: Some(vec![]), starts: BTreeMap::new() });
        let again = gone.run(|m| session_stop(&mut app, SID, m)).unwrap_err();
        assert!(again.message.contains("ended already"), "{}", again.message);
        assert!(gone.signalled().is_empty(), "an ended session is never signalled");
    }

    /// A refused signal stops nothing and records nothing.
    #[test]
    fn a_refused_signal_records_no_stop() {
        let mut app = scratch("stop-refused", "");
        session(&mut app);
        let fake = Fake { refuse: Some("Operation not permitted".into()), ..Fake::steady(kai_running()) };
        let error = fake.run(|m| session_stop(&mut app, SID, m)).unwrap_err();
        assert!(error.message.contains("Operation not permitted"), "{}", error.message);
        assert!(!ended(&mut app, SID));
    }

    /// The owner's check can stay open for minutes. The machine is read again after it: a session that ended, moved
    /// to another process, or whose process now belongs to another session or program is not stopped, and nothing is
    /// recorded. A process that can't be proven Kai's before the check is refused without asking.
    #[test]
    fn a_session_that_changed_while_the_owner_confirmed_is_not_stopped() {
        let mut app = scratch("stop-changed", "");
        session(&mut app);
        let other = "6f1c2d3e-0000-4000-8000-0000000000cc".to_string();
        let kai = kai_running();
        let later = Ts::from_unix_ms(60_000);
        let cases = [
            ("it ended", Shows { live: BTreeMap::new(), rows: Some(vec![]), starts: BTreeMap::new() }),
            ("its pid went to another session", Shows { live: BTreeMap::from([(other.clone(), 4242)]), ..kai.clone() }),
            (
                "it moved",
                Shows {
                    live: BTreeMap::from([(SID.into(), 5000)]),
                    rows: Some(vec![claude(5000, later)]),
                    starts: BTreeMap::from([(SID.into(), later)]),
                },
            ),
            ("it restarted on its pid", Shows { starts: BTreeMap::from([(SID.into(), later)]), ..kai.clone() }),
            ("its pid was reused", Shows { rows: Some(vec![claude(4242, later)]), ..kai.clone() }),
            (
                "another program",
                Shows { rows: Some(vec![Row { args: "zsh".into(), ..claude(4242, kai_start()) }]), ..kai.clone() },
            ),
            ("the table is unreadable", Shows { rows: None, ..kai.clone() }),
        ];
        for (what, after) in cases {
            let fake = Fake::changing(kai.clone(), after);
            let refused = fake.run(|m| session_stop(&mut app, SID, m)).unwrap_err();
            assert!(refused.message.contains("while you confirmed"), "{what}: {}", refused.message);
            assert!(fake.signalled().is_empty(), "{what}: nothing was signalled");
            assert!(!ended(&mut app, SID), "{what}: nothing was recorded");
        }
        let both = BTreeMap::from([(SID.to_string(), 4242), (other, 4242)]);
        let fake = Fake::steady(Shows { live: both, ..kai.clone() });
        let refused = fake.run(|m| session_stop(&mut app, SID, m)).unwrap_err();
        assert!(refused.message.contains("can't stop Kai"), "{}", refused.message);
        assert!(fake.signalled().is_empty() && !ended(&mut app, SID));
        // With no start on record, the process can't be told from a later one given its pid.
        let fake = Fake::steady(Shows { starts: BTreeMap::new(), ..kai });
        let refused = fake.run(|m| session_stop(&mut app, SID, m)).unwrap_err();
        assert!(refused.message.contains("no start time"), "{}", refused.message);
        assert!(fake.signalled().is_empty() && !ended(&mut app, SID));
    }

    fn kai_start() -> Ts {
        Ts::from_unix_ms(0)
    }

    /// A helper's recorded process is signalled only when proven its own: an agent's program, started when loom
    /// recorded it and since the run, and none of its session's processes. Otherwise its session is told, and says
    /// why.
    #[test]
    fn a_helper_process_is_signalled_only_when_proven_its_own() {
        let mut app = scratch("helper-pid", "");
        session(&mut app);
        let work = item(&mut app, "Fix the cart");
        // An older process record of the session: its pid is the session's, whatever runs there now.
        app.write(Source::Cli, |tx, ctx| {
            let data = json!({"pid": 6001, "comm": "claude", "runtime": "claude"});
            ops::emit(tx, ctx, ctx.event(ty::SESSION_PROCESS).session(Some(SID)).data(data))
        })
        .unwrap();
        // A helper run whose process loom recorded as `pid`, started at `born` when given.
        let run_with = |app: &mut App, pid: i64, born: Option<Ts>| {
            let run = helper(app, &work, Some(SID));
            app.write(Source::Cli, |tx, _| {
                tx.set_meta(&format!("run.agent_pid.{}", run.id), &pid.to_string())?;
                match born {
                    Some(at) => tx.set_meta(&format!("run.agent_start.{}", run.id), &at.unix_ms().to_string()),
                    None => Ok(()),
                }
            })
            .unwrap();
            run
        };
        let first = helper(&mut app, &work, None);
        let after = first.started_at;
        let run = run_with(&mut app, 5001, Some(after));
        let own = Shows { rows: Some(vec![claude(4242, kai_start()), claude(5001, after)]), ..kai_running() };
        let fake = Fake::steady(own.clone());
        let stopped = fake.run(|m| run_stop(&mut app, &run.id, m)).unwrap();
        assert_eq!((fake.signalled(), stopped["told_session"].clone()), (vec![5001], json!(null)), "{stopped}");

        let older = run.started_at.minus(std::time::Duration::from_secs(60));
        let cases = [
            ("the session's own process", 4242, own.clone(), "session's own"),
            (
                "an older process of the session",
                6001,
                Shows { rows: Some(vec![claude(6001, after)]), ..own.clone() },
                "session's own",
            ),
            ("not running", 5001, Shows { rows: Some(vec![claude(4242, kai_start())]), ..own.clone() }, "not running"),
            (
                "older than the run",
                5001,
                Shows { rows: Some(vec![claude(5001, older)]), ..own.clone() },
                "another process",
            ),
            (
                "another program",
                5001,
                Shows { rows: Some(vec![Row { args: "node server.js".into(), ..claude(5001, after) }]), ..own.clone() },
                "runs server.js",
            ),
            ("an unreadable table", 5001, Shows { rows: None, ..own.clone() }, "process table"),
            ("reused after the check", 5001, own.clone(), "changed or ended"),
            ("no start on record", 5001, own.clone(), "no start time"),
            (
                "an agent program started at another moment",
                5001,
                Shows {
                    rows: Some(vec![Row { args: "claude --chrome-native-host".into(), ..claude(5001, after) }]),
                    ..own.clone()
                },
                "another process",
            ),
        ];
        for (what, pid, shows, why) in cases {
            let born = match what {
                "no start on record" => None,
                "an agent program started at another moment" => Some(after.plus(std::time::Duration::from_secs(60))),
                _ => Some(after),
            };
            let run = run_with(&mut app, pid, born);
            let fake = match what {
                "reused after the check" => Fake::changing(
                    shows,
                    Shows { rows: Some(vec![Row { args: "codex".into(), ..claude(5001, after) }]), ..own.clone() },
                ),
                _ => Fake::steady(shows),
            };
            let stopped = fake.run(|m| run_stop(&mut app, &run.id, m)).unwrap();
            assert!(fake.signalled().is_empty(), "{what}: not signalled");
            assert_eq!(stopped["told_session"], true, "{what}: {stopped}");
            assert!(stopped["unsignalled"].as_str().unwrap().contains(why), "{what}: {stopped}");
        }
    }

    /// A helper with no process of its own is stopped through its session: the run ends and the session is told. With
    /// no session either, nothing is done.
    #[test]
    fn stopping_a_helper_tells_its_session_and_resume_asks_it_back() {
        let mut app = scratch("helper", "");
        let (_, run) = seed(&mut app);
        let fake = Fake::steady(kai_running());
        let stopped = fake.run(|m| run_stop(&mut app, &run, m)).unwrap();
        assert_eq!(stopped["told_session"], true, "{stopped}");
        assert!(fake.signalled().is_empty());
        let state = app.read(|r, _| Ok(ops::need_run(r, &run)?.exec_state)).unwrap();
        assert_eq!(state.to_string(), "killed");
        let again = fake.run(|m| run_stop(&mut app, &run, m)).unwrap_err();
        assert!(again.message.contains("nothing to stop"), "{}", again.message);
        let resumed = call(&mut app, Operation::RunResume, json!({"id": run})).unwrap();
        assert_eq!(resumed["session"], SID);
        let inbox = app.read(|r, ctx| ops::msg::list(r, ctx.now, SID, true)).unwrap();
        assert!(inbox.iter().any(|m| m.text.contains("loom run resume")), "the session is asked: {inbox:?}");

        let work = item(&mut app, "Alone");
        let alone = helper(&mut app, &work, None);
        let refused = fake.run(|m| run_stop(&mut app, &alone.id, m)).unwrap_err();
        assert!(refused.message.contains("no session to tell"), "{}", refused.message);
        assert!(app.read(|r, _| Ok(ops::need_run(r, &alone.id)?.exec_state.is_live())).unwrap(), "still running");
    }

    /// With the owner's check on, a declined check stops nothing and records nothing; an accepted one stops.
    #[cfg(not(target_os = "linux"))]
    #[test]
    fn a_declined_check_stops_nothing() {
        let _one = PROOF_CHECK.lock().unwrap_or_else(|e| e.into_inner());
        let mut app = scratch("stop-proof", "");
        let (_, run) = seed(&mut app);
        app.write(Source::Sync, |tx, _| tx.set_meta(loom::owner::META_KEY, "on")).unwrap();
        loom::owner::testing::fake(|_| false);
        let fake = Fake::steady(kai_running());
        let seq = |app: &mut App| app.read(|r, _| r.last_seq()).unwrap();
        let before = seq(&mut app);
        assert!(fake.run(|m| session_stop(&mut app, SID, m)).is_err());
        assert!(fake.run(|m| run_stop(&mut app, &run, m)).is_err());
        assert!(fake.signalled().is_empty(), "a declined check signals nothing");
        assert_eq!(seq(&mut app), before, "and records nothing");
        loom::owner::testing::fake(|words| words.starts_with("Stop session Kai (process 4242)"));
        let fake = Fake::steady(kai_running());
        fake.run(|m| session_stop(&mut app, SID, m)).unwrap();
        assert_eq!(fake.signalled(), [4242]);
    }

    /// Cancel, snooze, plan and block take many items in one call, list each refusal, and need a reason.
    #[test]
    fn bulk_levers_change_each_item_and_list_refusals() {
        let mut app = scratch("bulk", "");
        let (a, b) = (item(&mut app, "One"), item(&mut app, "Two"));
        let none = call(&mut app, Operation::WorkCancel, json!({"ids": [a], "reason": "  "})).unwrap_err();
        assert!(none.message.contains("say why"), "{}", none.message);
        let later = call(&mut app, Operation::WorkHorizon, json!({"ids": [a, b], "horizon": "later"})).unwrap();
        assert_eq!(later["done"], json!([a, b]));
        let snoozed =
            call(&mut app, Operation::WorkSnooze, json!({"ids": [a, "ITEM-999"], "until": "2099-01-01"})).unwrap();
        assert_eq!((snoozed["done"].clone(), snoozed["failed"][0]["id"].clone()), (json!([a]), json!("ITEM-999")));
        let bad = call(&mut app, Operation::WorkSnooze, json!({"ids": [b], "until": "soon"})).unwrap();
        assert!(bad["failed"][0]["why"].as_str().unwrap().contains("YYYY-MM-DD"), "{bad}");
        let blocked =
            call(&mut app, Operation::WorkBlock, json!({"ids": [b], "reason": "waits on the vendor"})).unwrap();
        assert_eq!(blocked["done"], json!([b]));
        let note = app.read(|r, _| Ok(need_work(r, &b)?.block_note)).unwrap();
        assert!(note.is_some_and(|n| n.contains("vendor")));
        call(&mut app, Operation::WorkUnblock, json!({"id": b})).unwrap();
        assert!(app.read(|r, _| Ok(need_work(r, &b)?.block_note)).unwrap().is_none());
        let cancelled = call(&mut app, Operation::WorkCancel, json!({"ids": [a, b], "reason": "stale"})).unwrap();
        assert_eq!(cancelled["done"], json!([a, b]));
        let state = app.read(|r, _| Ok(need_work(r, &a)?.state)).unwrap();
        assert_eq!(state, WorkState::Cancelled);
    }

    /// A bulk act rolls back an item it refuses alone, keeping what it did to the others; a store error fails the
    /// whole act with nothing written. Repeats count once, and more than 50 items are refused.
    #[test]
    fn a_bulk_act_rolls_back_each_refused_item_alone() {
        let mut app = scratch("bulk-rollback", "");
        let (a, b) = (item(&mut app, "One"), item(&mut app, "Two"));
        let mark = |app: &mut App, id: &str| app.read(|r, _| r.meta(&format!("test.mark.{id}"))).unwrap();
        let fails_on = |bad: String, code: ErrorCode| {
            move |tx: &mut dyn Tx, _: &Ctx, id: &str| {
                tx.set_meta(&format!("test.mark.{id}"), "1")?;
                match id == bad {
                    true if code == ErrorCode::Internal => Err(Error::internal("the disk is full")),
                    true => Err(Error::refused("not this one")),
                    false => Ok(()),
                }
            }
        };
        let out = bulk(&mut app, &[a.clone(), b.clone()], fails_on(b.clone(), ErrorCode::Refused)).unwrap();
        assert_eq!((out["done"].clone(), out["failed"][0]["why"].clone()), (json!([a]), json!("not this one")));
        assert_eq!(
            (mark(&mut app, &a), mark(&mut app, &b)),
            (Some("1".into()), None),
            "the refused item wrote nothing"
        );

        let c = item(&mut app, "Three");
        let error = bulk(&mut app, &[c.clone(), b.clone()], fails_on(b.clone(), ErrorCode::Internal)).unwrap_err();
        assert_eq!(error.code, ErrorCode::Internal);
        assert_eq!(mark(&mut app, &c), None, "a store error writes nothing at all");

        let twice = call(&mut app, Operation::WorkHorizon, json!({"ids": [a, a, format!(" {a} ")], "horizon": "next"}));
        assert_eq!(twice.unwrap()["done"], json!([a]), "a repeat counts once");
        let many: Vec<String> = (0..=BULK_MAX).map(|n| format!("ITEM-{n}")).collect();
        let refused = call(&mut app, Operation::WorkHorizon, json!({"ids": many, "horizon": "later"})).unwrap_err();
        assert!(refused.message.contains("more than 50"), "{}", refused.message);
    }

    /// Archiving many shared items reports each one: one the hub refuses never hides the others, and with no hub
    /// linked nothing is tried.
    #[test]
    fn archiving_many_shared_items_reports_each() {
        let ids: Vec<String> = ["a", "b", "c"].map(String::from).to_vec();
        let out = archive_each(&ids, |id| if id == "b" { Err(Error::refused("the hub said no")) } else { Ok(()) });
        assert_eq!(out.done, ["a", "c"]);
        assert_eq!((out.failed[0].id.as_str(), out.failed[0].why.as_str()), ("b", "the hub said no"));
        let mut app = scratch("archive-many", "");
        let args = json!({"ids": ["shared:01JAAAAAAAAAAAAAAAAAAAAAAA"], "archived": true});
        let unlinked = call(&mut app, Operation::SharedArchiveMany, args).unwrap_err();
        assert!(unlinked.message.contains("link this laptop"), "{}", unlinked.message);
    }

    /// Done is offered only with evidence: the check says what is missing, Done is refused without it, and the
    /// owner's passing QA check is that evidence.
    #[test]
    fn done_waits_for_evidence_and_the_owners_qa_check_gives_it() {
        let mut app = scratch("done", "");
        let id = item(&mut app, "Ship the banner");
        let check = call(&mut app, Operation::WorkDoneCheck, json!({"id": id})).unwrap();
        assert_eq!(check["ready"], false);
        assert!(check["missing"].as_str().unwrap().contains("no evidence"), "{check}");
        let refused = call(&mut app, Operation::WorkDone, json!({"id": id})).unwrap_err();
        assert!(refused.message.contains("no evidence"), "{}", refused.message);
        let empty = call(
            &mut app,
            Operation::EvidenceQa,
            json!({"id": id, "ok": true, "environment": "", "checks": "x", "result": "y"}),
        );
        assert!(empty.unwrap_err().message.contains("where you checked it"));
        let no_commit =
            json!({"id": id, "ok": true, "environment": "QA", "checks": "Opened the page", "result": "It shows"});
        let error = call(&mut app, Operation::EvidenceQa, no_commit).unwrap_err();
        assert!(error.message.contains("give the commit you checked"), "{}", error.message);
        let qa = json!({"id": id, "ok": true, "revision": "3f2a1c9e", "environment": "qa.example.com",
                        "checks": "Opened the landing page on a phone", "result": "The banner shows and links home",
                        "notes": "Checked in Safari only."});
        let evidence = call(&mut app, Operation::EvidenceQa, qa).unwrap();
        assert_eq!(evidence["kind"], "qa_verified");
        assert!(evidence["body_md"].as_str().unwrap().contains("Environment: qa.example.com"), "{evidence}");
        // A passing QA check is the evidence: the item is done by it, and Done has nothing left to do.
        let state = app.read(|r, _| Ok(need_work(r, &id)?.state)).unwrap();
        assert_eq!(state, WorkState::Done);
        let after = call(&mut app, Operation::WorkDoneCheck, json!({"id": id})).unwrap();
        assert_eq!(after["ready"], false);
        assert!(after["missing"].as_str().unwrap().contains("done already"), "{after}");
    }

    /// The owner's QA check reads what it asks of GitHub's commits before its write, as `loom evidence add` does:
    /// a merged PR that only carries another PR's merge (patch-release taking release's) is known as one the first
    /// time, so its missing QA deploy doesn't refuse the check.
    #[test]
    fn the_qa_check_reads_githubs_commits_first_for_a_carrier_pr() {
        let path = database("qa-carrier");
        let dir = path.parent().unwrap().to_path_buf();
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (origin, work) = (dir.join("origin.git"), dir.join("work"));
        let git = |args: &[&str]| -> String {
            let out = std::process::Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"])
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        let w = work.to_str().unwrap();
        git(&["init", "-q", "--bare", origin.to_str().unwrap()]);
        git(&["init", "-q", "-b", "release", w]);
        std::fs::write(work.join("a.ts"), "one\n").unwrap();
        git(&["-C", w, "add", "."]);
        git(&["-C", w, "commit", "-q", "-m", "base"]);
        git(&["-C", w, "checkout", "-q", "-b", "patch-release"]);
        std::fs::write(work.join("p.ts"), "fix\n").unwrap();
        git(&["-C", w, "add", "."]);
        git(&["-C", w, "commit", "-q", "-m", "a patch-release fix"]);
        git(&["-C", w, "checkout", "-q", "release"]);
        git(&["-C", w, "checkout", "-q", "-b", "item-x"]);
        std::fs::write(work.join("a.ts"), "two\n").unwrap();
        git(&["-C", w, "commit", "-q", "-am", "the change"]);
        let own = git(&["-C", w, "rev-parse", "HEAD"]);
        git(&["-C", w, "checkout", "-q", "release"]);
        git(&["-C", w, "merge", "-q", "--no-ff", "--no-edit", "item-x"]);
        let on_release = git(&["-C", w, "rev-parse", "HEAD"]);
        git(&["-C", w, "checkout", "-q", "patch-release"]);
        git(&["-C", w, "merge", "-q", "--no-ff", "--no-edit", "release"]);
        let landed = git(&["-C", w, "rev-parse", "HEAD"]);
        git(&["-C", w, "push", "-q", "--all", origin.to_str().unwrap()]);

        let config = "[gh]\nowner = \"acme\"\n[gh.repos]\napp = \"acme-app\"\n[deploy.repos]\napp = [\"Build and Deploy\"]\n";
        let mut cfg = Config::layered(config, "test config").unwrap();
        cfg.search.transcripts.clear();
        cfg.search.docs.clear();
        cfg.search.accounts = Some(String::new());
        cfg.gh.git_remote = Some(origin.to_string_lossy().into_owned());
        let mut app = App::open_embedded(cfg, &path, Caller::default(), Box::new(SystemClock)).unwrap();
        let id = item(&mut app, "Visitor intent");
        let pr = |n: i64, work: Option<&str>, branch: &str, base: &str, head: &str, merge: &str| -> loom::domain::model::Pr {
            serde_json::from_value(json!({
                "url": format!("https://github.com/acme/acme-app/pull/{n}"), "repo": "acme/acme-app", "number": n,
                "author_id": null, "branch": branch, "base": base, "work_id": work, "title": null, "state": "merged",
                "review": "none", "awaiting": "none", "review_rounds": 0, "ci": "success", "checks": [],
                "head_sha": head, "merge_sha": merge, "opened_at": null, "merged_at": "2026-11-03T10:00:00.000Z",
                "synced_at": "2026-11-03T10:00:00.000Z", "detail": {"files": ["a.ts"], "changed_files": 1}
            }))
            .unwrap()
        };
        // The item's change merged into release by another PR; this item's only PR carries it into patch-release.
        let (change, carrier) = (
            pr(506, None, "item-x", "release", &own, &on_release),
            pr(507, Some(&id), "patch-release-v0.3.34", "patch-release", &on_release, &landed),
        );
        app.write(Source::Cli, |tx, _| {
            tx.upsert_pr(&change)?;
            tx.upsert_pr(&carrier)
        })
        .unwrap();
        let qa = json!({"id": id, "ok": true, "revision": landed, "environment": "qa.example.com",
                        "checks": "Opened the landing page", "result": "It shows the banner"});
        let evidence = call(&mut app, Operation::EvidenceQa, qa).unwrap();
        assert_eq!(evidence["kind"], "qa_verified", "{evidence}");
    }

    /// A new item takes the sheet's fields; an empty title is refused.
    #[test]
    fn a_new_item_takes_its_fields() {
        let mut app = scratch("new", "[gh]\nowner = \"acme\"\n[gh.repos]\napp = \"acme-app\"\n");
        let made = call(
            &mut app,
            Operation::WorkNew,
            json!({"title": "  Faster sign-in ", "body_md": "Why", "repo": "app",
                                                             "type": "bug", "horizon": "next", "priority": "high"}),
        )
        .unwrap();
        assert_eq!((made["title"].as_str(), made["repo"].as_str()), (Some("Faster sign-in"), Some("app")));
        assert_eq!((made["type"].as_str(), made["horizon"].as_str()), (Some("bug"), Some("next")));
        assert!(call(&mut app, Operation::WorkNew, json!({"title": " "})).is_err());
    }

    /// Starting a builder needs the item's repo and a clone folder for it; a finished item is refused.
    #[test]
    fn starting_a_builder_needs_a_repo_and_an_open_item() {
        let mut app = scratch("start", "");
        let id = item(&mut app, "No repo");
        let error = call(&mut app, Operation::WorkStart, json!({"id": id})).unwrap_err();
        assert!(error.message.contains("names no repo"), "{}", error.message);
    }
}
