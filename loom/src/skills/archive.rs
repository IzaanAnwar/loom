//! Archiving a skill without deleting it. Each account folder that has the skill (`~/.claude`, `~/.codex`, a
//! project's `.claude`) gets one archive entry per operation:
//!
//! ```text
//! <account>/skills-archive/<key>/record.json       what moved, when and why: what a restore follows
//! <account>/skills-archive/<key>/ARCHIVED.md       the same, for a person
//! <account>/skills-archive/<key>/skills/<folder>   each install, moved as it was (a link moves as the link)
//! ```
//!
//! `key` is unique when it is made: free in every chosen account's archive and never used by an archive loom
//! recorded, so `restore <key>` brings back exactly the installs that operation moved (records of two operations
//! under one key are refused). The account folder is held open by handle and every step below it refuses links; no
//! move replaces anything, and a failure part way puts back what had moved. The record stays while anything it names
//! is still in the entry: an entry an undo or a restore could not finish is listed `incomplete`, and `restore`
//! finishes it. An archive applies only the plan a dry run showed (`Plan::hash`). Paths are the accounts' resolved
//! ones, in the plan and in what a restore reports alike. Off macOS and Linux there are no directory handles here
//! yet, so archive and restore are refused there.
//!
//! The owner's earlier hand-made layout (`<account>/skills-archive/<name>` beside `<name>.ARCHIVED.md`) is listed as
//! `legacy` and restored only by `restore_legacy`, into the account's `skills/<name>`: its prose note is never read
//! as a destination.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::held::{HeldDir, Kind};
use super::installed::{Origin, Root, Skill};
use super::record::Change;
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

/// Archive and restore move folders only through directory handles; where there are none, they are refused.
fn handles_supported() -> Result<()> {
    if cfg!(any(target_os = "macos", target_os = "linux")) {
        Ok(())
    } else {
        Err(Error::refused(
            "archive and restore move folders only through directory handles, which loom has on macOS and Linux \
             only: move the folder by hand here",
        ))
    }
}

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
    /// Some folders its record names are no longer in it: an undo or a restore stopped part way; `restore` finishes.
    pub incomplete: bool,
}

/// What a restore moved back, and the entries it had to keep because something else is still in them.
#[derive(Debug, Serialize)]
pub struct Restored {
    pub skill: String,
    pub moved: Vec<Moved>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub kept: Vec<PathBuf>,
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
/// refused: its source would bring it back. `roots` are every chosen skills folder: the key is free in all of them,
/// and none of `used` (the keys of every archive loom recorded).
pub fn plan(skill: &Skill, roots: &[Root], used: &BTreeSet<String>) -> Result<Plan> {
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
        let account = std::fs::canonicalize(&account)?;
        let folders = by_account.entry(account).or_default();
        if !folders.contains(&folder) {
            folders.push(folder);
        }
    }
    let first = by_account.values().flatten().next().cloned().unwrap_or_default();
    let mut archives: Vec<PathBuf> = accounts(roots).iter().map(|a| a.join(ARCHIVE_DIR)).collect();
    archives.extend(by_account.keys().map(|a| a.join(ARCHIVE_DIR)));
    let key = free_key(&first, &archives, used);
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
    handles_supported()?;
    let why = one_line(why);
    let mut done: Vec<Applied> = Vec::new();
    for g in &plan.groups {
        match apply_group(plan, g, &why, now) {
            Ok(a) => done.push(a),
            Err(e) => {
                let left: Vec<String> = done.iter().rev().filter_map(|a| a.undo().err()).collect();
                return Err(with_left(e, &left, &plan.key));
            }
        }
    }
    Ok(())
}

/// `e`, and what an undo could not put back, with how to finish it.
fn with_left(e: Error, left: &[String], key: &str) -> Error {
    if left.is_empty() {
        return e;
    }
    Error::refused(format!(
        "{e}; and could not put everything back: {}. Run `loom skills restore {key} --why \"...\"` once that is \
         cleared",
        left.join("; ")
    ))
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
    /// Moves back what moved and removes the entry; when something can't move back, the entry stays whole, record
    /// and note included, and the error says what is still in it.
    fn undo(&self) -> std::result::Result<(), String> {
        let mut stuck = Vec::new();
        if let Some(inner) = &self.inner {
            for f in self.moved.iter().rev() {
                if let Err(e) = inner.rename_new(f, &self.skills, f) {
                    stuck.push(format!("{} ({e})", inner.join(f).display()));
                }
            }
        }
        if !stuck.is_empty() {
            return Err(stuck.join(", "));
        }
        remove_entry(&self.archive, &self.entry, &self.key).map_err(|e| e.to_string())
    }
}

/// Removes an entry whose skills have all moved out: its empty `skills/` first, then the note, the record and the
/// entry itself. Anything else still in `skills/` keeps the whole entry.
fn remove_entry(archive: &HeldDir, entry: &HeldDir, key: &str) -> Result<()> {
    if entry.kind(SKILLS_DIR)?.is_some() {
        entry.remove_empty_dir(SKILLS_DIR).map_err(|e| {
            Error::refused(format!(
                "{} still holds other files ({e}); the record stays",
                entry.join(SKILLS_DIR).display()
            ))
        })?;
    }
    for f in [NOTE, RECORD] {
        if entry.kind(f)?.is_some() {
            entry.remove_file(f)?;
        }
    }
    archive.remove_empty_dir(key)?;
    Ok(())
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
        let left: Vec<String> = a.undo().err().into_iter().collect();
        return Err(with_left(e, &left, &plan.key));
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
    /// The entry's `skills/`; gone once an earlier restore moved everything out.
    inner: Option<HeldDir>,
    skills: HeldDir,
    record: Record,
    /// The folders still in the entry, to move back.
    pending: Vec<String>,
}

/// Moves back every install the archive `key` moved that is still in it, in every chosen account; nothing moves when
/// any can't. Then each entry goes, unless something else is in it: that one keeps its record (`kept`).
pub fn restore(key: &str, roots: &[Root]) -> Result<Restored> {
    handles_supported()?;
    if !valid_key(key) {
        return Err(Error::usage(format!("{key:?} is no archive key; `loom skills archived` lists them")));
    }
    let mut found: Vec<Found> = Vec::new();
    for account in accounts(roots) {
        if let Some(f) = find(&account, key)? {
            found.push(f);
        }
    }
    let Some(first) = found.first() else {
        return Err(Error::usage(format!("no archived skill {key}; `loom skills archived` lists them")));
    };
    let (skill, at) = (first.record.skill.clone(), first.record.at.clone());
    if found.iter().any(|f| f.record.skill != skill || f.record.at != at) {
        let places: Vec<String> = found.iter().map(|f| f.entry.path().display().to_string()).collect();
        return Err(Error::refused(format!(
            "the archives called {key} come from different operations ({}); restore by hand",
            places.join(", ")
        )));
    }
    let mut back: Vec<(&HeldDir, &HeldDir, &str)> = Vec::new();
    for f in &found {
        let Some(inner) = &f.inner else { continue };
        for name in &f.pending {
            if let Err(e) = inner.rename_new(name, &f.skills, name) {
                for (inner, skills, n) in back.iter().rev() {
                    let _ = skills.rename_new(n, inner, n);
                }
                return Err(e.into());
            }
            back.push((inner, &f.skills, name));
        }
    }
    let mut moved = Vec::new();
    let mut kept = Vec::new();
    for f in &found {
        if let Some(inner) = &f.inner {
            moved.extend(f.pending.iter().map(|n| Moved { from: inner.join(n), to: f.skills.join(n) }));
        }
        if remove_entry(&f.archive, &f.entry, key).is_err() {
            kept.push(f.entry.path().to_path_buf());
        }
    }
    Ok(Restored { skill, moved, kept })
}

/// The archive entry `key` loom wrote in `account`, checked: each folder its record names is still in it with its
/// place in `skills/` free, or already back in `skills/` (an earlier restore or undo moved it).
fn find(account: &Path, key: &str) -> Result<Option<Found>> {
    let Ok(acct) = HeldDir::open(account) else { return Ok(None) };
    let Ok(archive) = acct.child(ARCHIVE_DIR) else { return Ok(None) };
    if archive.kind(key)? != Some(Kind::Dir) {
        return Ok(None);
    }
    let entry = archive.child(key)?;
    let Some(record) = read_record(&entry)? else { return Ok(None) };
    if record.key != key {
        return Err(Error::refused(format!("{} is not an archive record loom wrote", entry.join(RECORD).display())));
    }
    let skills = acct.child(SKILLS_DIR)?;
    let inner = match entry.kind(SKILLS_DIR)? {
        Some(_) => Some(entry.child(SKILLS_DIR)?),
        None => None,
    };
    let mut pending = Vec::new();
    for f in &record.folders {
        let held = match &inner {
            Some(i) => i.kind(f)?.is_some(),
            None => false,
        };
        let back = skills.kind(f)?.is_some();
        match (held, back) {
            (true, true) => {
                return Err(Error::refused(format!("{} exists; move it first", skills.join(f).display())));
            }
            (true, false) => pending.push(f.clone()),
            (false, true) => {}
            (false, false) => {
                let path = entry.join(SKILLS_DIR).join(f);
                return Err(Error::refused(format!("{} is missing; restore by hand", path.display())));
            }
        }
    }
    Ok(Some(Found { archive, entry, inner, skills, record, pending }))
}

/// Writes a record and note for `key` into `entry`, as `fill` does, for tests that build an entry by hand.
#[cfg(test)]
fn write_record_for_test(entry: &Path, key: &str, folders: &[&str]) {
    let record = Record {
        version: RECORD_VERSION,
        key: key.into(),
        skill: key.into(),
        at: "2026-12-18T09:00:00Z".into(),
        why: "why".into(),
        folders: folders.iter().map(|f| f.to_string()).collect(),
    };
    std::fs::write(entry.join(RECORD), serde_json::to_string(&record).unwrap()).unwrap();
    std::fs::write(entry.join(NOTE), "note\n").unwrap();
}

/// The record in an archive entry, checked to be one loom wrote; `None` when the entry has none.
fn read_record(entry: &HeldDir) -> Result<Option<Record>> {
    if entry.kind(RECORD)? != Some(Kind::File) {
        return Ok(None);
    }
    let path = entry.join(RECORD);
    let record: Record = serde_json::from_str(&entry.read(RECORD, TEXT_MAX_BYTES)?)
        .map_err(|e| Error::refused(format!("{}: {e}", path.display())))?;
    if record.version != RECORD_VERSION || !record.folders.iter().all(|f| valid_key(f)) {
        return Err(Error::refused(format!("{} is not an archive record loom wrote", path.display())));
    }
    Ok(Some(record))
}

/// Moves the owner's hand-archived `<name>` (beside its `<name>.ARCHIVED.md`) back to its account's `skills/<name>`,
/// in every chosen account that has one; the note stays, as he wrote it.
pub fn restore_legacy(name: &str, roots: &[Root]) -> Result<Vec<Moved>> {
    handles_supported()?;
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
                        incomplete: false,
                    });
                }
                continue;
            }
            let Ok(entry) = archive.child(&name) else { continue };
            if let Ok(Some(r)) = read_record(&entry)
                && r.key == name
            {
                let inner = entry.child(SKILLS_DIR).ok();
                let held = |f: &String| inner.as_ref().is_some_and(|i| i.kind(f).ok().flatten().is_some());
                out.push(Entry {
                    incomplete: !r.folders.iter().all(held),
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

/// The key of every archive loom recorded: each archive move's destination is `<account>/skills-archive/<key>/...`.
pub fn recorded_keys(changes: &[Change]) -> BTreeSet<String> {
    let destinations = changes.iter().filter(|c| c.change == "archive").flat_map(|c| c.files.iter().skip(1).step_by(2));
    destinations
        .filter_map(|to| {
            let parts: Vec<&std::ffi::OsStr> = Path::new(to).iter().collect();
            let at = parts.iter().rposition(|p| *p == ARCHIVE_DIR)?;
            parts.get(at + 1).and_then(|k| k.to_str()).map(str::to_string)
        })
        .collect()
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

/// The first of `base`, `base-2`, `base-3`… that no archive holds, as an entry or a hand-made note, and that is not
/// in `used`. `base` is cut so the longest of those is still a valid key.
fn free_key(base: &str, archives: &[PathBuf], used: &BTreeSet<String>) -> String {
    let cut: String = base.chars().take(MAX_KEY - SUFFIX_ROOM).collect();
    let base = cut.trim_end_matches(['-', '_', '.']);
    let taken = |k: &str| {
        used.contains(k)
            || archives.iter().any(|a| {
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
    use std::collections::BTreeSet;
    use std::path::{Path, PathBuf};

    use super::{
        ARCHIVE_DIR, Applied, NOTE, RECORD, SKILLS_DIR, free_key, list, restore, valid_key, write_record_for_test,
    };
    use crate::skills::held::HeldDir;
    use crate::skills::installed::{Origin, Root};

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("loom-archive-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::canonicalize(&dir).unwrap()
    }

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
        let dir = temp("free-key");
        let long = "a".repeat(100);
        let none = BTreeSet::new();
        let first = free_key(&long, std::slice::from_ref(&dir), &none);
        std::fs::create_dir_all(dir.join(&first)).unwrap();
        let second = free_key(&long, std::slice::from_ref(&dir), &none);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(valid_key(&first) && valid_key(&second) && first != second, "{first} {second}");
    }

    #[test]
    fn a_key_loom_recorded_is_never_given_again() {
        let dir = temp("used-key");
        let used = BTreeSet::from(["demo".to_string()]);
        let key = free_key("demo", std::slice::from_ref(&dir), &used);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(key, "demo-2", "an archive in a folder not chosen now still holds demo");
    }

    #[cfg(unix)]
    #[test]
    fn an_undo_that_cannot_finish_keeps_the_record_and_restore_finishes_it() {
        let dir = temp("undo");
        let (skills, entry) = (dir.join(SKILLS_DIR), dir.join(ARCHIVE_DIR).join("quiet"));
        let inner = entry.join(SKILLS_DIR);
        for f in ["quiet", "quiet-copy"] {
            std::fs::create_dir_all(inner.join(f)).unwrap();
        }
        write_record_for_test(&entry, "quiet", &["quiet", "quiet-copy"]);
        // Something new took `quiet`'s place while the archive was failing.
        std::fs::create_dir_all(skills.join("quiet")).unwrap();
        let held = |p: &Path| HeldDir::open(p).unwrap();
        let a = Applied {
            skills: held(&skills),
            archive: held(&dir.join(ARCHIVE_DIR)),
            entry: held(&entry),
            inner: Some(held(&inner)),
            key: "quiet".into(),
            moved: vec!["quiet".into(), "quiet-copy".into()],
        };
        assert!(a.undo().is_err());
        assert!(entry.join(RECORD).is_file() && entry.join(NOTE).is_file(), "the record stays while quiet is in it");
        assert!(skills.join("quiet-copy").is_dir() && inner.join("quiet").is_dir());
        let roots = [Root::plain(skills.clone(), Origin::User, None)];
        let found = list(&roots);
        assert_eq!((found.len(), found[0].incomplete), (1, true));
        std::fs::remove_dir(skills.join("quiet")).unwrap();
        let r = restore("quiet", &roots).unwrap();
        let back: Vec<PathBuf> = r.moved.iter().map(|m| m.to.clone()).collect();
        assert_eq!(back, [skills.join("quiet")], "only what was still in the entry moves");
        assert!(r.kept.is_empty() && !entry.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
