//! Bash calls in flight, one meta row each from PreToolUse to PostToolUse: what a member is running now (the
//! room's presence), and how a `loom` command learns which subagent ran it without the hook rewriting the
//! command. Claude Code gives a Bash process the session (`CLAUDE_CODE_SESSION_ID`) but not the agent; the CLI
//! finds the call whose command its ancestor shell is running.

use serde::{Deserialize, Serialize};

use crate::clock::Ts;
use crate::domain::mask::{MASK, mask_command};
use crate::error::Result;
use crate::store::{Reader, Tx};

const PREFIX: &str = "call.";
const COMMAND_CHARS: usize = 2000;
/// A call nobody finished (a backgrounded command, a crash) is forgotten after this long.
const FORGET_AFTER: std::time::Duration = std::time::Duration::from_secs(12 * 3600);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Call {
    #[serde(skip)]
    pub tool_use_id: String,
    #[serde(rename = "s")]
    pub session: String,
    #[serde(rename = "a", default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// The command, masked as every stored command is.
    #[serde(rename = "c")]
    pub command: String,
    #[serde(rename = "l", default)]
    pub calls_loom: bool,
    /// What the call blocks on when the whole command is one blocking loom call: a lease (`loom lock run`) or a wait
    /// (`loom wait`, `room wait`, `decide wait`, `room ask --wait`).
    #[serde(rename = "w", default, skip_serializing_if = "Option::is_none")]
    pub blocks: Option<Block>,
    pub at: Ts,
}

/// What a blocking loom call waits on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Block {
    /// The lease of this domain (`heavy`), queued for or held while the wrapped command runs.
    Lease(String),
    /// A loom wait, which ends at its own deadline.
    Wait,
}

pub fn start(tx: &mut dyn Tx, call: &Call) -> Result<()> {
    for (key, value) in tx.meta_prefix(PREFIX)? {
        let stale = serde_json::from_str::<Call>(&value).map_or(true, |c| call.at.minus(FORGET_AFTER) > c.at);
        if stale {
            tx.delete_meta(&key)?;
        }
    }
    let mut call = call.clone();
    call.command = mask_command(&call.command).chars().take(COMMAND_CHARS).collect();
    tx.set_meta(&format!("{PREFIX}{}", call.tool_use_id), &serde_json::to_string(&call)?)
}

pub fn finish(tx: &mut dyn Tx, tool_use_id: &str) -> Result<()> {
    tx.delete_meta(&format!("{PREFIX}{tool_use_id}"))
}

/// Calls in flight, oldest first; one session's with `session`.
pub fn in_flight(r: &dyn Reader, session: Option<&str>) -> Result<Vec<Call>> {
    let mut out: Vec<Call> = r
        .meta_prefix(PREFIX)?
        .into_iter()
        .filter_map(|(key, value)| {
            let mut c: Call = serde_json::from_str(&value).ok()?;
            c.tool_use_id = key.strip_prefix(PREFIX)?.to_string();
            Some(c)
        })
        .filter(|c| session.is_none_or(|s| c.session == s))
        .collect();
    out.sort_by(|a, b| a.at.cmp(&b.at).then(a.tool_use_id.cmp(&b.tool_use_id)));
    Ok(out)
}

fn letters(s: &str) -> String {
    s.chars().filter(char::is_ascii_alphanumeric).collect()
}

/// How much of a recorded call `line` holds: the letters of every unmasked piece of the call, in order, or `None`.
/// The line is compared unmasked because masking depends on quoting, and the shell quotes the command again.
fn held_in(call: &str, line: &str) -> Option<usize> {
    let line = letters(line);
    let mut rest = line.as_str();
    let mut held = 0;
    for piece in call.split(MASK).map(letters).filter(|p| !p.is_empty()) {
        let at = rest.find(piece.as_str())?;
        rest = &rest[at + piece.len()..];
        held += piece.len();
    }
    (held > 0).then_some(held)
}

/// Which member ran a `loom` process, from the session's loom calls in flight and the command lines of the
/// process's ancestors (the Bash tool's shell holds the command, quoted). The longest command an ancestor holds
/// wins; `Some(None)` is the main agent. With no match, a single subagent call in flight is taken (one loom call
/// at a time is the common case); otherwise `None`, and the caller stays the main agent.
pub fn attribute(calls: &[Call], ancestors: &[String]) -> Option<Option<String>> {
    let loom: Vec<&Call> = calls.iter().filter(|c| c.calls_loom).collect();
    if loom.is_empty() {
        return None;
    }
    let best = loom
        .iter()
        .filter_map(|c| Some((c, ancestors.iter().filter_map(|a| held_in(&c.command, a)).max()?)))
        .max_by_key(|(c, held)| (*held, c.agent.is_none()));
    if let Some((c, _)) = best {
        return Some(c.agent.clone());
    }
    match loom.as_slice() {
        [one] if one.agent.is_some() => Some(one.agent.clone()),
        _ => None,
    }
}

/// Whether any Bash call in flight is the one an ancestor of this process runs. Every agent Bash call is
/// recorded by PreToolUse; a command the owner typed with `!` in a Claude Code session never is.
pub fn any_holds(calls: &[Call], ancestors: &[String]) -> bool {
    calls.iter().any(|c| ancestors.iter().any(|a| held_in(&c.command, a).is_some()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(id: &str, agent: Option<&str>, command: &str) -> Call {
        Call {
            tool_use_id: id.into(),
            session: "s1".into(),
            agent: agent.map(str::to_string),
            command: command.into(),
            calls_loom: true,
            blocks: None,
            at: "2026-11-06T10:00:00Z".parse().unwrap(),
        }
    }

    fn shell(command: &str) -> String {
        format!(
            "/bin/zsh -c source /x/snapshot.sh 2>/dev/null || true && eval '{}' < /dev/null && pwd -P >| /tmp/c",
            command.replace('\'', "'\\''")
        )
    }

    #[test]
    fn a_command_no_tool_call_carries_is_the_owners_bang_command() {
        let calls = [call("t1", None, "loom room read"), call("t2", Some("a1"), "cargo test --lib")];
        assert!(any_holds(&calls, &[shell("loom room read")]));
        assert!(!any_holds(&calls, &["loom config set deploy.qa_tags.x [\"pre.v*\"]".into(), "claude".into()]));
        assert!(!any_holds(&[], &[shell("loom room read")]), "no call in flight: nothing carries it");
    }

    #[test]
    fn the_shell_running_the_command_names_its_agent() {
        let calls = [
            call("t1", None, "loom room read"),
            call("t2", Some("a1"), "cd /x && loom room say --to parent 'half way'"),
            call("t3", Some("a2"), "loom room read M-4"),
        ];
        let ancestors = ["loom room say --to parent half way".to_string(), shell(&calls[1].command), "claude".into()];
        assert_eq!(attribute(&calls, &ancestors), Some(Some("a1".into())));
        assert_eq!(attribute(&calls, &[shell("loom room read M-4")]), Some(Some("a2".into())));
        assert_eq!(attribute(&calls, &[shell("loom room read")]), Some(None), "the main agent's own call");
    }

    #[test]
    fn no_match_takes_a_lone_subagent_call_and_otherwise_nobody() {
        let lone = [call("t1", Some("a1"), "loom room who")];
        assert_eq!(attribute(&lone, &["something else".into()]), Some(Some("a1".into())));
        let two = [call("t1", Some("a1"), "loom room who"), call("t2", Some("a2"), "loom msg list")];
        assert_eq!(attribute(&two, &["something else".into()]), None);
        assert_eq!(attribute(&[], &[shell("loom room who")]), None);
    }

    /// The shell quotes the command again (`eval '…'`), so `zoneLive=false` reads as an assignment there
    /// and is masked, while inside the recorded command's own quotes it is not.
    #[test]
    fn a_word_masked_only_under_the_shells_quoting_still_matches() {
        let raw =
            r#"loom room ask --wait "readiness's read: when zoneLive=false the page says 'not live'" 2>&1 | tail -3"#;
        let calls = [call("t1", Some("a1"), &mask_command(raw)), call("t2", None, "loom room who")];
        let claude_shell =
            format!("/bin/zsh -c source /x/snapshot.sh && eval '{}' < /dev/null", raw.replace('\'', r#"'"'"'"#));
        assert!(!letters(&mask_command(&claude_shell)).contains(&letters(&calls[0].command)), "the quoting differs");
        assert_eq!(attribute(&calls, &[claude_shell]), Some(Some("a1".into())));
    }

    #[test]
    fn a_masked_secret_still_matches() {
        let calls = [
            call("t1", Some("a1"), &mask_command("FOO_TOKEN=abc123 loom status")),
            call("t2", Some("a2"), "loom room who"),
        ];
        assert_eq!(
            attribute(&calls, &[shell("FOO_TOKEN=abc123 loom status"), "other".into()]),
            Some(Some("a1".into()))
        );
    }
}
