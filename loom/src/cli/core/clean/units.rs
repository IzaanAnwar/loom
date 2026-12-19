//! loom's own build units in Cargo target folders: who built each one, and which loom can prove unused (CER-919).
//! Nothing here goes by age. A unit is Cargo's output for one crate build (`<profile>/.fingerprint/<name>-<hash>` and
//! every file named `-<hash>` beside it). After each heavy run `lock run heavy` writes which units it built, and for
//! which worktree, to the folder's ledger; only units of that worktree's own workspace crates are written, so shared
//! dependencies are never anyone's to free. A unit is reclaimable when its worktree is gone or its branch merged, or
//! when a newer unit of the same worktree, crate and kind superseded it, and only while no process holds a file of it
//! open and no Cargo build holds its profile. A unit no ledger names stays, counted as "owner unknown".

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Inside a target folder: one `<profile>\t<unit>\t<worktree>` line per unit a heavy run built; the last line wins.
const LEDGER: &str = ".loom-units";
/// Cargo's locks on a profile; held, a build is going.
const CARGO_LOCKS: [&str; 3] = [".cargo-lock", ".cargo-artifact-lock", ".cargo-build-lock"];
/// Where Cargo writes a unit's files in a profile.
const UNIT_DIRS: [&str; 5] = [".fingerprint", "deps", "build", "examples", "incremental"];

/// One unit of one profile.
#[derive(Clone, Debug, PartialEq)]
pub struct Unit {
    pub profile: String,
    /// `<name>-<hash>`.
    pub id: String,
    pub name: String,
    /// The fingerprint's files (`test-lib-loom`, `bin-loom`): what was built.
    pub kinds: Vec<String>,
    /// When Cargo last built it (`invoked.timestamp`).
    pub built: SystemTime,
}

impl Unit {
    fn hash(&self) -> &str {
        self.id.rsplit_once('-').map_or("", |(_, h)| h)
    }
}

/// How the worktree that built a unit stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owner {
    Gone,
    Merged,
    Live,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Reclaimable {
    pub profile: String,
    pub unit: String,
    pub worktree: String,
    pub why: String,
    pub bytes: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scan {
    pub reclaimable: Vec<Reclaimable>,
    /// Bytes of workspace-crate units no ledger line names.
    pub owner_unknown: u64,
    /// Bytes of reclaimable units held back because a process has a file of them open.
    pub in_use: u64,
}

fn split_id(id: &str) -> Option<(&str, &str)> {
    let (name, hash) = id.rsplit_once('-')?;
    (hash.len() == 16 && hash.bytes().all(|b| b.is_ascii_hexdigit()) && !name.is_empty()).then_some((name, hash))
}

fn crate_key(name: &str) -> String {
    name.replace('-', "_")
}

fn is_dir(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok_and(|m| m.is_dir())
}

fn children(dir: &Path) -> Vec<(PathBuf, String)> {
    if !is_dir(dir) {
        return Vec::new();
    }
    let entries = fs::read_dir(dir).into_iter().flatten().flatten();
    entries.map(|e| (e.path(), e.file_name().to_string_lossy().into_owned())).collect()
}

/// The profiles of a target folder: its subfolders with a `.fingerprint`.
fn profiles(target: &Path) -> Vec<String> {
    children(target).into_iter().filter(|(p, _)| is_dir(&p.join(".fingerprint"))).map(|(_, n)| n).collect()
}

/// Every unit in a target folder.
pub fn units(target: &Path) -> Vec<Unit> {
    let mut out = Vec::new();
    for profile in profiles(target) {
        for (dir, id) in children(&target.join(&profile).join(".fingerprint")) {
            let Some((name, _)) = split_id(&id) else { continue };
            let files = children(&dir);
            let built = fs::metadata(dir.join("invoked.timestamp")).and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
            let kinds = files
                .iter()
                .map(|(_, n)| n.clone())
                .filter(|n| n != "invoked.timestamp" && !n.starts_with("dep-") && !n.starts_with("output-") && !n.ends_with(".json"))
                .collect();
            out.push(Unit { profile: profile.clone(), id: id.clone(), name: name.to_string(), kinds, built });
        }
    }
    out
}

/// The files and folders Cargo wrote for `unit`: entries of the profile's unit folders named `…-<hash>` (followed by
/// the end or a dot), and the `build/<package>/<hash>` unit folder of Cargo's newer layout. Never a symlink.
pub fn unit_paths(target: &Path, unit: &Unit) -> Vec<PathBuf> {
    let profile = target.join(&unit.profile);
    let tag = format!("-{}", unit.hash());
    let ours = |n: &str| n.find(&tag).is_some_and(|i| matches!(n.as_bytes().get(i + tag.len()), None | Some(b'.')));
    let mut out: Vec<PathBuf> = UNIT_DIRS
        .iter()
        .flat_map(|d| children(&profile.join(d)))
        .filter(|(_, n)| ours(n))
        .map(|(p, _)| p)
        .collect();
    out.extend(children(&profile.join("build")).into_iter().map(|(p, _)| p.join(unit.hash())).filter(|p| is_dir(p)));
    out.retain(|p| fs::symlink_metadata(p).is_ok_and(|m| !m.file_type().is_symlink()));
    out
}

fn bytes(p: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(p) else { return 0 };
    if meta.is_dir() {
        return children(p).iter().map(|(c, _)| bytes(c)).sum();
    }
    if meta.is_file() { meta.len() } else { 0 }
}

/// The ledger: unit (`<profile>/<unit>`) to the worktree that last built it.
pub fn ledger(target: &Path) -> BTreeMap<(String, String), String> {
    let text = fs::read_to_string(target.join(LEDGER)).unwrap_or_default();
    text.lines()
        .filter_map(|l| {
            let mut parts = l.splitn(3, '\t');
            Some(((parts.next()?.to_string(), parts.next()?.to_string()), parts.next()?.to_string()))
        })
        .filter(|((p, u), w)| !p.contains('/') && split_id(u).is_some() && Path::new(w).is_absolute())
        .collect()
}

/// After a heavy run that started at `since`: the units of `worktree`'s own crates (`members`) that it built go into
/// the ledger. Lines are appended, so two runs ending together don't overwrite each other.
pub fn note_built(target: &Path, worktree: &str, members: &[String], since: SystemTime) -> std::io::Result<usize> {
    let members: BTreeSet<String> = members.iter().map(|m| crate_key(m)).collect();
    let built: Vec<Unit> =
        units(target).into_iter().filter(|u| u.built >= since && members.contains(&crate_key(&u.name))).collect();
    if built.is_empty() || worktree.contains(['\t', '\n']) {
        return Ok(0);
    }
    let mut f = fs::OpenOptions::new().create(true).append(true).open(target.join(LEDGER))?;
    let lines: String = built.iter().map(|u| format!("{}\t{}\t{worktree}\n", u.profile, u.id)).collect();
    f.write_all(lines.as_bytes())?;
    Ok(built.len())
}

/// The crates of the workspace at `worktree` (`cargo metadata`): only their units are a worktree's own.
pub fn workspace_crates(worktree: &Path) -> Vec<String> {
    let out = std::process::Command::new("cargo")
        .args(["metadata", "--no-deps", "--format-version", "1", "--offline"])
        .current_dir(worktree)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output();
    let Some(json) = out.ok().filter(|o| o.status.success()).and_then(|o| serde_json::from_slice::<serde_json::Value>(&o.stdout).ok())
    else {
        return Vec::new();
    };
    crates_in(&json)
}

fn crates_in(metadata: &serde_json::Value) -> Vec<String> {
    let packages = metadata["packages"].as_array().cloned().unwrap_or_default();
    let mut out: BTreeSet<String> = BTreeSet::new();
    for p in &packages {
        out.extend(p["name"].as_str().map(str::to_string));
        for t in p["targets"].as_array().into_iter().flatten() {
            out.extend(t["name"].as_str().map(str::to_string));
        }
    }
    out.into_iter().collect()
}

/// Whether the worktree at `path` built into `target` before (the ledger names it): its next build is warm.
pub fn built_before(target: &Path, worktree: &str) -> bool {
    ledger(target).values().any(|w| w == worktree)
}

/// What in `target` loom can prove unused. `open` is every path held open under it; `owner` says how a worktree
/// stands.
pub fn scan(target: &Path, open: &BTreeSet<PathBuf>, owner: &dyn Fn(&str) -> Owner) -> Scan {
    let ledger = ledger(target);
    let all = units(target);
    let ours: BTreeSet<String> = ledger.keys().filter_map(|(_, u)| split_id(u).map(|(n, _)| crate_key(n))).collect();
    let mut scan = Scan::default();
    let mut by_kind: BTreeMap<(String, String, String, Vec<String>), Vec<&Unit>> = BTreeMap::new();
    for u in &all {
        match ledger.get(&(u.profile.clone(), u.id.clone())) {
            Some(w) => by_kind.entry((w.clone(), u.profile.clone(), crate_key(&u.name), u.kinds.clone())).or_default().push(u),
            None if ours.contains(&crate_key(&u.name)) => {
                scan.owner_unknown += unit_paths(target, u).iter().map(|p| bytes(p)).sum::<u64>();
            }
            None => {}
        }
    }
    let mut states: BTreeMap<String, Owner> = BTreeMap::new();
    for ((worktree, ..), mut group) in by_kind {
        let state = *states.entry(worktree.clone()).or_insert_with(|| owner(&worktree));
        group.sort_by_key(|u| std::cmp::Reverse(u.built));
        for (i, u) in group.iter().enumerate() {
            let why = match state {
                Owner::Gone => "its worktree is gone".to_string(),
                Owner::Merged => "its branch merged".to_string(),
                Owner::Live if i > 0 => format!("superseded by {}", group[0].id),
                Owner::Live => continue,
            };
            let paths = unit_paths(target, u);
            let size: u64 = paths.iter().map(|p| bytes(p)).sum();
            if paths.iter().any(|p| open.iter().any(|o| o.starts_with(p))) {
                scan.in_use += size;
                continue;
            }
            let item = Reclaimable { profile: u.profile.clone(), unit: u.id.clone(), worktree: worktree.clone(), why, bytes: size };
            scan.reclaimable.push(item);
        }
    }
    // A worktree that is gone or merged first: none of its units are needed again.
    scan.reclaimable.sort_by_key(|r| (r.why.starts_with("superseded"), std::cmp::Reverse(r.bytes)));
    scan
}

/// The profile's Cargo locks, all taken, or None while any build holds one: nothing in it is touched then. Kept for as
/// long as the returned files live, so no build starts in the profile while its units go.
fn lock_profile(profile: &Path) -> Option<Vec<File>> {
    let mut held = Vec::new();
    for name in CARGO_LOCKS {
        let path = profile.join(name);
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_file() => {
                let lock = File::options().read(true).write(true).open(&path).ok()?;
                lock.try_lock().ok()?;
                held.push(lock);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            _ => return None,
        }
    }
    Some(held)
}

/// Whether a Cargo build holds any profile under `target`.
pub fn building(target: &Path) -> bool {
    profiles(target).iter().any(|p| lock_profile(&target.join(p)).is_none())
}

/// Removes `items` from `target`, at most until `enough` bytes are freed, each only while its profile's Cargo locks
/// are free and none of its files is open (`open`, read just before); returns the units removed and the bytes freed.
/// The ledger loses their lines.
pub fn free(target: &Path, items: &[Reclaimable], open: &BTreeSet<PathBuf>, enough: u64) -> (Vec<String>, u64) {
    let mut freed = 0;
    let mut removed = Vec::new();
    let mut locks: BTreeMap<String, Option<Vec<File>>> = BTreeMap::new();
    let all = units(target);
    for item in items {
        if freed >= enough {
            break;
        }
        let held = locks.entry(item.profile.clone()).or_insert_with(|| lock_profile(&target.join(&item.profile)));
        let Some(unit) = held.as_ref().and(all.iter().find(|u| u.profile == item.profile && u.id == item.unit)) else {
            continue;
        };
        let paths = unit_paths(target, unit);
        if paths.iter().any(|p| open.iter().any(|o| o.starts_with(p))) {
            continue;
        }
        for p in &paths {
            let size = bytes(p);
            let gone = if is_dir(p) { fs::remove_dir_all(p) } else { fs::remove_file(p) };
            if gone.is_ok() {
                freed += size;
            }
        }
        removed.push(format!("{}/{}", item.profile, item.unit));
    }
    if !removed.is_empty() {
        let _ = forget(target, &removed);
    }
    (removed, freed)
}

/// Drops the ledger lines of removed units (a line appended meanwhile can be lost: that unit then counts as owner
/// unknown and stays, the safe side).
fn forget(target: &Path, removed: &[String]) -> std::io::Result<()> {
    let path = target.join(LEDGER);
    let text = fs::read_to_string(&path)?;
    let kept: String = text
        .lines()
        .filter(|l| {
            let mut p = l.splitn(3, '\t');
            let key = format!("{}/{}", p.next().unwrap_or_default(), p.next().unwrap_or_default());
            !removed.contains(&key)
        })
        .map(|l| format!("{l}\n"))
        .collect();
    let tmp = target.join(format!("{LEDGER}.{}", std::process::id()));
    fs::write(&tmp, kept)?;
    fs::rename(tmp, path)
}

#[cfg(test)]
mod tests;
