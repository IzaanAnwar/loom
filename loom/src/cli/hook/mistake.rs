//! The mistakes hooks record on their own (`[mistakes] auto`): a loom guard's block, a permission or hook denial, and
//! the same tool failing three times in a row. Each record is what the hook saw: the call, its error, where it ran,
//! what the session had loaded and how big its context was, and a pointer into the transcript. Fail-open: a record
//! that can't be written is dropped, never the call's own handling.

use std::process::{Command, Stdio};

use super::{Input, system};
use crate::cli::app::App;
use crate::cli::transcript;
use crate::domain::event::ty;
use crate::domain::model::*;
use crate::domain::ops::{self, Ctx, mistake};
use crate::error::Result;
use crate::store::{EventQuery, Tx};

pub const LOOM_GUARD: &str = "loom_guard";
pub const PERMISSION_DENIED: &str = "permission_denied";
pub const REPEATED_FAILURE: &str = "repeated_failure";
const FAILS: &str = "mistake.fails.";
const REPEATS: u32 = 3;

pub use crate::domain::ops::mistake::is_outage;

/// A PostToolUseFailure that was a denial rather than the tool failing: by a hook, by the user, or by permissions.
pub fn denial(error: &str) -> Option<&'static str> {
    let e = error.to_ascii_lowercase();
    if e.contains("hook") && ["block", "denied", "deny"].iter().any(|w| e.contains(w)) {
        Some("hook_denied")
    } else if e.contains("doesn't want to proceed") || e.contains("tool use was rejected") {
        Some("user_denied")
    } else if e.contains("permission to use") && e.contains("denied") {
        Some(PERMISSION_DENIED)
    } else {
        None
    }
}

fn member_key(input: &Input) -> Option<String> {
    let sid = input.session_id.as_deref()?;
    Some(match &input.agent_id {
        Some(a) => format!("{FAILS}{sid}/{a}"),
        None => format!("{FAILS}{sid}"),
    })
}

/// Counts this member's failures of one tool in a row; true on the third. A success clears the count.
pub fn count_failure(tx: &mut dyn Tx, input: &Input, failed: bool) -> Result<bool> {
    let Some(key) = member_key(input) else { return Ok(false) };
    let prev = tx.meta(&key)?.unwrap_or_default();
    if !failed {
        if !prev.is_empty() {
            tx.set_meta(&key, "")?;
        }
        return Ok(false);
    }
    let tool = input.tool_name.as_deref().unwrap_or("");
    let n = match prev.split_once('\t') {
        Some((t, n)) if t == tool => n.parse::<u32>().unwrap_or(0) + 1,
        _ => 1,
    };
    tx.set_meta(&key, &format!("{tool}\t{n}"))?;
    Ok(n == REPEATS)
}

fn git(cwd: &str, args: &[&str]) -> Option<String> {
    let out =
        Command::new("git").arg("-C").arg(cwd).args(args).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !s.is_empty()).then_some(s)
}

/// The instruction files and skills this member's session had loaded, from the hooks' own events.
fn loaded(tx: &dyn Tx, ctx: &Ctx, sid: &str) -> Result<Vec<String>> {
    let since = tx.session(sid)?.map(|s| s.started_at);
    let q = EventQuery {
        kinds: vec![ty::INSTRUCTIONS_LOADED.into(), ty::INSTRUCTIONS_READ.into(), ty::SKILL_INVOKED.into()],
        since,
        ..Default::default()
    };
    let mut out: Vec<String> = Vec::new();
    for e in tx.events(&q)? {
        let mine = e.run_id.is_some() && e.run_id == ctx.run_id;
        if e.session_id.as_deref() != Some(sid) || !(mine || e.kind == ty::INSTRUCTIONS_LOADED) {
            continue;
        }
        let Some(subject) = e.subject else { continue };
        let item =
            if e.kind == ty::SKILL_INVOKED { format!("skill:{subject}") } else { format!("instructions:{subject}") };
        if !out.contains(&item) {
            out.push(item);
        }
    }
    Ok(out)
}

/// Who stopped or failed the call a signal names: loom's guard, a third failure in a row, else the harness.
fn source_of(signal: &str) -> MistakeSource {
    match signal {
        LOOM_GUARD => MistakeSource::LoomGuard,
        REPEATED_FAILURE => MistakeSource::RepeatedFailure,
        _ => MistakeSource::Harness,
    }
}

/// Records what the hook saw of this call as an observed `tool_error`, once per tool call.
pub fn capture(app: &mut App, input: &Input, signal: &str, error: &str) {
    if !app.cfg.mistakes.auto {
        return;
    }
    let Some(sid) = input.session_id.clone() else { return };
    let transcript = match (&input.agent_id, &input.transcript_path) {
        (Some(agent), Some(t)) => {
            Some(input.agent_transcript_path.clone().unwrap_or_else(|| system::subagent_transcript(t, agent)))
        }
        (None, t) => t.clone(),
        _ => None,
    };
    let (context_tokens, _) = transcript.as_deref().map(transcript::tail_usage).unwrap_or((None, None));
    let cwd = input.cwd.clone();
    let (head, branch) = match cwd.as_deref() {
        Some(d) => (git(d, &["rev-parse", "HEAD"]), git(d, &["rev-parse", "--abbrev-ref", "HEAD"])),
        None => (None, None),
    };
    let repo = cwd.as_deref().and_then(|d| app.cfg.gh.repo_for_path(d).or_else(|| system::origin_repo(d)));
    let done = app.write(Source::Hook, |tx, ctx| {
        let mut m = mistake::draft(MistakeKind::ToolError, Provenance::Observed, ctx.now);
        m.signal = Some(signal.to_string());
        m.source = Some(source_of(signal));
        m.session_id = Some(sid.clone());
        m.run_id = ctx.run_id.clone();
        m.agent_id = input.agent_id.clone();
        m.work_id = match &ctx.run_id {
            Some(run) => tx.run(run)?.and_then(|r| r.work_id),
            None => None,
        };
        m.repo = repo.map(|r| r.rsplit('/').next().unwrap_or(&r).to_string());
        m.cwd = cwd;
        m.git_head = head;
        m.git_branch = branch;
        m.tool = input.tool_name.clone();
        m.tool_input = (!input.tool_input.is_null()).then(|| mistake::scrub_input(&input.tool_input));
        m.exit_code = error
            .strip_prefix("Exit code ")
            .and_then(|r| r.split(|c: char| !c.is_ascii_digit()).next())
            .and_then(|n| n.parse().ok());
        m.is_error = Some(true);
        m.error_text = Some(error.to_string());
        m.loaded = loaded(&*tx, ctx, &sid)?;
        m.context_tokens = context_tokens;
        m.transcript_path = transcript;
        m.transcript_ref = input.tool_use_id.clone();
        m.detected_by = Some(DetectedBy::Hook);
        let dedupe = input.tool_use_id.as_deref().map(|id| format!("tool:{id}"));
        ops::mistake::record(tx, ctx, m, dedupe.as_deref()).map(|_| ())
    });
    if let Err(e) = done {
        eprintln!("loom hook: mistake: {}", e.message);
    }
}

/// CER-317: the session's compaction summary carries a secret. Recorded once per summary with the kinds it seems to
/// carry and a pointer to the summary message, never the value.
pub fn summary_secret(app: &mut App, input: &Input, summary_uuid: &str, kinds: &[&str]) {
    if !app.cfg.mistakes.auto {
        return;
    }
    let Some(sid) = input.session_id.clone() else { return };
    let done = app.write(Source::Hook, |tx, ctx| {
        let mut m = mistake::draft(MistakeKind::Other, Provenance::Observed, ctx.now);
        m.signal = Some(super::compact::SECRET_IN_SUMMARY.to_string());
        m.session_id = Some(sid.clone());
        m.run_id = ctx.run_id.clone();
        m.agent_id = input.agent_id.clone();
        m.cwd = input.cwd.clone();
        m.error_text = Some(format!("the compaction summary carries what looks like {}", kinds.join(", ")));
        m.transcript_path = input.transcript_path.clone();
        m.transcript_ref = Some(summary_uuid.to_string()).filter(|u| !u.is_empty());
        m.detected_by = Some(DetectedBy::Hook);
        let dedupe = format!("compact:{sid}:{summary_uuid}");
        ops::mistake::record(tx, ctx, m, Some(&dedupe)).map(|_| ())
    });
    if let Err(e) = done {
        eprintln!("loom hook: mistake: {}", e.message);
    }
}

/// `InstructionsLoaded`: a CLAUDE.md or rules file entered the session's context.
pub fn instructions_loaded(app: &mut App, input: &Input) -> Result<()> {
    let (Some(sid), Some(path)) = (input.session_id.as_deref(), input.file_path.as_deref()) else { return Ok(()) };
    app.write(Source::Hook, |tx, ctx| {
        let ev = ctx
            .event(ty::INSTRUCTIONS_LOADED)
            .subject(path)
            .data(serde_json::json!({"memory_type": input.memory_type, "load_reason": input.load_reason}))
            .dedupe(format!("{}:{sid}:{}:{path}", ty::INSTRUCTIONS_LOADED, input.agent_id.as_deref().unwrap_or("")));
        ops::emit(tx, ctx, ev).map(|_| ())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_signal_has_its_source() {
        assert_eq!(source_of(LOOM_GUARD), MistakeSource::LoomGuard);
        assert_eq!(source_of(REPEATED_FAILURE), MistakeSource::RepeatedFailure);
        for s in [PERMISSION_DENIED, "hook_denied", "user_denied"] {
            assert_eq!(source_of(s), MistakeSource::Harness, "{s}");
        }
    }

    #[test]
    fn denials_are_told_apart_from_failures() {
        assert_eq!(denial("PreToolUse:Bash hook error: blocked by policy"), Some("hook_denied"));
        assert_eq!(
            denial("The user doesn't want to proceed with this tool use. The tool use was rejected"),
            Some("user_denied")
        );
        assert_eq!(denial("Permission to use Bash has been denied."), Some(PERMISSION_DENIED));
        assert_eq!(denial("Exit code 1\nls: /x: Permission denied"), None);
        assert_eq!(denial("Exit code 2\nerror: no such file"), None);
    }
}
