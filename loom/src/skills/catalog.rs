//! Which skill an invocation or an ask was: an installed one by its id (`plugin:name` or `name`), its short name or
//! (Codex) the SKILL.md path it read; else one an audit archived, by the id and folders its record kept, so its
//! history stays its own after it is gone.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use super::history::{Use, UseHow};
use super::installed::Skill;

/// A skill an audit archived and nothing restored since: its id and the folders it was installed in.
#[derive(Clone, Debug, Default)]
pub struct ArchivedSkill {
    pub id: String,
    pub folders: Vec<PathBuf>,
}

pub struct Catalog<'a> {
    pub skills: &'a [Skill],
    by_id: HashMap<String, usize>,
    by_name: HashMap<String, Vec<usize>>,
    by_path: HashMap<PathBuf, usize>,
    archived: BTreeMap<String, ArchivedSkill>,
    home: PathBuf,
}

/// The one row every invoked name that is neither installed nor archived through loom counts in: such a name comes
/// from a log (an agent's argument) and is never printed.
pub const NOT_INSTALLED: &str = "(not installed)";

/// What an invocation or an ask names.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Target {
    Installed(usize),
    /// Not installed now: archived through loom, by its recorded id, or any other name as `NOT_INSTALLED`.
    Gone(String),
}

impl<'a> Catalog<'a> {
    pub fn new(skills: &'a [Skill], home: &Path, archived: &[ArchivedSkill]) -> Catalog<'a> {
        let mut by_id = HashMap::new();
        let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
        let mut by_path = HashMap::new();
        for (i, s) in skills.iter().enumerate() {
            by_id.entry(s.id.clone()).or_insert(i);
            by_name.entry(s.name.clone()).or_default().push(i);
            by_path.insert(real(&s.path), i);
            for c in &s.copies {
                by_path.insert(real(&c.path), i);
            }
        }
        let archived =
            archived.iter().filter(|a| !by_id.contains_key(&a.id)).map(|a| (a.id.clone(), a.clone())).collect();
        Catalog { skills, by_id, by_name, by_path, archived, home: home.to_path_buf() }
    }

    pub fn resolve(&self, u: &Use) -> Option<Target> {
        match u.how {
            UseHow::Tool => {
                Some(self.by_skill_name(&u.skill).unwrap_or_else(|| Target::Gone(NOT_INSTALLED.to_string())))
            }
            UseHow::Slash => self.by_skill_name(&u.skill),
            UseHow::Path => self.by_file(&u.skill),
        }
    }

    /// The skill an invoked name means: its id, else the one skill with that short name, else an archived one.
    pub fn by_skill_name(&self, name: &str) -> Option<Target> {
        if let Some(&i) = self.by_id.get(name) {
            return Some(Target::Installed(i));
        }
        let short = short_name(name);
        match self.by_name.get(short).map(Vec::as_slice) {
            Some([i]) if !name.contains(':') => Some(Target::Installed(*i)),
            _ => self.archived_named(name),
        }
    }

    /// What an ask for `short` (with `plugin:` when the owner wrote one) means. With a plugin, only that plugin's
    /// skill; without, the owner's own skill of that name first, else the first plugin's, else an archived one.
    pub fn asked_for(&self, short: &str, plugin: Option<&str>) -> Option<Target> {
        if let Some(p) = plugin {
            let id = format!("{p}:{short}");
            return match self.by_id.get(&id) {
                Some(&i) => Some(Target::Installed(i)),
                None => self.archived.contains_key(&id).then_some(Target::Gone(id)),
            };
        }
        let named = self.by_name.get(short).map(Vec::as_slice).unwrap_or_default();
        let own = named.iter().find(|&&i| self.skills[i].plugin.is_none());
        match own.or(named.first()) {
            Some(&i) => Some(Target::Installed(i)),
            None => self.archived_named(short),
        }
    }

    /// Every short name an ask may use: the installed skills' and the archived ones'.
    pub fn short_names(&self) -> Vec<String> {
        let mut v: Vec<String> = self.by_name.keys().cloned().collect();
        v.extend(self.archived.keys().map(|id| short_name(id).to_string()));
        v.sort();
        v.dedup();
        v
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

    fn by_file(&self, path: &str) -> Option<Target> {
        let expanded = match path.strip_prefix("~/") {
            Some(rest) => self.home.join(rest),
            None => PathBuf::from(path),
        };
        if let Some(&i) = self.by_path.get(&real(&expanded)) {
            return Some(Target::Installed(i));
        }
        let dir = expanded.parent()?;
        if let Some(a) = self.archived.values().find(|a| a.folders.iter().any(|f| f == dir)) {
            return Some(Target::Gone(a.id.clone()));
        }
        let folder = dir.file_name()?.to_string_lossy().to_string();
        match self.by_name.get(&folder).and_then(|v| v.first()) {
            Some(&i) => Some(Target::Installed(i)),
            None => self.archived_named(&folder),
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

pub fn short_name(id: &str) -> &str {
    id.rsplit(':').next().unwrap_or(id)
}

fn real(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}
