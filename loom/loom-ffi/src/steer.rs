//! The owner's levers in the app: stop, rest, wake and resume agents; start, cancel, snooze, plan, block and finish
//! items; record his own QA check. Stopping an agent is critical (`owner::Act::of_stop`) and asks the system check
//! with loom's words; the rest are ordinary owner acts.

use loom::cli::app::App;
use loom::contract::*;
use loom::domain::input::{EvidenceAdd, MoveRequest, WorkCreate};
use loom::domain::model::{EvidenceKind, Source, WorkState};
use loom::domain::ops::resume::Probe;
use loom::domain::ops::{self, Ctx, need_work};
use loom::error::{Error, Result};
use loom::steer::Signal;
use loom::store::Tx;
use serde_json::{Value, json};

use crate::pages::{confirm, line, owner_write, read, session_terminal};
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
            let facts = loom::host::ResumeFacts::read();
            session_stop(app, &a.id, &facts.probe(), &loom::steer::terminate)
        }
        RunStop => {
            let a: ItemArgs = arguments(args)?;
            let facts = loom::host::ResumeFacts::read();
            run_stop(app, &a.id, &facts.probe(), &loom::steer::terminate)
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
            read(app, &|r, _| value(done_check(r, &a.id)?))
        }
        EvidenceQa => arguments::<QaArgs>(args).and_then(|a| qa_check(app, a)),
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

/// Runs `act` on each item in one write; an item it refuses is listed with why, and the rest still change.
fn bulk(app: &mut App, ids: &[String], act: impl Fn(&mut dyn Tx, &Ctx, &str) -> Result<()>) -> Result<Value> {
    if ids.is_empty() {
        return Err(Error::usage("name at least one item"));
    }
    owner_write(app, |tx, ctx| {
        let mut out = Bulk::default();
        for id in ids {
            match need_work(&*tx, id).and_then(|w| act(tx, ctx, &w.id).map(|()| w.id)) {
                Ok(done) => out.done.push(done),
                Err(e) => out.failed.push(BulkFailure { id: id.clone(), why: e.message }),
            }
        }
        value(out)
    })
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

/// Stops a session after the owner's proof, with its name and process in the words.
pub(crate) fn session_stop(app: &mut App, id: &str, probe: &Probe, signal: Signal) -> Result<Value> {
    owner(app)?;
    let x = loom::steer::stop_target(app, id, probe)?;
    let name = loom::sessions::label(&x);
    let what = match x.running {
        Some(pid) => format!("Stop session {name} (process {pid}): it ends now and its unsaved work is lost"),
        None => format!("Mark session {name} stopped: it shows no process, and loom stops listing it"),
    };
    confirm(app, loom::owner::Act::of_stop(), &line(&what))?;
    value(loom::steer::stop_session(app, Source::Ui, &x, probe, signal)?)
}

/// Stops a helper run after the owner's proof.
pub(crate) fn run_stop(app: &mut App, id: &str, probe: &Probe, signal: Signal) -> Result<Value> {
    owner(app)?;
    let run = app.read(|r, _| ops::need_run(r, id))?;
    let on = run.work_id.as_deref().map(|w| format!(" on {w}")).unwrap_or_default();
    let words = format!("Stop helper run {}{on}: its unsaved work is lost", run.id);
    confirm(app, loom::owner::Act::of_stop(), &line(&words))?;
    value(loom::steer::stop_run(app, Source::Ui, id, probe, signal)?)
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
    owner_write(app, |tx, ctx| {
        let by = ctx.cfg.me.name.clone().unwrap_or_else(|| ctx.actor.id.clone());
        let body_md = ops::evidence::owner_check(&*tx, &a, &by)?;
        let input = EvidenceAdd {
            work_id: need_work(&*tx, &a.id)?.id,
            kind: EvidenceKind::QaVerified,
            proof_n: None,
            revision: None,
            reference: None,
            body_md,
            ok: a.ok,
            flags: vec![],
        };
        value(ops::evidence::add(tx, ctx, &input)?)
    })
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::BTreeMap;
    use std::path::Path;

    use loom::cli::app::Caller;
    use loom::clock::SystemClock;
    use loom::config::Config;
    use loom::domain::input::RunStart;
    use loom::domain::model::RunKind;

    use super::*;

    fn scratch(name: &str, config: &str) -> App {
        let dir = std::env::temp_dir().join(format!("loom-ffi-steer-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut cfg = Config::layered(config, "test config").unwrap();
        cfg.search.transcripts.clear();
        cfg.search.docs.clear();
        cfg.search.accounts = Some(String::new());
        App::open_embedded(cfg, &dir.join("loom.db"), Caller::default(), Box::new(SystemClock)).unwrap()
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

    const SID: &str = "6f1c2d3e-0000-4000-8000-0000000000aa";

    fn session(app: &mut App) {
        app.write(Source::Cli, |tx, ctx| {
            ops::session::start(tx, ctx, SID, Some("/tmp"), "startup", None)?;
            ops::claim::name_session(tx, ctx, Some(SID), "Kai")
        })
        .unwrap();
    }

    /// A probe that sees `live` sessions running in the given processes, and nothing else.
    fn probe<'a>(home: &'a Path, live: &'a BTreeMap<String, i64>) -> Probe<'a> {
        Probe { home, booted_at: None, runs: &|_, _| false, live }
    }

    /// Every lever is offered to the app and dispatched by this module.
    #[test]
    fn every_lever_is_dispatched_here() {
        let mut app = scratch("dispatch", "");
        let levers: Vec<Operation> = Operation::ALL.iter().copied().filter(|op| handles(*op)).collect();
        assert_eq!(levers.len(), 15);
        for op in levers {
            assert!(crate::pages::handles(op), "{} reaches the page dispatcher", op.name());
            let answer = call(&mut app, op, json!({"unexpected": true}));
            assert!(answer.is_err(), "{} refuses unknown fields", op.name());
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
        let home = std::env::temp_dir();
        let live = BTreeMap::from([(SID.to_string(), 4242_i64)]);
        let signalled = RefCell::new(Vec::new());
        let signal = |pid: i64| {
            signalled.borrow_mut().push(pid);
            Ok(())
        };
        let stopped = session_stop(&mut app, SID, &probe(&home, &live), &signal).unwrap();
        assert_eq!(signalled.borrow().as_slice(), &[4242]);
        assert_eq!((stopped["name"].as_str(), stopped["process"].as_i64()), (Some("Kai"), Some(4242)));
        assert_eq!(stopped["runs"].as_array().unwrap().len(), 1, "its session run ended: {stopped}");
        app.write(Source::Cli, |tx, ctx| ops::session::end(tx, ctx, SID, "other", None).map(drop)).unwrap();
        let s = app.read(|r, _| Ok(r.session(SID)?.unwrap())).unwrap();
        assert_eq!(s.end_reason.as_deref(), Some(ops::resume::STOPPED_BY_OWNER), "the owner's stop stays the reason");
        let none = BTreeMap::new();
        let x = app.read(|r, ctx| ops::resume::find(r, ctx.now, SID, &probe(&home, &none))).unwrap();
        assert!(ops::resume::restore_reason(&x, x.last_seen_at.plus(std::time::Duration::from_secs(3600))).is_err());
        let again = session_stop(&mut app, SID, &probe(&home, &none), &signal).unwrap_err();
        assert!(again.message.contains("ended already"), "{}", again.message);
        assert_eq!(signalled.borrow().len(), 1, "an ended session is never signalled");
    }

    /// A refused signal stops nothing and records nothing.
    #[test]
    fn a_refused_signal_records_no_stop() {
        let mut app = scratch("stop-refused", "");
        session(&mut app);
        let home = std::env::temp_dir();
        let live = BTreeMap::from([(SID.to_string(), 4242_i64)]);
        let refused = |_: i64| Err("Operation not permitted".to_string());
        let error = session_stop(&mut app, SID, &probe(&home, &live), &refused).unwrap_err();
        assert!(error.message.contains("Operation not permitted"), "{}", error.message);
        assert!(app.read(|r, _| Ok(r.session(SID)?.unwrap().ended_at)).unwrap().is_none());
    }

    /// A helper with no process of its own is stopped through its session: the run ends and the session is told.
    #[test]
    fn stopping_a_helper_tells_its_session_and_resume_asks_it_back() {
        let mut app = scratch("helper", "");
        session(&mut app);
        let work = item(&mut app, "Fix the cart");
        let run = app
            .write(Source::Cli, |tx, ctx| {
                let input = RunStart {
                    kind: RunKind::Builder,
                    work_id: Some(work.clone()),
                    domains: vec![],
                    queue: false,
                    enforce: false,
                    session_id: Some(SID.into()),
                    agent_id: Some("agent-1".into()),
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
            .unwrap();
        let home = std::env::temp_dir();
        let live = BTreeMap::from([(SID.to_string(), 4242_i64)]);
        let signal = |pid: i64| -> std::result::Result<(), String> { panic!("signalled {pid}") };
        let stopped = run_stop(&mut app, &run.id, &probe(&home, &live), &signal).unwrap();
        assert_eq!(stopped["told_session"], true, "{stopped}");
        let state = app.read(|r, _| Ok(ops::need_run(r, &run.id)?.exec_state)).unwrap();
        assert_eq!(state.to_string(), "killed");
        let again = run_stop(&mut app, &run.id, &probe(&home, &live), &signal).unwrap_err();
        assert!(again.message.contains("nothing to stop"), "{}", again.message);
        let resumed = call(&mut app, Operation::RunResume, json!({"id": run.id})).unwrap();
        assert_eq!(resumed["session"], SID);
        let inbox = app.read(|r, ctx| ops::msg::list(r, ctx.now, SID, true)).unwrap();
        assert!(inbox.iter().any(|m| m.text.contains("loom run resume")), "the session is asked: {inbox:?}");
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
