//! A session as the audit sees it, whichever log it came from: the owner's prompts (his words, masked), the skills
//! invoked and when, the tool calls, and the commands that threw work away.

use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::clock::Ts;
use crate::domain::mask::{mask_command, withhold_lines};
use crate::search::text::clip;

/// Where a session's facts were read from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Log {
    Claude,
    Codex,
    /// loom's `skill.invoked` events, for a session whose transcript is gone.
    Loom,
}

#[derive(Clone, Debug)]
pub struct Prompt {
    pub at: Ts,
    /// The owner's words: reminders and pastes dropped, lines that look like a credential withheld.
    pub text: String,
}

/// A skill coming into a session: the Skill tool, a typed `/name`, or (Codex) its SKILL.md read.
#[derive(Clone, Debug)]
pub struct Use {
    pub at: Ts,
    /// As invoked: `name`, `plugin:name`, or the SKILL.md path Codex read.
    pub skill: String,
    pub how: UseHow,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UseHow {
    Tool,
    /// The owner typed `/name`; counts only when `name` is an installed skill (`/login` is not one).
    Slash,
    /// A path to a SKILL.md, matched to an installed skill by its path.
    Path,
}

#[derive(Clone, Debug)]
pub struct Session {
    pub id: String,
    pub log: Log,
    pub cwd: Option<PathBuf>,
    pub prompts: Vec<Prompt>,
    pub uses: Vec<Use>,
    /// When each tool call was made.
    pub calls: Vec<Ts>,
    /// When a command threw work away (`git revert`, `git reset --hard`, `git checkout -- …`, `git restore`).
    pub reverts: Vec<Ts>,
}

impl Session {
    pub fn new(id: &str, log: Log) -> Session {
        Session {
            id: id.to_string(),
            log,
            cwd: None,
            prompts: Vec::new(),
            uses: Vec::new(),
            calls: Vec::new(),
            reverts: Vec::new(),
        }
    }

    /// The folder name the session ran in, which is how the owner names a project.
    pub fn project(&self) -> String {
        self.cwd
            .as_ref()
            .and_then(|c| c.file_name())
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "(unknown)".into())
    }

    pub fn sort(&mut self) {
        self.prompts.sort_by_key(|p| p.at);
        self.uses.sort_by_key(|u| u.at);
        self.calls.sort();
        self.reverts.sort();
    }
}

/// Sessions by id; a subagent's facts join its parent's session.
pub type Sessions = BTreeMap<String, Session>;

/// A shell command that throws work away.
pub fn reverts_work(command: &str) -> bool {
    let c = command.split_whitespace().collect::<Vec<_>>().join(" ");
    ["git revert", "git reset --hard", "git checkout -- ", "git restore "].iter().any(|p| c.contains(p))
}

/// How long a quoted prompt may be in the report.
pub const QUOTE_CHARS: usize = 140;

/// A prompt as the report may print it: its first line, secrets masked, cut short.
pub fn quote(text: &str) -> String {
    let first = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    let safe = withhold_lines(&mask_command(first));
    let cut = clip(&safe, QUOTE_CHARS * 4);
    let mut out: String = cut.chars().take(QUOTE_CHARS).collect();
    if safe.chars().count() > QUOTE_CHARS || text.lines().filter(|l| !l.trim().is_empty()).count() > 1 {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{quote, reverts_work};

    #[test]
    fn quotes_one_line_masked_and_short() {
        assert_eq!(quote("use the x skill\nmore"), "use the x skill…");
        assert!(quote(&"a".repeat(300)).chars().count() <= super::QUOTE_CHARS + 1);
        assert!(!quote("export GITHUB_TOKEN=ghp_0123456789abcdefghijABCDEFGHIJ012345").contains("ghp_0123"));
    }

    #[test]
    fn knows_commands_that_throw_work_away() {
        assert!(reverts_work("git  reset --hard HEAD~1"));
        assert!(reverts_work("cd x && git revert abc"));
        assert!(!reverts_work("git reset --soft HEAD~1"));
    }
}
