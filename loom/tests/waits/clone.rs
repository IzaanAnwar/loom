//! A real clone of a made-up GitHub repository: its remotes name `github.com/<owner>/<name>` and push to bare
//! repositories beside it, so a push leaves the remote-tracking ref and its reflog entry exactly as git does. Each push
//! is dated (its reflog time) by the test's clock.

use std::path::{Path, PathBuf};
use std::process::Command;

use loom::clock::Ts;

pub const BRANCH: &str = "item-1-invoices";

pub struct Clone {
    root: PathBuf,
    pub dir: PathBuf,
}

impl Clone {
    /// A clone at `root/work` whose `origin` names `acme/acme-app`, with the PR's branch pushed at `at`: its head is
    /// the commit GitHub shows.
    pub fn new(root: &Path, at: Ts) -> Clone {
        let c = Clone { root: root.to_path_buf(), dir: root.join("work") };
        std::fs::create_dir_all(&c.dir).unwrap();
        c.git(&["init", "-q", "-b", "main"]);
        c.remote("origin", "acme/acme-app");
        c.commit("base");
        c.git(&["switch", "-q", "-c", BRANCH]);
        c.push(at, &["-u", "origin", BRANCH]);
        c
    }

    /// Adds remote `name` naming `github.com/<repo>`, pushing to a bare repository of its own.
    pub fn remote(&self, name: &str, repo: &str) {
        let bare = self.root.join(format!("{}.git", repo.replace('/', "-")));
        if !bare.exists() {
            run(&self.root, &["init", "-q", "--bare", bare.to_str().unwrap()], None);
        }
        self.git(&["remote", "add", name, &format!("https://github.com/{repo}.git")]);
        self.git(&["config", &format!("remote.{name}.pushurl"), bare.to_str().unwrap()]);
    }

    /// A new commit in this worktree; its sha.
    pub fn commit(&self, msg: &str) -> String {
        commit_in(&self.dir, msg)
    }

    /// `git push <args>` from this worktree, as if made at `at`.
    pub fn push(&self, at: Ts, args: &[&str]) {
        push_in(&self.dir, at, args);
    }

    pub fn git(&self, args: &[&str]) -> String {
        run(&self.dir, args, None)
    }

    /// A second worktree of the clone on a branch of its own.
    pub fn sibling(&self) -> PathBuf {
        let dir = self.root.join("sibling");
        self.git(&["worktree", "add", "-q", "-b", "sibling", dir.to_str().unwrap()]);
        dir
    }
}

pub fn commit_in(dir: &Path, msg: &str) -> String {
    std::fs::write(dir.join(format!("{msg}.txt")), msg).unwrap();
    run(dir, &["add", "."], None);
    run(dir, &["commit", "-q", "-m", msg], None);
    run(dir, &["rev-parse", "HEAD"], None)
}

pub fn push_in(dir: &Path, at: Ts, args: &[&str]) {
    let mut all = vec!["push", "-q"];
    all.extend_from_slice(args);
    run(dir, &all, Some(at));
}

/// git in `dir` with a fixed identity; `at` dates what it records (commits and reflog entries).
fn run(dir: &Path, args: &[&str], at: Option<Ts>) -> String {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(dir).args(["-c", "user.email=t@example.com", "-c", "user.name=t"]).args(args);
    if let Some(at) = at {
        let date = format!("@{} +0000", at.unix_ms() / 1000);
        cmd.env("GIT_COMMITTER_DATE", &date).env("GIT_AUTHOR_DATE", &date);
    }
    let out = cmd.output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}
