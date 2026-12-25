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
        let text: String = lines.iter().map(|(unit, wt)| format!("debug\t{unit}\t{}\n", rooted(wt))).collect();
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

/// `dir` opened so its times can be set.
fn folder_handle(dir: &Path) -> File {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        File::options().write(true).custom_flags(FILE_FLAG_BACKUP_SEMANTICS).open(dir).unwrap()
    }
    #[cfg(not(windows))]
    File::open(dir).unwrap()
}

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
    let scan = scan(&t.0, &BTreeSet::new(), &live, false);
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
    assert!(scan(&t.0, &BTreeSet::new(), &live, false).reclaimable.is_empty());
}

/// A crate built with two feature sets (`--features test-fault` and the plain build) has two current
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
    assert!(scan(&t.0, &BTreeSet::new(), &live, false).reclaimable.is_empty(), "both feature sets are current");
    t.unit(NEWER, "test-lib-loom", 30);
    t.config(NEWER, "test-lib-loom", "[]");
    t.ledger(&[(OLD, "/w/a"), (NEW, "/w/a"), (NEWER, "/w/a")]);
    let s = scan(&t.0, &BTreeSet::new(), &live, false);
    assert_eq!(units_of(&s), vec![OLD], "the plain build's newer unit supersedes its older one: {s:?}");
    assert!(s.reclaimable[0].superseded);
}

/// Cargo names a path crate's unit by its path in the workspace, so every worktree of a repo builds the same ids, and
/// a shared target's unit can be several worktrees' own. It goes only when none of them still uses it: a merged
/// worktree's line doesn't free the unit a live one built last.
#[test]
fn a_unit_a_live_worktree_still_uses_stays_whoever_else_listed_it() {
    let t = Target::new("shared-ids");
    t.unit(OLD, "test-lib-loom", 10);
    t.unit(NEW, "test-lib-loom", 20);
    t.ledger(&[(OLD, "/w/merged"), (NEW, "/w/live"), (NEW, "/w/merged")]);
    let owner = |w: &str| if w == rooted("/w/merged") { Owner::Merged } else { Owner::Live };
    let s = scan(&t.0, &BTreeSet::new(), &owner, false);
    assert_eq!(units_of(&s), vec![OLD], "the live worktree's current unit stays: {s:?}");
    assert_eq!(s.reclaimable[0].why, "its branch merged");
    let l = ledger(&t.0);
    assert_eq!(l[&("debug".to_string(), NEW.to_string())].len(), 2, "both worktrees are kept: {l:?}");
}

/// Compiler caches go only all at once: each unit configuration has a folder of its own, so which of a crate's the next
/// build uses can't be told. Every one goes in a shared folder (its builds use none) or once every worktree the ledger
/// names is gone or merged, and only while Cargo's lock on the profile is free.
#[test]
fn compiler_caches_go_all_at_once_in_a_shared_folder_or_when_every_worktree_is_done() {
    let t = Target::new("incremental");
    t.unit(NEW, "test-lib-loom", 20);
    t.ledger(&[(NEW, "/w/a")]);
    let inc = t.0.join("debug/incremental");
    for (name, secs) in [("loom-0aaa", 10), ("loom-0bbb", 30), ("owner_proof-0ccc", 20)] {
        let session = inc.join(name).join("s-1");
        fs::create_dir_all(&session).unwrap();
        fs::write(session.join("query-cache.bin"), vec![0u8; 4000]).unwrap();
        folder_handle(&inc.join(name)).set_modified(at(secs)).unwrap();
    }
    let caches = |s: &Scan| {
        let mut c: Vec<&str> = s.reclaimable.iter().filter(|r| r.incremental).map(|r| r.unit.as_str()).collect();
        c.sort();
        c.into_iter().map(str::to_string).collect::<Vec<_>>()
    };
    assert!(
        caches(&scan(&t.0, &BTreeSet::new(), &live, false)).is_empty(),
        "a live worktree's caches, any of them current"
    );
    let all = vec!["incremental/loom-0aaa", "incremental/loom-0bbb", "incremental/owner_proof-0ccc"];
    assert_eq!(caches(&scan(&t.0, &BTreeSet::new(), &|_| Owner::Merged, false)), all);
    let s = scan(&t.0, &BTreeSet::new(), &live, true);
    assert_eq!(caches(&s), all, "a shared folder's builds use no cache");
    assert!(s.reclaimable[0].incremental && s.reclaimable[0].bytes >= 4000, "caches first");
    let cargo = File::options().read(true).write(true).open(t.0.join("debug/.cargo-lock")).unwrap();
    cargo.lock().unwrap();
    assert_eq!(free(&t.0, &s.reclaimable, &BTreeSet::new(), u64::MAX).0.len(), 0, "not while Cargo builds");
    cargo.unlock().unwrap();
    let caches_only: Vec<Reclaimable> = s.reclaimable.iter().filter(|r| r.incremental).cloned().collect();
    assert_eq!(free(&t.0, &caches_only, &BTreeSet::new(), u64::MAX).0.len(), 3);
    assert!(!inc.join("loom-0bbb").exists());
    assert_eq!(ledger(&t.0).len(), 1, "a cache is no ledger line");
}

/// A gone or merged worktree's units all go, its newest too.
#[test]
fn a_gone_or_merged_worktrees_units_all_go() {
    let t = Target::new("gone");
    t.unit(OLD, "test-lib-loom", 10);
    t.unit(NEW, "test-lib-loom", 20);
    t.ledger(&[(OLD, "/w/gone"), (NEW, "/w/merged")]);
    let owner = |w: &str| if w == rooted("/w/gone") { Owner::Gone } else { Owner::Merged };
    let scan = scan(&t.0, &BTreeSet::new(), &owner, false);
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
    let scan = scan(&t.0, &BTreeSet::new(), &|_| Owner::Gone, false);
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
    let s = scan(&t.0, &open, &|_| Owner::Gone, false);
    assert!(s.reclaimable.is_empty() && s.in_use >= 3000, "{s:?}");
    let listed = scan(&t.0, &BTreeSet::new(), &|_| Owner::Gone, false);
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
    let s = scan(&target, &open, &|_| Owner::Gone, false);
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
    let s = scan(&t.0, &BTreeSet::new(), &|_| Owner::Gone, false);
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
    let s = scan(&t.0, &BTreeSet::new(), &|_| Owner::Gone, false);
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
    let n = note_built(&t.0, &rooted("/w/a"), &["loom".to_string(), "owner-proof".to_string()], since).unwrap();
    assert_eq!(n, 1);
    let l = ledger(&t.0);
    assert_eq!(l.len(), 1);
    assert_eq!(l[&("debug".to_string(), NEW.to_string())], BTreeSet::from([rooted("/w/a")]));
    assert!(built_before(&t.0, &rooted("/w/a")) && !built_before(&t.0, &rooted("/w/b")));
}

#[test]
fn workspace_crates_come_from_cargo_metadata() {
    let meta = serde_json::json!({"packages": [
        {"name": "loom", "targets": [{"name": "loom"}, {"name": "links"}], "manifest_path": "/r/loom/Cargo.toml"},
        {"name": "owner-proof", "targets": [{"name": "owner_proof"}], "manifest_path": "/r/loom/owner-proof/Cargo.toml"}
    ]});
    assert_eq!(crates_in(&meta), vec!["links", "loom", "owner-proof", "owner_proof"]);
    assert_eq!(
        manifests_in(&meta),
        vec![PathBuf::from("/r/loom/Cargo.toml"), PathBuf::from("/r/loom/owner-proof/Cargo.toml")]
    );
}

/// Two workspaces in one repo, neither at its root, both found; a member of the first isn't asked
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
    let git = |args: &[&str]| {
        assert!(std::process::Command::new("git").args(args).current_dir(&root).status().unwrap().success())
    };
    git(&["init", "-q"]);
    git(&["add", "."]);
    let crates = workspace_crates(&root, &root);
    assert_eq!(crates, vec!["app-core", "app-ffi", "app_core", "app_ffi", "gen-tool", "gen_tool"]);
    let _ = fs::remove_dir_all(root);
}

/// A dependency's dep-info, as Cargo writes it for a crate from the registry.
fn registry_dep(t: &Target, id: &str) {
    let d = format!("/t/debug/deps/{id}.d: /Users/me/.cargo/registry/src/index.crates.io-1/ahash-0.8.11/src/lib.rs\n");
    fs::write(t.0.join("debug/deps").join(format!("{id}.d")), d).unwrap();
}

/// Dates every file of unit `id` and its fingerprint folder `secs` past the epoch.
fn used_at(t: &Target, id: &str, files: &[PathBuf], secs: u64) {
    let times = fs::FileTimes::new().set_modified(at(secs)).set_accessed(at(secs));
    for f in files {
        File::options().write(true).open(f).unwrap().set_times(times).unwrap();
    }
    folder_handle(&t.0.join("debug/.fingerprint").join(id)).set_times(times).unwrap();
}

/// A shared folder keeps its workspace crates' most recently used outputs up to the cap, and the older ones go; a
/// third-party crate's output never does, old or not, whatever its name.
#[test]
fn a_shared_folder_keeps_its_newest_workspace_outputs_up_to_the_cap() {
    let t = Target::new("trim");
    let old = t.unit(OLD, "test-lib-loom", 10);
    let new = t.unit(NEW, "test-lib-loom", 20);
    let dep = t.unit(DEP, "lib-ahash", 5);
    registry_dep(&t, DEP);
    let named_like_ours = "loom-4444444444444444";
    let fake = t.unit(named_like_ours, "lib-loom", 1);
    registry_dep(&t, named_like_ours);
    used_at(&t, OLD, &old, 10);
    used_at(&t, NEW, &new, 20);
    used_at(&t, DEP, &dep, 5);
    used_at(&t, named_like_ours, &fake, 1);
    note_crates(&t.0, &["loom".into()]).unwrap();
    let one: u64 = new.iter().map(|f| bytes(f)).sum::<u64>() + bytes(&t.0.join("debug/.fingerprint").join(NEW));
    let folders = [t.0.clone()];
    assert_eq!(over_cap(&folders, one).iter().map(|o| o.unit.id.as_str()).collect::<Vec<_>>(), vec![OLD]);
    let trimmed = trim(&over_cap(&folders, one), u64::MAX);
    let (removed, freed) = (&trimmed[0].1, trimmed[0].2);
    assert_eq!(removed, &vec![format!("debug/{OLD}")]);
    assert!(freed >= 3000 && !old[0].exists(), "the older output goes");
    assert!(new.iter().chain(&dep).chain(&fake).all(|f| f.exists()), "the newest one and every dependency stay");
    assert!(over_cap(&folders, one).is_empty());
}

/// A folder no worktree noted its crates in trims nothing: without them nothing can be told the workspace's own.
#[test]
fn a_folder_with_no_crates_noted_trims_nothing() {
    let t = Target::new("trim-unknown");
    t.unit(OLD, "test-lib-loom", 10);
    assert!(over_cap(&[t.0.clone()], 0).is_empty());
}

/// A trim waits while anything holds the folder: a Cargo build, a heavy run, or another process's open file.
#[test]
fn a_held_folder_is_not_trimmed() {
    let t = Target::new("trim-held");
    t.unit(OLD, "test-lib-loom", 10);
    assert_eq!(held(&t.0, &BTreeSet::new(), false), None);
    assert!(held(&t.0, &BTreeSet::new(), true).is_some_and(|w| w.contains("heavy run")));
    let open = BTreeSet::from([t.0.join("debug/deps").join(OLD)]);
    assert!(held(&t.0, &open, false).is_some_and(|w| w.contains("open")));
    let cargo = File::options().read(true).write(true).open(t.0.join("debug/.cargo-lock")).unwrap();
    cargo.lock().unwrap();
    assert!(held(&t.0, &BTreeSet::new(), false).is_some_and(|w| w.contains("Cargo build")));
    note_crates(&t.0, &["loom".into()]).unwrap();
    assert!(trim(&over_cap(&[t.0.clone()], 0), u64::MAX).is_empty(), "and the trim itself takes Cargo's lock");
}

/// The cap is one total across every shared folder: a second folder's newer outputs push the first folder's older
/// ones out, so a new toolchain or repo never doubles what loom keeps.
#[test]
fn the_cap_holds_across_every_shared_folder() {
    let (a, b) = (Target::new("cap-a"), Target::new("cap-b"));
    let old = a.unit(OLD, "test-lib-loom", 10);
    let new = b.unit(NEW, "test-lib-loom", 20);
    used_at(&a, OLD, &old, 10);
    used_at(&b, NEW, &new, 20);
    note_crates(&a.0, &["loom".into()]).unwrap();
    note_crates(&b.0, &["loom".into()]).unwrap();
    let one: u64 = new.iter().map(|f| bytes(f)).sum::<u64>() + bytes(&b.0.join("debug/.fingerprint").join(NEW));
    let over = over_cap(&[a.0.clone(), b.0.clone()], one);
    assert_eq!(
        over.iter().map(|o| (o.target.clone(), o.unit.id.as_str())).collect::<Vec<_>>(),
        vec![(a.0.clone(), OLD)]
    );
    assert!(over_cap(&[a.0.clone()], one).is_empty(), "alone, either folder fits the cap");
}

/// A run from another worktree, or from sources loom can't name, gets the folder with the workspace crates'
/// fingerprints gone, so Cargo builds them from its own worktree; a run of the same worktree keeps them. Two worktrees
/// with the same files still differ: each build carries its worktree's path. Third-party builds always stay.
#[test]
fn a_folder_handed_to_another_worktree_builds_the_workspace_again() {
    let t = Target::new("hand-over");
    t.unit(OLD, "test-lib-loom", 10);
    t.unit(DEP, "lib-ahash", 5);
    registry_dep(&t, DEP);
    note_crates(&t.0, &["loom".into()]).unwrap();
    let fp = |id: &str| t.0.join("debug/.fingerprint").join(id);
    let debug = ["debug".to_string()];
    assert_eq!(hand_over(&t.0, Some("/w/a"), Some(&debug)).unwrap(), (vec![], 1), "nothing names the last worktree");
    t.unit(OLD, "test-lib-loom", 10);
    assert_eq!(hand_over(&t.0, Some("/w/a"), Some(&debug)).unwrap(), (vec![], 0), "the same worktree keeps its builds");
    assert!(fp(OLD).exists());
    let twin = hand_over(&t.0, Some("/w/twin"), Some(&debug)).unwrap();
    assert_eq!(twin, (vec!["/w/a".to_string()], 1), "a twin worktree, same files, builds its own");
    assert!(!fp(OLD).exists() && fp(DEP).exists(), "only the workspace's fingerprint goes");
    t.unit(OLD, "test-lib-loom", 10);
    assert_eq!(hand_over(&t.0, None, None).unwrap().1, 1, "sources loom can't name");
    t.unit(OLD, "test-lib-loom", 10);
    assert_eq!(hand_over(&t.0, None, None).unwrap().1, 1, "and again: unknown never matches");
    t.unit(OLD, "test-lib-loom", 10);
    assert_eq!(
        hand_over(&t.0, Some("/w/b"), None).unwrap().1,
        1,
        "after an unknown run, even a named worktree rebuilds"
    );
    t.unit(OLD, "test-lib-loom", 10);
    fs::write(t.0.join(LAST_SOURCE), "debug\tk1\t/w/b\n").unwrap();
    assert_eq!(hand_over(&t.0, Some("/w/b"), Some(&debug)).unwrap().1, 1, "a line of another shape names no worktree");
    let fresh = Target::new("hand-over-unnamed");
    fresh.unit(OLD, "test-lib-loom", 10);
    note_crates(&fresh.0, &["loom".into()]).unwrap();
    assert_eq!(
        hand_over(&fresh.0, None, None).unwrap(),
        (vec![], 1),
        "no last worktree and none named is no match either"
    );
}

/// A registry crate named like a workspace crate (the registry has a `loom`) is third-party: a hand-over keeps it.
#[test]
fn a_registry_crate_named_like_the_workspace_stays_at_a_hand_over() {
    let t = Target::new("hand-over-namesake");
    const NAMESAKE: &str = "loom-4444444444444444";
    t.unit(OLD, "test-lib-loom", 10);
    t.unit(NAMESAKE, "lib-loom", 5);
    registry_dep(&t, NAMESAKE);
    note_crates(&t.0, &["loom".into()]).unwrap();
    let debug = ["debug".to_string()];
    assert_eq!(hand_over(&t.0, Some("/w/a"), Some(&debug)).unwrap().1, 1, "only the workspace's own build goes");
    assert!(t.0.join("debug/.fingerprint").join(NAMESAKE).exists());
}

/// Cargo's newer layout keeps a unit in `<profile>/build/<name>/<hash>/`: its units are found and a hand-over drops
/// the workspace's fingerprint there, never a registry crate's.
#[test]
fn a_hand_over_works_in_cargos_newer_layout() {
    let t = Target::new("hand-over-newer");
    let _ = fs::remove_dir_all(t.0.join("debug/.fingerprint"));
    let unit = |name: &str, hash: &str, kind: &str, info: &str| {
        let dir = t.0.join("debug/build").join(name).join(hash);
        fs::create_dir_all(dir.join("fingerprint")).unwrap();
        fs::create_dir_all(dir.join("out")).unwrap();
        fs::write(dir.join("fingerprint").join(kind), "fp").unwrap();
        fs::write(dir.join("out").join(format!("{}-{hash}.d", name.replace('-', "_"))), info).unwrap();
        dir.join("fingerprint")
    };
    let ours = unit("loom", "1111111111111111", "test-lib-loom", "/w/a/src/lib.rs\n");
    let registry = "/Users/me/.cargo/registry/src/index.crates.io-1/loom-0.7.0/src/lib.rs\n";
    let namesake = unit("loom", "4444444444444444", "lib-loom", registry);
    let ids: Vec<String> = units(&t.0).into_iter().map(|u| u.id).collect();
    assert_eq!(ids.len(), 2, "{ids:?}");
    note_crates(&t.0, &["loom".into()]).unwrap();
    let debug = ["debug".to_string()];
    assert!(has_units(&t.0, &BTreeSet::from(["debug".to_string()])));
    assert_eq!(hand_over(&t.0, Some("/w/a"), Some(&debug)).unwrap().1, 1, "only the workspace's own build goes");
    assert!(!ours.exists() && namesake.exists());
}

/// Only the profiles a run builds are handed over: a `release` build from another worktree keeps `debug`, and `debug`
/// keeps its own worktree's note. A target platform's folder counts with its profile.
#[test]
fn only_the_profiles_a_run_builds_are_handed_over() {
    let t = Target::new("hand-over-profiles");
    t.unit(OLD, "test-lib-loom", 10);
    note_crates(&t.0, &["loom".into()]).unwrap();
    let release = t.0.join("release/.fingerprint").join(NEW);
    let platform = t.0.join("x86_64-unknown-linux-gnu/debug/.fingerprint").join(NEW);
    for fp in [&release, &platform] {
        fs::create_dir_all(fp).unwrap();
        fs::write(fp.join("lib-loom"), "fp").unwrap();
    }
    let (a, b) = ("/w/a", "/w/b");
    assert_eq!(hand_over(&t.0, Some(a), Some(&["debug".to_string()])).unwrap().1, 2, "debug and its platform folder");
    assert!(release.exists() && !platform.exists(), "release is not this run's");
    assert_eq!(hand_over(&t.0, Some(b), Some(&["release".to_string()])).unwrap().1, 1, "release from another worktree");
    t.unit(OLD, "test-lib-loom", 10);
    assert_eq!(hand_over(&t.0, Some(a), Some(&["debug".to_string()])).unwrap().1, 0, "debug still notes a");
    forget_sources(&t.0).unwrap();
    assert_eq!(hand_over(&t.0, Some(a), Some(&["debug".to_string()])).unwrap().1, 1, "a run loom didn't hand it to");
}

/// A Cargo build outside loom in the folder means its sources can't be handed over: an error, and nothing is noted.
#[test]
fn a_hand_over_fails_while_a_cargo_build_outside_loom_holds_the_profile() {
    let t = Target::new("hand-over-busy");
    t.unit(OLD, "test-lib-loom", 10);
    note_crates(&t.0, &["loom".into()]).unwrap();
    let cargo = File::options().read(true).write(true).open(t.0.join("debug/.cargo-lock")).unwrap();
    cargo.lock().unwrap();
    let a = "/w/a";
    let err = hand_over(&t.0, Some(a), Some(&["debug".to_string()])).unwrap_err();
    assert!(err.to_string().contains("a Cargo build outside loom holds"), "{err}");
    assert!(t.0.join("debug/.fingerprint").join(OLD).exists());
    cargo.unlock().unwrap();
    assert_eq!(hand_over(&t.0, Some(a), Some(&["debug".to_string()])).unwrap().1, 1, "once it ends");
}
