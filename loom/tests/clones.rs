//! loom finds a repo's clone by itself from the folders its sessions work in: only the owner's own folders, the
//! clone most checkouts lead to, each checkout read once, a vanished clone looked for again, and a clone the owner
//! picks checked the same way.

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;

use common::*;
use loom::domain::ops;
use loom::gh::clones;
use loom::store::Store;

const APP: &str = "https://github.com/acme/acme-app.git";
const DOMAINS: &str = "https://github.com/acme/acme-domains.git";
/// A repo loom doesn't follow.
const UNFOLLOWED: &str = "https://github.com/acme/scratch.git";

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

/// `dir` with every link resolved, written as git takes it (Windows' `\\?\` form is not).
fn real(dir: &Path) -> PathBuf {
    let dir = dir.canonicalize().unwrap();
    PathBuf::from(dir.to_string_lossy().trim_start_matches(r"\\?\").to_string())
}

/// A checkout at `dir` whose origin is `origin`, with one commit.
fn checkout(dir: &Path, origin: &str) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "-q", "-b", "main"]);
    git(dir, &["config", "remote.origin.url", origin]);
    git(dir, &["-c", "user.email=t@example.com", "-c", "user.name=t", "commit", "-q", "--allow-empty", "-m", "base"]);
    real(dir)
}

/// A linked worktree of `clone` at `dir`.
fn worktree(clone: &Path, dir: &Path) {
    git(clone, &["worktree", "add", "-q", "--detach", dir.to_str().unwrap()]);
}

/// A session working in `dir`.
fn works_in(env: &mut Env, sid: &str, dir: &Path) {
    let cwd = dir.to_string_lossy().into_owned();
    env.as_(&session(sid), |tx, ctx| ops::session::start(tx, ctx, sid, Some(&cwd), "startup", None));
}

/// The owner's home folder, as the checkouts in it are named (no symlink such as macOS's `/var` in it).
fn home(env: &Env) -> PathBuf {
    let home = env.dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    real(&home)
}

/// One look as a sync makes it, with `home` as the owner's home: what it found, by repo name.
fn look(env: &mut Env, home: &Path) -> Vec<(String, PathBuf)> {
    let (gh, now) = (env.cfg.gh.clone(), env.now());
    let Some(plan) = env.db.read(|r| clones::plan(r, &gh, now, home)).unwrap() else { return vec![] };
    let look = clones::look(&gh, plan);
    env.db.write(|tx| clones::keep(tx, &look)).unwrap();
    env.cfg.gh.found_clones = env.db.read(clones::remembered).unwrap();
    look.found.into_iter().map(|(n, d)| (n, real(&d))).collect()
}

fn found(name: &str, dir: &Path) -> Vec<(String, PathBuf)> {
    vec![(name.to_string(), dir.to_path_buf())]
}

/// A checkout of another repo gives nothing for this one, and one outside the home or in a hidden folder there is
/// never read.
#[test]
fn only_a_checkout_of_the_repo_in_the_owners_own_folders_counts() {
    let mut env = Env::new("clones-which");
    let home = home(&env);
    let other = checkout(&home.join("src").join("domains"), DOMAINS);
    let hidden = checkout(&home.join(".cache").join("acme-app"), APP);
    let outside = checkout(&env.dir.join("elsewhere").join("acme-app"), APP);
    for (sid, dir) in [("s1", &other), ("s2", &hidden), ("s3", &outside)] {
        works_in(&mut env, sid, dir);
    }
    let all = look(&mut env, &home);
    assert!(!all.iter().any(|(n, _)| n == "acme-app"), "{all:?}");
    assert_eq!(all, found("acme-domains", &other), "the other repo's own checkout is its clone");
}

/// Where several clones of a repo turn up, the one most checkouts lead to wins, whatever their paths.
#[test]
fn the_clone_most_checkouts_lead_to_wins() {
    let mut env = Env::new("clones-most");
    let home = home(&env);
    let stray = checkout(&home.join("a-copy").join("acme-app"), APP);
    let main = checkout(&home.join("work").join("acme-app"), APP);
    worktree(&main, &home.join("work").join("acme-app-1"));
    worktree(&main, &home.join("work").join("acme-app-2"));
    works_in(&mut env, "s1", &stray);
    works_in(&mut env, "s2", &home.join("work").join("acme-app-1"));
    works_in(&mut env, "s3", &home.join("work").join("acme-app-2"));
    assert_eq!(look(&mut env, &home), found("acme-app", &main));
}

/// A checkout is read once for the same missing repos; a new folder is read at the next look.
#[test]
fn each_checkout_is_read_once() {
    let mut env = Env::new("clones-once");
    let home = home(&env);
    let first = checkout(&home.join("first"), UNFOLLOWED);
    works_in(&mut env, "s1", &first);
    assert!(look(&mut env, &home).is_empty());
    // Pointed at acme-app since, it is not read again: only folders loom has not read are.
    git(&first, &["config", "remote.origin.url", APP]);
    assert!(look(&mut env, &home).is_empty(), "a checkout already read is not read again");
    let second = checkout(&home.join("second").join("acme-app"), APP);
    works_in(&mut env, "s2", &second);
    assert_eq!(look(&mut env, &home), found("acme-app", &second), "a new folder is read");
}

/// A found clone that is gone is forgotten and looked for again; `[gh.clone_dirs]` stops the looking.
#[test]
fn a_vanished_clone_is_looked_for_again_and_clone_dirs_stops_the_look() {
    let mut env = Env::new("clones-gone");
    let home = home(&env);
    let first = checkout(&home.join("one").join("acme-app"), APP);
    works_in(&mut env, "s1", &first);
    assert_eq!(look(&mut env, &home), found("acme-app", &first));
    std::fs::remove_dir_all(&first).unwrap();
    let second = checkout(&home.join("two").join("acme-app"), APP);
    works_in(&mut env, "s2", &second);
    assert_eq!(look(&mut env, &home), found("acme-app", &second), "looked for again, all folders read anew");
    assert_eq!(real(&env.cfg.gh.clone_dir("acme-app").unwrap()), second);

    env.cfg.gh.clone_dirs.insert("acme-app".into(), "/nowhere/acme-app".into());
    assert!(!clones::missing(&env.cfg.gh).iter().any(|(n, _)| n == "acme-app"), "the configured clone wins");
}

/// A clone the owner picks is checked as the look checks one: its GitHub origin must be the repo, and a worktree
/// gives its main clone.
#[test]
fn a_picked_clone_must_be_the_repos_and_a_worktree_gives_its_main_clone() {
    let env = Env::new("clones-picked");
    let gh = &env.cfg.gh;
    let main = checkout(&env.dir.join("acme-app"), APP);
    let tree = env.dir.join("acme-app-wt");
    worktree(&main, &tree);
    assert_eq!(real(&clones::clone_of(gh, &tree, "acme/acme-app").unwrap()), main);
    let other = clones::clone_of(gh, &main, "acme/acme-domains").unwrap_err();
    assert!(other.message.contains("is a clone of acme/acme-app"), "{}", other.message);
    let local = checkout(&env.dir.join("local"), "/srv/git/acme-app.git");
    let none = clones::clone_of(gh, &local, "acme/acme-app").unwrap_err();
    assert!(none.message.contains("has no origin on GitHub"), "{}", none.message);
    let plain = env.dir.join("plain");
    std::fs::create_dir_all(&plain).unwrap();
    assert!(clones::clone_of(gh, &plain, "acme/acme-app").unwrap_err().message.contains("not a git checkout"));
}
