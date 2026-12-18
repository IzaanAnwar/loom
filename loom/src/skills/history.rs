//! A session as the audit sees it, whichever transcript it came from: the account folder it was read under, the
//! owner's prompts (his words, masked) and the skills that came in and when. A prompt's text is read to find asks and
//! never leaves the audit: the report says how many words it had, nothing of what they were.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::clock::Ts;

/// Which agent's transcript a session came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Log {
    Claude,
    Codex,
}

#[derive(Clone, Debug)]
pub struct Prompt {
    pub at: Ts,
    /// The owner's words: reminders and pastes dropped, lines that look like a credential withheld.
    pub text: String,
}

/// A skill coming into a session.
#[derive(Clone, Debug)]
pub struct Use {
    pub at: Ts,
    /// As invoked: `name` or `plugin:name`, or the SKILL.md path Codex attached or read.
    pub skill: String,
    pub how: UseHow,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UseHow {
    /// The Skill tool, its result back without an error; `call` is its tool-use id.
    Tool { call: Option<String> },
    /// loom's `skill.invoked` event for a call the transcript lacks (it was cut short).
    Event,
    /// The owner typed `/name`; counts only when `name` is an installed skill (`/login` is not one).
    Slash,
    /// Codex attached the SKILL.md at this path to the owner's turn (a `$name` mention).
    Attached,
    /// A Codex command named the SKILL.md at this path; it came in only when `shown`, the command's output, holds
    /// the skill's own text.
    Read { shown: String },
}

#[derive(Clone, Debug)]
pub struct Session {
    pub id: String,
    pub log: Log,
    /// The chosen folder its transcript was read under (`~/.claude-work`, `~/.codex`): what it could see.
    pub account: PathBuf,
    /// The folder it ran in, as the log says: read only to name its project and to place a relative path Codex read,
    /// never as a place to read from.
    pub cwd: Option<PathBuf>,
    /// Its project, when the folder is one of the owner's (`label`).
    pub label: Option<String>,
    pub prompts: Vec<Prompt>,
    pub uses: Vec<Use>,
    /// Every Skill call the transcript holds, worked or not, by tool-use id: loom's record of one is not another.
    pub skill_calls: BTreeSet<String>,
}

impl Session {
    pub fn new(id: &str, log: Log, account: &Path) -> Session {
        Session {
            id: id.to_string(),
            log,
            account: account.to_path_buf(),
            cwd: None,
            label: None,
            prompts: Vec::new(),
            uses: Vec::new(),
            skill_calls: BTreeSet::new(),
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
    }
}

/// Sessions by id; a subagent's facts join its parent's session.
pub type Sessions = BTreeMap<String, Session>;

/// What the report calls a project that is none of the owner's configured ones.
pub const OTHER_PROJECT: &str = "other";

/// How many words a prompt had: all the report says of it.
pub fn words(text: &str) -> usize {
    text.split_whitespace().count()
}

/// What is in `dir`, sorted, links left out, and nothing when `dir` itself is a link: a transcript tree is read only
/// where it really is.
pub fn entries(dir: &Path) -> Vec<(PathBuf, std::fs::FileType)> {
    if !std::fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir()) {
        return Vec::new();
    }
    let mut v: Vec<(PathBuf, std::fs::FileType)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| Some((e.path(), e.file_type().ok()?)))
        .filter(|(_, t)| !t.is_symlink())
        .collect();
    v.sort_by(|a, b| a.0.cmp(&b.0));
    v
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::path::{Path, PathBuf};

    use super::{Log, Session};

    #[test]
    fn a_project_is_named_only_when_it_is_one_of_the_owners() {
        let known = BTreeSet::from(["acme-app".to_string()]);
        let mut s = Session::new("s", Log::Claude, Path::new("/h/.claude"));
        s.cwd = Some(PathBuf::from("/h/work/acme-app"));
        s.label(&known);
        assert_eq!(s.project(), "acme-app");
        s.cwd = Some(PathBuf::from("/h/work/orchidgarden"));
        s.label(&known);
        assert_eq!(s.project(), "other", "a folder name from a log is not printed");
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_folder_is_not_walked_even_at_the_top() {
        let dir = std::env::temp_dir().join(format!("loom-entries-{}", std::process::id()));
        let real = dir.join("real");
        std::fs::create_dir_all(&real).unwrap();
        std::fs::write(real.join("a.jsonl"), "{}\n").unwrap();
        std::os::unix::fs::symlink(&real, dir.join("projects")).unwrap();
        let (linked, direct) = (super::entries(&dir.join("projects")).len(), super::entries(&real).len());
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!((linked, direct), (0, 1));
    }
}
