use std::time::Duration;

use super::*;

/// A Cargo target folder with one `debug` profile.
struct Target(PathBuf);

impl Target {
    fn new(name: &str) -> Target {
        let dir = std::env::temp_dir().join(format!("loom-units-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("debug/.fingerprint")).unwrap();
        fs::write(dir.join("debug/.cargo-lock"), "").unwrap();
        Target(dir)
    }

    /// A unit built at `secs` past the epoch: its fingerprint, a test binary, its dep-info and an object file.
    fn unit(&self, id: &str, kind: &str, secs: u64) -> Vec<PathBuf> {
        let fp = self.0.join("debug/.fingerprint").join(id);
        fs::create_dir_all(&fp).unwrap();
        fs::write(fp.join(kind), "fp").unwrap();
        let stamp = fp.join("invoked.timestamp");
        fs::write(&stamp, "").unwrap();
        let at = SystemTime::UNIX_EPOCH + Duration::from_secs(secs);
        File::options().write(true).open(&stamp).unwrap().set_modified(at).unwrap();
        let deps = self.0.join("debug/deps");
        fs::create_dir_all(&deps).unwrap();
        let files = [deps.join(id), deps.join(format!("{id}.d")), deps.join(format!("{id}.loom.abc-cgu.0.rcgu.o"))];
        for f in &files {
            fs::write(f, vec![0u8; 1000]).unwrap();
        }
        files.to_vec()
    }

    fn ledger(&self, lines: &[(&str, &str)]) {
        let text: String = lines.iter().map(|(unit, wt)| format!("debug\t{unit}\t{wt}\n")).collect();
        fs::write(self.0.join(LEDGER), text).unwrap();
    }
}

impl Drop for Target {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const OLD: &str = "loom-1111111111111111";
const NEW: &str = "loom-2222222222222222";
const DEP: &str = "ahash-3333333333333333";

fn live(_: &str) -> Owner {
    Owner::Live
}

fn units_of(scan: &Scan) -> Vec<&str> {
    scan.reclaimable.iter().map(|r| r.unit.as_str()).collect()
}

/// In a live worktree the newest unit of a crate and kind is the current build and stays; the one it superseded goes.
/// A shared dependency no ledger names is neither listed nor counted.
#[test]
fn a_live_worktrees_superseded_unit_goes_and_its_current_one_stays() {
    let t = Target::new("superseded");
    t.unit(OLD, "test-lib-loom", 10);
    let current = t.unit(NEW, "test-lib-loom", 20);
    let dep = t.unit(DEP, "lib-ahash", 5);
    t.ledger(&[(OLD, "/w/a"), (NEW, "/w/a")]);
    let scan = scan(&t.0, &BTreeSet::new(), &live);
    assert_eq!(units_of(&scan), vec![OLD]);
    assert_eq!(scan.reclaimable[0].why, format!("superseded by {NEW}"));
    assert_eq!(scan.owner_unknown, 0, "a dependency is no one's to count");
    let (removed, freed) = free(&t.0, &scan.reclaimable, &BTreeSet::new(), u64::MAX);
    assert_eq!(removed, vec![format!("debug/{OLD}")]);
    assert!(freed >= 3000, "{freed}");
    assert!(current.iter().all(|f| f.exists()) && dep.iter().all(|f| f.exists()));
    assert!(!t.0.join("debug/deps").join(OLD).exists() && !t.0.join("debug/.fingerprint").join(OLD).exists());
    assert!(!fs::read_to_string(t.0.join(LEDGER)).unwrap().contains(OLD), "the ledger forgets it");
}

/// Different kinds of the same crate (the lib's tests, an integration test) are different builds: none supersedes
/// another.
#[test]
fn a_different_kind_of_the_same_crate_is_not_superseded() {
    let t = Target::new("kinds");
    t.unit(OLD, "test-lib-loom", 10);
    t.unit(NEW, "test-integration-test-links", 20);
    t.ledger(&[(OLD, "/w/a"), (NEW, "/w/a")]);
    assert!(scan(&t.0, &BTreeSet::new(), &live).reclaimable.is_empty());
}

/// A gone or merged worktree's units all go, its newest too.
#[test]
fn a_gone_or_merged_worktrees_units_all_go() {
    let t = Target::new("gone");
    t.unit(OLD, "test-lib-loom", 10);
    t.unit(NEW, "test-lib-loom", 20);
    t.ledger(&[(OLD, "/w/gone"), (NEW, "/w/merged")]);
    let owner = |w: &str| if w == "/w/gone" { Owner::Gone } else { Owner::Merged };
    let scan = scan(&t.0, &BTreeSet::new(), &owner);
    let mut whys: Vec<&str> = scan.reclaimable.iter().map(|r| r.why.as_str()).collect();
    whys.sort();
    assert_eq!(whys, vec!["its branch merged", "its worktree is gone"]);
}

/// A unit of loom's crates that no ledger line names stays, and its bytes are shown as owner unknown.
#[test]
fn a_unit_no_ledger_names_stays_and_is_counted() {
    let t = Target::new("unknown");
    t.unit(OLD, "test-lib-loom", 10);
    let kept = t.unit(NEW, "test-lib-loom", 20);
    t.ledger(&[(OLD, "/w/gone")]);
    let scan = scan(&t.0, &BTreeSet::new(), &|_| Owner::Gone);
    assert_eq!(units_of(&scan), vec![OLD]);
    assert!(scan.owner_unknown >= 3000, "{}", scan.owner_unknown);
    free(&t.0, &scan.reclaimable, &BTreeSet::new(), u64::MAX);
    assert!(kept.iter().all(|f| f.exists()));
}

/// A file some process holds open is in use: listed as in use, never removed, even when its owner is gone, and even
/// when the open set given to `free` was read after the scan.
#[test]
fn a_unit_with_an_open_file_is_never_removed() {
    let t = Target::new("open");
    let files = t.unit(OLD, "test-lib-loom", 10);
    t.ledger(&[(OLD, "/w/gone")]);
    let open: BTreeSet<PathBuf> = [files[0].clone()].into();
    let s = scan(&t.0, &open, &|_| Owner::Gone);
    assert!(s.reclaimable.is_empty() && s.in_use >= 3000, "{s:?}");
    let listed = scan(&t.0, &BTreeSet::new(), &|_| Owner::Gone);
    let (removed, _) = free(&t.0, &listed.reclaimable, &open, u64::MAX);
    assert!(removed.is_empty());
    assert!(files.iter().all(|f| f.exists()));
}

/// The same with the machine's real list: this test holds the binary open, `lsof` sees it, and nothing goes.
#[cfg(unix)]
#[test]
fn a_file_this_process_holds_open_is_seen_by_lsof_and_kept() {
    let t = Target::new("lsof");
    let files = t.unit(OLD, "test-lib-loom", 10);
    t.ledger(&[(OLD, "/w/gone")]);
    let target = fs::canonicalize(&t.0).unwrap();
    let _held = File::open(target.join("debug/deps").join(OLD)).unwrap();
    let open = crate::host::usage::open_under(&target).expect("lsof runs");
    assert!(open.contains(&target.join("debug/deps").join(OLD)), "{open:?}");
    let s = scan(&target, &open, &|_| Owner::Gone);
    assert!(s.reclaimable.is_empty(), "{s:?}");
    assert!(files.iter().all(|f| f.exists()));
}

/// While a Cargo build holds the profile's lock nothing in it is removed: it may be the current build.
#[test]
fn nothing_goes_while_cargo_holds_the_profile() {
    let t = Target::new("locked");
    let files = t.unit(OLD, "test-lib-loom", 10);
    t.ledger(&[(OLD, "/w/gone")]);
    let cargo = File::options().read(true).write(true).open(t.0.join("debug/.cargo-lock")).unwrap();
    cargo.lock().unwrap();
    assert!(building(&t.0));
    let s = scan(&t.0, &BTreeSet::new(), &|_| Owner::Gone);
    let (removed, freed) = free(&t.0, &s.reclaimable, &BTreeSet::new(), u64::MAX);
    assert_eq!((removed.len(), freed), (0, 0));
    assert!(files.iter().all(|f| f.exists()));
    cargo.unlock().unwrap();
    assert!(!building(&t.0));
}

/// `free` stops once it freed enough, the gone and merged first.
#[test]
fn freeing_stops_at_enough() {
    let t = Target::new("enough");
    t.unit(OLD, "test-lib-loom", 10);
    t.unit(NEW, "test-lib-loom", 20);
    t.ledger(&[(OLD, "/w/a"), (NEW, "/w/a")]);
    let s = scan(&t.0, &BTreeSet::new(), &|_| Owner::Gone);
    let (removed, _) = free(&t.0, &s.reclaimable, &BTreeSet::new(), 1);
    assert_eq!(removed.len(), 1);
}

/// After a run only units it built, of the worktree's own crates, go into the ledger.
#[test]
fn a_run_notes_only_its_own_crates_it_built() {
    let t = Target::new("note");
    t.unit(OLD, "test-lib-loom", 10);
    t.unit(NEW, "test-lib-loom", 30);
    t.unit(DEP, "lib-ahash", 30);
    let since = SystemTime::UNIX_EPOCH + Duration::from_secs(20);
    let n = note_built(&t.0, "/w/a", &["loom".to_string(), "owner-proof".to_string()], since).unwrap();
    assert_eq!(n, 1);
    let l = ledger(&t.0);
    assert_eq!(l.len(), 1);
    assert_eq!(l[&("debug".to_string(), NEW.to_string())], "/w/a");
    assert!(built_before(&t.0, "/w/a") && !built_before(&t.0, "/w/b"));
}

#[test]
fn workspace_crates_come_from_cargo_metadata() {
    let meta = serde_json::json!({"packages": [
        {"name": "loom", "targets": [{"name": "loom"}, {"name": "links"}]},
        {"name": "owner-proof", "targets": [{"name": "owner_proof"}]}
    ]});
    assert_eq!(crates_in(&meta), vec!["links", "loom", "owner-proof", "owner_proof"]);
}
