//! The skills installed on this machine: every `<root>/<name>/SKILL.md` under the roots an agent loads skills from,
//! with what its frontmatter says (name, description, author, licence) and its size.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde::Serialize;

use super::frontmatter::Frontmatter;

/// Where a skill comes from, which decides who may change it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    /// `<claude dir>/skills`: the owner's own.
    User,
    /// A Claude Code plugin's `skills/`: its plugin manages it.
    Plugin,
    /// A project's `.claude/skills` or `.agents/skills`.
    Project,
    /// `<codex dir>/skills` and the shared `~/.agents/skills`.
    Codex,
    /// Codex's bundled `.system` skills.
    CodexSystem,
}

impl Origin {
    /// Skills the owner keeps himself; the rest belong to a plugin or a tool and are changed at their source.
    pub fn owned(self) -> bool {
        matches!(self, Origin::User | Origin::Project | Origin::Codex)
    }
}

/// A folder of skills and what its skills are.
#[derive(Clone, Debug)]
pub struct Root {
    pub dir: PathBuf,
    pub origin: Origin,
    /// The plugin's name, for a plugin's skills (they are invoked as `<plugin>:<name>`).
    pub plugin: Option<String>,
    /// The plugin's manifest author, when it names one.
    pub plugin_author: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Skill {
    /// What an agent invokes: `<plugin>:<name>` for a plugin's skill, else its name.
    pub id: String,
    pub name: String,
    pub origin: Origin,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plugin: Option<String>,
    pub path: PathBuf,
    pub description: String,
    pub bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    /// Other copies of the same id elsewhere.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub copies: Vec<CopyOf>,
    /// The skill's whole text, for the overlap, privacy and needs checks; never printed.
    #[serde(skip)]
    pub text: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct CopyOf {
    pub path: PathBuf,
    pub origin: Origin,
    /// The copy's text is the first copy's, byte for byte.
    pub same_text: bool,
}

impl Skill {
    pub fn dir(&self) -> &Path {
        self.path.parent().unwrap_or(&self.path)
    }
}

/// The roots under one Claude config dir: its own skills and each installed plugin's.
pub fn claude_roots(config_dir: &Path) -> Vec<Root> {
    let mut out =
        vec![Root { dir: config_dir.join("skills"), origin: Origin::User, plugin: None, plugin_author: None }];
    let list = config_dir.join("plugins/installed_plugins.json");
    let Some(v) = read_json(&list) else { return out };
    let Some(plugins) = v.get("plugins").and_then(|p| p.as_object()) else { return out };
    for (key, installs) in plugins {
        let name = key.split('@').next().unwrap_or(key).to_string();
        let newest = installs.as_array().and_then(|a| a.last());
        let Some(install) = newest.and_then(|i| i.get("installPath")).and_then(|p| p.as_str()) else { continue };
        let install = PathBuf::from(install);
        let manifest = read_json(&install.join(".claude-plugin/plugin.json"));
        let declared = manifest.as_ref().and_then(|m| m.get("name")).and_then(|n| n.as_str());
        let author = manifest.as_ref().and_then(|m| m.pointer("/author/name")).and_then(|n| n.as_str());
        out.push(Root {
            dir: install.join("skills"),
            origin: Origin::Plugin,
            plugin: Some(declared.unwrap_or(&name).to_string()),
            plugin_author: author.map(str::to_string),
        });
    }
    out
}

/// Codex's own skills (its bundled `.system` ones apart) and the shared `~/.agents/skills`.
pub fn codex_roots(codex_dir: &Path, home: &Path) -> Vec<Root> {
    let root = |dir: PathBuf, origin| Root { dir, origin, plugin: None, plugin_author: None };
    vec![
        root(codex_dir.join("skills"), Origin::Codex),
        root(codex_dir.join("skills/.system"), Origin::CodexSystem),
        root(home.join(".agents/skills"), Origin::Codex),
    ]
}

/// A project's skill folders, in the dir a session ran in and each parent up to (not including) `home`.
pub fn project_roots(cwds: &BTreeSet<PathBuf>, home: &Path) -> Vec<Root> {
    let mut dirs = BTreeSet::new();
    for cwd in cwds {
        let mut at = Some(cwd.as_path());
        while let Some(d) = at.filter(|d| d.starts_with(home) && *d != home) {
            dirs.insert(d.to_path_buf());
            at = d.parent();
        }
    }
    let root = |dir: PathBuf| Root { dir, origin: Origin::Project, plugin: None, plugin_author: None };
    dirs.into_iter().flat_map(|d| [root(d.join(".claude/skills")), root(d.join(".agents/skills"))]).collect()
}

/// Every skill under `roots`, once per id: the first root's copy is the skill, and every other place the same id is
/// installed (another Claude account's copy, Codex's, a second link to the same file) is listed in its `copies`, which
/// an edit or an archive must reach too.
pub fn discover(roots: &[Root]) -> Vec<Skill> {
    let mut seen = BTreeSet::new();
    let mut out: Vec<Skill> = Vec::new();
    for root in roots {
        let Ok(entries) = std::fs::read_dir(&root.dir) else { continue };
        let mut dirs: Vec<PathBuf> =
            entries.flatten().map(|e| e.path()).filter(|p| p.join("SKILL.md").is_file()).collect();
        dirs.sort();
        for dir in dirs {
            let path = dir.join("SKILL.md");
            // A root listed twice reads the same folder twice; another path to the same file is another install.
            if !seen.insert(path.clone()) {
                continue;
            }
            let Some(skill) = read_skill(root, &path) else { continue };
            match out.iter_mut().find(|s| s.id == skill.id) {
                Some(first) => {
                    let same_text = skill.text == first.text;
                    first.copies.push(CopyOf { path: skill.path, origin: skill.origin, same_text });
                }
                None => out.push(skill),
            }
        }
    }
    out
}

/// The id of the owner's own skill whose SKILL.md is `path`: its frontmatter name, else its folder's.
pub fn own_id(path: &Path) -> Option<String> {
    let root =
        Root { dir: path.parent()?.parent()?.to_path_buf(), origin: Origin::User, plugin: None, plugin_author: None };
    read_skill(&root, path).map(|s| s.id)
}

fn read_skill(root: &Root, path: &Path) -> Option<Skill> {
    let text = std::fs::read_to_string(path).ok()?;
    let front = Frontmatter::parse(&text);
    let folder = path.parent()?.file_name()?.to_string_lossy().to_string();
    let name = front.get("name").unwrap_or(folder);
    let id = match &root.plugin {
        Some(p) => format!("{p}:{name}"),
        None => name.clone(),
    };
    let license = front.get("license").or_else(|| licence_file(path.parent()?, &root.dir));
    Some(Skill {
        id,
        name,
        origin: root.origin,
        plugin: root.plugin.clone(),
        path: path.to_path_buf(),
        description: front.get("description").unwrap_or_default(),
        bytes: text.len() as u64,
        author: front.get("author").or_else(|| front.get("metadata.author")).or_else(|| root.plugin_author.clone()),
        license,
        copies: Vec::new(),
        text,
    })
}

/// The first line of a LICENSE file in the skill's folder or a parent of it up to its root's parent (a plugin's).
fn licence_file(skill_dir: &Path, root: &Path) -> Option<String> {
    let stop = root.parent().unwrap_or(root);
    let mut at = Some(skill_dir);
    while let Some(dir) = at {
        for name in ["LICENSE", "LICENSE.md", "LICENSE.txt", "LICENCE"] {
            if let Ok(text) = std::fs::read_to_string(dir.join(name)) {
                let first = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("present");
                return Some(first.chars().take(60).collect());
            }
        }
        if dir == stop {
            break;
        }
        at = dir.parent();
    }
    None
}

fn read_json(path: &Path) -> Option<serde_json::Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}
