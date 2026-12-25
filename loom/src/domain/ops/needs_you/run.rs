//! Run and Apply asks: instead of asking the owner to paste a script or edit loom's settings, an agent's task names
//! the script (`--run`) or the setting (`--apply key=value`), and the row's button does it. A script runs only as the
//! exact bytes the owner was shown: loom reads them once, checks their hash, and pipes those bytes to bash, in the
//! folder the agent asked from, with a short fixed environment. A setting is shown as `key = value (now …)`.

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
/// The PATH a script runs with: system folders only, none an agent writes to.
pub const RUN_PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin:/opt/homebrew/bin";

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
    let dir = match cwd {
        Some(c) => std::path::PathBuf::from(c),
        None => full.parent().map(std::path::Path::to_path_buf).unwrap_or_default(),
    };
    Ok(json!({"path": full.display().to_string(), "sha256": sha256(&bytes), "cwd": dir.display().to_string()}))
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
/// (`changed` when it doesn't, and then no Run button).
pub fn shown_script(run: &Value) -> Value {
    let path = run["path"].as_str().unwrap_or_default();
    let mut out = run.clone();
    match std::fs::read(path) {
        Ok(bytes) if sha256(&bytes) == run["sha256"].as_str().unwrap_or_default() => {
            out["text"] = String::from_utf8_lossy(&bytes).into_owned().into();
        }
        _ => out["changed"] = true.into(),
    }
    out
}

/// What the owner's one Run press runs: the exact bytes, where, as whom, and loom's words for his system check.
#[derive(Clone, Debug)]
pub struct RunPlan {
    pub id: String,
    pub words: String,
    pub path: String,
    pub sha256: String,
    pub cwd: String,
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
    if !std::path::Path::new(&cwd).is_dir() {
        return Err(Error::refused(format!("{cwd}, the folder {id} was asked from, is gone")));
    }
    let words = format!(
        "Run {} ({}) in {} for {id}: {}",
        proven_words(&path),
        &asked_sha[..12.min(asked_sha.len())],
        proven_words(&cwd),
        proven_words(&super::rows::one_line(&d.what, 100)),
    );
    Ok(RunPlan { id: d.id, words, path, sha256: asked_sha, cwd, actor: d.asked_by, session: d.asked_by_session })
}

/// The script's bytes, read once: refused unless they hash to what the owner confirmed. These bytes, never the
/// path, are what runs.
pub fn pinned_bytes(plan: &RunPlan) -> Result<Vec<u8>> {
    let bytes = read_capped(std::path::Path::new(&plan.path))?;
    if sha256(&bytes) != plan.sha256 {
        return Err(Error::refused(format!(
            "{} changed since {} asked to run it: nothing ran; ask again with its new contents",
            plan.path, plan.id
        )));
    }
    Ok(bytes)
}

/// Runs the script's pinned bytes: piped to `bash -s` in the asked folder with a short fixed environment, stopped
/// (with everything it started) after `timeout`. `loom` inside acts as the asking agent, never as the owner.
/// The answer its end gives the ask, and the last lines of what it printed.
pub fn execute(plan: &RunPlan, bytes: Vec<u8>, timeout: std::time::Duration) -> (String, String) {
    use std::io::{Read, Write};
    use std::process::{Command, Stdio};
    let mut cmd = Command::new("/bin/bash");
    cmd.arg("-s")
        .current_dir(&plan.cwd)
        .env_clear()
        .env("PATH", RUN_PATH)
        .env("HOME", std::env::var("HOME").unwrap_or_default())
        .env("LANG", std::env::var("LANG").unwrap_or_else(|_| "en_US.UTF-8".into()))
        .env("LOOM_ACTOR", &plan.actor)
        .stdin(Stdio::piped())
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
    let stdin = child.stdin.take();
    std::thread::spawn(move || {
        if let Some(mut stdin) = stdin {
            let _ = stdin.write_all(&bytes);
        }
    });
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
    if run_plan(&*tx, &plan.id, &plan.sha256)?.words != plan.words {
        return Err(Error::refused(format!("{} changed while confirming: nothing ran", plan.id)));
    }
    if started_at(&*tx, &plan.id)?.is_some() {
        return Err(Error::refused(format!("{} already ran from Needs you", plan.id)));
    }
    let ev = ctx.event(RUN_STARTED).decision(&plan.id);
    emit(tx, ctx, ev.data(json!({"path": plan.path, "sha256": plan.sha256, "cwd": plan.cwd, "as": plan.actor})))?;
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
