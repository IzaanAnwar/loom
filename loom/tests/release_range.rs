//! `release record`'s git side on a fixture clone: the previous tag, the PRs, branches and lines in the
//! range, a tag fetched from origin, and the clone's branch and worktree untouched.

use std::path::{Path, PathBuf};
use std::process::Command;

use loom::gh::GhConfig;
use loom::gh::link::{SHIPPED_KEYWORDS, work_from_text};
use loom::gh::release::{parse_tag_arg, read_range};

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_AUTHOR_DATE", "2026-11-01T10:00:00Z")
        .env("GIT_COMMITTER_DATE", "2026-11-01T10:00:00Z")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn commit(dir: &Path, file: &str, msg: &str) {
    std::fs::write(dir.join(file), msg).unwrap();
    git(dir, &["add", file]);
    git(dir, &["commit", "-q", "-m", msg]);
}

struct Fixture {
    root: PathBuf,
    clone: PathBuf,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn fixture(name: &str) -> Fixture {
    let root = std::env::temp_dir().join(format!("loom-release-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let origin = root.join("origin.git");
    let clone = root.join("acme-app");
    std::fs::create_dir_all(&clone).unwrap();
    git(&root, &["init", "-q", "--bare", "-b", "main", origin.to_str().unwrap()]);
    git(&clone, &["init", "-q", "-b", "main"]);
    git(&clone, &["config", "user.email", "t@example.com"]);
    git(&clone, &["config", "user.name", "t"]);
    git(&clone, &["remote", "add", "origin", origin.to_str().unwrap()]);
    commit(&clone, "a", "first");
    git(&clone, &["tag", "rel-v0.1.9"]);
    git(&clone, &["checkout", "-q", "-b", "item-7-alerts"]);
    commit(&clone, "b", "feat: alerts");
    git(&clone, &["checkout", "-q", "main"]);
    git(&clone, &["merge", "-q", "--no-ff", "item-7-alerts", "-m", "Merge pull request #12 from acme/item-7-alerts"]);
    commit(&clone, "c", "feat: digest (#13)\n\nCloses ITEM-9\nsee ITEM-99\nfix ITEM-12 regression\nPart of ITEM-13");
    git(&clone, &["tag", "rel-v0.1.10"]);
    git(&clone, &["tag", "ent-v0.1.10"]);
    commit(&clone, "d", "fix: later");
    git(&clone, &["tag", "rel-v0.1.11-rc1"]);
    git(&clone, &["push", "-q", "origin", "main", "--tags"]);
    commit(&clone, "e", "feat: on origin only (#14)");
    git(&clone, &["push", "-q", "origin", "main"]);
    git(&clone, &["tag", "rel-v0.1.11"]);
    git(&clone, &["push", "-q", "origin", "rel-v0.1.11"]);
    git(&clone, &["tag", "-d", "rel-v0.1.11"]);
    git(&clone, &["reset", "-q", "--hard", "HEAD~1"]);
    git(&clone, &["checkout", "-q", "-b", "local-work"]);
    std::fs::write(clone.join("dirty"), "uncommitted").unwrap();
    Fixture { root, clone }
}

fn cfg() -> GhConfig {
    let mut c = GhConfig::default();
    c.repos.insert("app".into(), "acme-app".into());
    c
}

#[test]
fn the_range_since_the_previous_release_tag_names_its_prs_and_work() {
    let f = fixture("range");
    let (prev, range) = read_range(&f.clone, &parse_tag_arg(&cfg(), "app=rel-v0.1.10").unwrap(), &[]).unwrap();
    assert_eq!(prev, "rel-v0.1.9");
    assert_eq!(range.commits, 3);
    assert_eq!(range.prs, vec![12, 13]);
    assert_eq!(range.branches, vec!["item-7-alerts"]);
    assert_eq!(
        work_from_text(&range.text, &loom::domain::item_key::ItemKeys::new(["ITEM"]), SHIPPED_KEYWORDS),
        vec!["ITEM-9"],
        "only explicit lines ship work"
    );
}

#[test]
fn a_tag_only_on_origin_is_fetched_and_the_clone_is_left_alone() {
    let f = fixture("fetch");
    let head = git(&f.clone, &["rev-parse", "HEAD"]);
    let (prev, range) = read_range(&f.clone, &parse_tag_arg(&cfg(), "app=rel-v0.1.11").unwrap(), &[]).unwrap();
    assert_eq!(prev, "rel-v0.1.10", "the rc tag is not a release");
    assert_eq!(range.prs, vec![14]);
    assert_eq!(git(&f.clone, &["rev-parse", "--abbrev-ref", "HEAD"]), "local-work");
    assert_eq!(git(&f.clone, &["rev-parse", "HEAD"]), head);
    assert_eq!(git(&f.clone, &["status", "--porcelain"]), "?? dirty");
}

#[test]
fn an_explicit_range_and_a_first_tag() {
    let f = fixture("explicit");
    let (prev, range) =
        read_range(&f.clone, &parse_tag_arg(&cfg(), "app=rel-v0.1.9..ent-v0.1.10").unwrap(), &[]).unwrap();
    assert_eq!((prev.as_str(), range.commits), ("rel-v0.1.9", 3));
    let err = read_range(&f.clone, &parse_tag_arg(&cfg(), "app=rel-v0.1.9").unwrap(), &[]).unwrap_err();
    assert_eq!(err.exit, 2);
    assert!(err.message.contains("app=<prev>..rel-v0.1.9"), "{}", err.message);
}

#[test]
fn the_previous_tag_is_the_last_one_released_not_one_that_never_deployed() {
    let f = fixture("released");
    let arg = parse_tag_arg(&cfg(), "app=rel-v0.1.11").unwrap();
    let (prev, range) = read_range(&f.clone, &arg, &["rel-v0.1.9", "rel-v0.1.8"]).unwrap();
    assert_eq!(prev, "rel-v0.1.9", "rel-v0.1.10 is tagged but no release recorded it");
    assert_eq!(range.prs, vec![12, 13, 14]);
    let (prev, _) = read_range(&f.clone, &arg, &["rel-v0.1.12"]).unwrap();
    assert_eq!(prev, "rel-v0.1.10", "no lower released tag: the clone's highest lower tag");
}
