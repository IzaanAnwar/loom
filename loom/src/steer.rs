//! The owner's controls on agents from the app: stop a session or a helper, ask a session to resume a helper, and
//! start a builder on an item in a new terminal tab. Each is a person's act; the caller proves the owner first where
//! `owner::Act` says the act is critical.

use crate::cli::app::App;
use crate::clock::Ts;
use crate::contract::{Started, Stopped};
use crate::domain::model::{ExecState, RunOutcome, Source};
use crate::domain::ops::resume::{self, Resume};
use crate::domain::ops::{self, need_run, need_work};
use crate::domain::runtime;
use crate::error::{Error, Result};
use crate::host::ResumeFacts;
use crate::host::idle::Row;
use crate::host::procs::{self, Born, Expect, Seen};
use crate::owner::Act;
use crate::store::RunQuery;
use crate::terminal::{self, Terminal};

/// Ends a process: its pid, `Err` with why when the signal was refused.
pub type Signal<'a> = &'a dyn Fn(i64) -> std::result::Result<(), String>;

/// The machine a stop reads and acts on; each read is fresh, so one taken after the owner's check sees the machine
/// as it is then.
pub struct Machine<'a> {
    /// The sessions' processes: loom's records and Claude Code's registry.
    pub facts: &'a dyn Fn() -> ResumeFacts,
    /// The process table.
    pub table: &'a dyn Fn() -> Option<Vec<Row>>,
    pub signal: Signal<'a>,
}

impl Machine<'static> {
    /// This computer.
    pub fn here() -> Machine<'static> {
        Machine { facts: &ResumeFacts::read, table: &procs::table, signal: &terminate }
    }
}

/// Asks process `pid` to end (SIGTERM); one already gone counts as ended. Only the pid: an agent ends its own tool
/// processes when asked to end, and its process group can hold processes that are not its own.
pub fn terminate(pid: i64) -> std::result::Result<(), String> {
    if pid <= 1 {
        return Err(format!("{pid} is not a process loom stops"));
    }
    #[cfg(unix)]
    {
        let pid = libc::pid_t::try_from(pid).map_err(|_| format!("{pid} is not a process id"))?;
        // SAFETY: kill(2) on one process id; an id no longer in use answers ESRCH.
        if unsafe { libc::kill(pid, libc::SIGTERM) } == 0 {
            return Ok(());
        }
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::ESRCH) { Ok(()) } else { Err(err.to_string()) }
    }
    #[cfg(not(unix))]
    {
        // A console program takes no polite close, so the stop is forced.
        let status = std::process::Command::new("taskkill").args(["/F", "/PID", &pid.to_string()]).status();
        match status {
            Ok(s) if s.success() => Ok(()),
            Ok(s) => Err(format!("taskkill exited with {s}")),
            Err(e) => Err(e.to_string()),
        }
    }
}

/// A session's name, else the start of its id.
fn named(x: &Resume) -> String {
    crate::sessions::label(x)
}

/// What the owner's check says an agent is working on: ` on LOOM-12 "Fix the login" and 2 more`, or nothing.
fn working_on(items: &[(String, String)]) -> String {
    let Some((id, title)) = items.first() else { return String::new() };
    let title: String = title.lines().next().unwrap_or_default().trim().chars().take(60).collect();
    let more = match items.len() {
        1 => String::new(),
        n => format!(" and {} more", n - 1),
    };
    format!(" on {id} \u{201c}{title}\u{201d}{more}")
}

/// Opening, stopping and starting agents is a person's act; an agent's process is refused.
fn person_only(app: &mut App) -> Result<()> {
    app.read(|_, ctx| match ctx.is_human() {
        true => Ok(()),
        false => Err(Error::refused("only a person stops or starts agents from the app")),
    })
}

/// Stopping an agent loses its unsaved work, so it is a critical act: the owner's own system check every time
/// (`Act::of_stop`), shown with `words`. In the app it is asked while proof is on; in a terminal always.
pub fn prove_stop(app: &mut App, source: Source, words: &str) -> Result<()> {
    let ask = app.read(|r, ctx| {
        if !(ctx.is_human() && ctx.actor.is_self) {
            return Err(Error::refused("only the owner stops an agent"));
        }
        crate::owner::proof_on(r)
    })?;
    match source {
        Source::Cli | Source::Import => app.read(|_, ctx| ctx.prove_owner_for(Act::of_stop(), words)),
        _ if ask => crate::owner::confirm_action(Act::of_stop(), words),
        _ => Ok(()),
    }
}

/// The session `spec` names, when there is something to stop: a process running it, or a record still open.
pub fn stop_target(app: &mut App, spec: &str, facts: &ResumeFacts) -> Result<Resume> {
    person_only(app)?;
    let x = app.read(|r, ctx| resume::find(r, ctx.now, spec, &facts.probe()))?;
    if x.running.is_none() && x.ended_at.is_some() {
        return Err(Error::refused(format!("{} has ended already: nothing to stop", named(&x))));
    }
    Ok(x)
}

/// Claude Code registers a session once its program is up, at most this long after its process started.
const REGISTRY_LAG: std::time::Duration = std::time::Duration::from_secs(30);

/// When session `x`'s process started: Claude Code's registry for the process it names, else loom's own record.
fn session_born(app: &mut App, x: &Resume, facts: &ResumeFacts) -> Result<Option<Born>> {
    let Some(pid) = x.running else { return Ok(None) };
    if facts.live().get(&x.session_id) == Some(&pid)
        && let Some(at) = facts.registered_at(&x.session_id)
    {
        return Ok(Some(Born { at, early: REGISTRY_LAG }));
    }
    Ok(app.read(|r, _| resume::recorded_start(r, &x.session_id, pid))?.map(Born::exactly))
}

/// The process running session `x`, proven from `facts` and the process table: it runs the session's program,
/// started when its record says, and Claude Code's registry neither gives it to another session nor gives the
/// session another process.
fn session_process(
    x: &Resume,
    facts: &ResumeFacts,
    rows: Option<&[Row]>,
    now: Ts,
    born: Option<Born>,
) -> std::result::Result<Seen, String> {
    let pid = x.running.ok_or_else(|| "it shows no process".to_string())?;
    if let Some((other, _)) = facts.live().iter().find(|(id, p)| **p == pid && **id != x.session_id) {
        return Err(format!("process {pid} runs session {other} now"));
    }
    if let Some(other) = facts.live().get(&x.session_id).filter(|p| **p != pid) {
        return Err(format!("it runs in process {other} now, not {pid}"));
    }
    let expect = Expect { programs: &[x.runtime.as_str()], started_after: None, not: &[], born };
    procs::prove(rows, pid, &expect, now)
}

/// Stops session `spec` after the owner's check: signals its process, then records it stopped by the owner, which
/// ends its live runs and keeps a restore from reopening it. The machine is read again after the check, which can
/// stay open for minutes; anything that changed meanwhile refuses the stop with nothing done.
pub fn stop_session(app: &mut App, source: Source, spec: &str, m: &Machine) -> Result<Stopped> {
    let facts = (m.facts)();
    let x = stop_target(app, spec, &facts)?;
    let name = named(&x);
    let now = app.read(|_, ctx| Ok(ctx.now))?;
    let born = session_born(app, &x, &facts)?;
    let seen = match x.running {
        Some(_) => Some(
            session_process(&x, &facts, (m.table)().as_deref(), now, born)
                .map_err(|why| Error::refused(format!("loom can't stop {name}: {why}")))?,
        ),
        None => None,
    };
    let on = app.read(|r, _| {
        let items = ops::describe::items(r, &x.session_id)?;
        Ok(working_on(&items.into_iter().map(|w| (w.id, w.title)).collect::<Vec<_>>()))
    })?;
    let words = match &seen {
        Some(p) => format!("Stop session {name}{on} (process {}): it ends now and its unsaved work is lost", p.pid()),
        None => format!("Mark session {name}{on} stopped: it shows no process, and loom stops listing it"),
    };
    prove_stop(app, source, &words)?;
    let changed =
        |why: String| Error::refused(format!("{name} changed while you confirmed ({why}): nothing was stopped"));
    let fresh = (m.facts)();
    let now = app.read(|r, ctx| resume::find(r, ctx.now, &x.session_id, &fresh.probe()))?;
    if now.ended_at.is_some() && x.ended_at.is_none() {
        return Err(changed("it ended".into()));
    }
    if now.running != x.running {
        return Err(changed("its process changed".into()));
    }
    if let Some(seen) = &seen {
        let rows = (m.table)();
        let at = app.read(|_, ctx| Ok(ctx.now))?;
        let born_now = session_born(app, &now, &fresh)?;
        if born_now != born {
            return Err(changed("its process's start changed".into()));
        }
        session_process(&now, &fresh, rows.as_deref(), at, born_now).map_err(changed)?;
        if !procs::same(seen, rows.as_deref()) {
            return Err(changed(format!("process {} is another process now", seen.pid())));
        }
        procs::signal_if_same(seen, m.table, m.signal)
            .map_err(|why| Error::refused(format!("loom couldn't stop {name} (process {}): {why}", seen.pid())))?;
    }
    let id = x.session_id.clone();
    let runs = app.write(source, |tx, ctx| {
        let live = RunQuery { session_id: Some(id.clone()), states: ops::live_states(), ..Default::default() };
        let runs: Vec<String> = tx.runs(&live)?.into_iter().map(|r| r.id).collect();
        ops::session::end(tx, ctx, &id, resume::STOPPED_BY_OWNER, None)?;
        Ok(runs)
    })?;
    Ok(Stopped { id, name, process: x.running, runs, told_session: false, unsignalled: None })
}

/// Stops helper run `id` after the owner's check. Its recorded process is signalled only when proven its own: running
/// an agent's program, started when loom recorded it and since the run, and none of its session's processes (a
/// subagent usually runs inside its session's process). Otherwise its session is told to stop it; with no session either, nothing is done.
pub fn stop_run(app: &mut App, source: Source, id: &str, m: &Machine) -> Result<Stopped> {
    person_only(app)?;
    let stoppable = |run: &crate::domain::model::Run| run.exec_state.is_live() || run.exec_state == ExecState::Queued;
    let (run, before) = helper_process(app, id, m)?;
    if !stoppable(&run) {
        return Err(Error::refused(format!("run {id} is {} already: nothing to stop", run.exec_state)));
    }
    let (who, on) = app.read(|r, _| {
        let who = match (&run.session_id, &run.agent_id) {
            (Some(session), Some(agent)) => {
                let member = ops::msg::Member { session: session.clone(), agent: Some(agent.clone()) };
                format!("{} (helper run {id})", ops::msg::handle(r, &member)?)
            }
            _ => format!("helper run {id}"),
        };
        let item = match run.work_id.as_deref() {
            Some(w) => vec![(w.to_string(), r.work(w)?.map(|w| w.title).unwrap_or_default())],
            None => Vec::new(),
        };
        Ok((who, working_on(&item)))
    })?;
    let what = match &before {
        Ok(seen) => {
            format!("it ends {} (process {}), and its unsaved work is lost", procs::program(&seen.row), seen.pid())
        }
        Err(_) => "loom tells its session to stop it, and its unsaved work is lost".to_string(),
    };
    prove_stop(app, source, &format!("Stop {who}{on}: {what}"))?;
    let (run, after) = helper_process(app, id, m)?;
    if !stoppable(&run) {
        return Err(Error::refused(format!("run {id} ended while you confirmed: nothing to stop")));
    }
    // The stop does what the owner confirmed, or nothing.
    let changed =
        |why: &str| Error::refused(format!("run {id} changed while you confirmed ({why}): nothing was stopped"));
    let signalled = match (&before, after) {
        (Ok(was), Ok(seen)) if was.pid() == seen.pid() && procs::same(was, Some(std::slice::from_ref(&seen.row))) => {
            procs::signal_if_same(&seen, m.table, m.signal).map(|()| seen.pid())
        }
        (Ok(_), _) => return Err(changed("its process changed")),
        (Err(_), Ok(_)) => return Err(changed("it has a process of its own now")),
        (Err(_), Err(why)) => Err(why),
    };
    let (process, unsignalled) = match signalled {
        Ok(pid) => (Some(pid), None),
        Err(why) => (None, Some(why)),
    };
    let told = process.is_none();
    if told && run.session_id.is_none() {
        return Err(Error::refused(format!(
            "loom can't stop run {id}: {}, and it has no session to tell. Stop it where it runs",
            unsignalled.unwrap_or_default()
        )));
    }
    app.write(source, |tx, ctx| {
        ops::run::stop(tx, ctx, id, RunOutcome::Killed, Some("stopped by the owner"))?;
        if let (true, Some(session)) = (told, run.session_id.as_deref()) {
            let text = format!(
                "The owner stopped your helper run {id}{on} from the app: stop that helper now and don't start it \
                 again unless the owner asks."
            );
            ops::msg::send(tx, ctx, session, &text)?;
        }
        Ok(())
    })?;
    let name = run.agent_id.clone().unwrap_or_else(|| format!("run {id}"));
    Ok(Stopped { id: id.to_string(), name, process, runs: vec![id.to_string()], told_session: told, unsignalled })
}

/// Helper run `id` as it stands, and its own process when proven: running an agent's program, started when loom
/// recorded it and since the run, and none of its session's processes; else why not.
fn helper_process(
    app: &mut App,
    id: &str,
    m: &Machine,
) -> Result<(crate::domain::model::Run, std::result::Result<Seen, String>)> {
    let (run, own, born) = app.read(|r, _| {
        let run = need_run(r, id)?;
        Ok((run.clone(), ops::run::agent_process(r, &run)?, ops::run::agent_process_start(r, &run)?))
    })?;
    let fresh = (m.facts)();
    let session_pids = match run.session_id.as_deref() {
        Some(s) => app.read(|r, _| resume::session_pids(r, s, &fresh.probe())).map_err(|e| e.message),
        None => Ok(Vec::new()),
    };
    let programs: Vec<&str> = runtime::ALL.iter().map(|rt| rt.process).collect();
    let now = app.read(|_, ctx| Ok(ctx.now))?;
    let seen = match (own, session_pids) {
        (None, _) => Err("it has no process of its own on record".to_string()),
        (Some(_), Err(why)) => Err(format!("its session's processes couldn't be read ({why})")),
        (Some(pid), Ok(not)) => {
            let born = born.map(Born::exactly);
            let expect = Expect { programs: &programs, started_after: Some(run.started_at), not: &not, born };
            procs::prove((m.table)().as_deref(), i64::from(pid), &expect, now)
        }
    };
    Ok((run, seen))
}

/// Asks the session that ran helper `id` to resume it: the helper lived in that session, so only it can start one
/// again with the run's brief.
pub fn resume_run(app: &mut App, source: Source, id: &str) -> Result<String> {
    person_only(app)?;
    app.write(source, |tx, ctx| {
        let run = need_run(&*tx, id)?;
        if run.exec_state.is_live() || matches!(run.exec_state, ExecState::Completed | ExecState::Queued) {
            return Err(Error::refused(format!(
                "run {id} is {}; only an ended, unfinished run resumes",
                run.exec_state
            )));
        }
        if let Some(by) = &run.resumed_by {
            return Err(Error::refused(format!("run {id} was resumed already by {by}")));
        }
        let session = run.session_id.clone().ok_or_else(|| Error::refused(format!("run {id} has no session")))?;
        if tx.session(&session)?.is_none_or(|s| s.ended_at.is_some()) {
            return Err(Error::refused(format!("run {id}'s session has ended: resume the session first")));
        }
        let work = run.work_id.as_deref().map(|w| format!(" whose prompt starts `Work: {w}`")).unwrap_or_default();
        let text = format!(
            "The owner asks you to resume your helper run {id}: run `loom run resume {id}`, then start a helper{work} \
             with the brief it prints."
        );
        ops::msg::send(tx, ctx, &session, &text)?;
        Ok(session)
    })
}

/// The shell line that starts a builder on item `id` in `dir`: a new Claude Code session there whose prompt starts
/// `Work: <id>`. It changes to `dir` itself, since not every terminal opens a tab in a given folder.
pub fn builder_line(dir: &str, id: &str, title: &str) -> String {
    let prompt =
        format!("Work: {id} ({title}). Build it end to end: read `loom work show {id}` and `loom brief` first.");
    let prompt: String = prompt.chars().filter(|c| !c.is_control()).collect();
    format!("cd {} && claude {}", ops::home::shell_quote(dir), ops::home::shell_quote(&prompt))
}

/// Opens a terminal tab in the clone of item `id`'s repo, starting a builder on it. With no tab, says why and gives
/// the line to paste.
pub fn start_builder(app: &mut App, id: &str, t: Terminal) -> Result<Started> {
    person_only(app)?;
    let (work, dir) = app.read(|r, ctx| {
        let work = need_work(r, id)?;
        let repo = work.repo.clone().ok_or_else(|| Error::usage(format!("{id} names no repo: set one first")))?;
        let name = ctx.cfg.gh.resolve(&repo).map(|(_, name)| name).unwrap_or(repo);
        Ok((work, ctx.cfg.gh.clone_dir(&name)?))
    })?;
    if matches!(work.state, crate::domain::model::WorkState::Done | crate::domain::model::WorkState::Cancelled) {
        return Err(Error::refused(format!("{id} is {}: nothing to build", work.state)));
    }
    let dir = dir.display().to_string();
    let command = builder_line(&dir, &work.id, &work.title);
    let opened = terminal::open(t, &dir, &command);
    let not_opened = match opened {
        Ok(Ok(())) => None,
        Ok(Err(why)) => Some(why),
        Err(e) => Some(e.message),
    };
    let paste = not_opened.as_ref().map(|_| command.clone());
    Ok(Started { id: work.id, dir, command, opened: not_opened.is_none(), not_opened, paste })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stop_check_names_the_first_item_on_one_line() {
        let item = |id: &str, title: &str| (id.to_string(), title.to_string());
        assert_eq!(working_on(&[]), "");
        assert_eq!(working_on(&[item("L-1", "Fix the cart")]), " on L-1 \u{201c}Fix the cart\u{201d}");
        let two = working_on(&[item("L-1", "Fix the cart\nsecond line"), item("L-2", "x")]);
        assert_eq!(two, " on L-1 \u{201c}Fix the cart\u{201d} and 1 more");
        assert_eq!(working_on(&[item("L-1", &"a".repeat(200))]).chars().filter(|c| *c == 'a').count(), 60);
    }

    #[test]
    fn a_builder_line_quotes_the_title_and_starts_with_the_work_line() {
        let line = builder_line("/src/my app", "ITEM-4", "Fix the user's cart; it's empty");
        assert!(
            line.starts_with("cd '/src/my app' && claude 'Work: ITEM-4 (Fix the user'\\''s cart; it'\\''s empty)."),
            "{line}"
        );
        assert!(!line.chars().any(char::is_control));
        assert!(!builder_line("/src", "ITEM-4", "two\nlines").chars().any(char::is_control));
    }

    #[test]
    fn stopping_no_process_is_refused_and_a_gone_one_counts_as_stopped() {
        assert!(terminate(0).is_err() && terminate(1).is_err() && terminate(-5).is_err());
        // A pid far above any in use answers ESRCH: already gone.
        #[cfg(unix)]
        assert_eq!(terminate(i32::MAX as i64), Ok(()));
    }
}
