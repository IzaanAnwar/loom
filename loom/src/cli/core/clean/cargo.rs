//! Reclaims loom's own build units (`units`) and trims shared Cargo folders, only while no heavy run goes. The walk
//! runs under a cleanup lease that heavy admission honors, so no heavy run starts while units go; it runs after the
//! lease's transaction commits, so no other writer waits on the filesystem. A heavy run still short of disk after that
//! frees the least recently used units of any crate in the folders it recorded (`Press`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::units::{self, Owner, Scan};
use crate::cli::app::App;
use crate::clock::Ts;
use crate::domain::model::Source;
use crate::domain::ops::{heavy, settings};
use crate::store::Reader;

/// The cleanup lease (`Cleanup`) while a reclaim walks the targets.
const CLEANUP_KEY: &str = "clean.cargo_cleanup";
/// A walk takes seconds; a lease left by a cleaner that died runs out after this.
const CLEANUP_TTL: Duration = Duration::from_secs(15 * 60);

/// Who is cleaning. No heavy run is admitted meanwhile: a script can start an older executable from `deps` without
/// any Cargo lock, and the walk would remove it under it.
#[derive(serde::Serialize, serde::Deserialize)]
struct Cleanup {
    pid: i64,
    host: String,
    until: Ts,
}

/// The pid of another process cleaning now, while its cleanup lease runs and it is alive: a heavy run waits for it.
pub(in crate::cli::core) fn cleaning(
    r: &dyn Reader,
    now: Ts,
    pid: i64,
    host: &str,
) -> crate::error::Result<Option<i64>> {
    let Some(c) = lease(r)? else { return Ok(None) };
    let mine = c.pid == pid && c.host == host;
    let gone = c.until <= now || (c.host == host && !super::super::lock::pid_alive(c.pid));
    Ok((!mine && !gone).then_some(c.pid))
}

fn lease(r: &dyn Reader) -> crate::error::Result<Option<Cleanup>> {
    Ok(r.meta(CLEANUP_KEY)?.and_then(|v| serde_json::from_str(&v).ok()))
}

/// Whether anything may be freed now: no other process cleans and no heavy run holds a slot (one whose loom was killed
/// counts while its command runs). What a running build needs next can't be told from its folder.
fn quiet_in(r: &dyn Reader, now: Ts, pid: i64, host: &str) -> crate::error::Result<bool> {
    let running = |l: &crate::domain::model::Lock| l.host == host && super::super::lock::command_alive(l);
    Ok(cleaning(r, now, pid, host)?.is_none()
        && crate::domain::ops::lock::held_live(r, "heavy", now, &running)?.is_empty())
}

/// `quiet_in` now, for this process: asked before any scan, so a waiter beside a heavy run walks nothing.
pub(in crate::cli::core) fn quiet(app: &mut App) -> crate::error::Result<bool> {
    let (pid, host) = (std::process::id() as i64, super::super::lock::hostname());
    app.read(|r, ctx| quiet_in(r, ctx.now, pid, &host))
}

/// Runs `walk` under the cleanup lease, or not at all (None) while it isn't `quiet_in`.
fn under_lease<T>(app: &mut App, walk: impl FnOnce() -> T) -> crate::error::Result<Option<T>> {
    let (pid, host) = (std::process::id() as i64, super::super::lock::hostname());
    let taken = app.write(Source::Cli, |tx, ctx| {
        if !quiet_in(&*tx, ctx.now, pid, &host)? {
            return Ok(false);
        }
        let lease = Cleanup { pid, host: host.clone(), until: ctx.now.plus(CLEANUP_TTL) };
        tx.set_meta(
            CLEANUP_KEY,
            &serde_json::to_string(&lease).map_err(|e| crate::error::Error::internal(e.to_string()))?,
        )?;
        Ok(true)
    })?;
    if !taken {
        return Ok(None);
    }
    let out = walk();
    app.write(Source::Cli, |tx, _| {
        if lease(&*tx)?.is_some_and(|c| c.pid == pid && c.host == host) {
            tx.delete_meta(CLEANUP_KEY)?;
        }
        Ok(())
    })?;
    Ok(Some(out))
}

/// The Cargo target folders loom's heavy runs built into: each recorded one, and each folder under
/// `scheduler.target_root` but the worktrees' folder and hidden ones (a folder being removed). Only real directories,
/// never through a symlink.
fn targets(r: &dyn Reader, cfg: &crate::config::Config) -> crate::error::Result<Vec<PathBuf>> {
    let mut out: BTreeSet<PathBuf> = heavy::targets(r)?.into_iter().map(PathBuf::from).collect();
    let root = super::target_root(r, cfg)?;
    let worktrees = super::expand(&settings::get(r, cfg, "clean.worktrees")?);
    let worktrees = std::fs::canonicalize(&worktrees).unwrap_or(worktrees);
    if root.is_dir() {
        for entry in std::fs::read_dir(&root).into_iter().flatten().flatten() {
            let path = entry.path();
            let hidden = entry.file_name().to_string_lossy().starts_with('.');
            if !hidden && std::fs::canonicalize(&path).is_ok_and(|p| p != worktrees) {
                out.insert(path);
            }
        }
    }
    let real = |p: &PathBuf| std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir());
    Ok(out.into_iter().filter(real).filter_map(|p| std::fs::canonicalize(p).ok()).collect())
}

/// How the worktree at `path` stands: gone, its branch merged with no open PR and nobody holding it, or live.
fn owner_state(r: &dyn Reader, path: &str) -> crate::error::Result<Owner> {
    if !Path::new(path).exists() {
        return Ok(Owner::Gone);
    }
    let Some(branch) = super::run(Some(Path::new(path)), "git", &["rev-parse", "--abbrev-ref", "HEAD"]).ok() else {
        return Ok(Owner::Live);
    };
    Ok(if super::branch_done(r, &branch)? { Owner::Merged } else { Owner::Live })
}

/// One target folder's scan, whether worktrees share the folder, and why it goes whole, if it does.
pub(in crate::cli::core) struct TargetScan {
    pub target: PathBuf,
    pub scan: Scan,
    pub shared: bool,
    pub stale: Option<String>,
    /// When the folder was last used, as the scan saw it: a stale folder used since is kept.
    pub used: Option<std::time::SystemTime>,
}

/// A shared folder unused this long goes whole: its worktrees have moved on, and a build rebuilds it.
const STALE_AFTER: Duration = Duration::from_secs(14 * 24 * 3600);

/// Whether worktrees share `target`: loom made it as a shared folder under `root`, several worktrees built into it, or
/// it is inside none of the worktrees that did.
fn is_shared(target: &Path, root: &Path) -> bool {
    let builders = super::builders(target);
    super::super::shared_target::ours(target, root)
        || builders.len() > 1
        || builders.iter().any(|b| !target.starts_with(b))
}

/// Why one of loom's own shared folders goes whole, if it does: nothing used it for `STALE_AFTER`, or it is for a
/// toolchain no longer installed (`installed` holds those that are; empty when none could be read, and then none is
/// taken for gone). A folder loom didn't make under `root` (`shared_target::ours`) never goes whole, whatever its age.
fn stale(target: &Path, root: &Path, now: std::time::SystemTime, installed: &BTreeSet<String>) -> Option<String> {
    if !super::super::shared_target::ours(target, root) {
        return None;
    }
    let name = target.file_name()?.to_string_lossy().into_owned();
    if let Some(t) = super::super::shared_target::toolchain_in(&name)
        && !installed.is_empty()
        && !installed.contains(t)
    {
        return Some(format!("its toolchain {t} is not installed"));
    }
    let idle = now.duration_since(units::last_held(target)?).ok()?;
    (idle >= STALE_AFTER).then(|| format!("unused for {} days", idle.as_secs() / 86_400))
}

/// Scans every target folder against one reading of the machine's open files (one `lsof` per scan, not one per
/// folder). Nothing is scanned when the open files can't be listed: nothing is provably unused then.
pub(in crate::cli::core) fn scan_all(app: &mut App, by: Option<Instant>) -> crate::error::Result<Vec<TargetScan>> {
    let targets = app.read(|r, ctx| targets(r, ctx.cfg))?;
    let worktrees: BTreeSet<String> = targets.iter().flat_map(|t| units::ledger(t).into_values().flatten()).collect();
    let states: BTreeMap<String, Owner> = app.read(|r, _| {
        worktrees.iter().map(|w| Ok((w.clone(), owner_state(r, w)?))).collect::<crate::error::Result<_>>()
    })?;
    let open = match open_files_by(by) {
        Ok(open) => open,
        Err(why) => {
            crate::errln!("loom: build folders are not scanned for reclaimable builds: {why}");
            return Ok(Vec::new());
        }
    };
    let root = app.read(|r, ctx| super::target_root(r, ctx.cfg))?;
    let ours = targets.iter().any(|t| super::super::shared_target::ours(t, &root));
    let installed = if ours { super::super::shared_target::installed() } else { BTreeSet::new() };
    let now = crate::clock::file_now();
    Ok(targets
        .into_iter()
        .map(|target| {
            let shared = is_shared(&target, &root);
            let owner = |w: &str| states.get(w).copied().unwrap_or(Owner::Live);
            let used = units::last_held(&target);
            let scan = units::scan(&target, &open.under(&target), &owner, shared);
            let stale = stale(&target, &root, now, &installed);
            TargetScan { target, scan, shared, stale, used }
        })
        .collect())
}

/// The machine's open files, listed by `by` (no later than the listing's own deadline).
fn open_files_by(by: Option<Instant>) -> Result<crate::host::usage::OpenFiles, String> {
    match by {
        Some(b) => crate::host::usage::open_files_within(b.saturating_duration_since(Instant::now())),
        None => crate::host::usage::open_files(),
    }
}

/// A heavy run that doesn't fit: once what `clean` would free is gone and the disk is still short, the least recently
/// used units of any crate go too, and nothing is walked after `by`.
pub(in crate::cli::core) struct Press {
    pub by: Option<Instant>,
}

/// What was freed: bytes and the units, and the bytes per item `clean` listed (`unit_id`, `folder_id`).
#[derive(Default)]
pub(in crate::cli::core) struct Freed {
    pub bytes: u64,
    pub units: Vec<String>,
    pub by_item: BTreeMap<String, u64>,
}

impl Freed {
    fn take(&mut self, target: &Path, (units, bytes): (Vec<String>, u64)) {
        self.bytes += bytes;
        self.units.extend(units.into_iter().map(|u| format!("{}/{u}", target.display())));
    }

    fn take_for(&mut self, id: String, target: &Path, freed: (Vec<String>, u64)) {
        *self.by_item.entry(id).or_default() += freed.1;
        self.take(target, freed);
    }
}

/// Why a unit can go, as `clean` lists it: one line per worktree and reason.
pub(in crate::cli::core) fn unit_why(r: &units::Reclaimable) -> String {
    match (r.incremental, r.superseded) {
        (true, _) => "compiler cache (incremental/) no current build uses".to_string(),
        (false, true) => "superseded by a newer build".to_string(),
        (false, false) => r.why.clone(),
    }
}

/// The item `clean` lists a unit under: its target, worktree and reason.
pub(in crate::cli::core) fn unit_id(target: &Path, r: &units::Reclaimable) -> String {
    format!("units {} {} {}", target.display(), r.worktree, unit_why(r))
}

/// The item `clean` lists a shared folder under, whether it goes whole or is trimmed.
pub(in crate::cli::core) fn folder_id(target: &Path) -> String {
    format!("shared {}", target.display())
}

/// Frees provably unused units, the gone and merged worktrees' first, then the shared folders that go whole, then
/// trims the shared folders to `clean.shared_keep_gb` of workspace outputs in all, until `enough` bytes are free (all
/// of it with `u64::MAX`), and records the scan for `loom capacity`. With `press`, then the least recently used units
/// of any crate (`press_units`). Nothing while another process cleans or a heavy run goes. With `only`, just the items
/// it names (`unit_id`, `folder_id`), and nothing an interrupted removal left.
pub(in crate::cli::core) fn reclaim(
    app: &mut App,
    enough: u64,
    only: Option<&BTreeSet<String>>,
    press: Option<Press>,
) -> crate::error::Result<Freed> {
    let by = press.as_ref().and_then(|p| p.by);
    let scans = scan_all(app, by)?;
    let cap = app.read(|r, ctx| settings::count(r, ctx.cfg, "clean.shared_keep_gb"))?.saturating_mul(1 << 30);
    let root = app.read(|r, ctx| super::target_root(r, ctx.cfg))?;
    let waited = if press.is_some() { waited_for(app, &scans)? } else { BTreeSet::new() };
    let walked = under_lease(app, || {
        let mut freed = Freed::default();
        if only.is_none() && !root.as_os_str().is_empty() {
            let bytes = super::super::heavy::collect_tombs(&root, crate::clock::file_now());
            if bytes > 0 {
                freed.take(&root, (vec!["(folders an interrupted removal left)".into()], bytes));
            }
        }
        let rest = free_scanned(&scans, enough.saturating_sub(freed.bytes), cap, only, &crate::host::usage::open_files);
        freed.bytes += rest.bytes;
        freed.units.extend(rest.units);
        freed.by_item = rest.by_item;
        if let Some(p) = press.as_ref().filter(|_| freed.bytes < enough) {
            let more = press_units(&scans, enough - freed.bytes, p.by, &waited, &|| open_files_by(p.by));
            freed.bytes += more.bytes;
            freed.units.extend(more.units);
        }
        freed
    })?;
    if walked.is_none() {
        crate::errln!("loom: build units and shared folders are kept: a heavy run or another cleanup is going");
    }
    let freed = walked.unwrap_or_default();
    // A run in a hurry records the scan it has; the next one sees what went.
    let after = if freed.bytes > 0 && by.is_none() { scan_all(app, None)? } else { scans };
    record(app, &after)?;
    Ok(freed)
}

/// The scanned folders another process's heavy run waits its turn for.
fn waited_for(app: &mut App, scans: &[TargetScan]) -> crate::error::Result<BTreeSet<PathBuf>> {
    let (pid, host) = (std::process::id() as i64, super::super::lock::hostname());
    app.read(|r, ctx| {
        let mut out = BTreeSet::new();
        for t in scans {
            let queue = crate::domain::ops::lock::target_queue(&t.target.display().to_string());
            let waiters = crate::domain::ops::lock::waiting(r, &queue, ctx.now)?;
            if waiters.iter().any(|w| !(w.pid == pid && w.host == host)) {
                out.insert(t.target.clone());
            }
        }
        Ok(out)
    })
}

/// For a heavy run still short of disk: the least recently used units of any crate, oldest first, until `enough` is
/// free or `by` passes. Only in a folder loom holds as a heavy run would, that no other run waits for (`waited`), no
/// Cargo build uses and none of whose files is open, read again here at delete time.
fn press_units(
    scans: &[TargetScan],
    enough: u64,
    by: Option<Instant>,
    waited: &BTreeSet<PathBuf>,
    open_now: &dyn Fn() -> Result<crate::host::usage::OpenFiles, String>,
) -> Freed {
    let mut freed = Freed::default();
    let open = match open_now() {
        Ok(open) => open,
        Err(why) => {
            crate::errln!("loom: no more is freed: {why}");
            return freed;
        }
    };
    let who = format!("loom's cleanup (pid {})", std::process::id());
    let mut holds = Vec::new();
    for t in scans.iter().filter(|t| t.target.is_dir() && !waited.contains(&t.target)) {
        let Some(hold) = super::super::heavy::take_hold(&t.target, &who) else { continue };
        if units::held(&t.target, &open.under(&t.target), false).is_none() {
            holds.push(hold);
        }
    }
    let folders: Vec<PathBuf> = holds.iter().map(|h| h.folder().to_path_buf()).collect();
    for (target, removed, bytes) in units::trim(&units::oldest_first(&folders), enough, by) {
        freed.take(&target, (removed, bytes));
    }
    drop(holds);
    freed
}

/// The walk under the cleanup lease. The lease stops new heavy runs, and none was going when it was taken, but a
/// Cargo or test run outside loom may be: what is open is read again here, at delete time (the scan's list was read
/// before the lease and can be stale). A shared folder is trimmed only while nothing holds it (`units::held`). With
/// `only`, the items it doesn't name are left as they are.
fn free_scanned(
    scans: &[TargetScan],
    enough: u64,
    cap: u64,
    only: Option<&BTreeSet<String>>,
    open_now: &dyn Fn() -> Result<crate::host::usage::OpenFiles, String>,
) -> Freed {
    let picked = |id: &str| only.is_none_or(|ids| ids.contains(id));
    let mut freed = Freed::default();
    let open = match open_now() {
        Ok(open) => open,
        Err(why) => {
            crate::errln!("loom: nothing is freed: {why}");
            return freed;
        }
    };
    for t in scans {
        let left = enough.saturating_sub(freed.bytes);
        if left == 0 {
            break;
        }
        // One item at a time, in the scan's order (gone and merged worktrees first).
        let mut groups: Vec<(String, Vec<units::Reclaimable>)> = Vec::new();
        for r in t.scan.reclaimable.iter() {
            let id = unit_id(&t.target, r);
            match groups.iter_mut().find(|(g, _)| *g == id) {
                Some((_, rs)) => rs.push(r.clone()),
                None => groups.push((id, vec![r.clone()])),
            }
        }
        let open_here = open.under(&t.target);
        for (id, rs) in groups.into_iter().filter(|(id, _)| picked(id)) {
            let left = enough.saturating_sub(freed.bytes);
            if left == 0 {
                break;
            }
            freed.take_for(id, &t.target, units::free(&t.target, &rs, &open_here, left));
        }
    }
    // Each shared folder is changed only while loom holds it as a heavy run would, so no run takes it meanwhile.
    let who = format!("loom's cleanup (pid {})", std::process::id());
    let mut holds: Vec<super::super::heavy::TargetHold> = Vec::new();
    for t in scans.iter().filter(|t| t.shared && picked(&folder_id(&t.target))) {
        let Some(hold) = super::super::heavy::take_hold(&t.target, &who) else {
            crate::errln!("loom: {} is not trimmed: a heavy run holds it", t.target.display());
            continue;
        };
        if let Some(why) = units::held(&t.target, &open.under(&t.target), false) {
            crate::errln!("loom: {} is not trimmed: {why}", t.target.display());
        } else if t.stale.is_some() && hold.last_used() != t.used {
            crate::errln!("loom: {} is kept: a run used it since it was scanned", t.target.display());
        } else if t.stale.is_some() && freed.bytes < enough {
            let bytes = crate::host::usage::dir_bytes(&t.target);
            match hold.remove() {
                Ok(()) => freed.take_for(folder_id(&t.target), &t.target, (vec!["(whole folder)".into()], bytes)),
                Err(e) => crate::errln!("loom: {} was not removed: {e}", t.target.display()),
            }
        } else {
            holds.push(hold);
        }
    }
    // Held folders count toward the cap (they are kept), but only the ones loom holds lose units.
    let all: Vec<PathBuf> = scans.iter().filter(|t| t.shared && t.stale.is_none()).map(|t| t.target.clone()).collect();
    let free = |o: &units::Over| holds.iter().any(|h| h.folder() == o.target);
    let over: Vec<units::Over> = units::over_cap(&all, cap).into_iter().filter(free).collect();
    for (target, removed, bytes) in units::trim(&over, enough.saturating_sub(freed.bytes), None) {
        freed.take_for(folder_id(&target), &target, (removed, bytes));
    }
    drop(holds);
    freed
}

/// Records the latest scan for `loom capacity` and the board.
pub(in crate::cli::core) fn record(app: &mut App, scans: &[TargetScan]) -> crate::error::Result<()> {
    let mut summary = heavy::ReclaimScan { at: Some(app.clock.now()), ..Default::default() };
    for t in scans {
        for r in &t.scan.reclaimable {
            let name =
                Path::new(&r.worktree).file_name().map_or(r.worktree.clone(), |n| n.to_string_lossy().into_owned());
            *summary.reclaimable.entry(name).or_default() += r.bytes;
        }
        summary.owner_unknown += t.scan.owner_unknown;
        summary.folders.push((t.target.display().to_string(), crate::host::usage::dir_bytes(&t.target)));
    }
    summary.folders.sort_by_key(|(_, b)| std::cmp::Reverse(*b));
    summary.folders.truncate(5);
    app.write(Source::Cli, |tx, _| heavy::set_reclaim_scan(tx, &summary))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use crate::domain::ops::lock;

    /// One of loom's shared folders goes whole when its toolchain is no longer installed or nothing used it for two
    /// weeks; a folder whose toolchain can't be checked, or when no toolchain could be read, stays. A folder loom
    /// didn't make never goes whole, however old: the user's files, a main clone's build, one that only looks like
    /// loom's.
    #[test]
    fn a_shared_folder_goes_whole_when_its_toolchain_is_gone_or_it_sat_unused() {
        let base = std::env::temp_dir().join(format!("loom-cargo-stale-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let gone = base.join("loom-0a1b2c3d-1.90.0-a1b2c3d4");
        let here = base.join("loom-0a1b2c3d-1.97.1-b1b2c3d4");
        let plain = base.join("loom-0a1b2c3d-rust");
        for d in [&gone, &here, &plain] {
            super::super::super::shared_target::create(d).unwrap();
            std::fs::write(d.join(".loom-heavy.lock"), "").unwrap();
        }
        let installed = BTreeSet::from(["1.97.1-b1b2c3d4".to_string()]);
        let now = crate::clock::file_now();
        assert!(stale(&gone, &base, now, &installed).is_some_and(|w| w.contains("not installed")));
        assert_eq!(stale(&gone, &base, now, &BTreeSet::new()), None, "no toolchain read: none taken for gone");
        assert_eq!(stale(&here, &base, now, &installed), None);
        assert_eq!(stale(&plain, &base, now, &installed), None);
        let later = now + STALE_AFTER + Duration::from_secs(60);
        assert!(stale(&here, &base, later, &installed).is_some_and(|w| w.contains("unused for 14 days")));
        let lookalike = base.join("acme-0a1b2c3d-1.90.0-a1b2c3d4");
        std::fs::create_dir_all(&lookalike).unwrap();
        std::fs::write(lookalike.join(".loom-target"), "loom-0a1b2c3d-1.90.0-a1b2c3d4").unwrap();
        for not_ours in [base.join("Documents"), base.join("my-project"), base.join("acme-app"), lookalike] {
            std::fs::create_dir_all(not_ours.join("notes")).unwrap();
            std::fs::write(not_ours.join(".loom-heavy.lock"), "").unwrap();
            assert_eq!(stale(&not_ours, &base, later, &installed), None, "{not_ours:?} is not loom's to delete");
            assert!(!is_shared(&not_ours, &base), "{not_ours:?} is no shared folder");
        }
        let existing = base.join("old-0a1b2c3d-1.90.0-a1b2c3d4");
        std::fs::create_dir_all(&existing).unwrap();
        super::super::super::shared_target::create(&existing).unwrap();
        assert_eq!(
            stale(&existing, &base, later, &installed),
            None,
            "a folder that was there before loom stays unmarked"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A stale folder goes whole only under its hold: while a heavy run holds it, it stays; a run that used it after
    /// the scan keeps it; scanned again and free, it goes.
    #[test]
    fn a_stale_folder_held_by_a_run_stays() {
        let base = std::env::temp_dir().join(format!("loom-cargo-stale-held-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let folder = base.join("loom-0a1b2c3d-1.90.0-a1b2c3d4");
        super::super::super::shared_target::create(&folder).unwrap();
        let folder = std::fs::canonicalize(&folder).unwrap();
        let scan = |folder: &Path| {
            let used = units::last_held(folder);
            [TargetScan {
                target: folder.to_path_buf(),
                scan: Scan::default(),
                shared: true,
                stale: Some("old".into()),
                used,
            }]
        };
        let scans = scan(&folder);
        let nothing_open = || Ok(crate::host::usage::OpenFiles::default());
        let run = super::super::super::heavy::hold_target(&folder, "/w/a (pid 1)", true).unwrap().unwrap();
        assert!(free_scanned(&scans, u64::MAX, u64::MAX, None, &nothing_open).units.is_empty());
        assert!(folder.exists(), "a run holds it");
        drop(run);
        let started = std::time::Instant::now();
        while started.elapsed() < Duration::from_secs(1) {
            assert!(free_scanned(&scans, u64::MAX, u64::MAX, None, &nothing_open).units.is_empty());
        }
        assert!(folder.exists(), "the run used it after the scan: kept");
        let scans = scan(&folder);
        let started = std::time::Instant::now();
        while folder.exists() && started.elapsed() < Duration::from_secs(5) {
            free_scanned(&scans, u64::MAX, u64::MAX, None, &nothing_open);
        }
        assert!(!folder.exists(), "scanned again and free, it goes whole");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// The scan's open files were read before the cleanup lease; a run already going can open a unit's
    /// file after that. What is open is read again under the lease, at delete time, and that unit stays.
    #[test]
    fn open_files_are_read_again_at_delete_time() {
        let target = std::env::temp_dir().join(format!("loom-cargo-reread-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&target);
        let unit = "loom-1111111111111111";
        let fp = target.join("debug/.fingerprint").join(unit);
        std::fs::create_dir_all(&fp).unwrap();
        std::fs::write(fp.join("test-lib-loom"), "fp").unwrap();
        std::fs::write(fp.join("invoked.timestamp"), "").unwrap();
        std::fs::create_dir_all(target.join("debug/deps")).unwrap();
        let binary = target.join("debug/deps").join(unit);
        std::fs::write(&binary, vec![0u8; 1000]).unwrap();
        std::fs::write(target.join(".loom-units"), format!("debug\t{unit}\t/w/gone\n")).unwrap();
        let scan = units::scan(&target, &BTreeSet::new(), &|_| Owner::Gone, false);
        assert_eq!(scan.reclaimable.len(), 1, "nothing was open when it was scanned");
        let scans = [TargetScan { target: target.clone(), scan, shared: false, stale: None, used: None }];
        let opened_since = || Ok(crate::host::usage::OpenFiles::of([binary.clone()]));
        let freed = free_scanned(&scans, u64::MAX, u64::MAX, None, &opened_since);
        assert!(freed.units.is_empty() && binary.exists(), "a test binary opened after the scan stays");
        let nothing_open = || Ok(crate::host::usage::OpenFiles::default());
        assert_eq!(free_scanned(&scans, u64::MAX, u64::MAX, None, &nothing_open).units.len(), 1);
        assert!(!binary.exists());
        let _ = std::fs::remove_dir_all(target);
    }

    /// Freeing one listed item leaves another's units alone, in the same folder, and says what that one item freed.
    #[test]
    fn only_the_named_items_units_go() {
        let target = std::env::temp_dir().join(format!("loom-cargo-only-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&target);
        let mut ledger = String::new();
        let mut binaries = Vec::new();
        for (unit, worktree) in [("loom-1111111111111111", "/w/gone-a"), ("loom-2222222222222222", "/w/gone-b")] {
            let fp = target.join("debug/.fingerprint").join(unit);
            std::fs::create_dir_all(&fp).unwrap();
            std::fs::write(fp.join("test-lib-loom"), "fp").unwrap();
            std::fs::write(fp.join("invoked.timestamp"), "").unwrap();
            std::fs::create_dir_all(target.join("debug/deps")).unwrap();
            let binary = target.join("debug/deps").join(unit);
            std::fs::write(&binary, vec![0u8; 4096]).unwrap();
            binaries.push(binary);
            ledger.push_str(&format!("debug\t{unit}\t{worktree}\n"));
        }
        std::fs::write(target.join(".loom-units"), ledger).unwrap();
        let scan = units::scan(&target, &BTreeSet::new(), &|_| Owner::Gone, false);
        assert_eq!(scan.reclaimable.len(), 2);
        let a = scan.reclaimable.iter().find(|r| r.worktree == "/w/gone-a").unwrap();
        let picked = BTreeSet::from([unit_id(&target, a)]);
        let scans = [TargetScan { target: target.clone(), scan: scan.clone(), shared: false, stale: None, used: None }];
        let nothing_open = || Ok(crate::host::usage::OpenFiles::default());
        let freed = free_scanned(&scans, u64::MAX, u64::MAX, Some(&picked), &nothing_open);
        assert!(!binaries[0].exists(), "the named item's unit goes");
        assert!(binaries[1].exists(), "the other item's unit stays");
        assert_eq!(freed.by_item.keys().collect::<Vec<_>>(), picked.iter().collect::<Vec<_>>());
        assert!(freed.by_item[&unit_id(&target, a)] >= 4096, "{:?}", freed.by_item);
        assert_eq!(freed.bytes, freed.by_item.values().sum::<u64>());
        let _ = std::fs::remove_dir_all(target);
    }

    /// A unit of crate `name` in `target`'s debug profile: its fingerprint and a `bytes`-long output, last changed
    /// `age` seconds ago; the output's path.
    fn unit_aged(target: &Path, name: &str, hash: &str, bytes: usize, age: u64) -> PathBuf {
        let id = format!("{name}-{hash}");
        let fp = target.join("debug/.fingerprint").join(&id);
        std::fs::create_dir_all(&fp).unwrap();
        std::fs::write(fp.join("lib-x"), "fp").unwrap();
        std::fs::write(fp.join("invoked.timestamp"), "").unwrap();
        std::fs::create_dir_all(target.join("debug/deps")).unwrap();
        let out = target.join("debug/deps").join(format!("lib{id}.rlib"));
        std::fs::write(&out, vec![0u8; bytes]).unwrap();
        let at = std::time::SystemTime::now() - Duration::from_secs(age);
        for p in [&fp, &out] {
            std::fs::File::open(p).unwrap().set_modified(at).unwrap();
        }
        out
    }

    fn scanned(target: &Path) -> TargetScan {
        TargetScan { target: target.to_path_buf(), scan: Scan::default(), shared: false, stale: None, used: None }
    }

    /// A run short of disk frees the least recently used units of any crate, oldest first and only as many as it
    /// needs, and never in a folder a file of which is open, a heavy run holds, or another run waits for.
    #[cfg(unix)] // a folder's change time is set through a file handle
    #[test]
    fn a_short_run_frees_the_oldest_units_of_free_folders_only() {
        let base = std::env::temp_dir().join(format!("loom-cargo-press-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let folder = |n: &str| {
            std::fs::create_dir_all(base.join(n)).unwrap();
            std::fs::canonicalize(base.join(n)).unwrap()
        };
        let (open_one, held, waited_one, free) = (folder("open"), folder("held"), folder("waited"), folder("free"));
        let opened = unit_aged(&open_one, "serde", "1111111111111111", 4096, 9000);
        let in_held = unit_aged(&held, "serde", "2222222222222222", 4096, 9000);
        let in_waited = unit_aged(&waited_one, "serde", "3333333333333333", 4096, 9000);
        let oldest = unit_aged(&free, "tokio", "4444444444444444", 4096, 7000);
        let older = unit_aged(&free, "loom", "5555555555555555", 4096, 5000);
        let newest = unit_aged(&free, "regex", "6666666666666666", 4096, 10);
        let scans: Vec<TargetScan> = [&open_one, &held, &waited_one, &free].into_iter().map(|t| scanned(t)).collect();
        let run = super::super::super::heavy::hold_target(&held, "/w/a (pid 1)", true).unwrap().unwrap();
        let waited = BTreeSet::from([waited_one.clone()]);
        let open_now = || Ok(crate::host::usage::OpenFiles::of([opened.clone()]));
        let freed = press_units(&scans, 6000, None, &waited, &open_now);
        assert!(opened.exists() && in_held.exists() && in_waited.exists(), "open, held and waited folders stay");
        assert!(!oldest.exists() && !older.exists(), "the two oldest go, third-party or not: {:?}", freed.units);
        assert!(newest.exists(), "6000 bytes were enough before the newest");
        assert!(freed.bytes >= 8192, "{}", freed.bytes);
        drop(run);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Freeing for a short run walks only under the cleanup lease: while another process cleans, nothing goes; once
    /// it is done, the run's recorded folder gives up its oldest units.
    #[cfg(unix)]
    #[test]
    fn a_short_run_frees_only_under_the_cleanup_lease() {
        use crate::store::Store;
        let dir = std::env::temp_dir().join(format!("loom-cargo-press-lease-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("target")).unwrap();
        let target = std::fs::canonicalize(dir.join("target")).unwrap();
        let old = unit_aged(&target, "tokio", "7777777777777777", 4096, 7000);
        let cfg = crate::config::Config::parse(crate::config::BUILT_IN, "built-in").unwrap();
        let now: Ts = "2026-11-25T10:00:00Z".parse().unwrap();
        let mut app = App {
            db: crate::store::Db::open(&dir.join("loom.db")).unwrap(),
            cfg,
            clock: Box::new(crate::clock::FixedClock::new(now)),
            caller: crate::cli::app::Caller { check_ancestors: false, ..Default::default() },
            json: false,
        };
        let path = target.display().to_string();
        app.write(Source::Cli, |tx, _| heavy::note_target(tx, &path)).unwrap();
        // Another loom process on this host cleans: this test's parent, alive while it runs.
        let other = Cleanup {
            pid: i64::from(std::os::unix::process::parent_id()),
            host: crate::cli::core::lock::hostname(),
            until: now.plus(CLEANUP_TTL),
        };
        let lease_json = serde_json::to_string(&other).unwrap();
        app.db.write(|tx| tx.set_meta(CLEANUP_KEY, &lease_json)).unwrap();
        let freed = reclaim(&mut app, 1, None, Some(Press { by: None })).unwrap();
        assert_eq!(freed.bytes, 0, "another process cleans");
        assert!(old.exists());
        app.db.write(|tx| tx.delete_meta(CLEANUP_KEY)).unwrap();
        let freed = reclaim(&mut app, 1, None, Some(Press { by: None })).unwrap();
        assert!(freed.bytes >= 4096 && !old.exists(), "the lease is free: the oldest unit goes ({})", freed.bytes);
        assert!(app.read(|r, _| lease(r)).unwrap().is_none(), "and the lease ends with the walk");
        drop(app);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The walk runs after the lease's transaction commits, so another writer is not locked out while it reads the
    /// disk, and the lease is already visible to it; once the walk ends the lease is gone.
    #[test]
    fn the_walk_runs_outside_the_write_transaction() {
        use crate::store::Store;
        let dir = std::env::temp_dir().join(format!("loom-cargo-reclaim-tx-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("loom.db");
        let cfg = crate::config::Config::parse(crate::config::BUILT_IN, "built-in").unwrap();
        let now: crate::clock::Ts = "2026-11-25T10:00:00Z".parse().unwrap();
        let mut app = App {
            db: crate::store::Db::open(&db_path).unwrap(),
            cfg,
            clock: Box::new(crate::clock::FixedClock::new(now)),
            caller: crate::cli::app::Caller { check_ancestors: false, ..Default::default() },
            json: false,
        };
        let walked = under_lease(&mut app, || {
            // A second connection, as another loom process would open it.
            let mut other = crate::store::Db::open(&db_path).unwrap();
            let write = other.write(|tx| tx.set_meta("test.probe", "1"));
            let held = other.read(|r| r.meta(CLEANUP_KEY)).unwrap();
            (write.is_ok(), held.is_some())
        })
        .unwrap();
        assert_eq!(walked, Some((true, true)), "another writer writes during the walk, and sees the lease");
        assert!(app.read(|r, _| lease(r)).unwrap().is_none(), "the lease ends with the walk");
        drop(app);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// While the walk runs, another `lock run heavy` is not admitted (the cleaner's lease); once the walk ends it takes
    /// its slot. Meanwhile it keeps its place in the queue, and one
    /// whose wait runs out leaves the queue.
    #[cfg(unix)]
    #[test]
    fn no_heavy_run_starts_while_the_reclaim_walks() {
        use crate::cli::core::lock::{Turn, give_up_on_cleanup, take_turn};
        use crate::store::Store;
        let dir = std::env::temp_dir().join(format!("loom-cargo-reclaim-lease-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("loom.db");
        let cfg = crate::config::Config::parse(crate::config::BUILT_IN, "built-in").unwrap();
        let now: Ts = "2026-11-25T10:00:00Z".parse().unwrap();
        let caller = crate::cli::app::Caller { check_ancestors: false, ..Default::default() };
        let mut app = App {
            db: crate::store::Db::open(&db_path).unwrap(),
            cfg: cfg.clone(),
            clock: Box::new(crate::clock::FixedClock::new(now)),
            caller: caller.clone(),
            json: false,
        };
        let host = crate::cli::core::lock::hostname();
        let me = std::process::id() as i64;
        // Another loom process on this host: its own pid, alive while the test runs (this one's parent).
        let other = i64::from(std::os::unix::process::parent_id());
        let claim = lock::Claim {
            domain: "heavy",
            ttl: Duration::from_secs(600),
            pid: other,
            host: &host,
            command: "cargo test",
        };
        let turn = |db: &mut crate::store::Db| {
            db.write(|tx| {
                let ctx = caller.resolve(&*tx, &cfg, now, Source::Cli)?;
                take_turn(tx, &ctx, &claim, 0)
            })
            .unwrap()
        };
        let mut during = None;
        let mut queued = Vec::new();
        let mut left = None;
        under_lease(&mut app, || {
            let mut db = crate::store::Db::open(&db_path).unwrap();
            during = Some(turn(&mut db));
            queued = db.read(|r| lock::queue(r, "heavy")).unwrap();
            // A second waiter whose wait ran out during the cleanup.
            let mut quitter = App {
                db: crate::store::Db::open(&db_path).unwrap(),
                cfg: cfg.clone(),
                clock: Box::new(crate::clock::FixedClock::new(now)),
                caller: caller.clone(),
                json: false,
            };
            let gone = lock::Claim { pid: other + 1_000_000, ..claim };
            quitter.write(Source::Cli, |tx, ctx| take_turn(tx, ctx, &gone, 0)).unwrap();
            let err = give_up_on_cleanup(&mut quitter, "heavy", gone.pid, &host, me);
            let after = quitter.read(|r, _| lock::queue(r, "heavy")).unwrap();
            left = Some((err.code, after.iter().any(|w| w.pid == gone.pid), after.iter().any(|w| w.pid == other)));
            0
        })
        .unwrap();
        assert!(matches!(during, Some(Turn::Cleanup(p)) if p == me), "held back while the walk runs");
        assert!(queued.iter().any(|w| w.pid == other && w.seen_at == now), "it keeps its place: {queued:?}");
        assert_eq!(left, Some((crate::error::ErrorCode::Timeout, false, true)), "only the one that gave up left");
        let mut db = crate::store::Db::open(&db_path).unwrap();
        assert!(matches!(turn(&mut db), Turn::Lock(Ok(_))), "admitted once the walk ended");
        drop((app, db));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Nothing is freed while a heavy run holds a slot: Cargo finds another worktree's unit Fresh and runs its binary
    /// without rebuilding, so what a running build starts next can't be told from its folder. Once it ends, the walk
    /// runs.
    #[cfg(unix)]
    #[test]
    fn nothing_is_freed_while_a_heavy_run_holds_a_slot() {
        let dir = std::env::temp_dir().join(format!("loom-cargo-reclaim-held-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("loom.db");
        let cfg = crate::config::Config::parse(crate::config::BUILT_IN, "built-in").unwrap();
        let now: Ts = "2026-11-25T10:00:00Z".parse().unwrap();
        let caller = crate::cli::app::Caller { check_ancestors: false, ..Default::default() };
        let mut app = App {
            db: crate::store::Db::open(&db_path).unwrap(),
            cfg: cfg.clone(),
            clock: Box::new(crate::clock::FixedClock::new(now)),
            caller: caller.clone(),
            json: false,
        };
        let host = crate::cli::core::lock::hostname();
        let claim = lock::Claim {
            domain: "heavy",
            ttl: Duration::from_secs(600),
            pid: 4242,
            host: &host,
            command: "cargo test",
        };
        app.write(Source::Cli, |tx, ctx| lock::acquire_in_turn(tx, ctx, &claim, 0, &|_| true))
            .unwrap()
            .expect("a slot");
        assert_eq!(under_lease(&mut app, || ()).unwrap(), None, "held: no walk");
        assert_eq!(super::super::before_heavy(&mut app, 1), None, "held: a waiter scans nothing");
        assert!(app.read(|r, _| heavy::reclaim_scan(r)).unwrap().is_none(), "no scan was recorded");
        app.write(Source::Cli, |tx, ctx| lock::release(tx, ctx, "heavy", 4242, &host, None, None)).unwrap();
        // A lease that ran out while its command still runs here holds too: its loom was killed, the build goes on.
        let ran_out = lock::Claim { ttl: Duration::ZERO, pid: 4243, ..claim };
        app.write(Source::Cli, |tx, ctx| lock::acquire_in_turn(tx, ctx, &ran_out, 0, &|_| true))
            .unwrap()
            .expect("a slot");
        // SAFETY: getpgrp only reads this process's group id.
        let group = i64::from(unsafe { libc::getpgrp() });
        app.write(Source::Cli, |tx, _| lock::set_child(tx, "heavy", 4243, &host, group)).unwrap();
        assert_eq!(under_lease(&mut app, || ()).unwrap(), None, "its command runs: no walk");
        // Six hours on, the lease is no longer kept for its command: a daemon left in the group can't block for good.
        let mut later = App {
            db: crate::store::Db::open(&db_path).unwrap(),
            cfg: cfg.clone(),
            clock: Box::new(crate::clock::FixedClock::new(now.plus(lock::COMMAND_CEILING + Duration::from_secs(60)))),
            caller: caller.clone(),
            json: false,
        };
        assert_eq!(under_lease(&mut later, || ()).unwrap(), Some(()), "past the ceiling the walk runs");
        drop(later);
        app.write(Source::Cli, |tx, ctx| lock::release(tx, ctx, "heavy", 4243, &host, None, None)).unwrap();
        assert_eq!(under_lease(&mut app, || ()).unwrap(), Some(()), "free: the walk runs");
        drop(app);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
