//! Run and Apply asks: instead of asking the owner to paste a script or edit loom's settings, an agent's task names
//! the script (`--run`) or the setting (`--apply key=value`), and the row's button does it. A script runs only as the
//! exact bytes the owner was shown: loom reads them once, checks their hash, and hands those bytes to bash as its
//! command (stdin closed, so nothing in the script can read the rest of it), in the folder the agent asked from,
//! with a short fixed environment. A setting is shown as `key = value (now …)`.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::Digest;

use super::proven_words;
use crate::clock::Ts;
use crate::config::Config;
use crate::domain::event::ty;
use crate::domain::model::{Decision, DecisionKind, DecisionState};
use crate::domain::ops::{Ctx, decide, emit};
use crate::error::{Error, Result};
use crate::owner::Act;
use crate::store::{EventQuery, Reader, Tx};

/// The operation a Run ask's button calls (`{id, sha256}`).
pub const RUN_OP: &str = "needs_you.run";
/// The operation an Apply ask's button calls (`{id}`).
pub const APPLY_OP: &str = "needs_you.apply";
/// The owner started a Run ask's script from Needs you (`{path, sha256, cwd}`).
pub const RUN_STARTED: &str = "needs_you.run_started";
/// The most of a script the row shows and runs.
pub const SCRIPT_MAX: usize = 64 * 1024;
/// How long a script may run before loom stops it.
pub const RUN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(600);
/// The system part of the PATH a script runs with. Homebrew's folder is kept so `gh`, `jq` and the like resolve, but
/// it is writable by the owner's user, so anything running as him can change what those names run.
pub const RUN_PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin:/opt/homebrew/bin";

/// The PATH a script runs with: `RUN_PATH`, then the folder loom itself is installed in, so `loom` works. That folder
/// comes last, so nothing planted in it can stand in for a system program the script names.
pub fn run_path() -> String {
    match loom_dir() {
        Some(dir) => format!("{RUN_PATH}:{}", dir.display()),
        None => RUN_PATH.to_string(),
    }
}

/// The folder of the `loom` the app or the shell finds: on PATH, else the usual `~/.local/bin`.
fn loom_dir() -> Option<std::path::PathBuf> {
    let home = std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".local/bin"));
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).chain(home).find(|dir| dir.join("loom").is_file())
}

/// A script named by `decide ask --run`, asked from `cwd`: its full path, the hash of what it holds now, and the
/// folder it runs in.
pub fn script(path: &str, cwd: Option<&str>) -> Result<Value> {
    let home = std::env::var("HOME").unwrap_or_default();
    let full = match path.strip_prefix("~/") {
        Some(rest) => std::path::Path::new(&home).join(rest),
        None => std::path::PathBuf::from(path),
    };
    if !full.is_absolute() || !full.is_file() {
        return Err(Error::usage(format!("--run names no script at a full path: {path}")));
    }
    let full = full.canonicalize().map_err(|e| Error::usage(format!("--run {path}: {e}")))?;
    let bytes = read_capped(&full)?;
    checked_text(&bytes).map_err(|why| Error::usage(format!("--run {path}: {why}")))?;
    let dir = match cwd {
        Some(c) => std::path::PathBuf::from(c),
        None => full.parent().map(std::path::Path::to_path_buf).unwrap_or_default(),
    };
    // The folder as the system resolves it now, pinned: a link swapped in later can't send the script elsewhere.
    let dir = dir.canonicalize().map_err(|e| Error::usage(format!("--run from {}: {e}", dir.display())))?;
    let mut run =
        json!({"path": full.display().to_string(), "sha256": sha256(&bytes), "cwd": dir.display().to_string()});
    if let Some(id) = folder_id(&dir) {
        run["cwd_id"] = id.into();
    }
    Ok(run)
}

/// The folder's device and inode, so a folder replaced at the same path is caught.
fn folder_id(dir: &std::path::Path) -> Option<String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(dir).ok().map(|m| format!("{}:{}", m.dev(), m.ino()))
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        None
    }
}

/// A script's bytes as text loom may show and run: UTF-8 with no NUL and nothing invisible but tabs and line ends,
/// so what the owner reads is what bash runs; nothing that looks for its own file, which has none under `bash -c`;
/// and a shebang, if any, naming bash or sh.
pub fn checked_text(bytes: &[u8]) -> std::result::Result<&str, String> {
    if bytes.contains(&0) {
        return Err("it holds a NUL byte".into());
    }
    let text = std::str::from_utf8(bytes).map_err(|_| "it isn't UTF-8 text".to_string())?;
    for (n, line) in text.lines().enumerate() {
        if let Some(c) = line.chars().find(|c| *c != '\t' && crate::domain::ops::proven::invisible(*c)) {
            return Err(format!("line {} holds an invisible character (U+{:04X})", n + 1, c as u32));
        }
    }
    if let Some(line) = text.lines().find(|l| names_itself(l)) {
        return Err(format!(
            "it finds its own file (`{}`), and there is none when loom runs it: use full paths instead",
            line.trim()
        ));
    }
    Shell::of(text)?;
    Ok(text)
}

/// A line that takes the script's own path: `BASH_SOURCE`, `${0…}`, or `$0` handed to dirname, basename, readlink or
/// realpath. `$0` elsewhere (awk's `{print $0}`, a price like `$0.50`) is left alone.
fn names_itself(line: &str) -> bool {
    let path_tools = ["dirname", "basename", "readlink", "realpath"];
    line.contains("BASH_SOURCE")
        || line.contains("${0")
        || (line.contains("$0") && path_tools.iter().any(|t| line.contains(t)))
}

/// The shell a script runs under, from its shebang: bash when it names none, with the shebang's options kept.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shell {
    pub program: &'static str,
    pub flags: Option<String>,
}

impl Shell {
    /// Options a shebang may pass: errexit, nounset, xtrace, verbose.
    const FLAGS: &'static str = "euxv";

    pub fn of(text: &str) -> std::result::Result<Shell, String> {
        let Some(line) = text.lines().next().and_then(|l| l.strip_prefix("#!")) else {
            return Ok(Shell { program: "/bin/bash", flags: None });
        };
        let mut words = line.split_whitespace();
        let mut name = words.next().unwrap_or_default();
        if name.ends_with("/env") {
            name = words.next().unwrap_or_default();
        }
        let program = match name.rsplit('/').next().unwrap_or_default() {
            "bash" => "/bin/bash",
            "sh" => "/bin/sh",
            _ => return Err(format!("its shebang runs {}, not bash or sh", line.trim())),
        };
        let flags: Vec<&str> = words.collect();
        let ok = |f: &&str| f.len() > 1 && f.starts_with('-') && f[1..].chars().all(|c| Self::FLAGS.contains(c));
        match flags.as_slice() {
            [] => Ok(Shell { program, flags: None }),
            [f] if ok(f) => Ok(Shell { program, flags: Some(f.to_string()) }),
            _ => Err(format!("its shebang passes {}: put `set` lines in the script instead", flags.join(" "))),
        }
    }
}

fn read_capped(path: &std::path::Path) -> Result<Vec<u8>> {
    let bytes = std::fs::read(path).map_err(|e| Error::usage(format!("{}: {e}", path.display())))?;
    if bytes.len() > SCRIPT_MAX {
        return Err(Error::usage(format!(
            "{} is over {} KB: name a shorter script",
            path.display(),
            SCRIPT_MAX / 1024
        )));
    }
    Ok(bytes)
}

pub fn sha256(bytes: &[u8]) -> String {
    sha2::Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// What open decision `id` asks to run or apply (`run` or `apply` in its asked data), when it asks either.
pub fn asked(r: &dyn Reader, id: &str) -> Result<(Option<Value>, Option<Value>)> {
    let q = EventQuery {
        decision_id: Some(id.to_string()),
        kinds: vec![ty::DECISION_ASKED.into()],
        limit: Some(1),
        ..Default::default()
    };
    let e = r.events(&q)?.into_iter().next();
    let get = |k: &str| e.as_ref().and_then(|e| e.data.get(k)).filter(|v| v.is_object()).cloned();
    Ok((get("run"), get("apply")))
}

/// The script as its row shows it: path, hash, folder, and its text while the file still holds the asked bytes
/// (`changed` when it doesn't, and then no Run button). Any invisible character is written out, never drawn.
pub fn shown_script(run: &Value) -> Value {
    let path = run["path"].as_str().unwrap_or_default();
    let mut out = run.clone();
    match std::fs::read(path) {
        Ok(bytes) if sha256(&bytes) == run["sha256"].as_str().unwrap_or_default() => {
            out["text"] = shown_text(&String::from_utf8_lossy(&bytes)).into();
        }
        _ => out["changed"] = true.into(),
    }
    out
}

/// Script text as the card shows it: line ends and tabs kept, every other invisible character written as `\u{..}`.
fn shown_text(text: &str) -> String {
    text.split_inclusive('\n')
        .map(|line| {
            let (body, end) = line.strip_suffix('\n').map_or((line, ""), |b| (b, "\n"));
            let shown: Vec<String> = body.split('\t').map(crate::domain::ops::proven::shown).collect();
            format!("{}{end}", shown.join("\t"))
        })
        .collect()
}

/// What the owner's one Run press runs: the exact bytes, where, as whom, and loom's words for his system check.
#[derive(Clone, Debug)]
pub struct RunPlan {
    pub id: String,
    pub words: String,
    pub path: String,
    pub sha256: String,
    pub cwd: String,
    /// The folder's device and inode when it was asked, where the system has them.
    pub cwd_id: Option<String>,
    /// The asking agent: `loom` inside the script acts as it, never as the owner.
    pub actor: String,
    pub session: Option<String>,
}

fn open_ask(r: &dyn Reader, id: &str) -> Result<Decision> {
    let d = r.decision(id)?.ok_or_else(|| Error::not_found("decision", id))?;
    if d.state != DecisionState::Open {
        return Err(Error::refused(format!("{id} is already {}", d.state)));
    }
    if let Some(why) = super::held(r, id)? {
        return Err(Error::refused(format!("{id} is on hold: {why}")));
    }
    Ok(d)
}

/// The Run ask `id` as the row showed it (`sha256`): refused unless it is open, not held, asks a run, and its
/// folder is still there.
pub fn run_plan(r: &dyn Reader, id: &str, sha: &str) -> Result<RunPlan> {
    let d = open_ask(r, id)?;
    let (Some(run), _) = asked(r, id)? else {
        return Err(Error::refused(format!("{id} asks no script to run")));
    };
    let text = |k: &str| run[k].as_str().unwrap_or_default().to_string();
    let (path, asked_sha, cwd) = (text("path"), text("sha256"), text("cwd"));
    if asked_sha != sha {
        return Err(Error::refused(format!("{id} isn't the script Needs you showed: look at it again")));
    }
    let cwd_id = run["cwd_id"].as_str().map(str::to_string);
    folder_unchanged(id, &cwd, cwd_id.as_deref())?;
    let words = format!(
        "Run {} ({}) in {} for {id}: {}",
        proven_words(&path),
        &asked_sha[..12.min(asked_sha.len())],
        proven_words(&cwd),
        proven_words(&super::rows::one_line(&d.what, 100)),
    );
    Ok(RunPlan {
        id: d.id,
        words,
        path,
        sha256: asked_sha,
        cwd,
        cwd_id,
        actor: d.asked_by,
        session: d.asked_by_session,
    })
}

/// Refused unless the asked folder is still there, at the same real path, and (where known) the same folder.
fn folder_unchanged(id: &str, cwd: &str, cwd_id: Option<&str>) -> Result<()> {
    let gone = || Error::refused(format!("{cwd}, the folder {id} was asked from, is gone"));
    let real = std::path::Path::new(cwd).canonicalize().map_err(|_| gone())?;
    if !real.is_dir() {
        return Err(gone());
    }
    if real != std::path::Path::new(cwd) || cwd_id.is_some_and(|want| folder_id(&real).as_deref() != Some(want)) {
        return Err(Error::refused(format!(
            "{cwd}, the folder {id} was asked from, is now another folder: nothing ran; ask again"
        )));
    }
    Ok(())
}

/// The script's text, read once: refused unless it hashes to what the owner confirmed and is text loom runs. This
/// text, never the path, is what runs.
pub fn pinned_text(plan: &RunPlan) -> Result<String> {
    let bytes = read_capped(std::path::Path::new(&plan.path))?;
    if sha256(&bytes) != plan.sha256 {
        return Err(Error::refused(format!(
            "{} changed since {} asked to run it: nothing ran; ask again with its new contents",
            plan.path, plan.id
        )));
    }
    folder_unchanged(&plan.id, &plan.cwd, plan.cwd_id.as_deref())?;
    match checked_text(&bytes) {
        Ok(text) => Ok(text.to_string()),
        Err(why) => Err(Error::refused(format!("{} can't run from Needs you: {why}", plan.path))),
    }
}

/// Runs the script's pinned text as the shell's command (`bash -c`), with stdin closed so no command in it can read
/// the rest of the script, in the asked folder with a short fixed environment, stopped (with everything it started)
/// after `timeout`. `loom` inside acts as the asking agent, never as the owner.
/// The answer its end gives the ask, and the last lines of what it printed.
pub fn execute(plan: &RunPlan, text: String, timeout: std::time::Duration) -> (String, String) {
    use std::io::Read;
    use std::process::{Command, Stdio};
    let shell = match Shell::of(&text) {
        Ok(shell) => shell,
        Err(why) => return ("Failed (not run)".into(), why),
    };
    let mut cmd = Command::new(shell.program);
    cmd.args(shell.flags.as_deref())
        .arg("-c")
        .arg(text)
        .arg("loom-run")
        .current_dir(&plan.cwd)
        .env_clear()
        .env("PATH", run_path())
        .env("HOME", std::env::var("HOME").unwrap_or_default())
        .env("LANG", std::env::var("LANG").unwrap_or_else(|_| "en_US.UTF-8".into()))
        .env("LOOM_ACTOR", &plan.actor)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(session) = &plan.session {
        cmd.env("LOOM_SESSION", session);
    }
    crate::sys::own_group(&mut cmd);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return ("Failed (could not start bash)".into(), e.to_string()),
    };
    fn drain(pipe: Option<impl Read + Send + 'static>) -> std::thread::JoinHandle<Vec<u8>> {
        std::thread::spawn(move || {
            let mut out = Vec::new();
            if let Some(mut p) = pipe {
                let _ = p.read_to_end(&mut out);
            }
            out
        })
    }
    let (out, err) = (drain(child.stdout.take()), drain(child.stderr.take()));
    let deadline = std::time::Instant::now() + timeout;
    let (code, timed_out) = loop {
        match child.try_wait() {
            Ok(Some(status)) => break (status.code(), false),
            Ok(None) if std::time::Instant::now() >= deadline => {
                crate::sys::stop_group(child.id(), crate::sys::KILL);
                let _ = child.wait();
                break (None, true);
            }
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(100)),
            Err(_) => break (None, false),
        }
    };
    // Anything it left running still holds the pipes: stop the group so the reads end.
    crate::sys::stop_group(child.id(), crate::sys::KILL);
    let mut text = String::from_utf8_lossy(&out.join().unwrap_or_default()).into_owned();
    text.push_str(&String::from_utf8_lossy(&err.join().unwrap_or_default()));
    run_answer(code, timed_out, timeout, &crate::domain::mask::mask_command(&text))
}

/// The answer a script's end gives its ask, and the last lines of its output kept with it.
pub fn run_answer(code: Option<i32>, timed_out: bool, timeout: std::time::Duration, output: &str) -> (String, String) {
    let tail: Vec<&str> = output.lines().filter(|l| !l.trim().is_empty()).rev().take(TAIL_LINES).collect();
    let tail = tail.into_iter().rev().collect::<Vec<_>>().join("\n");
    let answer = match (code, timed_out) {
        (_, true) => format!("Failed (stopped after {}s)", timeout.as_secs()),
        (Some(0), _) => "Ran".to_string(),
        (Some(n), _) => format!("Failed (exit {n})"),
        (None, _) => "Failed (killed)".to_string(),
    };
    (answer, tail)
}

/// How many of a script's last lines its row keeps.
const TAIL_LINES: usize = 8;

/// What an Apply ask sets, and loom's words for it.
#[derive(Clone, Debug, PartialEq)]
pub struct ApplyPlan {
    pub key: String,
    pub value: String,
    pub current: String,
    /// "Apply key = value (now current) for D-n", escaped.
    pub words: String,
    /// The owner's system check it takes: a critical key's own act, or `OwnerSetting` for an owner-only key.
    pub act: Act,
}

/// Settings only the owner changes, with no system check of their own: an Apply of one still takes Touch ID.
const OWNER_ONLY: [&str; 3] = ["principles.", "self.", "team."];

pub fn apply_plan(r: &dyn Reader, cfg: &Config, id: &str) -> Result<ApplyPlan> {
    let d = open_ask(r, id)?;
    let (_, Some(apply)) = asked(r, id)? else {
        return Err(Error::refused(format!("{id} asks no setting to apply")));
    };
    let text = |k: &str| apply[k].as_str().unwrap_or_default().to_string();
    let (key, value) = (text("key"), text("value"));
    let current = crate::domain::ops::settings::get(r, cfg, &key)?;
    let words = format!(
        "Apply {} = {} (now {}) for {}",
        proven_words(&key),
        proven_words(&value),
        proven_words(&current),
        d.id
    );
    Ok(ApplyPlan { act: apply_act(&key), key, value, current, words })
}

/// The system check applying `key` takes: a critical key's own act, `OwnerSetting` for an owner-only key, else none
/// (the app asks the owner in a sheet naming the key, its value now and the new one).
pub fn apply_act(key: &str) -> Act {
    match Act::of_key(key) {
        a if a.critical() => a,
        _ if OWNER_ONLY.iter().any(|p| key.starts_with(p)) => Act::OwnerSetting,
        a => a,
    }
}

/// `--run` and `--apply` make a chore's button: only a task carries them, never both.
pub fn check_kind(kind: DecisionKind, run: bool, apply: bool) -> Result<()> {
    if run && apply {
        return Err(Error::usage("an ask runs a script or applies a setting, not both: ask twice"));
    }
    if (run || apply) && kind != DecisionKind::Task {
        return Err(Error::usage("--run and --apply make a task's button: ask with --kind task"));
    }
    Ok(())
}

/// A Run ask's script ended (`{answer, tail}`).
pub const RUN_ENDED: &str = "needs_you.run_ended";

/// Records that the owner started `plan` from Needs you, rechecked in the write: still open, not held, and the
/// same script. From here its row shows no Run button, across restarts too.
pub fn started(tx: &mut dyn Tx, ctx: &Ctx, plan: &RunPlan) -> Result<()> {
    started_by(tx, ctx, plan, std::process::id())
}

/// `started`, naming the process `pid` that runs the script.
pub fn started_by(tx: &mut dyn Tx, ctx: &Ctx, plan: &RunPlan, pid: u32) -> Result<()> {
    if run_plan(&*tx, &plan.id, &plan.sha256)?.words != plan.words {
        return Err(Error::refused(format!("{} changed while confirming: nothing ran", plan.id)));
    }
    if started_at(&*tx, &plan.id)?.is_some() {
        return Err(Error::refused(format!("{} already ran from Needs you", plan.id)));
    }
    let ev = ctx.event(RUN_STARTED).decision(&plan.id);
    let data = json!({"path": plan.path, "sha256": plan.sha256, "cwd": plan.cwd, "as": plan.actor, "pid": pid});
    emit(tx, ctx, ev.data(data))?;
    Ok(())
}

/// When the owner started ask `id`'s script from Needs you, if he did.
pub fn started_at(r: &dyn Reader, id: &str) -> Result<Option<Ts>> {
    let q = EventQuery {
        decision_id: Some(id.to_string()),
        kinds: vec![RUN_STARTED.into()],
        limit: Some(1),
        ..Default::default()
    };
    Ok(r.events(&q)?.into_iter().next().map(|e| e.ts))
}

/// A script's end answers its ask ("Ran" or "Failed (exit N)"), its last lines kept with the answer and on the
/// record for the Needs you page.
pub fn ended(tx: &mut dyn Tx, ctx: &Ctx, id: &str, answer: &str, tail: &str) -> Result<()> {
    emit(tx, ctx, ctx.event(RUN_ENDED).decision(id).data(json!({"answer": answer, "tail": tail})))?;
    if tx.decision(id)?.is_some_and(|d| d.state == DecisionState::Open) {
        let how = decide::How { context: Some(format!("the script's last lines:\n{tail}")), ..Default::default() };
        decide::answer_with(tx, ctx, id, answer, &how)??;
    }
    Ok(())
}

/// What a run's ask is answered when loom stopped before the script ended (the app quit while it ran).
pub const INTERRUPTED: &str = "Interrupted";

/// Answers every run that started but never ended, other than the `running` ones this process still watches and
/// those another live loom process started within a run's longest time: the app that started them quit. Their asks
/// read "Interrupted", so the owner knows to check what it did.
pub fn interrupted(tx: &mut dyn Tx, ctx: &Ctx, running: &[String]) -> Result<Vec<String>> {
    let q = EventQuery { kinds: vec![RUN_STARTED.into()], newest_first: true, limit: Some(50), ..Default::default() };
    let mut out = Vec::new();
    for e in tx.events(&q)? {
        let Some(id) = e.decision_id.clone() else { continue };
        if running.contains(&id) || out.contains(&id) {
            continue;
        }
        let pid = e.data.get("pid").and_then(Value::as_u64).and_then(|p| u32::try_from(p).ok());
        let recent = ctx.now.secs_since(e.ts) <= RUN_TIMEOUT.as_secs() as i64 + 300;
        if pid.is_some_and(|p| p != std::process::id() && crate::sys::alive(p)) && recent {
            continue;
        }
        let q = EventQuery {
            decision_id: Some(id.clone()),
            kinds: vec![RUN_ENDED.into()],
            limit: Some(1),
            ..Default::default()
        };
        if !tx.events(&q)?.is_empty() {
            continue;
        }
        let tail = "Loom quit before the script ended, so it may have done only part of its work";
        ended(tx, ctx, &id, INTERRUPTED, tail)?;
        out.push(id);
    }
    Ok(out)
}

/// A script run from Needs you that ended lately: its ask, the answer it gave and its last lines.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RunEnded {
    pub id: String,
    pub what: String,
    pub answer: String,
    pub tail: String,
    pub at: Ts,
}

/// Scripts run from Needs you that ended within the last day, newest first.
pub fn recent(r: &dyn Reader, now: Ts) -> Result<Vec<RunEnded>> {
    let q = EventQuery { kinds: vec![RUN_ENDED.into()], newest_first: true, limit: Some(10), ..Default::default() };
    let mut out = Vec::new();
    for e in r.events(&q)? {
        if now.secs_since(e.ts) > 24 * 3600 {
            continue;
        }
        let Some(id) = e.decision_id.clone() else { continue };
        let what = r.decision(&id)?.map(|d| super::rows::one_line(&d.what, 100)).unwrap_or_default();
        let text = |k: &str| e.data.get(k).and_then(|v| v.as_str()).unwrap_or_default().to_string();
        out.push(RunEnded { id, what, answer: text("answer"), tail: text("tail"), at: e.ts });
    }
    Ok(out)
}
