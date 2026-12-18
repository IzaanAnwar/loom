//! A session as the audit sees it, whichever log it came from: the owner's prompts (his words, masked), the skills
//! invoked and when, the tool calls, and the commands that threw work away. A prompt's text is read to find asks and
//! corrections and never leaves the audit: the report says how many words it had, nothing of what they were.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use crate::clock::Ts;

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
    /// The folder it ran in, as the log says: read only to name its project, never as a place to read.
    pub cwd: Option<PathBuf>,
    /// Its project, when the folder is one of the owner's (`label`).
    pub label: Option<String>,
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
            label: None,
            prompts: Vec::new(),
            uses: Vec::new(),
            calls: Vec::new(),
            reverts: Vec::new(),
        }
    }

    /// The project the session ran in, as the report names it: one of the owner's own project names, else
    /// `other`. A folder name from a log is never printed as it is.
    pub fn project(&self) -> String {
        self.label.clone().unwrap_or_else(|| OTHER_PROJECT.to_string())
    }

    /// Names the session's project when its folder is one of `known` (the owner's configured projects and repos).
    pub fn label(&mut self, known: &BTreeSet<String>) {
        let folder = self.cwd.as_ref().and_then(|c| c.file_name()).map(|n| n.to_string_lossy().to_string());
        self.label = folder.filter(|f| known.contains(f));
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

/// What the report calls a project that is none of the owner's configured ones.
pub const OTHER_PROJECT: &str = "other";

/// How many words a prompt had: all the report says of it.
pub fn words(text: &str) -> usize {
    text.split_whitespace().count()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::path::PathBuf;

    use super::{Log, Session, reverts_work};

    #[test]
    fn a_project_is_named_only_when_it_is_one_of_the_owners() {
        let known = BTreeSet::from(["acme-app".to_string()]);
        let mut s = Session::new("s", Log::Claude);
        s.cwd = Some(PathBuf::from("/h/work/acme-app"));
        s.label(&known);
        assert_eq!(s.project(), "acme-app");
        s.cwd = Some(PathBuf::from("/h/work/orchidgarden"));
        s.label(&known);
        assert_eq!(s.project(), "other", "a folder name from a log is not printed");
    }

    #[test]
    fn knows_commands_that_throw_work_away() {
        assert!(reverts_work("git  reset --hard HEAD~1"));
        assert!(reverts_work("cd x && git revert abc"));
        assert!(!reverts_work("git reset --soft HEAD~1"));
    }
}
