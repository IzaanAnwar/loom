//! Plan r7 §12: what judging commits after each command costs, measured on real git (median of runs, printed;
//! `cargo test --test file_claims -- cost:: --ignored --nocapture`). Ignored by default: timings belong to the PR's
//! record, not to a pass/fail suite run on a busy machine.

use std::path::Path;
use std::time::{Duration, Instant};

use loom::domain::ops::file_claim::git::{self, Budget};
use loom::domain::ops::file_claim::reflog::{self, Files};

use super::repo::{FILE, Repo, git as run, with_line};

fn median(mut f: impl FnMut() -> Duration, n: usize) -> Duration {
    let mut all: Vec<Duration> = (0..n).map(|_| f()).collect();
    all.sort();
    all[n / 2]
}

fn timed(f: impl FnOnce()) -> Duration {
    let t = Instant::now();
    f();
    t.elapsed()
}

fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("loom-cost-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::canonicalize(dir).unwrap()
}

fn commits(dir: &Path, n: usize) {
    for i in 0..n {
        std::fs::write(dir.join(FILE), with_line(dir, 1 + i % 40, &format!("c{i}"))).unwrap();
        run(dir, &["commit", "-q", "-am", &format!("c{i}")]);
    }
}

/// The new commits of a window: `for-each-ref`, then one `git log --stdin`.
fn newness(files: &Files, tip: &str, known: &[String]) -> usize {
    let b = Budget::new(Duration::from_secs(30), 64 << 20);
    let refs = git::refs(&files.top, &b).unwrap();
    assert!(!refs.is_empty());
    git::new_commits(&files.top, &[tip.to_string()], known, &b).unwrap().len()
}

#[test]
#[ignore]
fn cost_of_judging_commits_after_each_command() {
    let dir = scratch("made");
    let repo = Repo::at(&dir.join("clone"));
    let one = repo.branch("item-1-a", "main");
    let files = Files::of(&one).unwrap();
    let log = files.log();
    let runs = 21;

    // PreToolUse: the watch's position, per worktree (stat, the log's last lines, the HEAD file).
    let pre = median(|| timed(|| drop((reflog::end(&log), files.head()))), runs);
    // A call that moved nothing: stat against the cursor.
    let (pos, _) = reflog::end(&log).unwrap();
    let idle = median(|| timed(|| assert_eq!(reflog::stat(&log).map(|s| s.1), Some(pos.offset))), runs);

    // Relocation after a rewrite: a 2,000-line log, the anchor's line found again from the top.
    let big = dir.join("big-log");
    let line =
        |i: usize| format!("{:040x} {:040x} T <t@example.com> {} +0000\tcommit: c{i}\n", i, i + 1, 1_700_000_000 + i);
    let text: String = (0..2000).map(line).collect();
    std::fs::write(&big, &text).unwrap();
    let anchor = reflog::end(&big).unwrap().0;
    std::fs::write(dir.join("big-log.new"), &text).unwrap();
    std::fs::rename(dir.join("big-log.new"), &big).unwrap();
    let relocate =
        median(|| timed(|| assert_eq!(reflog::locate(&big, &anchor).map(|s| s.offset), Some(anchor.offset))), runs);

    let base = run(&one, &["rev-parse", "HEAD"]);
    let mut made = Vec::new();
    for n in [1usize, 20, 200] {
        run(&one, &["reset", "-q", "--hard", &base]);
        commits(&one, n);
        let tip = run(&one, &["rev-parse", "HEAD"]);
        let took = median(|| timed(|| assert_eq!(newness(&files, &tip, std::slice::from_ref(&base)), n)), 7);
        let b = Budget::new(Duration::from_secs(30), 64 << 20);
        let refs = median(|| timed(|| drop(git::refs(&files.top, &b))), 7);
        let log = median(
            || {
                timed(|| {
                    drop(git::new_commits(&files.top, std::slice::from_ref(&tip), std::slice::from_ref(&base), &b))
                })
            },
            7,
        );
        made.push((n, took, refs, log));
    }
    // A move to a non-tip ancestor: the same newness test, empty.
    let tip = run(&one, &["rev-parse", "HEAD"]);
    let back = run(&one, &["rev-parse", "HEAD~1"]);
    let b = Budget::new(Duration::from_secs(30), 64 << 20);
    let ancestor = median(
        || {
            timed(|| {
                let found = git::new_commits(&files.top, std::slice::from_ref(&back), std::slice::from_ref(&tip), &b);
                assert_eq!(found.unwrap().len(), 0)
            })
        },
        7,
    );

    // A bare `git push` at PreToolUse: one `git config --get-regexp`.
    let pattern = r"^(push\.default|remote\.pushdefault|remote\..*\.(push|url)|branch\..*\.(remote|pushremote|merge))$";
    let config = median(
        || {
            timed(|| {
                drop(
                    std::process::Command::new("git")
                        .arg("-C")
                        .arg(&one)
                        .args(["config", "--get-regexp", pattern])
                        .output(),
                )
            })
        },
        runs,
    );

    // The floor under every row that runs git: one process that does nothing.
    let spawn = median(|| timed(|| drop(std::process::Command::new("git").arg("--version").output())), runs);
    println!("§12 cost (median):");
    println!("  one `git --version` process (the floor of any row that runs git): {spawn:?}");
    println!("  PreToolUse watch per worktree: {pre:?} (target < 0.5 ms)");
    println!("  no-move check (stat): {idle:?} (target < 1 ms)");
    println!("  relocation in a 2,000-line log: {relocate:?} (target < 2 ms)");
    for (n, took, refs, log) in &made {
        println!(
            "  {n} commit(s) made, for-each-ref + git log --stdin: {took:?} (for-each-ref {refs:?}, log {log:?}; target: 200 ≤ 30 ms)"
        );
    }
    println!("  move to an ancestor, the added git log --stdin (empty): {ancestor:?} (target ≤ 10 ms)");
    println!("  bare push config read: {config:?} (target ≤ 10 ms)");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Whole hook processes, as a runtime runs them: a PostToolUse after a call that moved nothing, and after a
/// 200-commit rebase (git's own time printed beside it: no git hook taxes it).
#[test]
#[ignore]
fn cost_of_the_hooks_around_a_call() {
    use super::bench::S1;
    let b = super::hooks::Bench::new("cost-hooks");
    let one = b.repo.branch("item-1-a", "main");
    b.bash(S1, &one, "true");
    let idle = median(
        || {
            let id = b.start(S1, &one, "ls");
            timed(|| drop(b.post(S1, &one, "ls", &id, true)))
        },
        25,
    );
    // What one write transaction on this store costs (K10: r7a's code made two or three more per idle call).
    let mut db = loom::store::Db::open(&b.dir.join("data/loom.db")).unwrap();
    let write = median(
        || {
            timed(|| {
                loom::store::Store::write(&mut db, |tx| {
                    tx.meta("claims.sweep")?;
                    tx.set_meta("claims.cost-probe", "x")
                })
                .unwrap()
            })
        },
        25,
    );
    drop(db);
    for n in 0..200 {
        std::fs::write(one.join(format!("f{}.md", n % 50)), format!("{n}\n")).unwrap();
        run(&one, &["add", "-A"]);
        run(&one, &["commit", "-q", "-m", &format!("c{n}")]);
    }
    run(&b.repo.root, &["commit", "-q", "--allow-empty", "-m", "new base"]);
    let cmd = "git rebase -q main";
    let id = b.start(S1, &one, cmd);
    let rebase = timed(|| assert!(b.sh(Some("s1"), &one, cmd).status.success()));
    // Every git process the PostToolUse runs, by subcommand, with its own wall time.
    let wrap = b.dir.join("gitcount");
    std::fs::create_dir_all(&wrap).unwrap();
    let log = b.dir.join("git-calls.log");
    let real =
        String::from_utf8(std::process::Command::new("sh").args(["-c", "command -v git"]).output().unwrap().stdout)
            .unwrap();
    let script = format!(
        "#!/bin/bash\ns=$(perl -MTime::HiRes=time -e 'printf \"%.6f\", time')\n'{}' \"$@\"\nc=$?\ne=$(perl -MTime::HiRes=time -e 'printf \"%.6f\", time')\nsub=\"\"\nskip=0\nfor a in \"$@\"; do if [ $skip = 1 ]; then skip=0; continue; fi; case \"$a\" in -C|-c) skip=1;; -*) ;; *) sub=\"$a\"; break;; esac; done\necho \"$sub $s $e\" >> '{}'\nexit $c\n",
        real.trim(),
        log.display()
    );
    std::fs::write(wrap.join("git"), script).unwrap();
    std::fs::set_permissions(wrap.join("git"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    *b.path_front.borrow_mut() = Some(wrap);
    let post = timed(|| drop(b.post(S1, &one, cmd, &id, true)));
    let mut by: std::collections::BTreeMap<String, (usize, f64)> = std::collections::BTreeMap::new();
    for line in std::fs::read_to_string(&log).unwrap_or_default().lines() {
        let w: Vec<&str> = line.split_whitespace().collect();
        let (Some(sub), Some(s), Some(e)) = (w.first(), w.get(1), w.get(2)) else { continue };
        let took = e.parse::<f64>().unwrap_or(0.0) - s.parse::<f64>().unwrap_or(0.0);
        let at = by.entry(sub.to_string()).or_default();
        at.0 += 1;
        at.1 += took;
    }
    println!("hooks (wall, whole process):");
    println!("  PostToolUse after a call that moved nothing: {idle:?} (median of 25)");
    println!("  one write transaction on this store: {write:?} (median of 25)");
    println!("  git rebase of 200 commits: {rebase:?}; its PostToolUse, judging all 200: {post:?}");
    for (sub, (n, secs)) in &by {
        println!("    git {sub}: {n} process(es), {:.0} ms", secs * 1000.0);
    }
}
