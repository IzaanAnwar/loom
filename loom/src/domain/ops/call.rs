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
    pub at: Ts,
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

/// The letters and digits of `s`, leaving out the `\ooo` octal escapes macOS `ps` prints for a newline or tab, so
/// a command compares the same as `ps` lists it and as it was written.
fn letters(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(chars.len());
    let mut i = 0;
    while i < chars.len() {
        let escape = chars[i] == '\\' && chars.get(i + 1..i + 4).is_some_and(|d| d.iter().all(|c| c.is_digit(8)));
        if escape {
            i += 4;
            continue;
        }
        if chars[i].is_ascii_alphanumeric() {
            out.push(chars[i]);
        }
        i += 1;
    }
    out
}

/// How much of a recorded call the letters of a line hold: the letters of every unmasked piece of the call, in
/// order, or `None`. The line is compared unmasked because masking depends on quoting, and the shell quotes the
/// command again.
fn held_in(call: &str, line: &str) -> Option<usize> {
    let mut rest = line;
    let mut held = 0;
    for piece in call.split(MASK).map(letters).filter(|p| !p.is_empty()) {
        let at = rest.find(piece.as_str())?;
        rest = &rest[at + piece.len()..];
        held += piece.len();
    }
    (held > 0).then_some(held)
}

const EVAL: &str = " && eval ";

/// The command a Bash tool's shell runs, from its arguments. Claude Code starts `<shell> -c '<setup> && eval
/// '<command>' [< /dev/null] && pwd -P >| <file>'`, writing each `'` of the command as `'"'"'`.
pub fn tool_command(argv: &[String]) -> Option<String> {
    let [.., flag, script] = argv else { return None };
    if !flag.starts_with('-') || !flag.contains('c') {
        return None;
    }
    let (command, rest) = quoted_word(&script[script.find(EVAL)? + EVAL.len()..])?;
    (rest.is_empty() || rest.starts_with(' ')).then_some(command)
}

/// A word made only of `'…'` and `"…"` spans, as the runtime quotes it, and the text after it.
fn quoted_word(s: &str) -> Option<(String, &str)> {
    let mut word = String::new();
    let mut rest = s;
    while let Some(q) = rest.chars().next().filter(|c| *c == '\'' || *c == '"') {
        let end = 1 + rest[1..].find(q)?;
        word.push_str(&rest[1..end]);
        rest = &rest[end + 1..];
    }
    (rest.len() < s.len()).then_some((word, rest))
}

/// A command as PreToolUse stored it: masked and cut. Blanks at the end don't count; the runtime may add one.
fn stored(command: &str) -> String {
    let cut: String = mask_command(command).chars().take(COMMAND_CHARS).collect();
    cut.trim_end().to_string()
}

/// Which member ran a `loom` process, from the session's calls in flight and the exact arguments of the Bash tool's
/// own shell (`shell`, the child of the runtime), the one command line its caller can't choose. The call whose
/// stored command is exactly the one that shell runs is the caller; `Some(None)` is the main agent. Nobody is named
/// with no shell (the walk never reached the runtime, as for a process left running after its call ended), when no
/// call is that command, or when calls of different members are. Only a shell line in a form this doesn't read
/// falls back to a single subagent loom call in flight.
pub fn attribute(calls: &[Call], shell: Option<&[String]>) -> Option<Option<String>> {
    let shell = shell?;
    if let Some(command) = tool_command(shell) {
        let command = stored(&command);
        let mut agents = calls.iter().filter(|c| c.command.trim_end() == command).map(|c| &c.agent);
        let first = agents.next()?;
        return agents.all(|a| a == first).then(|| first.clone());
    }
    let loom: Vec<&Call> = calls.iter().filter(|c| c.calls_loom).collect();
    match loom.as_slice() {
        [one] if one.agent.is_some() => Some(one.agent.clone()),
        _ => None,
    }
}

/// Whether any Bash call in flight is the one an ancestor of this process runs. Every agent Bash call is
/// recorded by PreToolUse; a command the owner typed with `!` in a Claude Code session never is. Any ancestor
/// holding a call counts, so an agent's call is never taken for the owner's.
pub fn any_holds(calls: &[Call], ancestors: &[String]) -> bool {
    let lines: Vec<String> = ancestors.iter().map(|a| letters(a)).collect();
    calls.iter().any(|c| lines.iter().any(|l| held_in(&c.command, l).is_some()))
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
            at: "2026-11-06T10:00:00Z".parse().unwrap(),
        }
    }

    /// The Bash tool's shell as Claude Code starts it, running `command`.
    fn shell(command: &str) -> Vec<String> {
        let script = format!(
            "source /x/snapshot.sh 2>/dev/null || true && eval '{}' < /dev/null && pwd -P >| /tmp/c",
            command.replace('\'', r#"'"'"'"#)
        );
        vec!["/bin/zsh".into(), "-c".into(), script]
    }

    fn by(calls: &[Call], command: &str) -> Option<Option<String>> {
        attribute(calls, Some(&shell(command)))
    }

    /// `ps` prints the shell's line with each `'` quoted and a newline as `\012`.
    fn ps(command: &str) -> String {
        shell(command).join(" ").replace('\n', "\\012")
    }

    #[test]
    fn a_command_no_tool_call_carries_is_the_owners_bang_command() {
        let calls = [call("t1", None, "loom room read"), call("t2", Some("a1"), "cargo test --lib")];
        assert!(any_holds(&calls, &[ps("loom room read")]));
        assert!(!any_holds(&calls, &["loom config set deploy.qa_tags.x [\"pre.v*\"]".into(), "claude".into()]));
        assert!(!any_holds(&[], &[ps("loom room read")]), "no call in flight: nothing carries it");
    }

    /// macOS `ps` prints a newline as `\012`: an agent's multi-line call is still never taken for the owner's.
    #[test]
    fn a_multi_line_agent_call_is_never_the_owners() {
        let raw = "cd /tmp && R=/x/review.md\nloom evidence add --work ITEM-2 --file $R | tail -3";
        let calls = [call("t1", Some("a1"), &mask_command(raw))];
        assert!(any_holds(&calls, &[ps(raw)]));
    }

    #[test]
    fn the_shell_running_the_command_names_its_agent() {
        let calls = [
            call("t1", None, "loom room read"),
            call("t2", Some("a1"), "cd /x && loom room say --to parent 'half way'"),
            call("t3", Some("a2"), "loom room read M-4"),
        ];
        assert_eq!(by(&calls, &calls[1].command), Some(Some("a1".into())));
        assert_eq!(by(&calls, "loom room read M-4"), Some(Some("a2".into())));
        assert_eq!(by(&calls, "loom room read"), Some(None), "the main agent's own call");
    }

    /// Only the whole command counts: one call holding another's text, or held in it, is not that call.
    #[test]
    fn a_call_is_named_only_by_its_whole_command() {
        let calls = [call("t1", Some("r1"), "loom room who"), call("t2", Some("b1"), "loom room who --all")];
        assert_eq!(by(&calls, "loom room who --all"), Some(Some("b1".into())));
        assert_eq!(by(&calls, "loom room"), None);
        assert_eq!(by(&calls, "echo x; loom room who"), None);
    }

    /// A builder that puts a reviewer's command into its own loom call's words is still the builder.
    #[test]
    fn a_planted_reviewer_command_names_the_builder() {
        let reviewer = "cd /w/rev && CARGO_TARGET_DIR=/w/t cargo test -p loom --test merge";
        let builder = r#"loom evidence add --work A-1 --kind review --note "$(cat /tmp/p)""#;
        let calls = [call("t1", Some("r1"), &mask_command(reviewer)), call("t2", Some("b1"), &mask_command(builder))];
        assert_eq!(by(&calls, builder), Some(Some("b1".into())));
        let pasted = format!("loom evidence add --work A-1 --kind review --note \"{reviewer}\"");
        assert_eq!(by(&calls, &pasted), None, "a command no call ran names nobody");
    }

    /// A process the walk can't lead to the runtime, one left running after its call ended, names nobody,
    /// though a single subagent loom call is in flight.
    #[test]
    fn a_process_outliving_its_call_names_nobody() {
        let lone = [call("t1", Some("r1"), "loom lock run heavy -- cargo test")];
        assert_eq!(attribute(&lone, None), None);
    }

    /// Only a shell line in a form loom doesn't read falls back to a single subagent loom call.
    #[test]
    fn an_unread_shell_line_takes_a_lone_subagent_call_and_otherwise_nobody() {
        let other = ["/bin/sh".to_string(), "-c".into(), "something else".into()];
        let lone = [call("t1", Some("a1"), "loom room who")];
        assert_eq!(attribute(&lone, Some(&other)), Some(Some("a1".into())));
        let two = [call("t1", Some("a1"), "loom room who"), call("t2", Some("a2"), "loom msg list")];
        assert_eq!(attribute(&two, Some(&other)), None);
        assert_eq!(attribute(&[], Some(&shell("loom room who"))), None);
    }

    /// Two members running the same command name neither.
    #[test]
    fn the_same_command_from_two_members_names_neither() {
        let calls = [call("t1", Some("a1"), "loom room who"), call("t2", Some("a2"), "loom room who")];
        assert_eq!(by(&calls, "loom room who"), None);
    }

    /// The shell quotes the command again (`eval '…'`), so `zoneLive=false` reads as an assignment there and would
    /// be masked, while inside the recorded command's own quotes it is not: the command is unquoted first.
    #[test]
    fn a_word_masked_only_under_the_shells_quoting_still_matches() {
        let raw =
            r#"loom room ask --wait "readiness's read: when zoneLive=false the page says 'not live'" 2>&1 | tail -3"#;
        let calls = [call("t1", Some("a1"), &mask_command(raw)), call("t2", None, "loom room who")];
        assert_ne!(mask_command(&shell(raw)[2]), shell(raw)[2], "masked under the shell's quoting");
        assert_eq!(by(&calls, raw), Some(Some("a1".into())));
    }

    /// Loops, heredocs fed to a shell, multi-line and token-prefixed commands, from any folder, name their agent
    /// while the main agent has a loom call of its own in flight; so does one the runtime ends with a blank.
    #[test]
    fn every_shape_of_command_names_its_agent() {
        let shapes = [
            r#"cd /tmp && export GH_TOKEN=$(gh auth token --user me); for p in A-1:32 A-2:33; do loom evidence add --work ${p%%:*} --ref o/r#${p##*:} 2>&1 | tail -2; done"#,
            "bash <<'EOF'\ncd /w\nloom evidence add --work A-1 --note ok\nEOF",
            "cd /w && GH_TOKEN=$(gh auth token --user me) loom evidence add --work A-1\nGH_TOKEN=x loom evidence add --work A-2",
            "FOO_TOKEN=abc123 loom status",
        ];
        for raw in shapes {
            let mut theirs = call("t2", Some("a1"), &mask_command(raw));
            theirs.calls_loom = false;
            let calls = [call("t1", None, "loom wait pid 42"), theirs];
            assert_eq!(by(&calls, raw), Some(Some("a1".into())), "{raw}");
            assert_eq!(by(&calls, &format!("{raw} ")), Some(Some("a1".into())), "{raw} with a blank");
        }
    }

    #[test]
    fn the_runtime_shell_line_reads_back_its_command() {
        let raw = "x='a'\"'\"b\\c\ttab é\ncat <<'EOF'\nbody\nEOF";
        assert_eq!(tool_command(&shell(raw)).as_deref(), Some(raw));
        let no_eval = ["/bin/zsh".to_string(), "-c".into(), "loom status".into()];
        assert_eq!(tool_command(&no_eval), None);
        let loose = ["/bin/zsh".to_string(), "-c".into(), "x && eval 'a'b && pwd".into()];
        assert_eq!(tool_command(&loose), None, "an unquoted tail is not the runtime's quoting");
    }
}
