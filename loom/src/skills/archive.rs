//! Archiving a skill without deleting it: its folder (and each copy of it in the owner's folders) moves to
//! `skills-archive/` beside the skills folder it was in, with a note saying where from, why and how to bring it
//! back. Restoring moves each back to where the note says.

use std::path::{Path, PathBuf};

use serde::Serialize;

use super::installed::{Root, Skill};
use crate::error::{Error, Result};

const ARCHIVE_DIR: &str = "skills-archive";
pub const NOTE: &str = "ARCHIVED.md";
const FROM: &str = "From: ";

#[derive(Debug, Serialize)]
pub struct Moved {
    pub from: PathBuf,
    pub to: PathBuf,
    /// The folder was a link: the folder it points to stays where it is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link_to: Option<PathBuf>,
}

/// Moves `skill` and its copies in the owner's folders to their archives. A plugin's or a tool's skill is refused:
/// its source would bring it back.
pub fn archive(skill: &Skill, why: &str) -> Result<Vec<Moved>> {
    if !skill.origin.owned() {
        return Err(Error::refused(format!(
            "{} comes from {} ({}); change it at its source, or turn it off there",
            skill.id,
            skill.plugin.as_deref().unwrap_or("a tool's own skills"),
            skill.path.display()
        )));
    }
    let owned_copies = skill.copies.iter().filter(|c| c.origin.owned()).map(|c| c.path.as_path());
    let mut moved = Vec::new();
    for file in std::iter::once(skill.path.as_path()).chain(owned_copies) {
        let from = file.parent().unwrap_or(file).to_path_buf();
        let to = free_slot(&archive_dir(&from), &skill.name);
        std::fs::create_dir_all(to.parent().unwrap_or(&to))?;
        let link_to = std::fs::read_link(&from).ok();
        std::fs::rename(&from, &to)?;
        let note = format!(
            "# Archived skill\n\n{FROM}{}\nWhy: {why}\nRestore: `loom skills restore {} --why \"<why>\"`\n",
            from.display(),
            skill.id
        );
        if link_to.is_none() {
            std::fs::write(to.join(NOTE), note)?;
        } else {
            std::fs::write(to.with_extension("archived.md"), note)?;
        }
        moved.push(Moved { from, to, link_to });
    }
    Ok(moved)
}

/// Moves every archived copy of the skill called `name` under `roots` back where its note says it was; nothing
/// moves when any of those places is taken.
pub fn restore(name: &str, roots: &[Root]) -> Result<Vec<Moved>> {
    let mut plan = Vec::new();
    for root in roots.iter().filter(|r| r.origin.owned()) {
        let archived = archive_dir(&root.dir.join(name)).join(name);
        let link = archived.is_symlink();
        let note_file = if link { archived.with_extension("archived.md") } else { archived.join(NOTE) };
        let Ok(note) = std::fs::read_to_string(&note_file) else { continue };
        let from = note.lines().find_map(|l| l.strip_prefix(FROM)).map(PathBuf::from).unwrap_or(root.dir.join(name));
        if from.exists() || from.is_symlink() {
            return Err(Error::refused(format!("{} exists; move it first", from.display())));
        }
        // A folder's note moves with it; a link's sits beside where the link was.
        let note_after = if link { note_file } else { from.join(NOTE) };
        plan.push((archived, from, note_after));
    }
    if plan.is_empty() {
        return Err(Error::usage(format!("no archived skill {name}")));
    }
    let mut moved = Vec::new();
    for (archived, from, note_after) in plan {
        std::fs::rename(&archived, &from)?;
        std::fs::remove_file(note_after)?;
        moved.push(Moved { from: archived, to: from, link_to: None });
    }
    Ok(moved)
}

/// `<skills folder>/../skills-archive`.
fn archive_dir(skill_dir: &Path) -> PathBuf {
    let skills = skill_dir.parent().unwrap_or(skill_dir);
    skills.parent().unwrap_or(skills).join(ARCHIVE_DIR)
}

/// `dir/name`, or `dir/name-2` and on when an earlier archive holds the name.
fn free_slot(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() && !first.is_symlink() {
        return first;
    }
    (2..).map(|n| dir.join(format!("{name}-{n}"))).find(|p| !p.exists() && !p.is_symlink()).unwrap_or(first)
}
