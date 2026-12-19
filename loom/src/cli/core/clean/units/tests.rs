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

    /// The fingerprint's `<kind>.json`, as Cargo writes it: its features and profile.
    fn config(&self, id: &str, kind: &str, features: &str) {
        let json = serde_json::json!({"rustc": 1, "features": features, "profile": 42, "target": 7});
        fs::write(self.0.join("debug/.fingerprint").join(id).join(format!("{kind}.json")), json.to_string()).unwrap();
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

fn at(secs: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(secs)
}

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
    let (removed, freed) = free(&t.0, &scan.reclaimable, &BTreeSet::new(), None, u64::MAX);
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

/// C6 (review r1): a crate built with two feature sets (`--features test-fault` and the plain build) has two current
/// units; neither supersedes the other. A newer build of the same features still supersedes the older one.
#[test]
fn two_feature_sets_of_one_crate_are_both_current() {
    const NEWER: &str = "loom-4444444444444444";
    let t = Target::new("features");
    t.unit(OLD, "test-lib-loom", 10);
    t.config(OLD, "test-lib-loom", "[]");
    t.unit(NEW, "test-lib-loom", 20);
    t.config(NEW, "test-lib-loom", "[\"test-fault\"]");
    t.ledger(&[(OLD, "/w/a"), (NEW, "/w/a")]);
    assert!(scan(&t.0, &BTreeSet::new(), &live).reclaimable.is_empty(), "both feature sets are current");
    t.unit(NEWER, "test-lib-loom", 30);
    t.config(NEWER, "test-lib-loom", "[]");
    t.ledger(&[(OLD, "/w/a"), (NEW, "/w/a"), (NEWER, "/w/a")]);
    let s = scan(&t.0, &BTreeSet::new(), &live);
    assert_eq!(units_of(&s), vec![OLD], "the plain build's newer unit supersedes its older one: {s:?}");
    assert!(s.reclaimable[0].superseded);
}

/// C6 (review r1), review r3 (D3): while a heavy run holds the target no unit goes, a superseded one or a gone
/// worktree's: Cargo finds any unit of the folder Fresh and runs it without rebuilding, so nothing says which the run
/// starts next. Once the folder is free both go.
#[test]
fn no_unit_goes_while_a_run_holds_the_target() {
    let t = Target::new("in-use");
    t.unit(OLD, "test-lib-loom", 10);
    t.unit(NEW, "test-lib-loom", 20);
    t.unit("loom-5555555555555555", "test-lib-loom", 5);
    t.ledger(&[(OLD, "/w/a"), (NEW, "/w/a"), ("loom-5555555555555555", "/w/gone")]);
    let owner = |w: &str| if w == "/w/gone" { Owner::Gone } else { Owner::Live };
    let s = scan(&t.0, &BTreeSet::new(), &owner);
    assert_eq!(s.reclaimable.len(), 2, "{s:?}");
    let (removed, _) = free(&t.0, &s.reclaimable, &BTreeSet::new(), Some(at(100)), u64::MAX);
    assert!(removed.is_empty(), "held: {removed:?}");
    assert!(t.0.join("debug/deps").join(OLD).exists() && t.0.join("debug/deps/loom-5555555555555555").exists());
    let (removed, _) = free(&t.0, &s.reclaimable, &BTreeSet::new(), None, u64::MAX);
    assert_eq!(removed.len(), 2, "free: {removed:?}");
}

/// C18 (review r2): Cargo names a path crate's unit by its path in the workspace, so every worktree of a repo builds
/// the same ids, and a shared target's unit can be several worktrees' own. It goes only when none of them still uses it:
/// a merged worktree's line doesn't free the unit a live one built last.
#[test]
fn a_unit_a_live_worktree_still_uses_stays_whoever_else_listed_it() {
    let t = Target::new("shared-ids");
    t.unit(OLD, "test-lib-loom", 10);
    t.unit(NEW, "test-lib-loom", 20);
    t.ledger(&[(OLD, "/w/merged"), (NEW, "/w/live"), (NEW, "/w/merged")]);
    let owner = |w: &str| if w == "/w/merged" { Owner::Merged } else { Owner::Live };
    let s = scan(&t.0, &BTreeSet::new(), &owner);
    assert_eq!(units_of(&s), vec![OLD], "the live worktree's current unit stays: {s:?}");
    assert_eq!(s.reclaimable[0].why, "its branch merged");
    let l = ledger(&t.0);
    assert_eq!(l[&("debug".to_string(), NEW.to_string())].len(), 2, "both worktrees are kept: {l:?}");
}

/// C18 (review r2), review r3 (D3): while a heavy run holds the target, no unit goes, built before the holder was
/// admitted or since: the ledger names the run's units only after it ends, and a binary it built, or reuses Fresh,
/// and hasn't started yet is open nowhere.
#[test]
fn a_unit_built_since_the_holders_admission_stays() {
    let t = Target::new("held-since");
    let old = t.unit(OLD, "test-lib-loom", 10);
    let rebuilt = t.unit(NEW, "test-lib-loom", 20);
    t.ledger(&[(OLD, "/w/gone"), (NEW, "/w/gone")]);
    let s = scan(&t.0, &BTreeSet::new(), &|_| Owner::Gone);
    assert_eq!(s.reclaimable.len(), 2, "{s:?}");
    let (removed, _) = free(&t.0, &s.reclaimable, &BTreeSet::new(), Some(at(15)), u64::MAX);
    assert!(removed.is_empty(), "{removed:?}");
    assert!(rebuilt.iter().chain(&old).all(|f| f.exists()), "the folder is held");
}

/// C19 (review r2): a profile's `incremental/` folders other than each crate's newest go (a compiler cache nothing runs,
/// half of a dev target), first, and only while Cargo's lock on the profile is free; all of them go once every worktree
/// the ledger names is gone or merged.
#[test]
fn older_compiler_caches_go_and_each_crates_newest_stays() {
    let t = Target::new("incremental");
    t.unit(NEW, "test-lib-loom", 20);
    t.ledger(&[(NEW, "/w/a")]);
    let inc = t.0.join("debug/incremental");
    for (name, secs) in [("loom-0aaa", 10), ("loom-0bbb", 30), ("owner_proof-0ccc", 20)] {
        let session = inc.join(name).join("s-1");
        fs::create_dir_all(&session).unwrap();
        fs::write(session.join("query-cache.bin"), vec![0u8; 4000]).unwrap();
        File::open(inc.join(name)).unwrap().set_modified(at(secs)).unwrap();
    }
    let s = scan(&t.0, &BTreeSet::new(), &live);
    assert_eq!(units_of(&s), vec!["incremental/loom-0aaa"], "{s:?}");
    assert!(s.reclaimable[0].incremental && s.reclaimable[0].bytes >= 4000);
    let cargo = File::options().read(true).write(true).open(t.0.join("debug/.cargo-lock")).unwrap();
    cargo.lock().unwrap();
    assert_eq!(free(&t.0, &s.reclaimable, &BTreeSet::new(), None, u64::MAX).0.len(), 0, "not while Cargo builds");
    cargo.unlock().unwrap();
    let (kept, _) = free(&t.0, &s.reclaimable, &BTreeSet::new(), Some(at(5)), u64::MAX);
    assert!(kept.is_empty(), "written since the holder's admission: kept");
    let (removed, _) = free(&t.0, &s.reclaimable, &BTreeSet::new(), Some(at(100)), u64::MAX);
    assert_eq!(removed, vec!["debug/incremental/loom-0aaa".to_string()]);
    assert!(!inc.join("loom-0aaa").exists() && inc.join("loom-0bbb").exists());
    assert_eq!(ledger(&t.0).len(), 1, "a cache is no ledger line");
    let done = scan(&t.0, &BTreeSet::new(), &|_| Owner::Merged);
    let mut caches: Vec<&str> = done.reclaimable.iter().filter(|r| r.incremental).map(|r| r.unit.as_str()).collect();
    caches.sort();
    assert_eq!(caches, vec!["incremental/loom-0bbb", "incremental/owner_proof-0ccc"]);
    assert!(done.reclaimable[0].incremental, "caches first");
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
    free(&t.0, &scan.reclaimable, &BTreeSet::new(), None, u64::MAX);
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
    let (removed, _) = free(&t.0, &listed.reclaimable, &open, None, u64::MAX);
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
    let (removed, freed) = free(&t.0, &s.reclaimable, &BTreeSet::new(), None, u64::MAX);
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
    let (removed, _) = free(&t.0, &s.reclaimable, &BTreeSet::new(), None, 1);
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
    assert_eq!(l[&("debug".to_string(), NEW.to_string())], BTreeSet::from(["/w/a".to_string()]));
    assert!(built_before(&t.0, "/w/a") && !built_before(&t.0, "/w/b"));
}

#[test]
fn workspace_crates_come_from_cargo_metadata() {
    let meta = serde_json::json!({"packages": [
        {"name": "loom", "targets": [{"name": "loom"}, {"name": "links"}], "manifest_path": "/r/loom/Cargo.toml"},
        {"name": "owner-proof", "targets": [{"name": "owner_proof"}], "manifest_path": "/r/loom/owner-proof/Cargo.toml"}
    ]});
    assert_eq!(crates_in(&meta), vec!["links", "loom", "owner-proof", "owner_proof"]);
    assert_eq!(manifests_in(&meta), vec![PathBuf::from("/r/loom/Cargo.toml"), PathBuf::from("/r/loom/owner-proof/Cargo.toml")]);
}

/// C1 (review r1): two workspaces in one repo, neither at its root, both found; a member of the first isn't asked
/// again. A real `git` and a real `cargo metadata`.
#[test]
fn every_workspace_in_a_repo_is_found() {
    let root = std::env::temp_dir().join(format!("loom-units-ws-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let krate = |dir: &str, name: &str, extra: &str| {
        fs::create_dir_all(root.join(dir).join("src")).unwrap();
        let toml = format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n{extra}");
        fs::write(root.join(dir).join("Cargo.toml"), toml).unwrap();
        fs::write(root.join(dir).join("src/lib.rs"), "").unwrap();
    };
    krate("app", "app-core", "[workspace]\nmembers = [\"ffi\"]\n");
    krate("app/ffi", "app-ffi", "");
    krate("tools/gen", "gen-tool", "");
    let git = |args: &[&str]| assert!(std::process::Command::new("git").args(args).current_dir(&root).status().unwrap().success());
    git(&["init", "-q"]);
    git(&["add", "."]);
    let crates = workspace_crates(&root, &root);
    assert_eq!(crates, vec!["app-core", "app-ffi", "app_core", "app_ffi", "gen-tool", "gen_tool"]);
    let _ = fs::remove_dir_all(root);
}

/// Review r3 (R3-D5): in a shared target Cargo finds another worktree's unit Fresh (same unit id, the dep-info's
/// sources no newer than its output) and runs it without rebuilding (checked with a scratch crate in two folders and one
/// CARGO_TARGET_DIR: `Fresh c`, `Running …/deps/it-<hash>`). The live run then built nothing, so the ledger never names
/// it, and the unit was built before it was admitted: while it holds the folder and runs its earlier test binaries,
/// the merged worktree's line frees the binary it is about to run.
#[test]
fn review_r3_a_unit_a_live_holder_reuses_without_rebuilding_stays() {
    let t = Target::new("r3-fresh-reuse");
    let files = t.unit(OLD, "test-lib-loom", 10);
    t.ledger(&[(OLD, "/w/merged")]);
    let owner = |w: &str| if w == "/w/merged" { Owner::Merged } else { Owner::Live };
    let s = scan(&t.0, &BTreeSet::new(), &owner);
    // /w/live was admitted at 100 and holds the folder; cargo found OLD fresh for it and will run it next.
    let (removed, _) = free(&t.0, &s.reclaimable, &BTreeSet::new(), Some(at(100)), u64::MAX);
    assert!(removed.is_empty() && files[0].exists(), "a unit freed under a run that holds the folder: {removed:?}");
}
