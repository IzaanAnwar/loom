//! Archiving a skill without deleting it, in the layout the owner uses by hand: each install's folder (or link)
//! moves from `<account>/skills/<folder>` to `<account>/skills-archive/<key>`, and beside it
//! `<key>.ARCHIVED.md` says when, why and where it goes back:
//!
//! ```text
//! # Archived 2026-12-18
//!
//! <why>
//! Restore: move this folder back to <account>/skills/<folder>
//! ```
//!
//! `key` is the folder's name, with `-2`, `-3`… when an earlier archive holds it; one archive gives every install
//! the same key, so `restore <key>` brings them all back. Names come only from folder names checked to be one plain
//! path component, never from a skill's frontmatter, and a restore goes back only into the skills folder beside the
//! archive: a note naming any other place is refused. No folder on the way may be a link, and no move replaces
//! anything.

use std::io::Write;
use std::path::{Path, PathBuf};

use serde::Serialize;

use super::installed::{Origin, Root, Skill};
use crate::clock::Ts;
use crate::error::{Error, Result};

pub const ARCHIVE_DIR: &str = "skills-archive";
const NOTE_SUFFIX: &str = ".ARCHIVED.md";
const RESTORE_LINE: &str = "Restore: move this folder back to ";
const MAX_KEY: usize = 100;

#[derive(Debug, Serialize)]
pub struct Moved {
    pub from: PathBuf,
    pub to: PathBuf,
    /// The archive's note, beside the archived folder.
    pub note: PathBuf,
    /// The folder was a link: the folder it points to stays where it is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link_to: Option<PathBuf>,
}

/// What an archive moved, or (a dry run) would move.
#[derive(Debug, Serialize)]
pub struct Archived {
    pub key: String,
    pub moved: Vec<Moved>,
}

/// One archived entry: a folder in a `skills-archive` with its note.
#[derive(Debug, Serialize)]
pub struct Entry {
    pub key: String,
    pub path: PathBuf,
    /// Where a restore puts it.
    pub restores_to: PathBuf,
    pub why: String,
}

/// A name that is one plain path component: letters, digits, `-`, `_` and `.`, starting with a letter or digit.
pub fn valid_key(name: &str) -> bool {
    let mut chars = name.chars();
    name.len() <= MAX_KEY
        && chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && chars.all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
        && !name.contains("..")
}

/// Moves `skill` and every install of it in the owner's own folders to their archives, all under one key. A
/// plugin's or a tool's skill is refused: its source would bring it back. A dry run checks and plans the same and
/// moves nothing.
pub fn archive(skill: &Skill, why: &str, now: Ts, dry_run: bool) -> Result<Archived> {
    if !skill.origin.owned() {
        return Err(Error::refused(format!(
            "{} comes from {} ({}); change it at its source, or turn it off there",
            skill.id,
            skill.plugin.as_deref().unwrap_or("a tool's own skills"),
            skill.path.display()
        )));
    }
    let installs = std::iter::once((skill.path.as_path(), skill.origin))
        .chain(skill.copies.iter().map(|c| (c.path.as_path(), c.origin)))
        .filter(|(_, origin)| origin.owned());
    let mut places: Vec<Place> = Vec::new();
    for (file, _) in installs {
        let p = Place::of(file)?;
        if places.iter().any(|q| q.archive == p.archive) {
            return Err(Error::refused(format!(
                "{} is installed twice beside {}; archive one by hand first",
                skill.id,
                p.entry.display()
            )));
        }
        places.push(p);
    }
    let key = free_key(&places[0].folder, &places);
    let moved: Vec<Moved> = places
        .iter()
        .map(|p| Moved {
            from: p.entry.clone(),
            to: p.archive.join(&key),
            note: note_path(&p.archive, &key),
            link_to: std::fs::read_link(&p.entry).ok(),
        })
        .collect();
    if !dry_run {
        let date = now.to_string();
        let why = one_line(why);
        for (n, m) in moved.iter().enumerate() {
            if let Err(e) = move_one(m, &date[..10], &why) {
                undo(&moved[..n]);
                return Err(e);
            }
        }
    }
    Ok(Archived { key, moved })
}

/// Moves every archived entry called `key` under the owner's skills folders in `roots` back where it came from;
/// nothing moves when any of them can't.
pub fn restore(key: &str, roots: &[Root]) -> Result<Vec<Moved>> {
    if !valid_key(key) {
        return Err(Error::usage(format!("{key:?} is no archive key; `loom skills archived` lists them")));
    }
    let mut plan = Vec::new();
    for skills in owned_dirs(roots) {
        let archive = archive_of(&skills);
        let from = archive.join(key);
        if std::fs::symlink_metadata(&from).is_err() {
            continue;
        }
        no_links(&[skills.as_path(), parent(&skills), archive.as_path()])?;
        let note = note_path(&archive, key);
        let to = restores_to(&note, &skills)?;
        if std::fs::symlink_metadata(&to).is_ok() {
            return Err(Error::refused(format!("{} exists; move it first", to.display())));
        }
        plan.push(Moved { from, to, note, link_to: None });
    }
    if plan.is_empty() {
        return Err(Error::usage(format!("no archived skill {key}; `loom skills archived` lists them")));
    }
    for (n, m) in plan.iter().enumerate() {
        if let Err(e) = crate::sys::rename_new(&m.from, &m.to) {
            for done in &plan[..n] {
                let _ = crate::sys::rename_new(&done.to, &done.from);
            }
            return Err(e.into());
        }
    }
    for m in &plan {
        let _ = std::fs::remove_file(&m.note);
    }
    Ok(plan)
}

/// Every archived entry with a note under the owner's skills folders in `roots`.
pub fn list(roots: &[Root]) -> Vec<Entry> {
    let mut out = Vec::new();
    for skills in owned_dirs(roots) {
        let archive = archive_of(&skills);
        let Ok(found) = std::fs::read_dir(&archive) else { continue };
        let mut keys: Vec<String> = found
            .flatten()
            .filter_map(|e| e.file_name().to_str()?.strip_suffix(NOTE_SUFFIX).map(str::to_string))
            .filter(|k| valid_key(k))
            .collect();
        keys.sort();
        for key in keys {
            let path = archive.join(&key);
            let note = note_path(&archive, &key);
            let (Ok(_), Ok(to)) = (std::fs::symlink_metadata(&path), restores_to(&note, &skills)) else { continue };
            let text = std::fs::read_to_string(&note).unwrap_or_default();
            let why = text
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty() && !l.starts_with('#') && !l.starts_with(RESTORE_LINE))
                .unwrap_or("");
            out.push(Entry { key, path, restores_to: to, why: why.chars().take(200).collect() });
        }
    }
    out
}

/// Where one install sits: `<account>/skills/<folder>`, and the archive beside its skills folder.
struct Place {
    entry: PathBuf,
    folder: String,
    archive: PathBuf,
}

impl Place {
    fn of(skill_file: &Path) -> Result<Place> {
        let entry = parent(skill_file).to_path_buf();
        let skills = parent(&entry);
        let folder = entry.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string();
        if !valid_key(&folder) {
            return Err(Error::refused(format!("{}: its folder name is not a plain name", entry.display())));
        }
        let archive = archive_of(skills);
        no_links(&[skills, parent(skills), archive.as_path()])?;
        Ok(Place { entry, folder, archive })
    }
}

/// The first of `base`, `base-2`, `base-3`… free in every place's archive, note included.
fn free_key(base: &str, places: &[Place]) -> String {
    let taken = |p: &Path| std::fs::symlink_metadata(p).is_ok();
    let free = |k: &str| places.iter().all(|p| !taken(&p.archive.join(k)) && !taken(&note_path(&p.archive, k)));
    if free(base) {
        return base.to_string();
    }
    (2..).map(|n| format!("{base}-{n}")).find(|k| free(k)).unwrap_or_default()
}

/// The note first, created new so it replaces nothing; then the move, which replaces nothing either. A move that
/// fails takes its note back; an archive cut off between the two leaves the skill where it was and a note to remove.
fn move_one(m: &Moved, date: &str, why: &str) -> Result<()> {
    let archive = parent(&m.to);
    match std::fs::create_dir(archive) {
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(e.into()),
        _ => no_links(&[archive])?,
    }
    let text = format!("# Archived {date}\n\n{why}\n{RESTORE_LINE}{}\n", m.from.display());
    let mut note = std::fs::OpenOptions::new().write(true).create_new(true).open(&m.note)?;
    let written = note.write_all(text.as_bytes()).and_then(|()| note.sync_all());
    drop(note);
    if let Err(e) = written.and_then(|()| crate::sys::rename_new(&m.from, &m.to)) {
        let _ = std::fs::remove_file(&m.note);
        return Err(e.into());
    }
    Ok(())
}

fn undo(done: &[Moved]) {
    for m in done {
        if crate::sys::rename_new(&m.to, &m.from).is_ok() {
            let _ = std::fs::remove_file(&m.note);
        }
    }
}

/// Where a note says its folder goes back: only the skills folder beside the archive, under a plain name.
fn restores_to(note: &Path, skills: &Path) -> Result<PathBuf> {
    let meta = std::fs::symlink_metadata(note)
        .map_err(|_| Error::refused(format!("{} is missing; restore by hand", note.display())))?;
    if !meta.is_file() {
        return Err(Error::refused(format!("{} is not a plain file", note.display())));
    }
    let text = std::fs::read_to_string(note)?;
    let said = text.lines().rev().find_map(|l| l.trim().strip_prefix(RESTORE_LINE)).map(|p| PathBuf::from(p.trim()));
    let folder = said.as_deref().filter(|p| parent(p) == skills).and_then(Path::file_name).and_then(|f| f.to_str());
    match folder.filter(|f| valid_key(f)) {
        Some(f) => Ok(skills.join(f)),
        None => Err(Error::refused(format!(
            "{} does not name a folder in {}; restore by hand",
            note.display(),
            skills.display()
        ))),
    }
}

fn no_links(dirs: &[&Path]) -> Result<()> {
    for d in dirs {
        if std::fs::symlink_metadata(d).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(Error::refused(format!("{} is a link; archive and restore never go through one", d.display())));
        }
    }
    Ok(())
}

/// The owner's skills folders among `roots`, once each.
fn owned_dirs(roots: &[Root]) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> =
        roots.iter().filter(|r| r.origin.owned() && r.origin != Origin::CodexSystem).map(|r| r.dir.clone()).collect();
    dirs.sort();
    dirs.dedup();
    dirs
}

/// `<skills folder>/../skills-archive`.
fn archive_of(skills: &Path) -> PathBuf {
    parent(skills).join(ARCHIVE_DIR)
}

fn note_path(archive: &Path, key: &str) -> PathBuf {
    archive.join(format!("{key}{NOTE_SUFFIX}"))
}

fn parent(p: &Path) -> &Path {
    p.parent().unwrap_or(p)
}

/// The reason as one line, so it can't pass for the note's restore line.
fn one_line(why: &str) -> String {
    why.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::valid_key;

    #[test]
    fn keys_are_one_plain_component() {
        for k in ["demo", "demo-2", "a.b_c", "v2"] {
            assert!(valid_key(k), "{k}");
        }
        for k in ["", "..", "../x", "a/b", ".hidden", "-x", "a..b", "x\\y", "é", &"a".repeat(101)] {
            assert!(!valid_key(k), "{k}");
        }
    }
}
