//! Sessions loom can't reach: the wake module (the plugin's hooks module, which polls `loom inbox`) went
//! silent or never ran, or the session's last turn ended on a usage limit or an API error. Home and Now show each
//! with its cause and the exact fix; `sweep` tells the supervisor and the owner once per episode.

use serde::{Deserialize, Serialize};

use super::claim::CLAIM_TTL;
use super::msg::{self, Kind, Member};
use super::{Ctx, emit};
use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::model::*;
use crate::domain::runtime::{self, Runtime};
use crate::error::Result;
use crate::store::{EventQuery, Reader, RunQuery, Tx};

const WAKE: &str = "wake.";
/// An outage the owner was told about: `<since>`, kept until the session has been reachable and error-free for
/// `delivery.unreachable_after`, so failed automatic retries don't start a new one.
const EPISODE: &str = "reach.episode.";
/// When the session began doing well again during an episode: the first success after its last error, kept so
/// later successes don't push it on; dropped when it errs again.
const RECOVERED: &str = "reach.recovered.";
/// Resume prompts after an API error that may fail in a row before the owner must look: loom's backoff clears a
/// passing overload, and only a person can find out why retries keep failing (the account, its sign-in).
const RETRY_BUDGET: usize = 3;
/// How long loom's resumes may take to clear an API error, failing or not: the budget's backoff (1, 2 and 4 minutes)
/// and slack. A resume that never lands (a dialog took the prompt, the session never looked idle) records no
/// failure, so only the clock hands that session to the owner.
const RESUME_WITHIN_SECS: i64 = 10 * 60;
/// The heartbeat is written at most this often, though the module polls every few seconds.
const BEAT_EVERY_SECS: i64 = 30;

/// Records that the session's wake module is polling.
pub fn heartbeat(tx: &mut dyn Tx, session: &str, now: Ts) -> Result<()> {
    if last_beat(&*tx, session)?.is_some_and(|t| now.secs_since(t) < BEAT_EVERY_SECS) {
        return Ok(());
    }
    tx.set_meta(&format!("{WAKE}{session}"), &now.to_string())
}

fn episode(r: &dyn Reader, session: &str) -> Result<Option<Ts>> {
    Ok(r.meta(&format!("{EPISODE}{session}"))?.and_then(|v| v.parse().ok()))
}

/// The session's main run: its latest session-kind run.
fn main_run(r: &dyn Reader, session: &str) -> Result<Option<Run>> {
    let q = RunQuery {
        session_id: Some(session.to_string()),
        kind: Some(RunKind::Session),
        newest_first: true,
        limit: Some(1),
        ..Default::default()
    };
    Ok(r.runs(&q)?.pop())
}

/// The newest error of the session's main run (a subagent's error is not the session's outage).
fn last_error(r: &dyn Reader, main: &Run) -> Result<Option<Event>> {
    let q = EventQuery {
        run_id: Some(main.id.clone()),
        kinds: vec![ty::RUN_ERROR.into()],
        newest_first: true,
        limit: Some(1),
        ..Default::default()
    };
    Ok(r.events(&q)?.pop())
}

/// When the main loop first did well after `err`: its first tool call (an event of the main run itself; a
/// subagent's calls are its own run's), or the end of a turn that ended normally (the Stop hook sets it idle; a
/// StopFailure doesn't).
fn first_success_after(r: &dyn Reader, session: &str, main: &Run, err: Option<&Event>) -> Result<Option<Ts>> {
    let q = EventQuery {
        run_id: Some(main.id.clone()),
        kinds: vec![ty::TOOL_BASH.into(), ty::FILE_CHANGED.into()],
        after_seq: err.map(|e| e.seq),
        limit: Some(1),
        ..Default::default()
    };
    let tool = r.events(&q)?.first().map(|e| e.ts);
    let idle = super::room::presence(r, session)?.filter(|(state, _)| state == "idle").map(|(_, t)| t);
    let idle = idle.filter(|t| err.is_none_or(|e| *t > e.ts));
    Ok(tool.into_iter().chain(idle).min())
}

/// The main loop's errors since it last did well (the error that stalled it and the resumes that failed after it),
/// counting at most `RETRY_BUDGET + 1`, and when the first of those came.
fn failing_streak(r: &dyn Reader, session: &str, main: &Run) -> Result<(usize, Option<Ts>)> {
    let q = EventQuery {
        run_id: Some(main.id.clone()),
        kinds: vec![ty::RUN_ERROR.into()],
        newest_first: true,
        limit: Some(RETRY_BUDGET + 1),
        ..Default::default()
    };
    let errors = r.events(&q)?;
    let mut streak = 0;
    for (newer, older) in errors.iter().zip(errors.iter().skip(1).map(Some).chain([None])) {
        streak += 1;
        let Some(older) = older else { break };
        if first_success_after(r, session, main, Some(older))?.is_some_and(|t| t < newer.ts) {
            break;
        }
    }
    Ok((streak, errors.get(streak.saturating_sub(1)).map(|e| e.ts)))
}

pub fn last_beat(r: &dyn Reader, session: &str) -> Result<Option<Ts>> {
    Ok(r.meta(&format!("{WAKE}{session}"))?.and_then(|v| v.parse().ok()))
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Unreachable {
    pub session_id: String,
    pub name: String,
    /// `usage_limit`, `api_error`, `no_wake_module`, `wake_module_stopped` or `silent`.
    pub cause: String,
    pub since: Ts,
    /// The cause in words.
    pub why: String,
    /// What to do, in words, with the exact command when a person must act.
    pub fix: String,
    /// Who clears it: loom on its own, or the owner. Only the owner's fixes are told to the owner.
    #[serde(default)]
    pub fixed_by: FixedBy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<Ts>,
}

/// Who clears an unreachable session.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FixedBy {
    /// loom resumes it while its wake module beats: after a usage limit, once the limit resets; after an API error,
    /// with backoff, until `RETRY_BUDGET` resumes have failed in a row or `RESUME_WITHIN_SECS` have passed.
    Loom,
    /// A person must act: type in its terminal, update the plugin, restart it, or find out why loom's resumes after
    /// an API error keep failing (only a person can check the account).
    #[default]
    Owner,
}

/// The command that reopens the session under its recorded runtime (default Claude Code) and account.
pub(crate) fn resume_command(r: &dyn Reader, s: &Session) -> Result<String> {
    let q = EventQuery {
        session_id: Some(s.id.clone()),
        kinds: vec![ty::SESSION_PROCESS.into()],
        newest_first: true,
        limit: Some(1),
        ..Default::default()
    };
    let runtime = r
        .events(&q)?
        .pop()
        .and_then(|e| e.data["comm"].as_str().and_then(Runtime::by_process))
        .unwrap_or(runtime::CLAUDE_CODE);
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_default();
    Ok(super::resume::command(runtime, s.account.as_deref(), s.cwd.as_deref(), &s.id, &home))
}

/// The command that reopens a session in a terminal, safe to paste into a POSIX shell: the folder, the account
/// folder and the session id are each one quoted word, whatever they hold (a cwd with `$( )`, a space or
/// a `'` ran or broke the pasted command). `resume` is the runtime's command without the id (`claude --resume `);
/// `config_dir` is the runtime's config variable and the folder word it is set to for that command.
pub fn resume_line(cwd: Option<&str>, config_dir: Option<(&str, &str)>, resume: String, sid: &str) -> String {
    let q = super::home::shell_quote;
    let mut out = String::new();
    if let Some(cwd) = cwd {
        out.push_str(&format!("cd {} && ", q(cwd)));
    }
    if let Some((var, dir)) = config_dir {
        out.push_str(&format!("{var}={dir} "));
    }
    out.push_str(resume.trim_end());
    out.push(' ');
    out.push_str(&q(sid));
    out
}

/// A folder as one shell word: under the home folder `~/` and the rest quoted (so the shell still expands `~`),
/// else the whole path quoted.
pub fn home_word(path: &std::path::Path, home: Option<&std::path::Path>) -> String {
    match home.and_then(|h| path.strip_prefix(h).ok()) {
        Some(rest) if !rest.as_os_str().is_empty() => format!("~/{}", super::home::shell_quote(&rest.display().to_string())),
        _ => super::home::shell_quote(&path.display().to_string()),
    }
}

#[cfg(test)]
mod resume_tests {
    use super::*;

    /// A folder or account name with `$( )`, a space or a `'` stays one inert word.
    #[test]
    fn the_resume_command_quotes_every_word() {
        let cwd = "/w/it's a $(touch pwned) dir";
        let home = std::path::Path::new("/Users/me");
        let account = home.join(".claude it's $(id)");
        let word = home_word(&account, Some(home));
        let line = resume_line(Some(cwd), Some(("CLAUDE_CONFIG_DIR", &word)), "claude --resume ".into(), "s-1");
        assert_eq!(
            line,
            "cd '/w/it'\\''s a $(touch pwned) dir' && CLAUDE_CONFIG_DIR=~/'.claude it'\\''s $(id)' claude --resume s-1"
        );
        let odd = resume_line(None, None, "claude --resume ".into(), "x; rm -rf ~");
        assert_eq!(odd, "claude --resume 'x; rm -rf ~'");
        assert_eq!(home_word(std::path::Path::new("/opt/a b/.claude"), Some(home)), "'/opt/a b/.claude'");
        assert_eq!(home_word(&home.join(".claude-work"), Some(home)), "~/.claude-work");
        // Each pasted line parses back into the same words (`sh -n` would run nothing).
        let out = std::process::Command::new("sh").args(["-c", &format!("set -- {}; printf '%s\\n' \"$2\"", line.replace(" && ", " "))]).output();
        if let Ok(o) = out {
            assert_eq!(String::from_utf8_lossy(&o.stdout).trim(), cwd, "the cwd is one word, nothing ran");
        }
    }
}

/// When the used-up usage window resets, from the latest samples.
fn resets_at(r: &dyn Reader, now: Ts) -> Result<Option<Ts>> {
    let mut samples: Vec<UsageSample> =
        ["five_hour", "seven_day"].iter().filter_map(|w| r.latest_usage(w).ok().flatten()).collect();
    samples.retain(|s| s.resets_at.is_some_and(|t| t > now));
    samples.sort_by(|a, b| b.pct.total_cmp(&a.pct));
    Ok(samples.first().and_then(|s| s.resets_at))
}

/// The session's main run and the error that stalled it, when that is how its last turn ended.
fn stalled(r: &dyn Reader, s: &Session) -> Result<Option<(Run, Event, String)>> {
    let q = RunQuery {
        session_id: Some(s.id.clone()),
        kind: Some(RunKind::Session),
        newest_first: true,
        limit: Some(1),
        ..Default::default()
    };
    let Some(main) = r.runs(&q)?.pop() else { return Ok(None) };
    if main.exec_state != ExecState::Stalled {
        return Ok(None);
    }
    let q = EventQuery {
        run_id: Some(main.id.clone()),
        kinds: vec![ty::RUN_ERROR.into()],
        newest_first: true,
        limit: Some(1),
        ..Default::default()
    };
    Ok(r.events(&q)?.pop().map(|e| {
        let kind = e.data.get("kind").and_then(|k| k.as_str()).unwrap_or("api_error").to_string();
        (main, e, kind)
    }))
}

/// Live sessions loom can't reach now, oldest first. Resting sessions are left out (that is on purpose), and so
/// are sessions silent past the claim TTL (gone).
pub fn unreachable(r: &dyn Reader, ctx: &Ctx) -> Result<Vec<Unreachable>> {
    let after = super::settings::duration(r, ctx.cfg, "delivery.unreachable_after")?.as_secs() as i64;
    let mut out = Vec::new();
    for s in r.live_sessions()?.into_iter().filter(|s| !s.is_guest()) {
        let quiet = ctx.now.secs_since(s.last_seen_at);
        if s.rest_since.is_some() || quiet >= CLAIM_TTL.as_secs() as i64 {
            continue;
        }
        let name = msg::handle(r, &Member::main(&s.id))?;
        let beat = last_beat(r, &s.id)?;
        let module = beat.is_some_and(|t| ctx.now.secs_since(t) < after);
        let row = |cause: &str, since: Ts, why: String, (fixed_by, fix): (FixedBy, String), resets_at: Option<Ts>| {
            Unreachable {
                session_id: s.id.clone(),
                name: name.clone(),
                cause: cause.into(),
                since,
                why,
                fix,
                fixed_by,
                resets_at,
            }
        };
        if let Some((main, err, kind)) = stalled(r, &s)? {
            let message = err.data.get("message").and_then(|m| m.as_str()).unwrap_or("").to_string();
            let resets = if kind == "usage_limit" { resets_at(r, ctx.now)? } else { None };
            let (errors, first) = failing_streak(r, &s.id, &main)?;
            let since = first.unwrap_or(err.ts);
            let why = if kind == "usage_limit" {
                match resets {
                    Some(t) => format!("its last turn hit the usage limit, which resets at {t}"),
                    None => "its last turn hit the usage limit".to_string(),
                }
            } else if message.is_empty() {
                "its last turn ended on an API error".to_string()
            } else {
                format!("its last turn ended on an API error ({message})")
            };
            let fix = match (module, kind.as_str()) {
                (true, "usage_limit") => {
                    (FixedBy::Loom, "nothing: loom sends it a resume prompt once the limit resets".to_string())
                }
                (true, _) => {
                    let failed = errors.saturating_sub(1);
                    let waited = ctx.now.secs_since(since);
                    if failed < RETRY_BUDGET && waited < RESUME_WITHIN_SECS {
                        (
                            FixedBy::Loom,
                            "nothing yet: loom sends it resume prompts with backoff; the owner hears if they don't \
                             clear it"
                                .to_string(),
                        )
                    } else {
                        (
                            FixedBy::Owner,
                            format!(
                                "loom's resume prompts haven't cleared it ({failed} failed in {} min): check \
                                 the account (`/status` in it), then type `continue` there",
                                waited / 60
                            ),
                        )
                    }
                }
                (false, _) => (
                    FixedBy::Owner,
                    format!(
                        "type `continue` in its terminal{}; its wake module isn't running, so loom can't resume it \
                         (`loom plugin update`, then `/exit` and `{}`)",
                        if kind == "usage_limit" { " once the limit resets" } else { "" },
                        resume_command(r, &s)?
                    ),
                ),
            };
            out.push(row(&kind, since, why, fix, resets));
            continue;
        }
        match beat {
            None if ctx.now.secs_since(s.started_at) >= after => out.push(row(
                "no_wake_module",
                s.started_at,
                "it runs a loom plugin without the wake module (an old plugin), so nothing can wake it".into(),
                (
                    FixedBy::Owner,
                    format!("`loom plugin update`, then restart it: `/exit` and `{}`", resume_command(r, &s)?),
                ),
                None,
            )),
            Some(t) if !module && quiet >= after => out.push(row(
                "silent",
                t,
                format!(
                    "no sign of it since {}: the laptop slept or its terminal closed",
                    super::cards::ago(ctx.now, t)
                ),
                (FixedBy::Owner, format!("open its terminal; if it closed, `{}`", resume_command(r, &s)?)),
                None,
            )),
            Some(t) if !module => out.push(row(
                "wake_module_stopped",
                t,
                format!("its hooks run, but its wake module stopped {}", super::cards::ago(ctx.now, t)),
                (
                    FixedBy::Owner,
                    format!("run `/reload-plugins` in it, or restart it: `/exit` and `{}`", resume_command(r, &s)?),
                ),
                None,
            )),
            _ => {}
        }
    }
    for u in &mut out {
        if let Some(t) = episode(r, &u.session_id)? {
            u.since = u.since.min(t);
        }
    }
    out.sort_by(|a, b| a.since.cmp(&b.since).then(a.session_id.cmp(&b.session_id)));
    Ok(out)
}

/// Who loom can't reach and who isn't answering: Home and Now show both.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Reach {
    pub unreachable: Vec<Unreachable>,
    pub not_answering: Vec<super::room::NotAnswering>,
}

pub fn reach(r: &dyn Reader, ctx: &Ctx) -> Result<Reach> {
    let unreachable = unreachable(r, ctx)?;
    let not_answering = super::room::not_answering(r, ctx, &unreachable)?;
    Ok(Reach { unreachable, not_answering })
}

/// Whether an episode is over: the session is reachable and has been doing well, with no error of its main run,
/// for `after` seconds since it first did well after its last error. That start is stored once seen, so a busy
/// session's later successes don't keep pushing it on; an error, or being unreachable again, drops it.
fn episode_over(tx: &mut dyn Tx, sid: &str, unreachable: bool, now: Ts, after: i64) -> Result<bool> {
    let key = format!("{RECOVERED}{sid}");
    let main = main_run(&*tx, sid)?;
    if unreachable || main.is_none() {
        tx.delete_meta(&key)?;
        return Ok(!unreachable);
    }
    let main = main.expect("checked");
    let err = last_error(&*tx, &main)?;
    let stored: Option<Ts> = tx.meta(&key)?.and_then(|v| v.parse().ok());
    let began = match stored.filter(|b| err.as_ref().is_none_or(|e| *b > e.ts)) {
        Some(b) => Some(b),
        None => {
            let first = first_success_after(&*tx, sid, &main, err.as_ref())?;
            match first {
                Some(t) => tx.set_meta(&key, &t.to_string())?,
                None => tx.delete_meta(&key)?,
            }
            first
        }
    };
    let over = began.is_some_and(|b| now.secs_since(b) >= after);
    if over {
        tx.delete_meta(&key)?;
    }
    Ok(over)
}

/// What one sweep did.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Swept {
    pub chased: super::room::Chased,
    /// Sessions newly reported unreachable.
    pub reported: Vec<String>,
}

/// `loom serve`'s minute pass: chase unanswered requests, then record each session that became unreachable, and
/// tell the supervisor and the owner once about each one the owner must fix (one message to the owner, which reaches
/// the supervisor too). Nothing is told while no session's wake module is beating: the machine is waking from
/// sleep, or nobody could act on it.
pub fn sweep(tx: &mut dyn Tx, ctx: &Ctx) -> Result<Swept> {
    let chased = super::room::chase(tx, ctx)?;
    let mut reported = Vec::new();
    let after = super::settings::duration(&*tx, ctx.cfg, "delivery.unreachable_after")?.as_secs() as i64;
    let mut awake = false;
    for s in tx.live_sessions()? {
        awake |= last_beat(&*tx, &s.id)?.is_some_and(|t| ctx.now.secs_since(t) < after);
    }
    if !awake {
        return Ok(Swept { chased, reported });
    }
    let loom = Ctx { session_id: None, run_id: None, ..ctx.clone() };
    let now_out = unreachable(&*tx, ctx)?;
    for (key, _) in tx.meta_prefix(EPISODE)? {
        let Some(sid) = key.strip_prefix(EPISODE) else { continue };
        if episode_over(tx, sid, now_out.iter().any(|u| u.session_id == sid), ctx.now, after)? {
            tx.delete_meta(&key)?;
        }
    }
    for u in now_out {
        if episode(&*tx, &u.session_id)?.is_some() {
            continue;
        }
        // The owner hears only what the owner must fix. What loom resumes on its own is recorded once and opens no
        // episode, so when the owner must act after all (its wake module stopped too), the owner is still told.
        let key = format!("unreachable:{}:{}", u.session_id, u.since);
        let key = match u.fixed_by {
            FixedBy::Loom => format!("{key}:loom"),
            FixedBy::Owner => {
                tx.set_meta(&format!("{EPISODE}{}", u.session_id), &u.since.to_string())?;
                key
            }
        };
        if tx.has_dedupe(&key)? {
            continue;
        }
        let owner_notice = match u.fixed_by {
            FixedBy::Loom => None,
            FixedBy::Owner => {
                let text = format!("{} can't be reached: {}. Fix: {}", u.name, u.why, u.fix);
                let p = msg::Post { kind: Kind::Fyi, to: Some("owner".into()), text, ..Default::default() };
                Some(msg::post(tx, &loom, &p)?.id)
            }
        };
        let data = serde_json::json!({"cause": u.cause, "since": u.since.to_string(), "owner_notice": owner_notice,
                                      "fixed_by": u.fixed_by});
        emit(tx, &loom, loom.event(ty::SESSION_UNREACHABLE).subject(u.session_id.clone()).data(data).dedupe(key))?;
        reported.push(u.session_id);
    }
    Ok(Swept { chased, reported })
}
