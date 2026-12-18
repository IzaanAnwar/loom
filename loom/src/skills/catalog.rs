//! Which skill an invocation or an ask was. An installed one is found by its id (`plugin:name` or `name`), by its
//! short name among the skills the session could see (its account's, the projects', and for Codex the shared
//! `~/.agents/skills`), or (Codex) by the SKILL.md path, resolved at the date it was read: loom's record of archives
//! and restores says which skill a folder held when. A skill archived through loom keeps its id, so its history stays
//! its own after it is gone. A Codex command that named a SKILL.md counts only when its output holds that skill's text.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use super::history::{Log, Session, Use, UseHow};
use super::installed::{Origin, Skill};
use crate::clock::Ts;

/// A skill archived through loom and not restored since: its id, and its text as archived.
#[derive(Clone, Debug, Default)]
pub struct ArchivedSkill {
    pub id: String,
    pub text: String,
}

/// A folder that held a skill's SKILL.md for a while, from loom's record of archives and restores.
#[derive(Clone, Debug)]
pub struct PathSpan {
    pub dir: PathBuf,
    pub id: String,
    pub from: Option<Ts>,
    pub until: Option<Ts>,
}

/// What loom's record says about skills beyond what is installed now.
#[derive(Clone, Debug, Default)]
pub struct History {
    pub archived: Vec<ArchivedSkill>,
    pub spans: Vec<PathSpan>,
}

pub struct Catalog<'a> {
    pub skills: &'a [Skill],
    by_id: HashMap<String, usize>,
    by_name: HashMap<String, Vec<usize>>,
    by_path: HashMap<PathBuf, usize>,
    archived: HashMap<String, ArchivedSkill>,
    spans: Vec<PathSpan>,
    home: PathBuf,
}

/// The one row every invoked name that is neither installed nor archived through loom counts in: such a name comes
/// from a log (an agent's argument) and is never printed.
pub const NOT_INSTALLED: &str = "(not installed)";
/// A line of a skill this long, found in a command's output, shows the skill's text reached the agent.
const SHOWN_LINE: usize = 20;

/// What an invocation or an ask names.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Target {
    Installed(usize),
    /// Not installed now: archived through loom, by its recorded id, or any other name as `NOT_INSTALLED`.
    Gone(String),
}

impl<'a> Catalog<'a> {
    pub fn new(skills: &'a [Skill], home: &Path, history: &History) -> Catalog<'a> {
        let mut by_id = HashMap::new();
        let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
        let mut by_path = HashMap::new();
        for (i, s) in skills.iter().enumerate() {
            by_id.entry(s.id.clone()).or_insert(i);
            by_name.entry(s.name.clone()).or_default().push(i);
            by_path.insert(real(s.dir()), i);
            for c in &s.copies {
                by_path.insert(real(c.path.parent().unwrap_or(&c.path)), i);
            }
        }
        let archived =
            history.archived.iter().filter(|a| !by_id.contains_key(&a.id)).map(|a| (a.id.clone(), a.clone())).collect();
        let spans = history.spans.iter().map(|s| PathSpan { dir: real(&s.dir), ..s.clone() }).collect();
        Catalog { skills, by_id, by_name, by_path, archived, spans, home: home.to_path_buf() }
    }

    /// The skill a use in session `s` brought in; `None` for one that brought nothing (a typed `/login`, a Codex
    /// command whose output does not hold the skill).
    pub fn resolve(&self, u: &Use, s: &Session) -> Option<Target> {
        match &u.how {
            UseHow::Tool { .. } | UseHow::Event => {
                Some(self.by_skill_name(&u.skill, Some(s)).unwrap_or_else(|| Target::Gone(NOT_INSTALLED.to_string())))
            }
            UseHow::Slash => self.by_skill_name(&u.skill, Some(s)),
            UseHow::Attached => self.by_file(&u.skill, u.at),
            UseHow::Read { shown } => self.by_file(&u.skill, u.at).filter(|t| shown_in(self.text_of(t), shown)),
        }
    }

    /// The skill an invoked name means: its id, else the skill with that short name the session could see (its own
    /// before a plugin's), else an archived one.
    pub fn by_skill_name(&self, name: &str, s: Option<&Session>) -> Option<Target> {
        if let Some(&i) = self.by_id.get(name) {
            return Some(Target::Installed(i));
        }
        if name.contains(':') {
            return self.archived_named(name);
        }
        match self.named(name, s) {
            Some(i) => Some(Target::Installed(i)),
            None => self.archived_named(name),
        }
    }

    /// What an ask for `short` in session `s` means: with a plugin, only that plugin's skill; without, the session's
    /// skill of that name (its own before a plugin's), else an archived one.
    pub fn asked_for(&self, short: &str, plugin: Option<&str>, s: &Session) -> Option<Target> {
        match plugin {
            Some(p) => {
                let id = format!("{p}:{short}");
                match self.by_id.get(&id) {
                    Some(&i) => Some(Target::Installed(i)),
                    None => self.archived.contains_key(&id).then_some(Target::Gone(id)),
                }
            }
            None => match self.named(short, Some(s)) {
                Some(i) => Some(Target::Installed(i)),
                None => self.archived_named(short),
            },
        }
    }

    /// Whether `x` answers an ask that meant `asked` (with the plugin the owner named, if any).
    pub fn answers(&self, asked: &Target, plugin: bool, x: &Target) -> bool {
        if plugin { x == asked } else { self.short_of(x) == self.short_of(asked) }
    }

    /// Every short name an ask may use: the installed skills' and the archived ones'.
    pub fn short_names(&self) -> BTreeSet<String> {
        let mut v: BTreeSet<String> = self.by_name.keys().cloned().collect();
        v.extend(self.archived.keys().map(|id| short_name(id).to_string()));
        v
    }

    /// The skill called `short` that session `s` could see (any, without a session): its own before a plugin's.
    fn named(&self, short: &str, s: Option<&Session>) -> Option<usize> {
        let named = self.by_name.get(short).map(Vec::as_slice).unwrap_or_default();
        let seen: Vec<usize> = named.iter().copied().filter(|&i| s.is_none_or(|s| self.visible(i, s))).collect();
        seen.iter().copied().find(|&i| self.skills[i].plugin.is_none()).or(seen.first().copied())
    }

    /// Skill `i` is one session `s` could load: installed under its account, in a project, or (Codex) shared.
    fn visible(&self, i: usize, s: &Session) -> bool {
        let skill = &self.skills[i];
        let installs = std::iter::once((skill.account.as_deref(), skill.origin))
            .chain(skill.copies.iter().map(|c| (c.account.as_deref(), c.origin)));
        installs.into_iter().any(|(account, origin)| {
            account == Some(s.account.as_path())
                || origin == Origin::Project
                || (s.log == Log::Codex && account.is_none() && origin == Origin::Codex)
        })
    }

    fn archived_named(&self, name: &str) -> Option<Target> {
        if self.archived.contains_key(name) {
            return Some(Target::Gone(name.to_string()));
        }
        let mut same = self.archived.keys().filter(|id| short_name(id) == name);
        match (same.next(), same.next()) {
            (Some(id), None) if !name.contains(':') => Some(Target::Gone(id.clone())),
            _ => None,
        }
    }

    /// The skill whose SKILL.md `path` was at `at`: the folder's skill then, by loom's record, else the one
    /// installed there now, else the skill named like the folder.
    fn by_file(&self, path: &str, at: Ts) -> Option<Target> {
        let expanded = match path.strip_prefix("~/") {
            Some(rest) => self.home.join(rest),
            None => PathBuf::from(path),
        };
        let dir = real(expanded.parent()?);
        let then = self
            .spans
            .iter()
            .filter(|s| s.dir == dir && s.from.is_none_or(|f| f <= at) && s.until.is_none_or(|u| at < u))
            .max_by_key(|s| s.from);
        if let Some(span) = then {
            return Some(self.target_of(&span.id));
        }
        if let Some(&i) = self.by_path.get(&dir) {
            return Some(Target::Installed(i));
        }
        let folder = dir.file_name()?.to_string_lossy().to_string();
        match self.by_name.get(&folder).and_then(|v| v.first()) {
            Some(&i) => Some(Target::Installed(i)),
            None => self.archived_named(&folder),
        }
    }

    fn target_of(&self, id: &str) -> Target {
        match self.by_id.get(id) {
            Some(&i) => Target::Installed(i),
            None => Target::Gone(id.to_string()),
        }
    }

    fn text_of(&self, t: &Target) -> &str {
        match t {
            Target::Installed(i) => &self.skills[*i].text,
            Target::Gone(id) => self.archived.get(id).map_or("", |a| a.text.as_str()),
        }
    }

    /// The short name a skill is asked for by.
    pub fn short_of(&self, t: &Target) -> String {
        match t {
            Target::Installed(i) => self.skills[*i].name.clone(),
            Target::Gone(n) => short_name(n).to_string(),
        }
    }

    /// The id a report row knows the skill by.
    pub fn id_of(&self, t: &Target) -> String {
        match t {
            Target::Installed(i) => self.skills[*i].id.clone(),
            Target::Gone(n) => n.clone(),
        }
    }
}

/// A line of `skill`'s text long enough to be its own appears in `shown`.
pub fn shown_in(skill: &str, shown: &str) -> bool {
    skill.lines().map(str::trim).filter(|l| l.chars().count() >= SHOWN_LINE).any(|l| shown.contains(l))
}

pub fn short_name(id: &str) -> &str {
    id.rsplit(':').next().unwrap_or(id)
}

fn real(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::shown_in;

    #[test]
    fn a_read_counts_only_when_the_skills_own_text_came_back() {
        let skill = "---\nname: alpha\ndescription: Review a pull request with a second model.\n---\n\nSteps.\n";
        assert!(shown_in(
            skill,
            "Exit code: 0\nOutput:\n---\nname: alpha\ndescription: Review a pull request with a second model.\n"
        ));
        assert!(!shown_in(skill, "Exit code: 0\nOutput:\n"), "thrown away (`> /dev/null`) or empty");
        assert!(!shown_in(skill, "cat: SKILL.md: No such file or directory"));
        assert!(!shown_in(skill, "---\nname: alpha\n"), "short lines prove nothing");
    }
}
