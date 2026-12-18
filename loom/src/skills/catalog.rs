//! Which installed skill an invocation was: by its id (`plugin:name` or `name`), by its short name, or (Codex) by
//! the SKILL.md path it read.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::history::{Use, UseHow};
use super::installed::Skill;

pub struct Catalog<'a> {
    pub skills: &'a [Skill],
    by_id: HashMap<String, usize>,
    by_name: HashMap<String, Vec<usize>>,
    by_path: HashMap<PathBuf, usize>,
    home: PathBuf,
}

/// What an invocation names.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Target {
    Installed(usize),
    /// A skill invoked by the Skill tool that is not installed now (renamed, removed, another machine's).
    Gone(String),
}

impl<'a> Catalog<'a> {
    pub fn new(skills: &'a [Skill], home: &Path) -> Catalog<'a> {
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
        Catalog { skills, by_id, by_name, by_path, home: home.to_path_buf() }
    }

    pub fn resolve(&self, u: &Use) -> Option<Target> {
        match u.how {
            UseHow::Tool => Some(self.by_skill_name(&u.skill).unwrap_or_else(|| Target::Gone(u.skill.clone()))),
            UseHow::Slash => self.by_skill_name(&u.skill),
            UseHow::Path => self.by_file(&u.skill),
        }
    }

    /// The skill an invoked name means: its id, else the one skill with that short name.
    pub fn by_skill_name(&self, name: &str) -> Option<Target> {
        if let Some(&i) = self.by_id.get(name) {
            return Some(Target::Installed(i));
        }
        let short = short_name(name);
        match self.by_name.get(short).map(Vec::as_slice) {
            Some([i]) if !name.contains(':') => Some(Target::Installed(*i)),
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
        let folder = expanded.parent()?.file_name()?.to_string_lossy().to_string();
        self.by_name.get(&folder).and_then(|v| v.first()).map(|&i| Target::Installed(i))
    }

    /// The short name an invocation is asked for by, whatever it resolved to.
    pub fn short_of(&self, t: &Target) -> String {
        match t {
            Target::Installed(i) => self.skills[*i].name.clone(),
            Target::Gone(n) => short_name(n).to_string(),
        }
    }
}

pub fn short_name(id: &str) -> &str {
    id.rsplit(':').next().unwrap_or(id)
}

fn real(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}
