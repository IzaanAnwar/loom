//! Reclaims loom's own build units (`units`) and trims shared Cargo folders, only while no heavy run goes. The walk
//! runs under a cleanup lease that heavy admission honors, so no heavy run starts while units go; it runs after the
//! lease's transaction commits, so no other writer waits on the filesystem.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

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
pub(in crate::cli::core) fn cleaning(r: &dyn Reader, now: Ts, pid: i64, host: &str) -> crate::error::Result<Option<i64>> {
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
    let running = |l: &crate::domain::model::Lock| l.host == host && super::super::lock::holder_alive(l);
    Ok(cleaning(r, now, pid, host)?.is_none() && crate::domain::ops::lock::held_live(r, "heavy", now, &running)?.is_empty())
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

/// The Cargo target folders loom's heavy runs built into: each recorded one, and each worktree's folder under
/// `scheduler.target_root`. Only real directories, never through a symlink.
fn targets(r: &dyn Reader, cfg: &crate::config::Config) -> crate::error::Result<Vec<PathBuf>> {
    let mut out: BTreeSet<PathBuf> = heavy::targets(r)?.into_iter().map(PathBuf::from).collect();
    let root = super::target_root(r, cfg)?;
    if root.is_dir() {
        for entry in std::fs::read_dir(&root).into_iter().flatten().flatten() {
            out.insert(entry.path());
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
    let Some(branch) = super::run(Some(Path::new(path)), "git", &["rev-parse", "--abbrev-ref", "HEAD"]) else {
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
}

/// A shared folder unused this long goes whole: its worktrees have moved on, and a build rebuilds it.
const STALE_AFTER: Duration = Duration::from_secs(14 * 24 * 3600);

/// Whether `target` is one of loom's own shared folders, under the set `root`.
fn under_root(target: &Path, root: &Path) -> bool {
    !root.as_os_str().is_empty() && target.starts_with(root)
}

/// Whether worktrees share `target`: it is under `root` (loom's shared folders), several worktrees built into it, or
/// it is inside none of the worktrees that did.
fn is_shared(target: &Path, root: &Path) -> bool {
    let builders = super::builders(target);
    under_root(target, root) || builders.len() > 1 || builders.iter().any(|b| !target.starts_with(b))
}

/// Why one of loom's own shared folders goes whole, if it does: nothing used it for `STALE_AFTER`, or it is for a
/// toolchain no longer installed (`installed` holds those that are; empty when none could be read, and then none is
/// taken for gone).
fn stale(target: &Path, now: std::time::SystemTime, installed: &BTreeSet<String>) -> Option<String> {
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
pub(in crate::cli::core) fn scan_all(app: &mut App) -> crate::error::Result<Vec<TargetScan>> {
    let targets = app.read(|r, ctx| targets(r, ctx.cfg))?;
    let root = app.read(|r, ctx| super::target_root(r, ctx.cfg))?;
    let root = std::fs::canonicalize(&root).unwrap_or(root);
    let worktrees: BTreeSet<String> = targets.iter().flat_map(|t| units::ledger(t).into_values().flatten()).collect();
    let states: BTreeMap<String, Owner> = app.read(|r, _| {
        worktrees.iter().map(|w| Ok((w.clone(), owner_state(r, w)?))).collect::<crate::error::Result<_>>()
    })?;
    let open = match crate::host::usage::open_files() {
        Ok(open) => open,
        Err(why) => {
            crate::errln!("loom: build folders are not scanned for reclaimable builds: {why}");
            return Ok(Vec::new());
        }
    };
    let ours = targets.iter().any(|t| under_root(t, &root));
    let installed = if ours { super::super::shared_target::installed() } else { BTreeSet::new() };
    let now = std::time::SystemTime::now();
    Ok(targets
        .into_iter()
        .map(|target| {
            let shared = is_shared(&target, &root);
            let owner = |w: &str| states.get(w).copied().unwrap_or(Owner::Live);
            let scan = units::scan(&target, &open.under(&target), &owner, shared);
            let stale = under_root(&target, &root).then(|| stale(&target, now, &installed)).flatten();
            TargetScan { target, scan, shared, stale }
        })
        .collect())
}

/// What was freed: bytes and the units.
pub(in crate::cli::core) struct Freed {
    pub bytes: u64,
    pub units: Vec<String>,
}

impl Freed {
    fn take(&mut self, target: &Path, (units, bytes): (Vec<String>, u64)) {
        self.bytes += bytes;
        self.units.extend(units.into_iter().map(|u| format!("{}/{u}", target.display())));
    }
}

/// Frees provably unused units, the gone and merged worktrees' first, then the shared folders that go whole, then
/// trims the shared folders to `clean.shared_keep_gb` of workspace outputs in all, until `enough` bytes are free (all
/// of it with `u64::MAX`), and records the scan for `loom capacity`. Nothing while another process cleans or a heavy
/// run goes.
pub(in crate::cli::core) fn reclaim(app: &mut App, enough: u64) -> crate::error::Result<Freed> {
    let scans = scan_all(app)?;
    let cap = app.read(|r, ctx| settings::count(r, ctx.cfg, "clean.shared_keep_gb"))?.saturating_mul(1 << 30);
    let walked = under_lease(app, || free_scanned(&scans, enough, cap, &crate::host::usage::open_files))?;
    if walked.is_none() {
        crate::errln!("loom: build units and shared folders are kept: a heavy run or another cleanup is going");
    }
    let freed = walked.unwrap_or(Freed { bytes: 0, units: Vec::new() });
    let after = if freed.bytes > 0 { scan_all(app)? } else { scans };
    record(app, &after)?;
    Ok(freed)
}

/// The walk under the cleanup lease. The lease stops new heavy runs, and none was going when it was taken, but a
/// Cargo or test run outside loom may be: what is open is read again here, at delete time (the scan's list was read
/// before the lease and can be stale). A shared folder is trimmed only while nothing holds it (`units::held`).
fn free_scanned(
    scans: &[TargetScan],
    enough: u64,
    cap: u64,
    open_now: &dyn Fn() -> Result<crate::host::usage::OpenFiles, String>,
) -> Freed {
    let mut freed = Freed { bytes: 0, units: Vec::new() };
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
        freed.take(&t.target, units::free(&t.target, &t.scan.reclaimable, &open.under(&t.target), left));
    }
    let held = |t: &TargetScan| units::held(&t.target, &open.under(&t.target), super::super::heavy::target_in_use(&t.target));
    let mut free: Vec<PathBuf> = Vec::new();
    for t in scans.iter().filter(|t| t.shared) {
        match held(t) {
            Some(why) => crate::errln!("loom: {} is not trimmed: {why}", t.target.display()),
            None if t.stale.is_some() && freed.bytes < enough => {
                let bytes = crate::host::usage::dir_bytes(&t.target);
                if std::fs::remove_dir_all(&t.target).is_ok() {
                    freed.take(&t.target, (vec!["(whole folder)".into()], bytes));
                }
            }
            None => free.push(t.target.clone()),
        }
    }
    // Held folders count toward the cap (they are kept), but only free ones lose units.
    let all: Vec<PathBuf> = scans.iter().filter(|t| t.shared && t.stale.is_none()).map(|t| t.target.clone()).collect();
    let over: Vec<units::Over> = units::over_cap(&all, cap).into_iter().filter(|o| free.contains(&o.target)).collect();
    for (target, removed, bytes) in units::trim(&over, enough.saturating_sub(freed.bytes)) {
        freed.take(&target, (removed, bytes));
    }
    freed
}

/// Records the latest scan for `loom capacity` and the board.
pub(in crate::cli::core) fn record(app: &mut App, scans: &[TargetScan]) -> crate::error::Result<()> {
    let mut summary = heavy::ReclaimScan { at: Some(app.clock.now()), ..Default::default() };
    for t in scans {
        for r in &t.scan.reclaimable {
            let name = Path::new(&r.worktree).file_name().map_or(r.worktree.clone(), |n| n.to_string_lossy().into_owned());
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
    use crate::domain::ops::lock;

    /// One of loom's shared folders goes whole when its toolchain is no longer installed or nothing used it for two
    /// weeks; a folder whose toolchain can't be checked, or when no toolchain could be read, stays.
    #[test]
    fn a_shared_folder_goes_whole_when_its_toolchain_is_gone_or_it_sat_unused() {
        let base = std::env::temp_dir().join(format!("loom-cargo-stale-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let gone = base.join("loom-0a1b2c3d-1.90.0-a1b2c3d4");
        let here = base.join("loom-0a1b2c3d-1.97.1-b1b2c3d4");
        let plain = base.join("loom-0a1b2c3d-rust");
        for d in [&gone, &here, &plain] {
            std::fs::create_dir_all(d).unwrap();
            std::fs::write(d.join(".loom-heavy.lock"), "").unwrap();
        }
        let installed = BTreeSet::from(["1.97.1-b1b2c3d4".to_string()]);
        let now = std::time::SystemTime::now();
        assert!(stale(&gone, now, &installed).is_some_and(|w| w.contains("not installed")));
        assert_eq!(stale(&gone, now, &BTreeSet::new()), None, "no toolchain read: none taken for gone");
        assert_eq!(stale(&here, now, &installed), None);
        assert_eq!(stale(&plain, now, &installed), None);
        let later = now + STALE_AFTER + Duration::from_secs(60);
        assert!(stale(&here, later, &installed).is_some_and(|w| w.contains("unused for 14 days")));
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
        let scans = [TargetScan { target: target.clone(), scan, shared: false, stale: None }];
        let opened_since = || Ok(crate::host::usage::OpenFiles::of([binary.clone()]));
        let freed = free_scanned(&scans, u64::MAX, u64::MAX, &opened_since);
        assert!(freed.units.is_empty() && binary.exists(), "a test binary opened after the scan stays");
        let nothing_open = || Ok(crate::host::usage::OpenFiles::default());
        assert_eq!(free_scanned(&scans, u64::MAX, u64::MAX, &nothing_open).units.len(), 1);
        assert!(!binary.exists());
        let _ = std::fs::remove_dir_all(target);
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
        let claim = lock::Claim { domain: "heavy", ttl: Duration::from_secs(600), pid: 4242, host: &host, command: "cargo test" };
        app.write(Source::Cli, |tx, ctx| lock::acquire_in_turn(tx, ctx, &claim, 0, &|_| true)).unwrap().expect("a slot");
        assert_eq!(under_lease(&mut app, || ()).unwrap(), None, "held: no walk");
        assert_eq!(super::super::before_heavy(&mut app, 1), None, "held: a waiter scans nothing");
        assert!(app.read(|r, _| heavy::reclaim_scan(r)).unwrap().is_none(), "no scan was recorded");
        app.write(Source::Cli, |tx, ctx| lock::release(tx, ctx, "heavy", 4242, &host, None, None)).unwrap();
        // A lease that ran out while its command still runs here holds too: its loom was killed, the build goes on.
        let ran_out = lock::Claim { ttl: Duration::ZERO, pid: 4243, ..claim };
        app.write(Source::Cli, |tx, ctx| lock::acquire_in_turn(tx, ctx, &ran_out, 0, &|_| true)).unwrap().expect("a slot");
        // SAFETY: getpgrp only reads this process's group id.
        let group = i64::from(unsafe { libc::getpgrp() });
        app.write(Source::Cli, |tx, _| lock::set_child(tx, "heavy", 4243, &host, group)).unwrap();
        assert_eq!(under_lease(&mut app, || ()).unwrap(), None, "its command runs: no walk");
        app.write(Source::Cli, |tx, ctx| lock::release(tx, ctx, "heavy", 4243, &host, None, None)).unwrap();
        assert_eq!(under_lease(&mut app, || ()).unwrap(), Some(()), "free: the walk runs");
        drop(app);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
