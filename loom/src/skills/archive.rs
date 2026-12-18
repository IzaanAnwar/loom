//! Archiving a skill without deleting it. Each account folder that has the skill (`~/.claude`, `~/.codex`, a
//! project's `.claude`) gets one archive entry per operation:
//!
//! ```text
//! <account>/skills-archive/<key>/record.json       what moved, when and why: what a restore follows
//! <account>/skills-archive/<key>/ARCHIVED.md       the same, for a person
//! <account>/skills-archive/<key>/skills/<folder>   each install, moved as it was (a link moves as the link)
//! ```
//!
//! `key` is unique across every chosen account's archive when it is made, so `restore <key>` brings back exactly the
//! installs that operation moved. The account folder is held open by handle and every step below it refuses links;
//! no move replaces anything, and a failure part way puts back what had moved. An archive applies only the plan a dry
//! run showed (`Plan::hash`).
//!
//! The owner's earlier hand-made layout (`<account>/skills-archive/<name>` beside `<name>.ARCHIVED.md`) is listed as
//! `legacy` and restored only by `restore_legacy`, into the account's `skills/<name>`: its prose note is never read
//! as a destination.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::held::{HeldDir, Kind};
use super::installed::{Origin, Root, Skill};
use crate::clock::Ts;
use crate::error::{Error, Result};

pub const ARCHIVE_DIR: &str = "skills-archive";
const SKILLS_DIR: &str = "skills";
const RECORD: &str = "record.json";
const NOTE: &str = "ARCHIVED.md";
const LEGACY_NOTE_SUFFIX: &str = ".ARCHIVED.md";
const RECORD_VERSION: u32 = 1;
/// A record or note longer than this is not one loom wrote.
const TEXT_MAX_BYTES: u64 = 64 * 1024;
const MAX_KEY: usize = 100;
/// Room kept at a key's end for `-N` when an earlier archive holds its base.
const SUFFIX_ROOM: usize = 6;

/// One account folder's part of an archive: the installs in its `skills/` that move.
#[derive(Clone, Debug, Serialize)]
pub struct Group {
    pub account: PathBuf,
    pub folders: Vec<String>,
}

/// What an archive will move. `hash` names exactly this plan: an archive is given it back and refuses a plan that
/// has changed since (an install added, a key taken).
#[derive(Clone, Debug, Serialize)]
pub struct Plan {
    pub key: String,
    pub skill: String,
    pub groups: Vec<Group>,
    pub hash: String,
}

impl Plan {
    /// Each install's place now and in the archive.
    pub fn moves(&self) -> Vec<Moved> {
        let mut out = Vec::new();
        for g in &self.groups {
            for f in &g.folders {
                out.push(Moved {
                    from: g.account.join(SKILLS_DIR).join(f),
                    to: g.account.join(ARCHIVE_DIR).join(&self.key).join(SKILLS_DIR).join(f),
                });
            }
        }
        out
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Moved {
    pub from: PathBuf,
    pub to: PathBuf,
}

/// What `record.json` says.
#[derive(Debug, Serialize, Deserialize)]
struct Record {
    version: u32,
    key: String,
    skill: String,
    at: String,
    why: String,
    folders: Vec<String>,
}

/// One archived entry, as `list` finds it.
#[derive(Debug, Serialize)]
pub struct Entry {
    pub key: String,
    /// The skill's id, from the record; empty for a legacy entry.
    pub skill: String,
    pub account: PathBuf,
    pub folders: Vec<String>,
    pub why: String,
    /// The owner's hand-made layout: restored with `restore_legacy`.
    pub legacy: bool,
}

/// What a restore moved back.
#[derive(Debug, Serialize)]
pub struct Restored {
    pub skill: String,
    pub moved: Vec<Moved>,
}

/// A name that is one plain path component: letters, digits, `-`, `_` and `.`, starting with a letter or digit.
pub fn valid_key(name: &str) -> bool {
    let mut chars = name.chars();
    name.len() <= MAX_KEY
        && chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && chars.all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
        && !name.contains("..")
}

/// The plan to archive `skill` and every install of it in the owner's own folders. A plugin's or a tool's skill is
/// refused: its source would bring it back. `roots` are every chosen skills folder: the key is free in all of them.
pub fn plan(skill: &Skill, roots: &[Root]) -> Result<Plan> {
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
    let mut by_account: BTreeMap<PathBuf, Vec<String>> = BTreeMap::new();
    for (file, _) in installs {
        let (account, folder) = place(file)?;
        let folders = by_account.entry(account).or_default();
        if !folders.contains(&folder) {
            folders.push(folder);
        }
    }
    let first = by_account.values().flatten().next().cloned().unwrap_or_default();
    let mut archives: Vec<PathBuf> = accounts(roots).iter().map(|a| a.join(ARCHIVE_DIR)).collect();
    archives.extend(by_account.keys().map(|a| a.join(ARCHIVE_DIR)));
    let key = free_key(&first, &archives);
    let groups: Vec<Group> = by_account.into_iter().map(|(account, folders)| Group { account, folders }).collect();
    let mut hasher = Sha256::new();
    hasher.update(format!("{key}\n{}\n", skill.id));
    for g in &groups {
        hasher.update(format!("{}\t{}\n", g.account.display(), g.folders.join("\t")));
    }
    let hash = hasher.finalize().iter().take(8).map(|b| format!("{b:02x}")).collect();
    Ok(Plan { key, skill: skill.id.clone(), groups, hash })
}

/// Moves what `plan` lists, each account's installs into one new archive entry; nothing stays moved when any part
/// fails.
pub fn apply(plan: &Plan, why: &str, now: Ts) -> Result<()> {
    let why = one_line(why);
    let mut done: Vec<Applied> = Vec::new();
    for g in &plan.groups {
        match apply_group(plan, g, &why, now) {
            Ok(a) => done.push(a),
            Err(e) => {
                done.iter().rev().for_each(Applied::undo);
                return Err(e);
            }
        }
    }
    Ok(())
}

/// One account's archive entry as it is being made, held so it can be taken back.
struct Applied {
    skills: HeldDir,
    archive: HeldDir,
    entry: HeldDir,
    inner: Option<HeldDir>,
    key: String,
    moved: Vec<String>,
}

impl Applied {
    fn undo(&self) {
        if let Some(inner) = &self.inner {
            for f in self.moved.iter().rev() {
                let _ = inner.rename_new(f, &self.skills, f);
            }
        }
        let _ = self.entry.remove_empty_dir(SKILLS_DIR);
        let _ = self.entry.remove_file(NOTE);
        let _ = self.entry.remove_file(RECORD);
        let _ = self.archive.remove_empty_dir(&self.key);
    }
}

fn apply_group(plan: &Plan, g: &Group, why: &str, now: Ts) -> Result<Applied> {
    let account = HeldDir::open(&g.account)?;
    let skills = account.child(SKILLS_DIR)?;
    for f in &g.folders {
        if skills.kind(f)?.is_none() {
            return Err(Error::refused(format!("{} is gone; run the dry run again", skills.join(f).display())));
        }
    }
    let archive = account.child_or_new(ARCHIVE_DIR)?;
    let entry = archive.new_child(&plan.key).map_err(|e| match e.kind() {
        std::io::ErrorKind::AlreadyExists => {
            Error::refused(format!("{} exists; run the dry run again", archive.join(&plan.key).display()))
        }
        _ => e.into(),
    })?;
    let mut a = Applied { skills, archive, entry, inner: None, key: plan.key.clone(), moved: Vec::new() };
    if let Err(e) = fill(&mut a, plan, g, why, now) {
        a.undo();
        return Err(e);
    }
    Ok(a)
}

/// The record and the note first, then each move.
fn fill(a: &mut Applied, plan: &Plan, g: &Group, why: &str, now: Ts) -> Result<()> {
    let at = now.to_string();
    let record = Record {
        version: RECORD_VERSION,
        key: plan.key.clone(),
        skill: plan.skill.clone(),
        at: at.clone(),
        why: why.to_string(),
        folders: g.folders.clone(),
    };
    let json = serde_json::to_string_pretty(&record).map_err(|e| Error::internal(e.to_string()))?;
    a.entry.write_new(RECORD, json.as_bytes())?;
    let note = format!(
        "# Archived {}: {}\n\n{why}\n\nRestore with: loom skills restore {} --why \"<why>\"\n",
        &at[..10],
        plan.skill,
        plan.key
    );
    a.entry.write_new(NOTE, note.as_bytes())?;
    let inner = a.inner.insert(a.entry.new_child(SKILLS_DIR)?);
    for f in &g.folders {
        a.skills.rename_new(f, inner, f)?;
        a.moved.push(f.clone());
    }
    Ok(())
}

/// One account's archive entry a restore found, checked and ready to move back.
struct Found {
    archive: HeldDir,
    entry: HeldDir,
    inner: HeldDir,
    skills: HeldDir,
    record: Record,
}

/// Moves back every install the archive `key` moved, in every chosen account; nothing moves when any can't.
pub fn restore(key: &str, roots: &[Root]) -> Result<Restored> {
    if !valid_key(key) {
        return Err(Error::usage(format!("{key:?} is no archive key; `loom skills archived` lists them")));
    }
    let mut found: Vec<Found> = Vec::new();
    for account in accounts(roots) {
        if let Some(f) = find(&account, key)? {
            found.push(f);
        }
    }
    let Some(skill) = found.first().map(|f| f.record.skill.clone()) else {
        return Err(Error::usage(format!("no archived skill {key}; `loom skills archived` lists them")));
    };
    if found.iter().any(|f| f.record.skill != skill) {
        return Err(Error::refused(format!("the archives called {key} hold different skills; restore by hand")));
    }
    let mut back: Vec<(&HeldDir, &HeldDir, &str)> = Vec::new();
    for f in &found {
        for name in &f.record.folders {
            if let Err(e) = f.inner.rename_new(name, &f.skills, name) {
                for (inner, skills, n) in back.iter().rev() {
                    let _ = skills.rename_new(n, inner, n);
                }
                return Err(e.into());
            }
            back.push((&f.inner, &f.skills, name));
        }
    }
    let mut moved = Vec::new();
    for f in &found {
        let _ = f.entry.remove_empty_dir(SKILLS_DIR);
        let _ = f.entry.remove_file(NOTE);
        let _ = f.entry.remove_file(RECORD);
        let _ = f.archive.remove_empty_dir(key);
        moved.extend(f.record.folders.iter().map(|n| Moved { from: f.inner.join(n), to: f.skills.join(n) }));
    }
    Ok(Restored { skill, moved })
}

/// The archive entry `key` loom wrote in `account`, checked: every install it moved is still there and its place in
/// `skills/` is free.
fn find(account: &Path, key: &str) -> Result<Option<Found>> {
    let Ok(acct) = HeldDir::open(account) else { return Ok(None) };
    let Ok(archive) = acct.child(ARCHIVE_DIR) else { return Ok(None) };
    if archive.kind(key)? != Some(Kind::Dir) {
        return Ok(None);
    }
    let entry = archive.child(key)?;
    if entry.kind(RECORD)? != Some(Kind::File) {
        return Ok(None);
    }
    let path = entry.join(RECORD);
    let record: Record = serde_json::from_str(&entry.read(RECORD, TEXT_MAX_BYTES)?)
        .map_err(|e| Error::refused(format!("{}: {e}", path.display())))?;
    if record.version != RECORD_VERSION || record.key != key || !record.folders.iter().all(|f| valid_key(f)) {
        return Err(Error::refused(format!("{} is not an archive record loom wrote", path.display())));
    }
    let skills = acct.child(SKILLS_DIR)?;
    let inner = entry.child(SKILLS_DIR)?;
    for f in &record.folders {
        if inner.kind(f)?.is_none() {
            return Err(Error::refused(format!("{} is missing; restore by hand", inner.join(f).display())));
        }
        if skills.kind(f)?.is_some() {
            return Err(Error::refused(format!("{} exists; move it first", skills.join(f).display())));
        }
    }
    Ok(Some(Found { archive, entry, inner, skills, record }))
}

/// Moves the owner's hand-archived `<name>` (beside its `<name>.ARCHIVED.md`) back to its account's `skills/<name>`,
/// in every chosen account that has one; the note stays, as he wrote it.
pub fn restore_legacy(name: &str, roots: &[Root]) -> Result<Vec<Moved>> {
    if !valid_key(name) {
        return Err(Error::usage(format!("{name:?} is no archived folder name")));
    }
    let mut plan: Vec<(HeldDir, HeldDir)> = Vec::new();
    for account in accounts(roots) {
        let Ok(acct) = HeldDir::open(&account) else { continue };
        let Ok(archive) = acct.child(ARCHIVE_DIR) else { continue };
        let note = format!("{name}{LEGACY_NOTE_SUFFIX}");
        if archive.kind(&note)? != Some(Kind::File) || archive.kind(name)?.is_none() {
            continue;
        }
        let skills = acct.child(SKILLS_DIR)?;
        if skills.kind(name)?.is_some() {
            return Err(Error::refused(format!("{} exists; move it first", skills.join(name).display())));
        }
        plan.push((archive, skills));
    }
    if plan.is_empty() {
        return Err(Error::usage(format!("no hand-archived {name}; `loom skills archived` lists them")));
    }
    let mut out: Vec<Moved> = Vec::new();
    for (n, (archive, skills)) in plan.iter().enumerate() {
        if let Err(e) = archive.rename_new(name, skills, name) {
            for (a, s) in plan[..n].iter().rev() {
                let _ = s.rename_new(name, a, name);
            }
            return Err(e.into());
        }
        out.push(Moved { from: archive.join(name), to: skills.join(name) });
    }
    Ok(out)
}

/// Every archived entry in the chosen accounts: loom's, and the owner's hand-made ones as `legacy`.
pub fn list(roots: &[Root]) -> Vec<Entry> {
    let mut out = Vec::new();
    for account in accounts(roots) {
        let Ok(archive) = HeldDir::open(&account).and_then(|a| a.child(ARCHIVE_DIR)) else { continue };
        for name in archive.names().unwrap_or_default() {
            if let Some(key) = name.strip_suffix(LEGACY_NOTE_SUFFIX) {
                if valid_key(key) && archive.kind(key).ok().flatten().is_some() {
                    let text = archive.read(&name, TEXT_MAX_BYTES).unwrap_or_default();
                    let why = text.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('#'));
                    out.push(Entry {
                        key: key.to_string(),
                        skill: String::new(),
                        account: account.clone(),
                        folders: vec![key.to_string()],
                        why: why.unwrap_or("").chars().take(200).collect(),
                        legacy: true,
                    });
                }
                continue;
            }
            let record = archive.child(&name).and_then(|e| e.read(RECORD, TEXT_MAX_BYTES)).ok();
            if let Some(r) = record.and_then(|t| serde_json::from_str::<Record>(&t).ok()).filter(|r| r.key == name) {
                out.push(Entry {
                    key: r.key,
                    skill: r.skill,
                    account: account.clone(),
                    folders: r.folders,
                    why: r.why.chars().take(200).collect(),
                    legacy: false,
                });
            }
        }
    }
    out
}

/// The account folder and the folder name of an install: `<account>/skills/<folder>/SKILL.md`.
fn place(skill_file: &Path) -> Result<(PathBuf, String)> {
    let entry = skill_file.parent().unwrap_or(skill_file);
    let skills = entry.parent().unwrap_or(entry);
    let folder = entry.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string();
    if !valid_key(&folder) {
        return Err(Error::refused(format!("{}: its folder name is not a plain name", entry.display())));
    }
    if skills.file_name().and_then(|n| n.to_str()) != Some(SKILLS_DIR) {
        return Err(Error::refused(format!("{} is not in a skills folder", entry.display())));
    }
    Ok((skills.parent().unwrap_or(skills).to_path_buf(), folder))
}

/// The first of `base`, `base-2`, `base-3`… that no archive holds, as an entry or a hand-made note. `base` is cut
/// so the longest of those is still a valid key.
fn free_key(base: &str, archives: &[PathBuf]) -> String {
    let cut: String = base.chars().take(MAX_KEY - SUFFIX_ROOM).collect();
    let base = cut.trim_end_matches(['-', '_', '.']);
    let taken = |k: &str| {
        archives.iter().any(|a| {
            std::fs::symlink_metadata(a.join(k)).is_ok()
                || std::fs::symlink_metadata(a.join(format!("{k}{LEGACY_NOTE_SUFFIX}"))).is_ok()
        })
    };
    if !taken(base) {
        return base.to_string();
    }
    (2..).map(|n| format!("{base}-{n}")).find(|k| !taken(k)).unwrap_or_default()
}

/// The account folders of the owner's skills folders among `roots`, once each.
fn accounts(roots: &[Root]) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = roots
        .iter()
        .filter(|r| r.origin.owned() && r.origin != Origin::CodexSystem)
        .filter(|r| r.dir.file_name().and_then(|n| n.to_str()) == Some(SKILLS_DIR))
        .filter_map(|r| r.dir.parent().map(Path::to_path_buf))
        .collect();
    dirs.sort();
    dirs.dedup();
    dirs
}

/// The reason as one line.
fn one_line(why: &str) -> String {
    why.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::{free_key, valid_key};

    #[test]
    fn keys_are_one_plain_component() {
        for k in ["demo", "demo-2", "a.b_c", "v2"] {
            assert!(valid_key(k), "{k}");
        }
        for k in ["", "..", "../x", "a/b", ".hidden", "-x", "a..b", "x\\y", "é", &"a".repeat(101)] {
            assert!(!valid_key(k), "{k}");
        }
    }

    #[test]
    fn a_long_folder_still_gets_a_valid_second_key() {
        let dir = std::env::temp_dir().join(format!("loom-free-key-{}", std::process::id()));
        let long = "a".repeat(100);
        let first = free_key(&long, std::slice::from_ref(&dir));
        std::fs::create_dir_all(dir.join(&first)).unwrap();
        let second = free_key(&long, std::slice::from_ref(&dir));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(valid_key(&first) && valid_key(&second) && first != second, "{first} {second}");
    }
}
