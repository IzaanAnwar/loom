//! Sessions loom can't reach (CER-311): the wake module (the plugin's hooks module, which polls `loom inbox`) went
//! silent or never ran, or the session's last turn ended on a usage limit or an API error. Home and Now show each
//! with its cause and the exact fix; `sweep` tells the supervisor and the owner once per episode.

use serde::{Deserialize, Serialize};

use super::claim::CLAIM_TTL;
use super::msg::{self, Kind, Member};
use super::{Ctx, emit};
use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::model::*;
use crate::error::Result;
use crate::store::{EventQuery, Reader, RunQuery, Tx};

const WAKE: &str = "wake.";
/// An outage the owner was told about: `<since>`, kept until the session has been reachable and error-free for
/// `delivery.unreachable_after`, so failed automatic retries don't start a new one (CER-311 review).
const EPISODE: &str = "reach.episode.";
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

/// When the session last did well after `since`: a turn that ended normally (the Stop hook sets it idle; a
/// StopFailure doesn't) or a tool call of its main loop.
fn succeeded_after(r: &dyn Reader, session: &str, since: Option<Ts>) -> Result<Option<Ts>> {
    let idle = super::room::presence(r, session)?.filter(|(state, _)| state == "idle").map(|(_, t)| t);
    let q = EventQuery {
        session_id: Some(session.to_string()),
        kinds: vec![ty::TOOL_BASH.into(), ty::FILE_CHANGED.into()],
        newest_first: true,
        limit: 1.into(),
        ..Default::default()
    };
    let main = |e: &Event| e.data.get("from_agent").is_none() && e.data.get("agent_id").is_none();
    let tool = r.events(&q)?.into_iter().find(main).map(|e| e.ts);
    Ok(idle.into_iter().chain(tool).filter(|t| since.is_none_or(|s| *t > s)).max())
}

/// The newest run error of the session, any run.
fn last_error(r: &dyn Reader, session: &str) -> Result<Option<Ts>> {
    let q = EventQuery {
        session_id: Some(session.to_string()),
        kinds: vec![ty::RUN_ERROR.into()],
        newest_first: true,
        limit: Some(1),
        ..Default::default()
    };
    Ok(r.events(&q)?.pop().map(|e| e.ts))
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
    /// What to do, with the exact command; "nothing" when loom resumes it on its own.
    pub fix: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<Ts>,
}

fn resume_command(s: &Session) -> String {
    match &s.cwd {
        Some(cwd) => format!("cd {cwd} && claude --resume {}", s.id),
        None => format!("claude --resume {}", s.id),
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

/// The error that stalled the session's main run, when that is how its last turn ended.
fn stalled(r: &dyn Reader, s: &Session) -> Result<Option<(Event, String)>> {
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
        (e, kind)
    }))
}

/// Live sessions loom can't reach now, oldest first. Resting sessions are left out (that is on purpose), and so
/// are sessions silent past the claim TTL (gone).
pub fn unreachable(r: &dyn Reader, ctx: &Ctx) -> Result<Vec<Unreachable>> {
    let after = super::settings::duration(r, ctx.cfg, "delivery.unreachable_after")?.as_secs() as i64;
    let mut out = Vec::new();
    for s in r.live_sessions()? {
        let quiet = ctx.now.secs_since(s.last_seen_at);
        if s.rest_since.is_some() || quiet >= CLAIM_TTL.as_secs() as i64 {
            continue;
        }
        let name = msg::handle(r, &Member::main(&s.id))?;
        let beat = last_beat(r, &s.id)?;
        let module = beat.is_some_and(|t| ctx.now.secs_since(t) < after);
        let row = |cause: &str, since: Ts, why: String, fix: String, resets_at: Option<Ts>| Unreachable {
            session_id: s.id.clone(),
            name: name.clone(),
            cause: cause.into(),
            since,
            why,
            fix,
            resets_at,
        };
        if let Some((err, kind)) = stalled(r, &s)? {
            let message = err.data.get("message").and_then(|m| m.as_str()).unwrap_or("").to_string();
            let resets = if kind == "usage_limit" { resets_at(r, ctx.now)? } else { None };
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
                (true, "usage_limit") => "nothing: loom sends it a resume prompt once the limit resets".to_string(),
                (true, _) => "nothing: loom sends it resume prompts with backoff; if they keep failing, check the \
                              account (`/status` in it), then type `continue` there"
                    .to_string(),
                (false, _) => format!(
                    "type `continue` in its terminal{}; its wake module isn't running, so loom can't resume it \
                     (`loom plugin update`, then `/exit` and `{}`)",
                    if kind == "usage_limit" { " once the limit resets" } else { "" },
                    resume_command(&s)
                ),
            };
            out.push(row(&kind, err.ts, why, fix, resets));
            continue;
        }
        match beat {
            None if ctx.now.secs_since(s.started_at) >= after => out.push(row(
                "no_wake_module",
                s.started_at,
                "it runs a loom plugin without the wake module (an old plugin), so nothing can wake it".into(),
                format!("`loom plugin update`, then restart it: `/exit` and `{}`", resume_command(&s)),
                None,
            )),
            Some(t) if !module && quiet >= after => out.push(row(
                "silent",
                t,
                format!(
                    "no sign of it since {}: the laptop slept or its terminal closed",
                    super::cards::ago(ctx.now, t)
                ),
                format!("open its terminal; if it closed, `{}`", resume_command(&s)),
                None,
            )),
            Some(t) if !module => out.push(row(
                "wake_module_stopped",
                t,
                format!("its hooks run, but its wake module stopped {}", super::cards::ago(ctx.now, t)),
                format!("run `/reload-plugins` in it, or restart it: `/exit` and `{}`", resume_command(&s)),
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

/// What one sweep did.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Swept {
    pub chased: super::room::Chased,
    /// Sessions newly reported unreachable.
    pub reported: Vec<String>,
}

/// `loom serve`'s minute pass: chase unanswered requests, then tell the supervisor and the owner once about each
/// session that became unreachable (one message to the owner, which reaches the supervisor too). Nothing is told
/// while no session's wake module is beating: the machine is waking from sleep, or nobody could act on it.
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
        // Recovered only when it has done well since its last error, for `unreachable_after` since then: a sweep
        // while a resume prompt's turn is still running (or about to fail again) keeps the episode.
        let calm = succeeded_after(&*tx, sid, last_error(&*tx, sid)?)?.is_some_and(|t| ctx.now.secs_since(t) >= after);
        if !now_out.iter().any(|u| u.session_id == sid) && calm {
            tx.delete_meta(&key)?;
        }
    }
    for u in now_out {
        if episode(&*tx, &u.session_id)?.is_some() {
            continue;
        }
        tx.set_meta(&format!("{EPISODE}{}", u.session_id), &u.since.to_string())?;
        let key = format!("unreachable:{}:{}", u.session_id, u.since);
        if tx.has_dedupe(&key)? {
            continue;
        }
        let text = format!("{} can't be reached: {}. Fix: {}", u.name, u.why, u.fix);
        let p = msg::Post { kind: Kind::Fyi, to: Some("owner".into()), text, ..Default::default() };
        msg::post(tx, &loom, &p)?;
        let data = serde_json::json!({"cause": u.cause, "since": u.since.to_string()});
        emit(tx, &loom, loom.event(ty::SESSION_UNREACHABLE).subject(u.session_id.clone()).data(data).dedupe(key))?;
        reported.push(u.session_id);
    }
    Ok(Swept { chased, reported })
}
