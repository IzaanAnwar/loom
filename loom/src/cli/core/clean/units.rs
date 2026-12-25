//! loom's own build units in Cargo target folders: who built each one, which loom can prove unused, and which of a
//! shared folder's are the least recently used. A unit is Cargo's output for one crate build
//! (`<profile>/.fingerprint/<name>-<hash>` and every file named `-<hash>` beside it, or, in Cargo's newer layout,
//! `<profile>/build/<name>/<hash>/` with its `fingerprint/`). After each heavy run `lock run
//! heavy` writes which units it built, and for which worktree, to the folder's ledger; only units of that worktree's
//! own workspace crates are written, so shared dependencies are never anyone's to free. A unit is reclaimable when its
//! worktree is gone or its branch merged, or when a newer unit of the same worktree, crate and kind superseded it, and
//! only while no process holds a file of it open and no Cargo build holds its profile. A unit no ledger names stays,
//! counted as "owner unknown". Every worktree of a repo builds the same unit ids, so the ledger keeps every worktree
//! that built a unit, and the unit goes only when none of them still uses it. A shared folder is also trimmed: its
//! workspace crates' units beyond a size cap go, least recently used first; third-party crates' never do.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime};

/// Inside a target folder: one `<profile>\t<unit>\t<worktree>` line per unit a heavy run built.
const LEDGER: &str = ".loom-units";
/// Inside a target folder: the workspace crates of the worktrees that built into it, one a line.
const CRATES: &str = ".loom-crates";
/// The kinds of build (`heavy::Kinds`) runs that held the folder built there.
const BUILDS: &str = ".loom-builds";
/// The worktree each profile of the folder was last built from: `<profile>\t<worktree>` lines. A profile with no line
/// was last built from sources loom couldn't name.
const LAST_SOURCE: &str = ".loom-last-source";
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
    /// plain build) are both current builds, so neither supersedes the other.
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

/// Whether `dir` is a profile folder: Cargo keeps its fingerprints there, in either layout.
fn is_profile(dir: &Path) -> bool {
    is_dir(&dir.join(".fingerprint")) || !fingerprints(dir).is_empty()
}

/// The profiles of a target folder: its profile subfolders, and those of a target platform's folder
/// (`x86_64-unknown-linux-gnu/debug`).
fn profiles(target: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for (dir, name) in children(target).into_iter().filter(|(p, n)| !n.starts_with('.') && is_dir(p)) {
        if is_profile(&dir) {
            out.push(name);
            continue;
        }
        let nested = children(&dir).into_iter().filter(|(p, _)| is_profile(p));
        out.extend(nested.map(|(_, n)| format!("{name}/{n}")));
    }
    out
}

/// A profile's fingerprint folders with their unit ids (`<name>-<hash>`): `.fingerprint/<id>`, or
/// `build/<name>/<hash>/fingerprint` in Cargo's newer layout.
fn fingerprints(profile: &Path) -> Vec<(PathBuf, String)> {
    let mut out = children(&profile.join(".fingerprint"));
    for (package, name) in children(&profile.join("build")) {
        for (unit, hash) in children(&package) {
            let id = format!("{name}-{hash}");
            if split_id(&id).is_some() && is_dir(&unit.join("fingerprint")) {
                out.push((unit.join("fingerprint"), id));
            }
        }
    }
    out
}

/// Every unit in a target folder.
pub fn units(target: &Path) -> Vec<Unit> {
    let mut out = Vec::new();
    for profile in profiles(target) {
        for (dir, id) in fingerprints(&target.join(&profile)) {
            let Some((name, _)) = split_id(&id) else { continue };
            let files = children(&dir);
            let built = fs::metadata(dir.join("invoked.timestamp"))
                .and_then(|m| m.modified())
                .unwrap_or(SystemTime::UNIX_EPOCH);
            let kinds: Vec<String> = files
                .iter()
                .map(|(_, n)| n.clone())
                .filter(|n| {
                    n != "invoked.timestamp"
                        && !n.starts_with("dep-")
                        && !n.starts_with("output-")
                        && !n.ends_with(".json")
                })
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
    let mut out: Vec<PathBuf> =
        UNIT_DIRS.iter().flat_map(|d| children(&profile.join(d))).filter(|(_, n)| ours(n)).map(|(p, _)| p).collect();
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
/// path in the workspace, so every worktree of one repo builds the same unit ids, and in a shared target one unit can
/// be several worktrees' own.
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
/// the ledger, and the crates into the folder's list. Lines are appended, so two runs ending together don't overwrite
/// each other.
pub fn note_built(target: &Path, worktree: &str, members: &[String], since: SystemTime) -> std::io::Result<usize> {
    note_crates(target, members)?;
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

/// Adds `members` to the folder's list of workspace crates, the only ones a trim touches.
pub fn note_crates(target: &Path, members: &[String]) -> std::io::Result<()> {
    let known = noted_crates(target);
    let new: String = members
        .iter()
        .map(|m| crate_key(m))
        .filter(|m| !known.contains(m) && !m.is_empty() && !m.contains(['\n', '/']))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(|m| format!("{m}\n"))
        .collect();
    if new.is_empty() {
        return Ok(());
    }
    fs::create_dir_all(target)?;
    fs::OpenOptions::new().create(true).append(true).open(target.join(CRATES))?.write_all(new.as_bytes())
}

/// The workspace crates the folder's list and ledger name.
pub fn noted_crates(target: &Path) -> BTreeSet<String> {
    let listed = fs::read_to_string(target.join(CRATES)).unwrap_or_default();
    let mut out: BTreeSet<String> =
        listed.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect();
    out.extend(ledger(target).keys().filter_map(|(_, u)| split_id(u).map(|(n, _)| crate_key(n))));
    out
}

/// Notes the kinds of build a run that held `target` built there.
pub fn note_builds(target: &Path, kinds: &[String]) -> std::io::Result<()> {
    let known = noted_builds(target);
    let new: String =
        kinds.iter().filter(|k| !known.contains(*k) && !k.contains('\n')).map(|k| format!("{k}\n")).collect();
    if new.is_empty() {
        return Ok(());
    }
    fs::create_dir_all(target)?;
    fs::OpenOptions::new().create(true).append(true).open(target.join(BUILDS))?.write_all(new.as_bytes())
}

/// The kinds of build noted in `target`.
pub fn noted_builds(target: &Path) -> BTreeSet<String> {
    let listed = fs::read_to_string(target.join(BUILDS)).unwrap_or_default();
    listed.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect()
}

/// The crates of every Cargo workspace in `worktree`: only their units are a worktree's own. A workspace need not sit
/// at the git root (loom's is in `loom/`), and a repo can hold several, so each `Cargo.toml` git
/// tracks is asked (`cargo metadata --manifest-path`), shallowest first, skipping the members of a workspace already
/// read; `dir`'s nearest manifest is asked too, for a crate git doesn't track yet.
pub fn workspace_crates(worktree: &Path, dir: &Path) -> Vec<String> {
    let mut manifests = tracked_manifests(worktree);
    manifests.sort_by_key(|m| (m.components().count(), m.clone()));
    if let Some(near) =
        dir.ancestors().take_while(|d| d.starts_with(worktree)).map(|d| d.join("Cargo.toml")).find(|m| m.is_file())
    {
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
    out.stdout
        .split(|b| *b == 0)
        .filter(|p| !p.is_empty())
        .map(|p| worktree.join(String::from_utf8_lossy(p).as_ref()))
        .collect()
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
    packages
        .iter()
        .filter_map(|p| p["manifest_path"].as_str())
        .map(|m| fs::canonicalize(m).unwrap_or_else(|_| PathBuf::from(m)))
        .collect()
}

/// Whether the worktree at `path` built into `target` before (the ledger names it).
#[cfg(test)]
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
/// unit of the same crate, kind, features and profile. Compiler caches (`incremental/`) go too, freed only while
/// Cargo's lock on the profile is free: every one in a `shared` folder, whose runs build with `CARGO_INCREMENTAL=0`,
/// else all once every worktree the ledger names is gone or merged.
pub fn scan(target: &Path, open: &BTreeSet<PathBuf>, owner: &dyn Fn(&str) -> Owner, shared: bool) -> Scan {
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
    if shared || all_done {
        scan.reclaimable.extend(incremental(target, open, shared));
    }
    // The compiler's older caches first (nothing runs them), then units of gone or merged worktrees, then superseded.
    scan.reclaimable.sort_by_key(|r| (!r.incremental, r.superseded, std::cmp::Reverse(r.bytes)));
    scan
}

/// Every `incremental/<crate>-<id>` folder of each profile but those open. Each unit configuration has a folder of its
/// own, so which of a crate's folders the next build uses can't be told: they go only all at once.
fn incremental(target: &Path, open: &BTreeSet<PathBuf>, shared: bool) -> Vec<Reclaimable> {
    let mut out = Vec::new();
    for profile in profiles(target) {
        for (path, name) in children(&target.join(&profile).join("incremental")) {
            if !is_dir(&path) || open.iter().any(|o| o.starts_with(&path)) {
                continue;
            }
            let why = if shared {
                "a compiler cache in a shared folder, whose builds use none".to_string()
            } else {
                "a compiler cache of worktrees that are gone or merged".to_string()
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
    profiles(target).iter().any(|p| match lock_profile(&target.join(p)) {
        // Unlocked at once: a child process forked meanwhile holds the file until it execs, and its lock with it.
        Some(locks) => !locks.iter().all(|l| l.unlock().is_ok()),
        None => true,
    })
}

/// Removes `items` from `target`, at most until `enough` bytes are freed, each only while its profile's Cargo locks
/// are free and none of its files is open (`open`, which the caller reads under the cleanup lease, right before, and
/// only while no heavy run goes: Cargo finds another worktree's unit Fresh and runs its binary without rebuilding, so
/// nothing says what a running build starts next); returns what it removed and the bytes freed. The ledger loses the
/// removed units' lines.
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
        if held.is_none() {
            continue;
        }
        let paths = if item.incremental {
            vec![target.join(&item.profile).join(&item.unit)]
        } else {
            let Some(unit) = all.iter().find(|u| u.profile == item.profile && u.id == item.unit) else { continue };
            unit_paths(target, unit)
        };
        if paths.iter().any(|p| open.iter().any(|o| o.starts_with(p))) {
            continue;
        }
        freed += remove_all(&paths);
        removed.push(format!("{}/{}", item.profile, item.unit));
    }
    let units: Vec<String> = removed.iter().filter(|r| !r.contains("/incremental/")).cloned().collect();
    if !units.is_empty() {
        let _ = forget(target, &units);
    }
    (removed, freed)
}

/// Removes each path, a folder with what is in it; the bytes freed.
fn remove_all(paths: &[PathBuf]) -> u64 {
    let mut freed = 0;
    for p in paths {
        let size = bytes(p);
        let gone = if is_dir(p) { fs::remove_dir_all(p) } else { fs::remove_file(p) };
        if gone.is_ok() {
            freed += size;
        }
    }
    freed
}

/// When a unit was last built or run: the latest change of any of its files, or the latest read of an executable
/// one (a test binary run Fresh is used without being written). Other reads don't count: loom reads dep-info and
/// folders itself.
fn last_used(paths: &[PathBuf]) -> SystemTime {
    let at = |p: &PathBuf| {
        let m = fs::symlink_metadata(p).ok()?;
        let changed = m.modified().ok()?;
        Some(if m.is_file() && executable(&m) { changed.max(m.accessed().unwrap_or(changed)) } else { changed })
    };
    paths.iter().filter_map(at).max().unwrap_or(SystemTime::UNIX_EPOCH)
}

#[cfg(unix)]
fn executable(m: &fs::Metadata) -> bool {
    std::os::unix::fs::PermissionsExt::mode(&m.permissions()) & 0o111 != 0
}

#[cfg(not(unix))]
fn executable(_: &fs::Metadata) -> bool {
    false
}

/// Whether a unit is a third-party crate's: its dep-info names sources in Cargo's registry or git checkouts. Such a
/// unit is never trimmed, whatever its name.
fn third_party(target: &Path, unit: &Unit) -> bool {
    let profile = target.join(&unit.profile);
    let newer = children(&profile.join("build").join(&unit.name).join(unit.hash()).join("out"));
    let mut infos: Vec<PathBuf> = newer.into_iter().filter(|(_, n)| n.ends_with(".d")).map(|(p, _)| p).collect();
    infos.push(profile.join("deps").join(format!("{}.d", unit.id)));
    let from_outside = |t: &str| t.contains("/registry/src/") || t.contains("/git/checkouts/");
    infos.iter().filter_map(|d| fs::read_to_string(d).ok()).any(|t| from_outside(&t))
}

/// A unit's fingerprint folder, in whichever layout Cargo wrote it.
fn fingerprint_dir(target: &Path, unit: &Unit) -> PathBuf {
    let profile = target.join(&unit.profile);
    let older = profile.join(".fingerprint").join(&unit.id);
    if is_dir(&older) { older } else { profile.join("build").join(&unit.name).join(unit.hash()).join("fingerprint") }
}

/// Why a folder can't be trimmed now, if it can't: a Cargo build holds a profile, a heavy run holds the folder, or a
/// process other than this one has a file in it open (`open`) or works in it.
pub fn held(target: &Path, open: &BTreeSet<PathBuf>, run_holds: bool) -> Option<String> {
    if building(target) {
        Some("a Cargo build holds it".into())
    } else if run_holds {
        Some("a heavy run holds it".into())
    } else if !open.is_empty() {
        Some(format!("{} of its files are open", open.len()))
    } else {
        None
    }
}

/// One workspace-crate unit past the shared folders' cap, in folder `target`.
#[derive(Clone, Debug)]
pub struct Over {
    pub target: PathBuf,
    pub unit: Unit,
    pub paths: Vec<PathBuf>,
    pub bytes: u64,
}

/// The shared folders' workspace-crate units past `cap` bytes in all: each folder's list and ledger name its crates, a
/// third-party unit never counts, and units are kept newest use first across every folder up to `cap`; every older one
/// is returned, newest first. One cap for all, so a new toolchain or repo never multiplies what loom keeps.
pub fn over_cap(targets: &[PathBuf], cap: u64) -> Vec<Over> {
    let mut ours: Vec<(SystemTime, Over)> = Vec::new();
    for target in targets {
        let crates = noted_crates(target);
        for u in units(target).into_iter().filter(|u| crates.contains(&crate_key(&u.name)) && !third_party(target, u)) {
            let paths = unit_paths(target, &u);
            let size = paths.iter().map(|p| bytes(p)).sum();
            ours.push((last_used(&paths), Over { target: target.clone(), unit: u, paths, bytes: size }));
        }
    }
    ours.sort_by_key(|(used, _)| std::cmp::Reverse(*used));
    let mut kept = 0u64;
    let mut over = false;
    let mut out = Vec::new();
    for (_, o) in ours {
        over = over || kept + o.bytes > cap;
        if over {
            out.push(o);
        } else {
            kept += o.bytes;
        }
    }
    out
}

/// Every unit in `targets`, least recently used first, third-party crates' too: what a run short of disk may free
/// once nothing else could be, since a build rebuilds any of them.
pub fn oldest_first(targets: &[PathBuf]) -> Vec<Over> {
    let mut all: Vec<(SystemTime, Over)> = Vec::new();
    for target in targets {
        for u in units(target) {
            let paths = unit_paths(target, &u);
            let size = paths.iter().map(|p| bytes(p)).sum();
            all.push((last_used(&paths), Over { target: target.clone(), unit: u, paths, bytes: size }));
        }
    }
    all.sort_by_key(|(used, _)| *used);
    all.into_iter().map(|(_, o)| o).collect()
}

/// Removes `over`'s units, at most until `enough` bytes are freed or `by` passes, each profile only while its Cargo
/// locks are free; per folder, the units removed and the bytes. The caller leaves out the folders `held` names.
pub fn trim(over: &[Over], enough: u64, by: Option<Instant>) -> Vec<(PathBuf, Vec<String>, u64)> {
    let mut locks: BTreeMap<PathBuf, Option<Vec<File>>> = BTreeMap::new();
    let mut done: BTreeMap<PathBuf, (Vec<String>, u64)> = BTreeMap::new();
    let mut freed = 0u64;
    for o in over {
        if freed >= enough || by.is_some_and(|b| Instant::now() >= b) {
            break;
        }
        let profile = o.target.join(&o.unit.profile);
        if locks.entry(profile.clone()).or_insert_with(|| lock_profile(&profile)).is_none() {
            continue;
        }
        let bytes = remove_all(&o.paths);
        freed += bytes;
        let entry = done.entry(o.target.clone()).or_default();
        entry.0.push(format!("{}/{}", o.unit.profile, o.unit.id));
        entry.1 += bytes;
    }
    unlock(locks.values());
    for (target, (removed, _)) in &done {
        let _ = forget(target, removed);
    }
    done.into_iter().map(|(t, (r, b))| (t, r, b)).collect()
}

/// The worktree each profile was last built from (`LAST_SOURCE`).
pub fn last_sources(target: &Path) -> BTreeMap<String, String> {
    let text = fs::read_to_string(target.join(LAST_SOURCE)).unwrap_or_default();
    text.lines()
        .filter_map(|l| l.split_once('\t'))
        .filter(|(_, worktree)| !worktree.is_empty())
        .map(|(profile, worktree)| (profile.to_string(), worktree.to_string()))
        .collect()
}

/// What a hand-over touches: the profile folders a Cargo call writes (`run`), and those of them last built from
/// elsewhere (`stale`).
#[derive(Debug, Default, PartialEq)]
pub struct Plan {
    pub run: BTreeSet<String>,
    pub stale: BTreeSet<String>,
}

/// The `Plan` for a call that builds `profiles` (None: every one in `target`) from the worktree `source`.
pub fn plan(target: &Path, source: Option<&str>, profiles: Option<&[String]>) -> Plan {
    let last = last_sources(target);
    let existing = self::profiles(target);
    let run: BTreeSet<String> = match profiles {
        Some(given) => {
            let platform = |p: &String| p.rsplit('/').next().is_some_and(|leaf| given.iter().any(|g| g == leaf));
            given.iter().cloned().chain(existing.iter().filter(|p| platform(p)).cloned()).collect()
        }
        None => existing.iter().cloned().collect(),
    };
    let differs = |p: &String| source.is_none_or(|s| last.get(p).is_none_or(|l| l != s));
    let stale = run.iter().filter(|p| differs(p)).cloned().collect();
    Plan { run, stale }
}

/// Whether any of `profiles` in `target` holds a build.
pub fn has_units(target: &Path, profiles: &BTreeSet<String>) -> bool {
    profiles.iter().any(|p| !fingerprints(&target.join(p)).is_empty())
}

/// Hands `target` to a run that builds `profiles` (None: loom can't tell, so every one) from the worktree `source`
/// (None: loom can't tell): in each of them last built from another worktree, or from sources loom couldn't name, the
/// workspace crates' fingerprints go, each profile under Cargo's lock, so Cargo builds them again from this run's
/// worktree. A workspace build carries its worktree's path (`CARGO_MANIFEST_DIR`) and reads its ignored files, so it
/// is never another worktree's, however alike their files. Each profile is then noted as built from `source`. A profile
/// folder of a target platform counts with its profile. The worktrees the dropped profiles were last built from, and
/// how many fingerprints went.
pub fn hand_over(
    target: &Path,
    source: Option<&str>,
    profiles: Option<&[String]>,
) -> std::io::Result<(Vec<String>, usize)> {
    let mut last = last_sources(target);
    let Plan { run, stale } = plan(target, source, profiles);
    let mut gone = 0;
    if !stale.is_empty() {
        let crates = noted_crates(target);
        let mut locks: BTreeMap<PathBuf, Option<Vec<File>>> = BTreeMap::new();
        let mut drop_fingerprints = || -> std::io::Result<()> {
            let ours = |u: &Unit| {
                stale.contains(&u.profile) && crates.contains(&crate_key(&u.name)) && !third_party(target, u)
            };
            for u in units(target).into_iter().filter(ours) {
                let profile = target.join(&u.profile);
                if locks.entry(profile.clone()).or_insert_with(|| lock_profile(&profile)).is_none() {
                    return Err(std::io::Error::other(format!(
                        "a Cargo build outside loom holds {} (`lsof {}` shows it)",
                        profile.display(),
                        profile.join(".cargo-lock").display()
                    )));
                }
                fs::remove_dir_all(fingerprint_dir(target, &u))?;
                gone += 1;
            }
            Ok(())
        };
        let dropped = drop_fingerprints();
        unlock(locks.values());
        dropped?;
    }
    let mut from: Vec<String> = stale.iter().filter_map(|p| last.get(p).cloned()).collect();
    from.sort();
    from.dedup();
    for p in &run {
        match source {
            Some(s) => last.insert(p.clone(), s.to_string()),
            None => last.remove(p),
        };
    }
    fs::create_dir_all(target)?;
    let text: String = last.iter().map(|(p, w)| format!("{p}\t{w}\n")).collect();
    let tmp = target.join(format!("{LAST_SOURCE}.{}", std::process::id()));
    fs::write(&tmp, text)?;
    fs::rename(tmp, target.join(LAST_SOURCE))?;
    Ok((from, gone))
}

/// Forgets what `target` was last built from, after a run loom didn't hand it to: the next shared run builds the
/// workspace again.
pub fn forget_sources(target: &Path) -> std::io::Result<()> {
    match fs::remove_file(target.join(LAST_SOURCE)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// When a shared folder was last used: the newest of its holder's name (written at each hold), its lock, its ledger and
/// the folder itself.
pub fn last_held(target: &Path) -> Option<SystemTime> {
    [target.join(".loom-heavy.who"), target.join(".loom-heavy.lock"), target.join(LEDGER), target.to_path_buf()]
        .iter()
        .filter_map(|p| fs::metadata(p).and_then(|m| m.modified()).ok())
        .max()
}

/// Lets go of Cargo's profile locks at once: a child process forked meanwhile holds the files until it execs, and
/// dropping them would leave the locks with it.
fn unlock<'a>(locks: impl Iterator<Item = &'a Option<Vec<File>>>) {
    for f in locks.flatten().flatten() {
        let _ = f.unlock();
    }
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
