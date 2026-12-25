//! What resuming a session takes (runtime, account folder, folder, id) and which sessions a restore reopens.
//! Missing facts come from the conversation file: `~/<account>/projects/*/<id>.jsonl` for Claude Code,
//! `~/<account>/sessions/YYYY/MM/DD/rollout-*-<id>.jsonl` for Codex.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::model::*;
use crate::domain::runtime::{self, Runtime};
use crate::error::{Error, Result};
use crate::store::{EventQuery, Reader, RunQuery, Tx};

use super::Ctx;

/// Shorter-lived sessions were opened and left (a `/resume` picker, a quick look): never restored.
pub const MIN_LIFE: Duration = Duration::from_secs(5 * 60);
/// A session seen this recently with no process on record may still be running: never reopened on a guess.
pub const QUIET_FOR: Duration = Duration::from_secs(10 * 60);
/// How far back the app's session list reaches.
pub const LIST_FOR: Duration = Duration::from_secs(7 * 86_400);
/// How far back `session resume` looks up a name or id.
const FIND_FOR: Duration = Duration::from_secs(60 * 86_400);
/// End reasons a person chose (`/exit`, `/clear`, logout, `/resume`); any other end means it was cut off.
const LEFT_ON_PURPOSE: &[&str] =
    &["prompt_input_exit", "clear", "logout", "resume", "bypass_permissions_disabled", STOPPED_BY_OWNER];
/// The end reason the owner's stop records; a later end from the stopped process keeps it.
pub const STOPPED_BY_OWNER: &str = "stopped";
/// A tab loom opened this recently may still be starting: it is not opened again.
const OPENING_FOR: Duration = Duration::from_secs(120);
/// Process records read per session: a resumed session has one per process it ran in.
const PROCESS_RECORDS: usize = 10;

/// What resuming a session takes, from loom's record and the conversation file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Resume {
    pub session_id: String,
    pub name: Option<String>,
    /// `claude` or `codex`.
    pub runtime: String,
    /// The account folder under the home folder (`.claude-work`, `.codex`); `None` when nothing says.
    pub account: Option<String>,
    /// The conversation file the account was read from, when loom had none on record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_from: Option<String>,
    pub cwd: Option<String>,
    /// The conversation's file, when found.
    pub transcript: Option<String>,
    pub started_at: Ts,
    pub last_seen_at: Ts,
    pub ended_at: Option<Ts>,
    pub end_reason: Option<String>,
    /// The process id it runs in now, on this machine.
    pub running: Option<i64>,
    /// The program that started a Codex conversation when not the CLI (`Codex Desktop`, `codex_exec`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opened_by: Option<String>,
    /// When loom last opened a tab for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reopened_at: Option<Ts>,
    /// The owner put it to rest.
    #[serde(default)]
    pub resting: bool,
    /// A process was recorded for it.
    #[serde(skip)]
    pub has_process: bool,
    /// Whether `session restore` reopens it.
    pub restore: bool,
    /// Why it is, or is not, reopened by a restore.
    pub why: String,
    /// The shell line that continues the conversation; `None` when it can't be resumed (`missing` says why).
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missing: Option<String>,
}

/// The machine facts a resume reads.
pub struct Probe<'a> {
    /// The folder holding the account folders.
    pub home: &'a Path,
    /// A process recorded before boot is gone, whatever holds its pid now.
    pub booted_at: Option<Ts>,
    /// Whether a pid runs a program.
    pub runs: &'a dyn Fn(i64, &str) -> bool,
    /// Session id to pid from Claude Code's own registry ([`live_registry`]).
    pub live: &'a BTreeMap<String, i64>,
}

/// Session id to pid from each account's `sessions/<pid>.json`, for pids still running `claude`.
pub fn live_registry(home: &Path, runs: &dyn Fn(i64, &str) -> bool) -> BTreeMap<String, i64> {
    let mut live = BTreeMap::new();
    for acct in account_dirs(home, ".claude") {
        let Ok(entries) = std::fs::read_dir(acct.join("sessions")) else { continue };
        for e in entries.filter_map(|e| e.ok()) {
            let path = e.path();
            if path.extension().is_none_or(|x| x != "json") {
                continue;
            }
            let Some(v) =
                std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
            else {
                continue;
            };
            if let (Some(pid), Some(id)) = (v["pid"].as_i64(), v["sessionId"].as_str())
                && runs(pid, runtime::CLAUDE_CODE.process)
            {
                live.insert(id.to_string(), pid);
            }
        }
    }
    live
}

/// Session id to when Claude Code registered it (`startedAt`), from each account's `sessions/<pid>.json`: soon after
/// its process started. Only the file of the process `live` names for the session counts: a file a process left
/// behind before the session moved on keeps its old start.
pub fn registry_starts(home: &Path, live: &BTreeMap<String, i64>) -> BTreeMap<String, Ts> {
    let mut starts = BTreeMap::new();
    for acct in account_dirs(home, ".claude") {
        let Ok(entries) = std::fs::read_dir(acct.join("sessions")) else { continue };
        for e in entries.filter_map(|e| e.ok()) {
            let path = e.path();
            if path.extension().is_none_or(|x| x != "json") {
                continue;
            }
            let Some(v) =
                std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
            else {
                continue;
            };
            if let (Some(at), Some(id), Some(pid)) =
                (v["startedAt"].as_i64(), v["sessionId"].as_str(), v["pid"].as_i64())
                && live.get(id) == Some(&pid)
            {
                starts.insert(id.to_string(), Ts::from_unix_ms(at));
            }
        }
    }
    starts
}

/// When process `pid` of session `id` started, as its newest process record says; `None` for a record written
/// before loom kept starts.
pub fn recorded_start(r: &dyn Reader, id: &str, pid: i64) -> Result<Option<Ts>> {
    Ok(processes(r, id)?
        .iter()
        .find(|e| e.data["pid"].as_i64() == Some(pid))
        .and_then(|e| e.data["started_at"].as_i64())
        .map(Ts::from_unix_ms))
}

/// What any launcher (a terminal tab, a session host) needs to continue a conversation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ResumeSpec {
    /// `claude` or `codex`.
    pub agent: String,
    pub account_dir: PathBuf,
    pub cwd: PathBuf,
    pub session_id: String,
    pub name: Option<String>,
}

impl Resume {
    /// The launch facts, when it can be resumed; an unknown account is the runtime's default folder.
    pub fn spec(&self, home: &Path) -> Option<ResumeSpec> {
        let cwd = self.cwd.as_deref().filter(|_| self.missing.is_none())?;
        let rt = Runtime::by_process(&self.runtime)?;
        let acct = self.account.as_deref().unwrap_or(rt.home_dir());
        Some(ResumeSpec {
            agent: self.runtime.clone(),
            account_dir: if acct.starts_with('/') { PathBuf::from(acct) } else { home.join(acct) },
            cwd: PathBuf::from(cwd),
            session_id: self.session_id.clone(),
            name: self.name.clone(),
        })
    }
}

/// The shell line that continues conversation `id`, every word quoted. The account variable is set only for a
/// non-default folder: Claude Code moves its settings file when `CLAUDE_CONFIG_DIR` is set at all.
pub fn command(rt: Runtime, account: Option<&str>, cwd: Option<&str>, id: &str) -> String {
    let dir = account.filter(|a| *a != rt.home_dir()).map(|a| match a.starts_with('/') {
        true => super::home::shell_quote(a),
        false => format!("~/{}", super::home::shell_quote(a)),
    });
    super::reach::resume_line(cwd, dir.as_deref().map(|d| (rt.config_dir_var, d)), rt.resume_command(""), id)
}

/// The runtime the SessionStart hook recorded.
fn recorded_runtime(events: &[Event]) -> Option<Runtime> {
    events.iter().find_map(|e| {
        e.data["runtime"]
            .as_str()
            .and_then(Runtime::by_process)
            .or_else(|| e.data["comm"].as_str().and_then(Runtime::by_process))
    })
}

/// A recorded process, started since boot, that still runs its program. The host name is not compared: it
/// changes with the network, and loom's record is this Mac's own.
fn live_process(events: &[Event], probe: &Probe) -> Option<i64> {
    events.iter().find_map(|e| {
        let (pid, comm) = (e.data["pid"].as_i64()?, e.data["comm"].as_str()?);
        let since_boot = probe.booted_at.is_none_or(|b| e.ts >= b);
        (since_boot && (probe.runs)(pid, comm)).then_some(pid)
    })
}

/// Every process session `id` is known to run in: its process records and Claude Code's registry. A session loom
/// has no record of is an error, never an empty list.
pub fn session_pids(r: &dyn Reader, id: &str, probe: &Probe) -> Result<Vec<i64>> {
    r.session(id)?.ok_or_else(|| Error::not_found("session", id))?;
    let mut pids: Vec<i64> = processes(r, id)?.iter().filter_map(|e| e.data["pid"].as_i64()).collect();
    pids.extend(probe.live.get(id));
    pids.sort_unstable();
    pids.dedup();
    Ok(pids)
}

/// The session's latest process records, newest first.
fn processes(r: &dyn Reader, id: &str) -> Result<Vec<Event>> {
    r.events(&EventQuery {
        session_id: Some(id.to_string()),
        kinds: vec![ty::SESSION_PROCESS.into()],
        newest_first: true,
        limit: Some(PROCESS_RECORDS),
        ..Default::default()
    })
}

/// Account folders under `home` whose name starts with `prefix` (`.claude`, `.codex`).
fn account_dirs(home: &Path, prefix: &str) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(home) else { return Vec::new() };
    let mut dirs: Vec<PathBuf> = entries
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().starts_with(prefix))
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    dirs
}

/// The newest Claude transcript of `id` in any account folder: `~/.claude*/projects/*/<id>.jsonl`.
fn claude_transcript(home: &Path, id: &str) -> Option<PathBuf> {
    let file = format!("{id}.jsonl");
    let found = account_dirs(home, ".claude").into_iter().filter_map(|acct| {
        let projects = std::fs::read_dir(acct.join("projects")).ok()?;
        projects.filter_map(|p| p.ok()).map(|p| p.path().join(&file)).find(|f| f.is_file())
    });
    found.max_by_key(|f| std::fs::metadata(f).and_then(|m| m.modified()).ok())
}

/// A Codex rollout of `id`: the day folders around `around` (they use local dates), then the archive.
fn codex_rollout(home: &Path, id: &str, around: Ts) -> Option<PathBuf> {
    let suffix = format!("-{id}.jsonl");
    let day = Duration::from_secs(86_400);
    let days: Vec<String> =
        [around.minus(day), around, around.plus(day)].iter().map(|t| t.to_string()[..10].replace('-', "/")).collect();
    let in_dir = |dir: PathBuf| -> Option<PathBuf> {
        std::fs::read_dir(dir)
            .ok()?
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .find(|p| p.file_name().is_some_and(|n| n.to_string_lossy().ends_with(&suffix)))
    };
    account_dirs(home, ".codex").into_iter().find_map(|acct| {
        days.iter()
            .find_map(|d| in_dir(acct.join("sessions").join(d)))
            .or_else(|| in_dir(acct.join("archived_sessions")))
    })
}

/// The rollout's `originator` when it is the Codex app or `codex exec`, not the CLI.
fn codex_originator(path: &Path) -> Option<String> {
    use std::io::BufRead;
    let file = std::fs::File::open(path).ok()?;
    let first = std::io::BufReader::new(file).lines().next()?.ok()?;
    let v: serde_json::Value = serde_json::from_str(&first).ok()?;
    let who = v.pointer("/payload/originator")?.as_str()?;
    (who.contains("Desktop") || who.contains("exec")).then(|| who.to_string())
}

/// The folder a conversation ran in: the first `cwd` in its file.
fn transcript_cwd(path: &Path) -> Option<String> {
    use std::io::BufRead;
    let file = std::fs::File::open(path).ok()?;
    std::io::BufReader::new(file).lines().take(200).map_while(|l| l.ok()).find_map(|line| {
        let v: serde_json::Value = serde_json::from_str(&line).ok()?;
        v.get("cwd")
            .or_else(|| v.pointer("/payload/cwd"))
            .and_then(|c| c.as_str())
            .filter(|c| !c.is_empty())
            .map(str::to_string)
    })
}

/// The account folder a conversation file lives in.
fn account_of(path: &Path, home: &Path) -> Option<String> {
    let rest = path.strip_prefix(home).ok()?;
    rest.components().next().map(|c| c.as_os_str().to_string_lossy().into_owned()).filter(|a| a.starts_with('.'))
}

/// Looks for the conversation file when the record lacks something; a Codex rollout is always read, since it
/// says whether the Codex app owns the conversation.
fn conversation_file(s: &Session, rt: Option<Runtime>, home: &Path) -> Option<PathBuf> {
    let complete = s.account.is_some() && s.cwd.is_some() && rt.is_some_and(|r| r != runtime::CODEX);
    if complete {
        return None;
    }
    match rt {
        Some(r) if r == runtime::CODEX => codex_rollout(home, &s.id, s.started_at),
        Some(_) => claude_transcript(home, &s.id),
        None => claude_transcript(home, &s.id).or_else(|| codex_rollout(home, &s.id, s.started_at)),
    }
}

/// The runtime that wrote a conversation file: Codex keeps rollouts under `sessions/`.
fn file_runtime(path: &Path) -> Runtime {
    // By folder name, not by "/sessions/" in the text: Windows paths use backslashes.
    match path.parent().is_some_and(|p| p.components().any(|c| c.as_os_str() == "sessions")) {
        true => runtime::CODEX,
        false => runtime::CLAUDE_CODE,
    }
}

/// Whether `id` has a conversation id's form: 8-4-4-4-12 hex digits, as Claude Code and Codex both use.
fn valid_id(id: &str) -> bool {
    let parts: Vec<&str> = id.split('-').collect();
    parts.iter().map(|p| p.len()).eq([8, 4, 4, 4, 12]) && parts.iter().all(|p| p.chars().all(|c| c.is_ascii_hexdigit()))
}

/// Whether `s` holds a character a terminal acts on (a control character).
fn has_control(s: &str) -> bool {
    s.chars().any(char::is_control)
}

/// When loom last opened a tab for session `id`.
fn last_reopen(r: &dyn Reader, id: &str) -> Result<Option<Ts>> {
    let q = EventQuery {
        kinds: vec![ty::SESSION_REOPENED.to_string(), ty::SESSION_OPEN_FAILED.to_string()],
        session_id: Some(id.to_string()),
        newest_first: true,
        limit: Some(5),
        ..Default::default()
    };
    let last = r.events(&q)?.into_iter().find(|e| e.kind == ty::SESSION_OPEN_FAILED || e.data["by"] == "loom");
    Ok(last.filter(|e| e.kind == ty::SESSION_REOPENED).map(|e| e.ts))
}

/// What resuming `s` takes; [`list`] fills the restore fields.
pub fn of(r: &dyn Reader, s: &Session, probe: &Probe) -> Result<Resume> {
    let procs = processes(r, &s.id)?;
    let main = r.runs(&RunQuery {
        session_id: Some(s.id.clone()),
        kind: Some(RunKind::Session),
        newest_first: true,
        limit: Some(1),
        ..Default::default()
    })?;
    let recorded = main.first().and_then(|run| run.transcript_path.clone()).map(PathBuf::from).filter(|p| p.is_file());
    let rt = recorded_runtime(&procs)
        .or_else(|| s.account.as_deref().and_then(|a| a.starts_with(".codex").then_some(runtime::CODEX)));
    let found = recorded.or_else(|| conversation_file(s, rt, probe.home));
    let known = rt.or_else(|| found.as_ref().map(|p| file_runtime(p)));
    let rt = known.unwrap_or(runtime::CLAUDE_CODE);
    let opened_by = found.as_deref().filter(|_| rt == runtime::CODEX).and_then(codex_originator);
    let from_file = found.as_deref().filter(|_| s.account.is_none()).and_then(|p| account_of(p, probe.home));
    let account_from = from_file.as_ref().and(found.as_ref()).map(|p| p.display().to_string());
    let account = s.account.clone().or(from_file);
    let cwd = s.cwd.clone().filter(|c| !c.is_empty()).or_else(|| found.as_deref().and_then(transcript_cwd));
    let missing = match (&cwd, &account) {
        _ if known.is_none() => Some("its conversation file was not found and no runtime was recorded".to_string()),
        _ if !valid_id(&s.id) => Some("its id is not a conversation id".to_string()),
        (None, _) => Some("loom has no folder for it and its conversation file was not found".to_string()),
        (Some(c), _) if has_control(c) || !c.starts_with('/') => Some("its folder is not a plain absolute path".into()),
        (_, Some(a)) if has_control(a) => Some("its account folder has control characters".to_string()),
        (Some(_), Some(a)) if !a.starts_with('/') && !probe.home.join(a).is_dir() => {
            Some(format!("its account folder ~/{a} is not on this machine"))
        }
        _ => None,
    };
    let command = missing.is_none().then(|| command(rt, account.as_deref(), cwd.as_deref(), &s.id));
    Ok(Resume {
        session_id: s.id.clone(),
        name: s.name.clone(),
        runtime: rt.process.to_string(),
        account,
        cwd,
        transcript: found.map(|p| p.display().to_string()),
        started_at: s.started_at,
        last_seen_at: s.last_seen_at,
        ended_at: s.ended_at,
        end_reason: s.end_reason.clone(),
        // Claude Code's registry names the process it runs in now; an older record's pid may have been reused.
        running: probe.live.get(&s.id).copied().or_else(|| live_process(&procs, probe)),
        opened_by,
        reopened_at: last_reopen(r, &s.id)?,
        resting: s.rest_since.is_some(),
        has_process: procs.iter().any(|e| e.data["pid"].is_i64()),
        account_from,
        restore: false,
        why: String::new(),
        command,
        missing,
    })
}

/// `Ok(why)` when a restore reopens `x`, `Err(why)` when not. Reopened: not running, not left on purpose, not
/// owned by the Codex app, lived at least `MIN_LIFE`, and resumable.
pub fn restore_reason(x: &Resume, now: Ts) -> std::result::Result<String, String> {
    if let Some(pid) = x.running {
        return Err(format!("running now (process {pid})"));
    }
    if let Some(at) = x.reopened_at.filter(|at| now.secs_since(*at) < OPENING_FOR.as_secs() as i64) {
        return Err(format!("opening now: loom opened a tab for it at {at}"));
    }
    if x.resting {
        return Err("put to rest by the owner".into());
    }
    if !x.has_process && now.secs_since(x.last_seen_at) < QUIET_FOR.as_secs() as i64 {
        return Err("seen in the last minutes with no process on record: it may still be running".into());
    }
    if let Some(reason) = x.end_reason.as_deref().filter(|r| LEFT_ON_PURPOSE.contains(r)) {
        return Err(format!("left on purpose ({reason})"));
    }
    if let Some(app) = &x.opened_by {
        return Err(format!(
            "started by {app}, which keeps its own conversations: resume it by hand if you want it here"
        ));
    }
    if x.last_seen_at.secs_since(x.started_at) < MIN_LIFE.as_secs() as i64 {
        return Err("lived under 5 minutes".into());
    }
    if let Some(m) = &x.missing {
        return Err(format!("can't be resumed: {m}"));
    }
    if let Some(cwd) = x.cwd.as_deref().filter(|c| !Path::new(c).is_dir()) {
        return Err(format!("its folder {cwd} is gone"));
    }
    Ok(match x.end_reason.as_deref() {
        None => "never ended: the machine or its terminal went down".into(),
        Some("process gone") => "its process went away without ending it".into(),
        Some(other) => format!("ended without a person choosing to ({other})"),
    })
}

/// Sessions seen within `LIST_FOR`, newest first. Restore marks the cut-off ones last seen within `within` of the
/// latest cut-off one, so sessions that went down together come back together however long the Mac was off.
pub fn list(r: &dyn Reader, now: Ts, within: Duration, probe: &Probe) -> Result<Vec<Resume>> {
    let mut out = Vec::new();
    let mut eligible = Vec::new();
    let mut sessions = r.sessions_since(now.minus(LIST_FOR))?;
    sessions.retain(|s| !s.is_guest());
    sessions.sort_by(|a, b| b.last_seen_at.cmp(&a.last_seen_at).then(a.id.cmp(&b.id)));
    for s in &sessions {
        let mut x = of(r, s, probe)?;
        match restore_reason(&x, now) {
            Ok(why) => {
                x.why = why;
                eligible.push(out.len());
            }
            Err(why) => x.why = why,
        }
        out.push(x);
    }
    if let Some(latest) = eligible.iter().map(|i| out[*i].last_seen_at).max() {
        let from = latest.minus(within);
        for i in eligible {
            if out[i].last_seen_at >= from {
                out[i].restore = true;
            } else {
                out[i].why =
                    format!("cut off, but over {}h before the latest cut-off session", within.as_secs() / 3600);
            }
        }
    }
    Ok(out)
}

/// The sessions `session restore` reopens, most recently seen first.
pub fn restore_set(r: &dyn Reader, now: Ts, within: Duration, probe: &Probe) -> Result<Vec<Resume>> {
    Ok(list(r, now, within, probe)?.into_iter().filter(|x| x.restore).collect())
}

/// The session named by id, a name (the newest with it) or a unique id prefix of 6+ characters.
pub fn find(r: &dyn Reader, now: Ts, spec: &str, probe: &Probe) -> Result<Resume> {
    let spec = spec.trim();
    if let Some(s) = r.session(spec)? {
        return of(r, &s, probe);
    }
    let mut seen = r.sessions_since(now.minus(FIND_FOR))?;
    seen.retain(|s| !s.is_guest());
    seen.sort_by(|a, b| b.last_seen_at.cmp(&a.last_seen_at));
    let named = seen.iter().find(|s| s.name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(spec)));
    if let Some(s) = named {
        return of(r, s, probe);
    }
    let by_prefix: Vec<&Session> = seen.iter().filter(|s| spec.len() >= 6 && s.id.starts_with(spec)).collect();
    match by_prefix.as_slice() {
        [one] => of(r, one, probe),
        [] => Err(Error::not_found("session", spec)),
        _ => Err(Error::usage(format!("{spec:?} starts more than one session id; give more of it"))),
    }
}

/// The command to open, refused while the conversation runs or a tab for it is still opening: a second copy
/// would fork it.
pub fn openable(x: &Resume, now: Ts) -> Result<&str> {
    let label = x.name.as_deref().unwrap_or(&x.session_id);
    if let Some(pid) = x.running {
        return Err(Error::refused(format!(
            "{label} is running now (process {pid}); opening it again would start a second copy of its conversation. \
             `loom session resume {label} --print` shows the command"
        )));
    }
    if let Some(at) = x.reopened_at.filter(|at| now.secs_since(*at) < OPENING_FOR.as_secs() as i64) {
        return Err(Error::refused(format!("{label} is opening now: loom opened a tab for it at {at}")));
    }
    let cwd = x.cwd.as_deref().unwrap_or_default();
    match (&x.command, &x.missing) {
        (Some(_), _) if !Path::new(cwd).is_dir() => Err(Error::usage(format!("{label}'s folder {cwd} is gone"))),
        (Some(c), _) => Ok(c),
        (None, m) => Err(Error::usage(format!("{label} can't be resumed: {}", m.as_deref().unwrap_or("unknown")))),
    }
}

/// Marks a session reopened: loom wakes it only after its person's first prompt, and with `by` `loom` no second
/// tab opens for it for a while. Written before the tab opens, so the session's first start finds it.
pub fn reopened(tx: &mut dyn Tx, ctx: &Ctx, session: &str, by: &str) -> Result<()> {
    super::emit(tx, ctx, ctx.event(ty::SESSION_REOPENED).session(Some(session)).data(json!({"by": by})))?;
    Ok(())
}

/// Records that loom's tab for `session` didn't open: its opening mark and its hold end.
pub fn open_failed(tx: &mut dyn Tx, ctx: &Ctx, session: &str, why: &str) -> Result<()> {
    super::emit(tx, ctx, ctx.event(ty::SESSION_OPEN_FAILED).session(Some(session)).data(json!({"why": why})))?;
    Ok(())
}

/// Finds session `spec` and marks it opening, in one write: two callers can't both open it.
pub fn claim_one(tx: &mut dyn Tx, ctx: &Ctx, spec: &str, probe: &Probe) -> Result<Resume> {
    let x = find(&*tx, ctx.now, spec, probe)?;
    openable(&x, ctx.now)?;
    reopened(tx, ctx, &x.session_id, "loom")?;
    Ok(x)
}

/// The restore set (only `ids` when given), each marked opening, in one write: two restores can't both open it.
pub fn claim_restore(
    tx: &mut dyn Tx,
    ctx: &Ctx,
    within: Duration,
    ids: Option<&[String]>,
    probe: &Probe,
) -> Result<Vec<Resume>> {
    let mut set = restore_set(&*tx, ctx.now, within, probe)?;
    if let Some(ids) = ids {
        set.retain(|x| ids.contains(&x.session_id));
    }
    for x in &set {
        reopened(tx, ctx, &x.session_id, "loom")?;
    }
    Ok(set)
}

/// Records the account found on disk for sessions recorded without one.
pub fn backfill(tx: &mut dyn Tx, found: &[Resume]) -> Result<usize> {
    let mut n = 0;
    for x in found {
        let Some(acct) = x.account.as_deref() else { continue };
        if tx.session(&x.session_id)?.is_some_and(|s| s.account.is_none()) {
            tx.set_session_account(&x.session_id, acct)?;
            n += 1;
        }
    }
    Ok(n)
}

/// Whether `session` was reopened and its person has not prompted it since. Until then loom never wakes it:
/// what queued while it was closed waits for the person.
pub fn awaits_person(r: &dyn Reader, session: &str) -> Result<bool> {
    let q = EventQuery {
        kinds: vec![
            ty::SESSION_REOPENED.to_string(),
            ty::SESSION_PROMPTED.to_string(),
            ty::SESSION_OPEN_FAILED.to_string(),
        ],
        session_id: Some(session.to_string()),
        newest_first: true,
        limit: Some(1),
        ..Default::default()
    };
    Ok(r.events(&q)?.pop().is_some_and(|e| e.kind == ty::SESSION_REOPENED))
}

/// Records the person's first prompt to a resumed session; false when it wasn't waiting for one.
pub fn prompted(tx: &mut dyn Tx, ctx: &Ctx, session: &str) -> Result<bool> {
    if !awaits_person(&*tx, session)? {
        return Ok(false);
    }
    super::emit(tx, ctx, ctx.event(ty::SESSION_PROMPTED).session(Some(session)))?;
    Ok(true)
}
