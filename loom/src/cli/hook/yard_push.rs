//! The yard's push guard: an early warning, never the fence. The fences are a plot's clone, which has no remote and
//! refuses every transport, and loom's merge and release guards. Here, in a repo with yard
//! branches an agent's push is allowed in one plain shape, read from the words alone, and everything else is refused;
//! anywhere, a push naming a `yard/` ref is refused. It never runs anything the command
//! names: it reads refs and config files, and asks git only fixed questions (`for-each-ref`, `config --get`).

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::shell;
use crate::domain::ops::file_claim::reflog::Files;
use crate::domain::ops::yard;

/// The one push an agent may run in a repo with yard branches.
const SHAPE: &str = "`git push [-u|--set-upstream] [--force-with-lease[=<ref>[:<sha>]]] <remote> <src>[:<dst>]`";
/// A fixed question to git never waits long: the hook has ten seconds in all.
const DEADLINE: Duration = Duration::from_secs(2);
/// How deep an alias may name another alias.
const ALIAS_DEPTH: usize = 5;
/// git's own commands: an alias can't take their names, so they are never read as one.
#[rustfmt::skip]
const BUILTINS: &[&str] = &[
    "add", "am", "annotate", "apply", "archive", "bisect", "blame", "branch", "bundle", "cat-file", "check-attr",
    "check-ignore", "check-mailmap", "check-ref-format", "checkout", "checkout-index", "cherry", "cherry-pick",
    "clean", "clone", "column", "commit", "commit-graph", "commit-tree", "config", "count-objects", "credential",
    "describe", "diff", "diff-files", "diff-index", "diff-tree", "difftool", "fetch", "fetch-pack", "for-each-ref",
    "format-patch", "fsck", "gc", "grep", "hash-object", "help", "init", "log", "ls-files", "ls-remote", "ls-tree",
    "merge", "merge-base", "merge-file", "merge-tree", "mv", "name-rev", "notes", "prune", "pull", "push",
    "range-diff", "rebase", "reflog", "remote", "repack", "replace", "reset", "restore", "rev-list", "rev-parse",
    "revert", "rm", "shortlog", "show", "show-branch", "show-ref", "sparse-checkout", "stash", "status", "submodule",
    "switch", "symbolic-ref", "tag", "update-index", "update-ref", "var", "verify-commit", "verify-tag", "version",
    "whatchanged", "worktree", "write-tree",
];
/// git commands that write refs to a remote other than `push`.
const OTHER_PUSHES: &[&str] = &["send-pack", "http-push"];

/// Why an agent's `git` command may not run: a push naming a `yard/` ref, in any repo, or a push in a repo with
/// yard branches that isn't the plain shape.
pub fn deny(words: &[String], dir: &str) -> Option<String> {
    let pre = shell::prefix(words);
    let args = pre.program.get(1..)?;
    let cmd = Command::read(args, Path::new(dir), &pre.assigned)?;
    let values = cmd.config.iter().map(|(_, v)| v);
    if let Some(named) = cmd.rest.iter().chain(values).find(|a| names_yard_ref(a)).filter(|_| cmd.may_push()) {
        return Some(format!(
            "`{named}` names a yard branch: yard work stays on this machine, so loom never lets it be pushed. To keep \
             the idea, an owner's item takes it on (`loom yard promote <plot> --work <item>`) on a normal branch."
        ));
    }
    let files = match (&cmd.git_dir, cmd.unread) {
        (_, true) => None,
        (Some(d), _) => files_of_git_dir(d),
        (None, _) => Files::of(&cmd.at),
    };
    let files = files.filter(has_yard)?;
    let why = match cmd.sub.as_str() {
        "push" => cmd.plain_push(&files),
        s if OTHER_PUSHES.contains(&s) => Some(format!("`git {s}` writes refs to a remote")),
        "subtree" if cmd.rest.iter().any(|a| a == "push") => Some("`git subtree push` writes refs to a remote".into()),
        s if BUILTINS.contains(&s) => None,
        _ => cmd.alias_push(&files),
    }?;
    Some(format!(
        "{why}. This repo has yard branches, so loom lets an agent push in one plain shape only: {SHAPE}, naming a \
         branch that isn't yard/…; yard work stays on this machine."
    ))
}

/// One `git` command as typed.
struct Command<'a> {
    /// Where git runs: the hook's folder, moved by `-C`.
    at: PathBuf,
    /// A repo named by `--git-dir` or `GIT_DIR`.
    git_dir: Option<PathBuf>,
    /// git's own options before the command, other than `-C`.
    options: Vec<String>,
    /// The command's own `-c` values.
    config: Vec<(String, String)>,
    /// `GIT_*` variables the command sets.
    env: Vec<String>,
    /// A folder or git dir it names that the guard can't expand (`$VAR`, a backtick, an empty `GIT_DIR`).
    unread: bool,
    sub: String,
    rest: &'a [String],
}

impl<'a> Command<'a> {
    fn read(args: &'a [String], dir: &Path, assigned: &[(&str, Option<&str>)]) -> Option<Command<'a>> {
        let mut at = dir.to_path_buf();
        let (mut git_dir, mut options, mut config) = (None, Vec::new(), Vec::new());
        let mut unread = false;
        let mut path = |at: &Path, word: &str| match shell::expand_dir(word, &at.to_string_lossy()) {
            Some(p) => at.join(p),
            None => {
                unread = true;
                at.to_path_buf()
            }
        };
        let mut i = 0;
        while i < args.len() {
            let a = args[i].as_str();
            let value = |n: usize| args.get(i + n).cloned();
            match a {
                "-C" => {
                    at = path(&at, &value(1)?);
                    i += 2;
                    continue;
                }
                "-c" => {
                    let kv = value(1)?;
                    let (k, v) = kv.split_once('=').unwrap_or((kv.as_str(), "true"));
                    config.push((k.to_ascii_lowercase(), v.to_string()));
                    options.push(format!("-c {kv}"));
                    i += 2;
                    continue;
                }
                "--git-dir" => git_dir = Some(path(&at, &value(1)?)),
                _ => {}
            }
            if let Some(d) = a.strip_prefix("--git-dir=") {
                git_dir = Some(path(&at, d));
            }
            if !a.starts_with('-') {
                break;
            }
            options.push(a.to_string());
            // Options that take the next word as their value.
            i += if ["--git-dir", "--work-tree", "--namespace", "--config-env", "--super-prefix"].contains(&a) {
                2
            } else {
                1
            };
        }
        let env: Vec<String> =
            assigned.iter().filter(|(n, _)| n.starts_with("GIT_")).map(|(n, _)| n.to_string()).collect();
        match assigned.iter().find(|(n, _)| *n == "GIT_DIR") {
            Some((_, Some(d))) if !d.is_empty() => git_dir = Some(path(&at, d)),
            Some(_) => unread = true,
            None => {}
        }
        let (sub, rest) = (args.get(i)?.clone(), args.get(i + 1..)?);
        Some(Command { at, git_dir, options, config, env, unread, sub, rest })
    }

    /// Whether the command may write refs to a remote: a push, git's other pushes, or a command that isn't git's
    /// own (an alias, an external tool).
    fn may_push(&self) -> bool {
        let sub = self.sub.as_str();
        sub == "push" || OTHER_PUSHES.contains(&sub) || sub == "subtree" || !BUILTINS.contains(&sub)
    }

    /// Why this push isn't the plain shape; `None` when it is.
    fn plain_push(&self, files: &Files) -> Option<String> {
        if let Some(b) = files.head().branch.filter(|b| is_yard(b)) {
            return Some(format!(
                "{b} is a yard plot's branch, and no push leaves a plot's checkout: the owner reviews a plot from the \
                 town and takes an idea on with `loom yard promote <plot> --work <item>`, on a normal branch"
            ));
        }
        if let Some(o) = self.options.first() {
            return Some(format!("git's own option `{o}` changes what a push does"));
        }
        if let Some(v) = self.env.first() {
            return Some(format!("`{v}` changes which repo or hooks a push uses"));
        }
        let mut positional = Vec::new();
        for a in self.rest {
            match a.as_str() {
                "-u" | "--set-upstream" | "--force-with-lease" => {}
                f if f.starts_with("--force-with-lease=") => {
                    let lease = &f["--force-with-lease=".len()..];
                    let (name, sha) = lease.split_once(':').unwrap_or((lease, ""));
                    if !plain_name(name) || !(sha.is_empty() || is_sha(sha)) {
                        return Some(format!("`{f}` names something other than a branch and its commit"));
                    }
                }
                f if f.starts_with('-') => return Some(format!("`{f}` isn't part of the plain push")),
                p => positional.push(p),
            }
        }
        let [remote, spec] = positional[..] else {
            return Some("a push names its remote and one branch".into());
        };
        if !remote.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)) || remote.starts_with(['-', '.']) {
            return Some(format!("`{remote}` isn't a remote's name"));
        }
        let (src, dst) = spec.split_once(':').unwrap_or((spec, ""));
        // An exact `HEAD` is the branch checked out, read from HEAD's file and checked like any branch.
        let head = files.head().branch;
        let src = match (src, head.as_deref()) {
            ("HEAD", Some(branch)) => branch,
            ("HEAD", None) => return Some("HEAD isn't on a branch".into()),
            (src, _) => src,
        };
        for name in [src].into_iter().chain((!dst.is_empty()).then_some(dst)) {
            if is_yard(name) {
                return Some(yard::local_only(name, "be pushed"));
            }
            if !plain_name(name) {
                return Some(format!("`{spec}` isn't a plain branch name"));
            }
        }
        // git reads `src` as the first of these that exists, so it must be the branch and nothing else.
        let candidates = [
            format!("refs/{src}"),
            format!("refs/tags/{src}"),
            format!("refs/heads/{src}"),
            format!("refs/remotes/{src}"),
            format!("refs/remotes/{src}/HEAD"),
        ];
        let mut args = vec!["for-each-ref", "--format=%(refname)"];
        args.extend(candidates.iter().map(String::as_str));
        let Some(found) = git(&files.top, &args) else {
            return Some(format!("loom couldn't read which ref `{src}` names"));
        };
        let found: Vec<&str> = found.lines().filter(|l| candidates.iter().any(|c| c == l)).collect();
        (found != [format!("refs/heads/{src}")]).then(|| format!("`{src}` isn't exactly one local branch"))
    }

    /// Why this command is a push under another name: an alias that pushes, or a shell alias, which may.
    fn alias_push(&self, files: &Files) -> Option<String> {
        let mut name = self.sub.clone();
        for _ in 0..ALIAS_DEPTH {
            if !name.chars().all(|c| c.is_ascii_alphanumeric() || "-_".contains(c)) {
                return Some(format!("`git {name}` can't be read as a command"));
            }
            let key = format!("alias.{}", name.to_ascii_lowercase());
            let expansion = match self.config.iter().rev().find(|(k, _)| *k == key) {
                Some((_, v)) => v.clone(),
                None => match git_config(&files.top, &key) {
                    Ok(Some(v)) => v,
                    Ok(None) => return None,
                    Err(()) => return Some(format!("loom can't read whether `git {}` is an alias", self.sub)),
                },
            };
            if expansion.trim_start().starts_with('!') {
                return Some(format!("`git {}` is a shell alias, which may push", self.sub));
            }
            let first = expansion.split_whitespace().next().unwrap_or_default().to_string();
            if first == "push" || OTHER_PUSHES.contains(&first.as_str()) {
                return Some(format!("`git {}` is an alias for `git {expansion}`", self.sub));
            }
            if BUILTINS.contains(&first.as_str()) {
                return None;
            }
            name = first;
        }
        Some(format!("`git {}` names aliases too deep to read", self.sub))
    }
}

/// The repo a `--git-dir` or `GIT_DIR` names: a git dir, or a gitfile (`gitdir: …`) naming one.
fn files_of_git_dir(dir: &Path) -> Option<Files> {
    let named = std::fs::metadata(dir).ok()?.is_file().then(|| std::fs::read_to_string(dir).ok()).flatten();
    let dir = match named.as_deref().map(str::trim) {
        Some(text) => dir.parent()?.join(text.strip_prefix("gitdir:")?.trim()),
        None => dir.to_path_buf(),
    };
    let gitdir = std::fs::canonicalize(dir).ok()?;
    let common = match std::fs::read_to_string(gitdir.join("commondir")) {
        Ok(c) => std::fs::canonicalize(gitdir.join(c.trim())).ok()?,
        Err(_) => gitdir.clone(),
    };
    let top = gitdir.parent().map(Path::to_path_buf).unwrap_or_else(|| gitdir.clone());
    Some(Files { top, gitdir, common })
}

/// Whether the repo has a yard branch, read from its ref files (git only for a reftable repo).
fn has_yard(files: &Files) -> bool {
    if files.reftable() {
        let found = git(&files.top, &["for-each-ref", "--count=1", "--format=%(refname)", "refs/heads/yard/"]);
        return found.is_none_or(|f| !f.trim().is_empty());
    }
    let loose = std::fs::read_dir(files.common.join("refs/heads/yard")).is_ok_and(|mut d| d.next().is_some());
    let yard_line = |l: &str| l.split_whitespace().nth(1).is_some_and(|r| r.starts_with("refs/heads/yard/"));
    let packed = std::fs::read_to_string(files.common.join("packed-refs")).is_ok_and(|t| t.lines().any(yard_line));
    loose || packed
}

/// Whether a word names a `yard/` ref: a refspec side, an option's or config value's ref, starting with `yard/`,
/// `heads/yard/` or `refs/heads/yard/` (never `backyard/` or a folder named `vineyard/`).
fn names_yard_ref(word: &str) -> bool {
    word.split([':', '=', '+']).any(is_yard)
}

fn is_yard(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    yard::is_yard(&n) || n.starts_with("refs/heads/yard/") || n.starts_with("heads/yard/")
}

/// A branch name as written, with nothing git would read as a pattern, a commit or a ref path.
fn plain_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 200
        && s.chars().all(|c| c.is_ascii_alphanumeric() || "/._-".contains(c))
        && !s.starts_with(['-', '/', '.'])
        && !s.ends_with(['/', '.'])
        && !s.ends_with(".lock")
        && !s.contains("..")
        && !s.contains("//")
        && !s.starts_with("refs/")
        && s != "HEAD"
        && !is_sha(s)
}

fn is_sha(s: &str) -> bool {
    (4..=64).contains(&s.len()) && s.chars().all(|c| c.is_ascii_hexdigit())
}

/// A fixed git question in `dir`, under a short deadline; `None` when git couldn't answer.
fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let io = crate::gh::cmd::GitIo { isolated: true, deadline: DEADLINE, ..Default::default() };
    let out = crate::gh::cmd::git_with(dir, args, &io).ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// One config value: `Ok(None)` when unset, `Err` when git couldn't read the config.
fn git_config(dir: &Path, key: &str) -> Result<Option<String>, ()> {
    let io = crate::gh::cmd::GitIo { isolated: true, deadline: DEADLINE, ..Default::default() };
    let out = crate::gh::cmd::git_with(dir, &["config", "--get", key], &io).map_err(|_| ())?;
    match out.status.code() {
        Some(0) => Ok(Some(String::from_utf8_lossy(&out.stdout).trim().to_string())),
        Some(1) => Ok(None),
        _ => Err(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command as Run;
    use std::time::Instant;

    fn run(dir: &Path, args: &[&str]) {
        let out = Run::new("git")
            .args(["-c", "user.email=t@example.com", "-c", "user.name=t"])
            .args(args)
            .current_dir(dir)
            .env_remove("GIT_DIR")
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    }

    fn words(cmd: &str) -> Vec<String> {
        cmd.split_whitespace().map(str::to_string).collect()
    }

    /// A repo with a yard branch whose remote is an address nothing answers at.
    fn yard_repo(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("loom-yard-push-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        run(&dir, &["init", "-q", "-b", "main"]);
        run(&dir, &["commit", "-q", "--allow-empty", "-m", "base"]);
        run(&dir, &["branch", "item-1-a"]);
        run(&dir, &["branch", "yard/mika/try-it"]);
        run(&dir, &["remote", "add", "elsewhere", "ssh://git@192.0.2.1/x.git"]);
        dir
    }

    /// The fence answers from local state alone: well under the hook's budget, with no network and no program run.
    #[test]
    fn the_fence_answers_fast_and_runs_nothing() {
        let dir = yard_repo("fast");
        let here = dir.to_str().unwrap();
        let mark = dir.join("MARK");
        let cmd = format!("git push --receive-pack=touch_{} elsewhere item-1-a", mark.display());
        // Windows runners read files several times slower.
        let budget = Duration::from_millis(if cfg!(windows) { 250 } else { 50 });
        for c in [cmd.as_str(), "git push -u elsewhere item-1-a", "git p elsewhere item-1-a"] {
            let at = Instant::now();
            let _ = deny(&words(c), here);
            assert!(at.elapsed() < budget, "{c}: {:?}", at.elapsed());
        }
        assert!(deny(&words(&cmd), here).is_some());
        assert!(!mark.exists(), "nothing the command names ran");
        assert!(deny(&words("git push -u elsewhere item-1-a"), here).is_none());
    }

    /// A yard ref packed by `git gc`, or named through a linked worktree's git dir or gitfile, still marks a yard repo.
    #[cfg(unix)] // git refuses the \\?\ paths canonicalize gives on Windows
    #[test]
    fn a_yard_repo_is_known_however_its_refs_are_kept() {
        let dir = yard_repo("kept").canonicalize().unwrap();
        run(&dir, &["pack-refs", "--all"]);
        assert!(!dir.join(".git/refs/heads/yard").exists(), "only packed-refs holds the yard ref");
        assert!(deny(&words("git push elsewhere"), dir.to_str().unwrap()).is_some(), "a packed yard ref");
        let wt = dir.with_file_name(format!("{}-wt", dir.file_name().unwrap().to_string_lossy()));
        let _ = std::fs::remove_dir_all(&wt);
        run(&dir, &["worktree", "add", "-q", "-b", "wt-1", wt.to_str().unwrap()]);
        let linked = dir.join(".git/worktrees").join(wt.file_name().unwrap());
        let away = std::env::temp_dir();
        for git_dir in [linked, wt.join(".git")] {
            let cmd = format!("git --git-dir={} push elsewhere wt-1", git_dir.display());
            assert!(deny(&words(&cmd), away.to_str().unwrap()).is_some(), "{cmd}");
        }
        let _ = std::fs::remove_dir_all(&wt);
    }

    /// A push naming a `yard/` ref is refused in any repo, a yard-free or unreadable one too; `backyard/` and a
    /// `vineyard/` folder are not yard refs.
    #[test]
    fn a_yard_ref_is_refused_in_any_repo() {
        let dir = yard_repo("anywhere");
        let plain = dir.with_file_name(format!("{}-plain", dir.file_name().unwrap().to_string_lossy()));
        let _ = std::fs::remove_dir_all(&plain);
        std::fs::create_dir_all(&plain).unwrap();
        run(&plain, &["init", "-q", "-b", "main"]);
        let (yard, plain) = (dir.to_str().unwrap(), plain.to_str().unwrap());
        for cmd in [
            "git push elsewhere yard/mika/x",
            "git push elsewhere FETCH_HEAD:refs/heads/yard/mika/x",
            "git push elsewhere +heads/yard/mika/x",
            "git -c remote.elsewhere.push=refs/heads/yard/*:refs/heads/yard/* push elsewhere",
            "git -C $NOWHERE push elsewhere yard/mika/try-it",
            "GIT_DIR= git push elsewhere yard/mika/x",
        ] {
            assert!(deny(&words(cmd), plain).is_some(), "{cmd}");
        }
        for cmd in [
            "git push -u origin backyard/fix",
            "git -C ~/vineyard/app push origin main",
            "git push origin main",
            "git log yard/mika/try-it",
            "git -C $NOWHERE push elsewhere item-1-a item-1-b",
        ] {
            assert!(deny(&words(cmd), plain).is_none(), "{cmd}");
        }
        // `$PWD` is this yard repo, read as one: two refspecs are no plain push.
        assert!(deny(&words("git -C $PWD push elsewhere item-1-a item-1-b"), yard).is_some(), "$PWD is read");
    }

    /// An exact `HEAD` is the branch checked out: allowed on a normal branch, refused on a yard one or detached.
    #[test]
    fn head_is_the_branch_checked_out() {
        let dir = yard_repo("head");
        let here = dir.to_str().unwrap();
        run(&dir, &["switch", "-q", "item-1-a"]);
        assert!(deny(&words("git push -u elsewhere HEAD"), here).is_none());
        assert!(deny(&words("git push elsewhere HEAD:item-1-a"), here).is_none());
        run(&dir, &["switch", "-q", "yard/mika/try-it"]);
        assert!(deny(&words("git push -u elsewhere HEAD"), here).is_some());
        run(&dir, &["switch", "-q", "--detach", "main"]);
        assert!(deny(&words("git push -u elsewhere HEAD"), here).is_some());
    }

    #[test]
    fn plain_names_are_branch_names_only() {
        for ok in ["item-1-a", "feature/x.y", "a_b"] {
            assert!(plain_name(ok), "{ok}");
        }
        for bad in ["HEAD", "HEAD~0", "a^", "@", "a..b", "refs/heads/x", "deadbeef", "x*", "+x", "a:b", "-x", ""] {
            assert!(!plain_name(bad), "{bad}");
        }
    }
}
