//! loom's own build units in Cargo target folders: who built each one, and which loom can prove unused (CER-919).
//! Nothing here goes by age. A unit is Cargo's output for one crate build (`<profile>/.fingerprint/<name>-<hash>` and
//! every file named `-<hash>` beside it). After each heavy run `lock run heavy` writes which units it built, and for
//! which worktree, to the folder's ledger; only units of that worktree's own workspace crates are written, so shared
//! dependencies are never anyone's to free. A unit is reclaimable when its worktree is gone or its branch merged, or
//! when a newer unit of the same worktree, crate and kind superseded it, and only while no process holds a file of it
//! open and no Cargo build holds its profile. A unit no ledger names stays, counted as "owner unknown". Every worktree
//! of a repo builds the same unit ids, so the ledger keeps every worktree that built a unit, and the unit goes only
//! when none of them still uses it. A profile's older compiler caches (`incremental/`) go too, under the same locks.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Inside a target folder: one `<profile>\t<unit>\t<worktree>` line per unit a heavy run built.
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
    /// The fingerprint's features and profile hash: two feature sets of one crate (`--features test-fault` and the
    /// plain build) are both current builds, so neither supersedes the other (C6 of review r1).
    pub config: String,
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
    /// Freed because a newer unit of its live worktree replaced it, not because the worktree is done with it.
    pub superseded: bool,
    /// An `incremental/` folder (`unit` is `incremental/<name>`): the compiler's cache, not a unit.
    pub incremental: bool,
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
            let kinds: Vec<String> = files
                .iter()
                .map(|(_, n)| n.clone())
                .filter(|n| n != "invoked.timestamp" && !n.starts_with("dep-") && !n.starts_with("output-") && !n.ends_with(".json"))
                .collect();
            let config = kinds.iter().find_map(|k| config_of(&dir.join(format!("{k}.json")))).unwrap_or_default();
            out.push(Unit { profile: profile.clone(), id: id.clone(), name: name.to_string(), kinds, config, built });
        }
    }
    out
}

/// A fingerprint's `features` and `profile` (Cargo's `<kind>.json`), as one key; None when it can't be read.
fn config_of(json: &Path) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(&fs::read_to_string(json).ok()?).ok()?;
    Some(format!("{} profile {}", v.get("features")?.as_str().unwrap_or_default(), v.get("profile")?))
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

/// The ledger: unit (`<profile>`, `<unit>`) to every worktree that built it. Cargo names a path crate's unit by its
/// path in the workspace, so every worktree of one repo builds the same unit ids (C18 of review r2), and in a shared
/// target one unit can be several worktrees' own.
pub fn ledger(target: &Path) -> BTreeMap<(String, String), BTreeSet<String>> {
    let text = fs::read_to_string(target.join(LEDGER)).unwrap_or_default();
    let mut out: BTreeMap<(String, String), BTreeSet<String>> = BTreeMap::new();
    for l in text.lines() {
        let mut parts = l.splitn(3, '\t');
        let (Some(p), Some(u), Some(w)) = (parts.next(), parts.next(), parts.next()) else { continue };
        if !p.contains('/') && split_id(u).is_some() && Path::new(w).is_absolute() {
            out.entry((p.to_string(), u.to_string())).or_default().insert(w.to_string());
        }
    }
    out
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

/// The crates of every Cargo workspace in `worktree`: only their units are a worktree's own. A workspace need not sit
/// at the git root (loom's is in `loom/`, C1 of review r1), and a repo can hold several, so each `Cargo.toml` git
/// tracks is asked (`cargo metadata --manifest-path`), shallowest first, skipping the members of a workspace already
/// read; `dir`'s nearest manifest is asked too, for a crate git doesn't track yet.
pub fn workspace_crates(worktree: &Path, dir: &Path) -> Vec<String> {
    let mut manifests = tracked_manifests(worktree);
    manifests.sort_by_key(|m| (m.components().count(), m.clone()));
    if let Some(near) = dir.ancestors().take_while(|d| d.starts_with(worktree)).map(|d| d.join("Cargo.toml")).find(|m| m.is_file()) {
        manifests.push(near);
    }
    let mut known: BTreeSet<PathBuf> = BTreeSet::new();
    let mut out: BTreeSet<String> = BTreeSet::new();
    for manifest in manifests {
        let real = fs::canonicalize(&manifest).unwrap_or(manifest);
        if known.contains(&real) {
            continue;
        }
        known.insert(real.clone());
        let Some(json) = cargo_metadata(&real) else { continue };
        out.extend(crates_in(&json));
        known.extend(manifests_in(&json));
    }
    out.into_iter().collect()
}

/// Every `Cargo.toml` git tracks in `worktree`.
fn tracked_manifests(worktree: &Path) -> Vec<PathBuf> {
    let out = std::process::Command::new("git")
        .args(["ls-files", "-z", "--", ":(glob)**/Cargo.toml"])
        .current_dir(worktree)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output();
    let Some(out) = out.ok().filter(|o| o.status.success()) else { return Vec::new() };
    out.stdout.split(|b| *b == 0).filter(|p| !p.is_empty()).map(|p| worktree.join(String::from_utf8_lossy(p).as_ref())).collect()
}

/// Cargo for loom's own calls: the one that runs loom's build when set (`CARGO`), else `cargo` on PATH, else rustup's.
fn cargo_programs() -> Vec<std::ffi::OsString> {
    let mut out: Vec<std::ffi::OsString> = std::env::var_os("CARGO").into_iter().collect();
    out.push("cargo".into());
    if let Some(home) = std::env::var_os("HOME") {
        out.push(Path::new(&home).join(".cargo/bin/cargo").into_os_string());
    }
    out
}

fn cargo_metadata(manifest: &Path) -> Option<serde_json::Value> {
    for cargo in cargo_programs() {
        let out = std::process::Command::new(&cargo)
            .args(["metadata", "--no-deps", "--format-version", "1", "--offline", "--manifest-path"])
            .arg(manifest)
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output();
        match out {
            Ok(o) if o.status.success() => return serde_json::from_slice(&o.stdout).ok(),
            Ok(_) => return None,
            Err(_) => continue,
        }
    }
    None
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

/// The manifests of a workspace's members, so they aren't asked again.
fn manifests_in(metadata: &serde_json::Value) -> Vec<PathBuf> {
    let packages = metadata["packages"].as_array().cloned().unwrap_or_default();
    packages.iter().filter_map(|p| p["manifest_path"].as_str()).map(|m| fs::canonicalize(m).unwrap_or_else(|_| PathBuf::from(m))).collect()
}

/// Whether the worktree at `path` built into `target` before (the ledger names it): its next build is warm.
pub fn built_before(target: &Path, worktree: &str) -> bool {
    ledger(target).values().any(|w| w.contains(worktree))
}

/// Units that can supersede each other: worktree, profile, crate, fingerprint kinds, and features with profile hash.
type KindKey = (String, String, String, Vec<String>, String);

/// How one worktree that lists a unit stands with it.
#[derive(Clone, Debug)]
enum Use {
    /// Its newest of the kind: kept.
    Current,
    Superseded(String),
    Done(Owner),
}

/// What in `target` loom can prove unused. `open` is every path held open under it; `owner` says how a worktree
/// stands. A unit goes only when no worktree that lists it still uses it: each one is gone, merged, or built a newer
/// unit of the same crate, kind, features and profile. A worktree's older `incremental/` folders go too (C19 of
/// review r2): a compiler cache nothing runs, freed only while Cargo's lock on the profile is free.
pub fn scan(target: &Path, open: &BTreeSet<PathBuf>, owner: &dyn Fn(&str) -> Owner) -> Scan {
    let ledger = ledger(target);
    let all = units(target);
    let ours: BTreeSet<String> = ledger.keys().filter_map(|(_, u)| split_id(u).map(|(n, _)| crate_key(n))).collect();
    let mut scan = Scan::default();
    let mut by_kind: BTreeMap<KindKey, Vec<&Unit>> = BTreeMap::new();
    for u in &all {
        match ledger.get(&(u.profile.clone(), u.id.clone())) {
            Some(worktrees) => {
                for w in worktrees {
                    let key = (w.clone(), u.profile.clone(), crate_key(&u.name), u.kinds.clone(), u.config.clone());
                    by_kind.entry(key).or_default().push(u);
                }
            }
            None if ours.contains(&crate_key(&u.name)) => {
                scan.owner_unknown += unit_paths(target, u).iter().map(|p| bytes(p)).sum::<u64>();
            }
            None => {}
        }
    }
    let mut states: BTreeMap<String, Owner> = BTreeMap::new();
    let mut uses: BTreeMap<(String, String), Vec<(String, Use)>> = BTreeMap::new();
    for ((worktree, ..), mut group) in by_kind {
        let state = *states.entry(worktree.clone()).or_insert_with(|| owner(&worktree));
        group.sort_by_key(|u| std::cmp::Reverse(u.built));
        for (i, u) in group.iter().enumerate() {
            let used = match state {
                Owner::Live if i == 0 => Use::Current,
                Owner::Live => Use::Superseded(group[0].id.clone()),
                done => Use::Done(done),
            };
            uses.entry((u.profile.clone(), u.id.clone())).or_default().push((worktree.clone(), used));
        }
    }
    for u in &all {
        let Some(by) = uses.get(&(u.profile.clone(), u.id.clone())) else { continue };
        if by.iter().any(|(_, used)| matches!(used, Use::Current)) {
            continue;
        }
        let newer = by.iter().find_map(|(_, used)| if let Use::Superseded(n) = used { Some(n.clone()) } else { None });
        let why = match (&newer, by.iter().all(|(_, used)| matches!(used, Use::Done(Owner::Gone)))) {
            (Some(n), _) => format!("superseded by {n}"),
            (None, true) => "its worktree is gone".to_string(),
            (None, false) if by.len() == 1 => "its branch merged".to_string(),
            (None, false) => "its worktrees are gone or merged".to_string(),
        };
        let paths = unit_paths(target, u);
        let size: u64 = paths.iter().map(|p| bytes(p)).sum();
        if paths.iter().any(|p| open.iter().any(|o| o.starts_with(p))) {
            scan.in_use += size;
            continue;
        }
        scan.reclaimable.push(Reclaimable {
            profile: u.profile.clone(),
            unit: u.id.clone(),
            worktree: by[0].0.clone(),
            why,
            bytes: size,
            superseded: newer.is_some(),
            incremental: false,
        });
    }
    let all_done = !states.is_empty() && states.values().all(|s| *s != Owner::Live);
    scan.reclaimable.extend(incremental(target, open, all_done));
    // The compiler's older caches first (nothing runs them), then units of gone or merged worktrees, then superseded.
    scan.reclaimable.sort_by_key(|r| (!r.incremental, r.superseded, std::cmp::Reverse(r.bytes)));
    scan
}

/// The `incremental/<crate>-<id>` folders of each profile that can go: all but the newest of each crate, or every one
/// when every worktree the ledger names is gone or merged. rustc clears old sessions only inside one folder, and each
/// unit configuration gets a folder of its own, so the old ones stay until something frees them.
fn incremental(target: &Path, open: &BTreeSet<PathBuf>, all_done: bool) -> Vec<Reclaimable> {
    let mut out = Vec::new();
    for profile in profiles(target) {
        let mut by_crate: BTreeMap<String, Vec<(SystemTime, PathBuf, String)>> = BTreeMap::new();
        for (path, name) in children(&target.join(&profile).join("incremental")) {
            let Some((krate, _)) = name.rsplit_once('-') else { continue };
            if !is_dir(&path) {
                continue;
            }
            let at = fs::metadata(&path).and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
            by_crate.entry(krate.to_string()).or_default().push((at, path, name));
        }
        for (krate, mut dirs) in by_crate {
            dirs.sort_by_key(|(at, ..)| std::cmp::Reverse(*at));
            let skip = if all_done { 0 } else { 1 };
            for (_, path, name) in dirs.into_iter().skip(skip) {
                if open.iter().any(|o| o.starts_with(&path)) {
                    continue;
                }
                let why = if all_done {
                    "a compiler cache of worktrees that are gone or merged".to_string()
                } else {
                    format!("an older compiler cache of {krate}")
                };
                out.push(Reclaimable {
                    profile: profile.clone(),
                    unit: format!("incremental/{name}"),
                    worktree: "compiler cache".into(),
                    why,
                    bytes: bytes(&path),
                    superseded: false,
                    incremental: true,
                });
            }
        }
    }
    out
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
/// are free and none of its files is open (`open`, which the caller reads under the cleanup lease, right before);
/// returns what it removed and the bytes freed. While a heavy run holds the target (`held_since`, the earliest holder's
/// admission) no unit goes, only older compiler caches untouched since then (review r3, D3): Cargo finds another
/// worktree's unit Fresh and runs its binary without rebuilding, so neither the ledger nor a build time says what the
/// run will start next, and lsof sees a binary only once it runs. A gone or merged worktree's units wait until the
/// folder is free. The ledger loses the removed units' lines.
pub fn free(
    target: &Path,
    items: &[Reclaimable],
    open: &BTreeSet<PathBuf>,
    held_since: Option<SystemTime>,
    enough: u64,
) -> (Vec<String>, u64) {
    let mut freed = 0;
    let mut removed = Vec::new();
    let mut locks: BTreeMap<String, Option<Vec<File>>> = BTreeMap::new();
    let all = units(target);
    for item in items {
        if freed >= enough {
            break;
        }
        if held_since.is_some() && !item.incremental {
            continue;
        }
        let held = locks.entry(item.profile.clone()).or_insert_with(|| lock_profile(&target.join(&item.profile)));
        if held.is_none() {
            continue;
        }
        let paths = if item.incremental {
            let path = target.join(&item.profile).join(&item.unit);
            let touched = fs::metadata(&path).and_then(|m| m.modified()).ok();
            if held_since.is_some_and(|since| touched.is_none_or(|t| t >= since)) {
                continue;
            }
            vec![path]
        } else {
            let Some(unit) = all.iter().find(|u| u.profile == item.profile && u.id == item.unit) else { continue };
            unit_paths(target, unit)
        };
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
    let units: Vec<String> = removed.iter().filter(|r| !r.contains("/incremental/")).cloned().collect();
    if !units.is_empty() {
        let _ = forget(target, &units);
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
