//! Reclaims loom's own build units (`units`) when a heavy run does not fit, and nothing by age (CER-919). The walk runs
//! under a cleanup lease that heavy admission honors, so no heavy run starts while units go; it runs after the lease's
//! transaction commits, so no other writer waits on the filesystem.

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

/// Runs `walk` under the cleanup lease, or not at all (None) while another process holds it.
fn under_lease<T>(app: &mut App, walk: impl FnOnce() -> T) -> crate::error::Result<Option<T>> {
    let (pid, host) = (std::process::id() as i64, super::super::lock::hostname());
    let taken = app.write(Source::Cli, |tx, ctx| {
        if cleaning(&*tx, ctx.now, pid, &host)?.is_some() {
            return Ok(false);
        }
        let lease = Cleanup { pid, host: host.clone(), until: ctx.now.plus(CLEANUP_TTL) };
        tx.set_meta(CLEANUP_KEY, &serde_json::to_string(&lease).map_err(|e| crate::error::Error::internal(e.to_string()))?)?;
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
    let root = super::expand(&settings::get(r, cfg, "scheduler.target_root")?);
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

/// One target folder's scan, with the open files it was made against.
pub(in crate::cli::core) struct TargetScan {
    pub target: PathBuf,
    pub scan: Scan,
    open: BTreeSet<PathBuf>,
}

/// Scans every target folder. A folder whose open files can't be listed is skipped: nothing in it is provably unused.
pub(in crate::cli::core) fn scan_all(app: &mut App) -> crate::error::Result<Vec<TargetScan>> {
    let targets = app.read(|r, ctx| targets(r, ctx.cfg))?;
    let worktrees: BTreeSet<String> = targets.iter().flat_map(|t| units::ledger(t).into_values()).collect();
    let states: BTreeMap<String, Owner> = app.read(|r, _| {
        worktrees.iter().map(|w| Ok((w.clone(), owner_state(r, w)?))).collect::<crate::error::Result<_>>()
    })?;
    let mut out = Vec::new();
    for target in targets {
        let open = match crate::host::usage::open_under(&target) {
            Ok(open) => open,
            Err(why) => {
                eprintln!("loom: {} is not scanned for reclaimable builds: {why}", target.display());
                continue;
            }
        };
        let scan = units::scan(&target, &open, &|w| states.get(w).copied().unwrap_or(Owner::Live));
        out.push(TargetScan { target, scan, open });
    }
    Ok(out)
}

/// What was freed: bytes and the units, and what stays.
pub(in crate::cli::core) struct Freed {
    pub bytes: u64,
    pub units: Vec<String>,
}

/// Frees provably unused units, the gone and merged worktrees' first, until `enough` bytes are free (all of them with
/// `u64::MAX`), and records the scan for `loom capacity`. Nothing while another process cleans.
pub(in crate::cli::core) fn reclaim(app: &mut App, enough: u64) -> crate::error::Result<Freed> {
    let scans = scan_all(app)?;
    let walked = under_lease(app, || {
        let mut freed = Freed { bytes: 0, units: Vec::new() };
        for t in &scans {
            let left = enough.saturating_sub(freed.bytes);
            if left == 0 {
                break;
            }
            let (units, bytes) = units::free(&t.target, &t.scan.reclaimable, &t.open, left);
            freed.bytes += bytes;
            freed.units.extend(units.into_iter().map(|u| format!("{}/{u}", t.target.display())));
        }
        freed
    })?;
    let freed = walked.unwrap_or(Freed { bytes: 0, units: Vec::new() });
    let after = scan_all(app)?;
    record(app, &after)?;
    Ok(freed)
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
    }
    app.write(Source::Cli, |tx, _| heavy::set_reclaim_scan(tx, &summary))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::ops::lock;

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
        let claim = lock::Claim { domain: "heavy", ttl: Duration::from_secs(600), pid: other, host: &host, command: "cargo test" };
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
}
