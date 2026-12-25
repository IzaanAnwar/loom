//! Prune stale artifacts in loom's shared Cargo targets while builds are idle.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::cli::app::App;
use crate::clock::Ts;
use crate::domain::model::Source;
use crate::domain::ops::{lock, settings};
use crate::store::Reader;

const PRUNE_KEY: &str = "clean.cargo_pruned_at";
const PRUNE_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);
const KEEP_AGE: Duration = Duration::from_secs(3 * 24 * 60 * 60);
/// The cleanup lease (`Cleanup`) while a prune walks the targets.
const CLEANUP_KEY: &str = "clean.cargo_cleanup";
/// A walk takes seconds; a lease left by a pruner that died runs out after this.
const CLEANUP_TTL: Duration = Duration::from_secs(15 * 60);

/// Who is pruning. No heavy run is admitted meanwhile: a script can start an older executable from `deps` without
/// any Cargo lock, and the walk would remove it under it.
#[derive(serde::Serialize, serde::Deserialize)]
struct Cleanup {
    pid: i64,
    host: String,
    until: Ts,
}

pub(in crate::cli::core) fn before_heavy(app: &mut App) {
    if super::command::refused().is_some() {
        return;
    }
    match prune_when_due(app, prune_root) {
        Ok(freed) if freed > 0 => crate::errln!("loom: pruned {} of stale Cargo artifacts", super::gb(freed)),
        Err(error) => crate::errln!("loom: could not prune stale Cargo artifacts: {error}"),
        _ => {}
    }
}

/// The pid of another process pruning now, while its cleanup lease runs and it is alive: a heavy run waits for it.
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

/// A short write transaction takes the turn: the throttle, the heavy-lease check, the stamp and the cleanup lease,
/// which heavy admission honors until the walk ends. The walk runs after it commits, so no other writer waits on the
/// filesystem.
fn prune_when_due(app: &mut App, prune: impl FnOnce(&Path, SystemTime) -> u64) -> crate::error::Result<u64> {
    let (pid, host) = (std::process::id() as i64, super::super::lock::hostname());
    let due = app.write(Source::Cli, |tx, ctx| {
        let last = tx.meta(PRUNE_KEY)?.and_then(|last| last.parse::<Ts>().ok());
        if last.is_some_and(|last| last > ctx.now.minus(PRUNE_INTERVAL))
            || !lock::held(tx, "heavy", ctx.now)?.is_empty()
            || cleaning(&*tx, ctx.now, pid, &host)?.is_some()
        {
            return Ok(None);
        }
        let root = super::expand(&settings::get(tx, ctx.cfg, "scheduler.target_root")?);
        let cutoff = UNIX_EPOCH + Duration::from_millis(ctx.now.minus(KEEP_AGE).unix_ms().max(0) as u64);
        tx.set_meta(PRUNE_KEY, &ctx.now.to_string())?;
        let lease = Cleanup { pid, host: host.clone(), until: ctx.now.plus(CLEANUP_TTL) };
        tx.set_meta(
            CLEANUP_KEY,
            &serde_json::to_string(&lease).map_err(|e| crate::error::Error::internal(e.to_string()))?,
        )?;
        Ok(Some((root, cutoff)))
    })?;
    let Some((root, cutoff)) = due else { return Ok(0) };
    let freed = prune(&root, cutoff);
    app.write(Source::Cli, |tx, _| {
        if lease(&*tx)?.is_some_and(|c| c.pid == pid && c.host == host) {
            tx.delete_meta(CLEANUP_KEY)?;
        }
        Ok(())
    })?;
    Ok(freed)
}

fn prune_root(root: &Path, cutoff: SystemTime) -> u64 {
    let mut freed = 0;
    for_each_dir(root, |target| {
        for_each_dir(target, |profile| {
            freed += prune_profile(profile, cutoff);
        });
    });
    freed
}

fn for_each_dir(root: &Path, mut visit: impl FnMut(&Path)) {
    if !fs::symlink_metadata(root).is_ok_and(|meta| meta.is_dir()) {
        return;
    }
    for entry in fs::read_dir(root).into_iter().flatten().flatten() {
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            visit(&entry.path());
        }
    }
}

fn prune_profile(profile: &Path, cutoff: SystemTime) -> u64 {
    let lock_path = profile.join(".cargo-lock");
    if !fs::symlink_metadata(&lock_path).is_ok_and(|meta| meta.is_file()) {
        return 0;
    }
    let mut locks = Vec::new();
    for name in [".cargo-lock", ".cargo-artifact-lock", ".cargo-build-lock"] {
        let path = profile.join(name);
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_file() => {
                let Ok(lock) = File::options().read(true).write(true).open(path) else { return 0 };
                if lock.try_lock().is_err() {
                    return 0;
                }
                locks.push(lock);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && name != ".cargo-lock" => {}
            _ => return 0,
        }
    }
    prune_artifacts(profile, cutoff)
}

/// The stale compiler output of one profile: files in `deps` and sessions in `incremental`, and Cargo 1.100's units
/// (`build/<package>/<hash>`, each unit's outputs beside its fingerprint), removed whole so Cargo rebuilds them.
fn prune_artifacts(profile: &Path, cutoff: SystemTime) -> u64 {
    let mut freed = 0;
    let mut prune = |path: PathBuf, is_dir: bool| {
        let Some(bytes) = stale_artifact(&path, cutoff) else { return };
        let removed = if is_dir { fs::remove_dir_all(&path) } else { fs::remove_file(&path) };
        if removed.is_ok() {
            freed += bytes;
        }
    };
    for (path, is_dir) in entries(&profile.join("deps")) {
        if !is_dir {
            prune(path, false);
        }
    }
    for (path, is_dir) in entries(&profile.join("incremental")) {
        if is_dir {
            prune(path, true);
        }
    }
    for (package, is_dir) in entries(&profile.join("build")) {
        if !is_dir {
            continue;
        }
        for (unit, is_dir) in entries(&package) {
            if is_dir && fs::symlink_metadata(unit.join("fingerprint")).is_ok_and(|meta| meta.is_dir()) {
                prune(unit, true);
            }
        }
        // Only a package folder its pruned units left empty goes.
        let _ = fs::remove_dir(&package);
    }
    freed
}

/// The entries of `dir` that are no symlink, each with whether it is a directory; none when `dir` is no directory.
fn entries(dir: &Path) -> Vec<(PathBuf, bool)> {
    if !fs::symlink_metadata(dir).is_ok_and(|meta| meta.is_dir()) {
        return Vec::new();
    }
    let kinds = fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|e| Some((e.path(), e.file_type().ok()?)));
    kinds.filter(|(_, kind)| !kind.is_symlink()).map(|(path, kind)| (path, kind.is_dir())).collect()
}

/// The bytes of a file, or of a folder every file of which (at any depth) was neither written nor read since
/// `cutoff`; none when one was. A folder's own times don't count: they move whenever an entry is added or removed.
fn stale_artifact(path: &Path, cutoff: SystemTime) -> Option<u64> {
    let meta = fs::symlink_metadata(path).ok()?;
    if meta.is_dir() {
        let mut size = 0;
        for child in fs::read_dir(path).ok()? {
            size += stale_artifact(&child.ok()?.path(), cutoff)?;
        }
        return Some(size);
    }
    if meta.modified().ok()? >= cutoff || meta.accessed().is_ok_and(|access| access >= cutoff) {
        return None;
    }
    meta.is_file().then_some(meta.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The walk runs after the throttle's transaction commits, so another writer is not locked out while it reads the
    /// disk, and the stamp is already visible to it; a second call inside the interval walks nothing.
    #[test]
    fn the_prune_walk_runs_outside_the_write_transaction() {
        let dir = std::env::temp_dir().join(format!("loom-cargo-prune-tx-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("loom.db");
        let mut cfg = crate::config::Config::parse(crate::config::BUILT_IN, "built-in").unwrap();
        cfg.settings.insert("scheduler.target_root".into(), dir.join("targets").display().to_string());
        let now: crate::clock::Ts = "2026-11-25T10:00:00Z".parse().unwrap();
        let mut app = App {
            db: crate::store::Db::open(&db_path).unwrap(),
            cfg,
            clock: Box::new(crate::clock::FixedClock::new(now)),
            caller: crate::cli::app::Caller { check_ancestors: false, ..Default::default() },
            json: false,
        };
        let mut walked = None;
        prune_when_due(&mut app, |root, _| {
            use crate::store::Store;
            // A second connection, as another loom process would open it: it waits its busy timeout, then fails.
            let mut other = crate::store::Db::open(&db_path).unwrap();
            let write = other.write(|tx| tx.set_meta("test.probe", "1"));
            let stamp = other.read(|r| r.meta(PRUNE_KEY)).unwrap();
            walked = Some((root.to_path_buf(), write.is_ok(), stamp));
            0
        })
        .unwrap();
        let (root, wrote, stamp) = walked.expect("due on the first call");
        assert_eq!(root, dir.join("targets"));
        assert!(wrote, "another writer can take the write lock during the walk");
        assert_eq!(stamp, Some(now.to_string()), "the stamp committed before the walk");
        prune_when_due(&mut app, |_, _| panic!("walked again inside the interval")).unwrap();
        drop(app);
        fs::remove_dir_all(dir).unwrap();
    }

    /// While the walk runs, another `lock run heavy` is not admitted (the pruner's cleanup lease), though it skips
    /// pruning on the stamp; once the walk ends it takes its slot. Meanwhile it keeps its place in the queue, and one
    /// whose wait runs out leaves the queue.
    #[cfg(unix)]
    #[test]
    fn no_heavy_run_starts_while_the_prune_walks() {
        use crate::cli::core::lock::{Turn, give_up_on_cleanup, take_turn};
        use crate::store::Store;
        let dir = std::env::temp_dir().join(format!("loom-cargo-prune-lease-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("loom.db");
        let mut cfg = crate::config::Config::parse(crate::config::BUILT_IN, "built-in").unwrap();
        cfg.settings.insert("scheduler.target_root".into(), dir.join("targets").display().to_string());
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
        prune_when_due(&mut app, |_, _| {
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
        fs::remove_dir_all(dir).unwrap();
    }

    /// Sets a file's write and read times; a file opened only for reading can't take them on Windows.
    fn age(path: &Path, at: SystemTime) {
        let file = File::options().write(true).open(path).unwrap();
        file.set_times(fs::FileTimes::new().set_modified(at).set_accessed(at)).unwrap();
    }

    /// Every file under `dir`, at any depth.
    fn files(dir: &Path) -> Vec<PathBuf> {
        entries(dir).into_iter().flat_map(|(path, is_dir)| if is_dir { files(&path) } else { vec![path] }).collect()
    }

    #[test]
    fn pruning_drops_only_stale_artifacts_and_keeps_each_target() {
        let dir = std::env::temp_dir().join(format!("loom-cargo-prune-{}", std::process::id()));
        let profile = dir.join("debug");
        let old = UNIX_EPOCH + Duration::from_secs(10);
        let fresh = UNIX_EPOCH + Duration::from_secs(30);
        let write = |relative: &str, at| {
            let path = profile.join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, "data").unwrap();
            age(&path, at);
            path
        };
        let stale = write("deps/libold.rmeta", old);
        let active = write("deps/libnew.rmeta", fresh);
        let incremental = write("incremental/used/file", fresh);
        let cutoff = UNIX_EPOCH + Duration::from_secs(20);
        assert_eq!(prune_artifacts(&profile, cutoff), 4);
        assert!(!stale.exists());
        assert!(profile.exists() && active.is_file() && incremental.is_file());
        fs::remove_dir_all(dir).unwrap();
    }

    /// Cargo 1.100 keeps each unit in `build/<package>/<hash>` with its fingerprint and no `deps` folder: a stale
    /// unit goes whole, a unit with one fresh file stays, and folders that hold no unit are left alone.
    #[test]
    fn pruning_takes_whole_stale_units_from_the_build_dir() {
        let dir = std::env::temp_dir().join(format!("loom-cargo-prune-units-{}", std::process::id()));
        let profile = dir.join("debug");
        let old = UNIX_EPOCH + Duration::from_secs(10);
        let fresh = UNIX_EPOCH + Duration::from_secs(30);
        let write = |relative: &str, at| {
            let path = profile.join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, "data").unwrap();
            age(&path, at);
            path
        };
        write("build/app/1111/fingerprint/lib-app", old);
        write("build/app/1111/out/libapp-1111.rmeta", old);
        let kept = write("build/app/2222/out/libapp-2222.rlib", fresh);
        write("build/app/2222/fingerprint/lib-app", old);
        write("build/gone/3333/fingerprint/lib-gone", old);
        let script = write("build/legacy-4444/out/generated.rs", old);
        let uplifted = write("libapp.rlib", old);
        let cutoff = UNIX_EPOCH + Duration::from_secs(20);
        assert_eq!(prune_artifacts(&profile, cutoff), 12);
        assert!(!profile.join("build/app/1111").exists() && !profile.join("build/gone").exists());
        assert!(kept.is_file() && profile.join("build/app/2222/fingerprint/lib-app").is_file());
        assert!(script.is_file() && uplifted.is_file(), "only units go");
        fs::remove_dir_all(dir).unwrap();
    }

    /// The real Cargo, whichever layout it builds: every artifact of a stale build is pruned, and the next build
    /// makes them again.
    #[test]
    fn cargo_rebuilds_after_its_stale_metadata_is_pruned() {
        let project = std::env::temp_dir().join(format!("loom-cargo-prune-build-{}", std::process::id()));
        let _ = fs::remove_dir_all(&project);
        fs::create_dir_all(project.join("src")).unwrap();
        fs::write(project.join("Cargo.toml"), "[package]\nname = \"prune-fixture\"\nversion = \"0.1.0\"\n").unwrap();
        fs::write(project.join("src/lib.rs"), "pub fn answer() -> u32 { 42 }").unwrap();
        let target = project.join("target");
        let build = || {
            let output = std::process::Command::new(env!("CARGO"))
                .args(["check", "--offline", "--target-dir"])
                .arg(&target)
                .current_dir(&project)
                .env_remove("CARGO_BUILD_BUILD_DIR")
                .output()
                .unwrap();
            assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        };
        let profile = target.join("debug");
        let artifacts = || [profile.join("deps"), profile.join("build")].iter().flat_map(|d| files(d)).count();
        build();
        assert!(artifacts() > 0, "the check wrote its metadata");
        let old = UNIX_EPOCH + Duration::from_secs(10);
        for file in ["deps", "build", "incremental"].iter().flat_map(|d| files(&profile.join(d))) {
            age(&file, old);
        }
        let cutoff = UNIX_EPOCH + Duration::from_secs(20);
        assert!(prune_profile(&profile, cutoff) > 0);
        assert_eq!(artifacts(), 0);
        build();
        assert!(artifacts() > 0, "rebuilt");
        fs::remove_dir_all(project).unwrap();
    }
}
