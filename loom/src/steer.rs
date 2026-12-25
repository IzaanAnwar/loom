//! The owner's controls on agents from the app: stop a session or a helper, ask a session to resume a helper, and
//! start a builder on an item in a new terminal tab. Each is a person's act; the caller proves the owner first where
//! `owner::Act` says the act is critical.

use crate::cli::app::App;
use crate::contract::{Started, Stopped};
use crate::domain::model::{ExecState, RunOutcome, Source};
use crate::domain::ops::resume::{self, Probe, Resume};
use crate::domain::ops::{self, need_run, need_work};
use crate::error::{Error, Result};
use crate::store::RunQuery;
use crate::terminal::{self, Terminal};

/// Ends a process: its pid, `Err` with why when the signal was refused.
pub type Signal<'a> = &'a dyn Fn(i64) -> std::result::Result<(), String>;

/// Asks process `pid` to end (SIGTERM); one already gone counts as ended.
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
        let status = std::process::Command::new("taskkill").args(["/PID", &pid.to_string()]).status();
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

/// Opening, stopping and starting agents is a person's act; an agent's process is refused.
fn person_only(app: &mut App) -> Result<()> {
    app.read(|_, ctx| match ctx.is_human() {
        true => Ok(()),
        false => Err(Error::refused("only a person stops or starts agents from the app")),
    })
}

/// The session `spec` names, when there is something to stop: a process running it, or a record still open.
pub fn stop_target(app: &mut App, spec: &str, probe: &Probe) -> Result<Resume> {
    person_only(app)?;
    let x = app.read(|r, ctx| resume::find(r, ctx.now, spec, probe))?;
    if x.running.is_none() && x.ended_at.is_some() {
        return Err(Error::refused(format!("{} has ended already: nothing to stop", named(&x))));
    }
    Ok(x)
}

/// Stops session `x` as `stop_target` read it: signals its process, then records it stopped by the owner, which ends
/// its live runs and keeps a restore from reopening it. Refused, with nothing done, when its process changed since.
pub fn stop_session(app: &mut App, source: Source, x: &Resume, probe: &Probe, signal: Signal) -> Result<Stopped> {
    let now = app.read(|r, ctx| resume::find(r, ctx.now, &x.session_id, probe))?;
    if now.running != x.running {
        return Err(Error::refused(format!("{} changed while you confirmed: look again, then stop it", named(x))));
    }
    if let Some(pid) = x.running {
        signal(pid).map_err(|why| Error::refused(format!("loom couldn't stop {} (process {pid}): {why}", named(x))))?;
    }
    let id = x.session_id.clone();
    let runs = app.write(source, |tx, ctx| {
        let live = RunQuery { session_id: Some(id.clone()), states: ops::live_states(), ..Default::default() };
        let runs: Vec<String> = tx.runs(&live)?.into_iter().map(|r| r.id).collect();
        ops::session::end(tx, ctx, &id, resume::STOPPED_BY_OWNER, None)?;
        Ok(runs)
    })?;
    Ok(Stopped { id, name: named(x), process: x.running, runs, told_session: false })
}

/// Stops helper run `id`: its own process when it has one apart from its session's, else its session is told to
/// stop it. Either way the run is recorded as killed by the owner.
pub fn stop_run(app: &mut App, source: Source, id: &str, probe: &Probe, signal: Signal) -> Result<Stopped> {
    person_only(app)?;
    let (run, own) = app.read(|r, _| {
        let run = need_run(r, id)?;
        Ok((run.clone(), ops::run::agent_process(r, &run)?))
    })?;
    if !(run.exec_state.is_live() || run.exec_state == ExecState::Queued) {
        return Err(Error::refused(format!("run {id} is {} already: nothing to stop", run.exec_state)));
    }
    let host = match run.session_id.as_deref() {
        Some(s) => app.read(|r, ctx| resume::find(r, ctx.now, s, probe).map(|x| x.running).or(Ok(None)))?,
        None => None,
    };
    let own = own.map(i64::from).filter(|pid| Some(*pid) != host);
    if let Some(pid) = own {
        signal(pid).map_err(|why| Error::refused(format!("loom couldn't stop run {id} (process {pid}): {why}")))?;
    }
    let told = own.is_none() && run.session_id.is_some();
    let what = run.work_id.as_deref().map(|w| format!(" on {w}")).unwrap_or_default();
    app.write(source, |tx, ctx| {
        ops::run::stop(tx, ctx, id, RunOutcome::Killed, Some("stopped by the owner"))?;
        if let (true, Some(session)) = (told, run.session_id.as_deref()) {
            let text = format!(
                "The owner stopped your helper run {id}{what} from the app: stop that helper now and don't start it \
                 again unless the owner asks."
            );
            ops::msg::send(tx, ctx, session, &text)?;
        }
        Ok(())
    })?;
    let name = run.agent_id.clone().unwrap_or_else(|| format!("run {id}"));
    Ok(Stopped { id: id.to_string(), name, process: own, runs: vec![id.to_string()], told_session: told })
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

/// The shell line that starts a builder on item `id`: a new Claude Code session whose prompt starts `Work: <id>`.
pub fn builder_line(id: &str, title: &str) -> String {
    let prompt =
        format!("Work: {id} ({title}). Build it end to end: read `loom work show {id}` and `loom brief` first.");
    let prompt: String = prompt.chars().filter(|c| !c.is_control()).collect();
    format!("claude {}", ops::home::shell_quote(&prompt))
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
    let command = builder_line(&work.id, &work.title);
    let opened = terminal::open(t, &dir, &command);
    let not_opened = match opened {
        Ok(Ok(())) => None,
        Ok(Err(why)) => Some(why),
        Err(e) => Some(e.message),
    };
    let paste = not_opened.as_ref().map(|_| format!("cd {} && {command}", ops::home::shell_quote(&dir)));
    Ok(Started { id: work.id, dir, command, opened: not_opened.is_none(), not_opened, paste })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_builder_line_quotes_the_title_and_starts_with_the_work_line() {
        let line = builder_line("ITEM-4", "Fix the user's cart; it's empty");
        assert!(line.starts_with("claude 'Work: ITEM-4 (Fix the user'\\''s cart; it'\\''s empty)."), "{line}");
        assert!(!line.chars().any(char::is_control));
        assert!(!builder_line("ITEM-4", "two\nlines").chars().any(char::is_control));
    }

    #[test]
    fn stopping_no_process_is_refused_and_a_gone_one_counts_as_stopped() {
        assert!(terminate(0).is_err() && terminate(1).is_err() && terminate(-5).is_err());
        // A pid far above any in use answers ESRCH: already gone.
        #[cfg(unix)]
        assert_eq!(terminate(i32::MAX as i64), Ok(()));
    }
}
