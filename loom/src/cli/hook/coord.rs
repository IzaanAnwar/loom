//! What a Bash command does that other sessions care about: pushing, opening a PR or merging (area claims), and
//! cutting a prod tag (release leases). Parsing only; `hook.rs` looks the owners up and warns.

use std::path::Path;

use super::shell::{self, Simple};

#[derive(Debug, PartialEq, Eq)]
pub struct Touch {
    /// push, open a PR, merge.
    pub what: &'static str,
    /// `owner/name` when the command names it (`-R`, a PR URL, merge-when-green.sh's argument).
    pub repo: Option<String>,
    /// The directory it runs in (`git -C`, an earlier `cd`), when not the hook's cwd.
    pub dir: Option<String>,
    /// The PR a merge is of, when the command names it.
    pub pr: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct TagCut {
    /// The tag, or `--tags` for a push of every tag.
    pub tag: String,
    pub dir: Option<String>,
    /// Runs inside `loom lock run release:<service> --`.
    pub leased: Option<String>,
}

fn join(base: Option<&str>, dir: &str) -> String {
    if Path::new(dir).has_root() {
        return dir.to_string();
    }
    match base {
        Some(b) => format!("{}/{dir}", b.trim_end_matches('/')),
        None => dir.to_string(),
    }
}

pub(super) fn git_dir(words: &[String], cd: Option<&str>) -> Option<String> {
    let args = shell::program(words);
    let at = args.iter().position(|w| w == "-C")?;
    args.get(at + 1).map(|d| join(cd, d))
}

/// Walks the simple commands with the directory each runs in (`cd`, `pushd` and `popd` move it), relative to the
/// hook's cwd. A folder the shell would expand past `~`, `$HOME` and `$PWD` stays as written, so it reads as no repo.
pub(super) fn walk<'a>(simples: &'a [Simple], cwd: &str) -> Vec<(&'a Simple, String)> {
    let mut dir = cwd.to_string();
    let mut stack = Vec::new();
    let mut out = Vec::new();
    for s in simples {
        let (prog, args) = shell::split_program(&s.words).unwrap_or(("", &[]));
        match prog {
            "popd" => dir = stack.pop().unwrap_or(dir),
            "cd" | "pushd" => {
                if prog == "pushd" {
                    stack.push(dir.clone());
                }
                let to = args.first().map_or("~", String::as_str);
                dir = join(Some(&dir), &shell::expand_dir(to, &dir).unwrap_or_else(|| to.to_string()));
            }
            _ => out.push((s, dir.clone())),
        }
    }
    out
}

/// The directories a `git commit` in the command runs in.
pub fn commits(command: &str, cwd: &str) -> Vec<String> {
    let simples = shell::expand(command);
    walk(&simples, cwd)
        .into_iter()
        .filter(|(s, _)| matches!(shell::git_sub(&s.words), Some(("commit", _))))
        .map(|(s, dir)| git_dir(&s.words, Some(&dir)).unwrap_or(dir))
        .collect()
}

/// The worktrees a Bash call may write, for its watches (`file_claim::made`): the hook's cwd always (a script or a
/// tool may run git there), every folder a command in it runs in (`cd`, `git -C`), and the folders `git worktree add`
/// is about to make (planned: not a worktree yet).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Heads {
    pub dirs: Vec<String>,
    pub planned: Vec<String>,
    /// A git command in it moves HEAD or a branch: of the calls open in a worktree, its report goes to this one.
    pub writes_git: bool,
}

/// git subcommands that move HEAD or a branch.
const WRITES_GIT: &[&str] = &[
    "commit",
    "merge",
    "rebase",
    "pull",
    "cherry-pick",
    "revert",
    "am",
    "reset",
    "checkout",
    "switch",
    "stash",
    "update-ref",
    "symbolic-ref",
    "worktree",
    "commit-tree",
];

/// `git worktree add`'s options that take a value.
const WORKTREE_ADD_VALUED: &[&str] = &["-b", "-B", "--reason"];

pub fn heads(command: &str, cwd: &str) -> Heads {
    let simples = shell::expand(command);
    let mut h = Heads { dirs: vec![cwd.to_string()], ..Default::default() };
    let add = |list: &mut Vec<String>, d: String| {
        if !list.contains(&d) {
            list.push(d);
        }
    };
    for (s, dir) in walk(&simples, cwd) {
        let here = git_dir(&s.words, Some(&dir)).unwrap_or(dir);
        add(&mut h.dirs, here.clone());
        let Some((sub, args)) = shell::git_sub(&s.words) else { continue };
        let moves_branch = sub == "branch"
            && args.iter().any(|a| matches!(a.as_str(), "-m" | "-M" | "-f" | "--force" | "--move" | "-c" | "-C"));
        h.writes_git |= WRITES_GIT.contains(&sub) || moves_branch;
        if sub == "worktree" && args.first().map(String::as_str) == Some("add") {
            let mut rest = args[1..].iter();
            while let Some(a) = rest.next() {
                if WORKTREE_ADD_VALUED.contains(&a.as_str()) {
                    rest.next();
                } else if !a.starts_with('-') {
                    add(&mut h.planned, join(Some(&here), a));
                    break;
                }
            }
        }
    }
    h
}

pub fn touches(command: &str, cwd: &str) -> Vec<Touch> {
    let simples = shell::expand(command);
    let mut out = Vec::new();
    for (s, dir) in walk(&simples, cwd) {
        let here = |d: Option<String>| d.or_else(|| (dir != cwd).then(|| dir.clone()));
        if let Some(("push", _)) = shell::git_sub(&s.words) {
            out.push(Touch { what: "push", repo: None, dir: here(git_dir(&s.words, Some(&dir))), pr: None });
        } else if let Some((sub @ ("create" | "merge"), args)) = shell::gh_pr_sub(&s.words) {
            let pr_ref = shell::pr_ref(&args);
            let repo = pr_ref.as_ref().and_then(|p| p.repo.clone()).or_else(|| flag_repo(&args));
            let what = if sub == "create" { "open a PR" } else { "merge" };
            let pr = pr_ref.and_then(|p| p.url).filter(|_| sub == "merge");
            out.push(Touch { what, repo, dir: here(None), pr });
        }
    }
    out.extend(super::policy::merges(command).iter().filter_map(|url| merge_of(url)));
    out
}

/// A merge of the PR at `url`.
pub fn merge_of(url: &str) -> Option<Touch> {
    let (owner, name, _) = crate::gh::parse_pr_url(url).ok()?;
    Some(Touch { what: "merge", repo: Some(format!("{owner}/{name}")), dir: None, pr: Some(url.to_string()) })
}

fn flag_repo(args: &[String]) -> Option<String> {
    let at = args.iter().position(|a| a == "-R" || a == "--repo")?;
    args.get(at + 1).cloned()
}

/// `git tag <prod tag>` (not a list or a delete) and `git push` of a prod tag or of `--tags`; a prod tag matches one
/// of `prod_tags` (`[coord] prod_tags`).
pub fn release_tags(command: &str, cwd: &str, prod_tags: &[String]) -> Vec<TagCut> {
    let prod = |t: &str| prod_tags.iter().any(|g| crate::gh::glob::glob_match(g, t));
    let simples = shell::expand(command);
    let mut out = Vec::new();
    for (s, dir) in walk(&simples, cwd) {
        let Some((sub, args)) = shell::git_sub(&s.words) else { continue };
        let leased = s.locked.clone().filter(|d| d.starts_with("release:"));
        let dir = git_dir(&s.words, Some(&dir)).or_else(|| (dir != cwd).then(|| dir.clone()));
        let tags: Vec<String> = match sub {
            "tag"
                if !args
                    .iter()
                    .any(|a| matches!(a.as_str(), "-l" | "--list" | "-d" | "--delete" | "-v" | "--verify")) =>
            {
                args.iter().filter(|a| !a.starts_with('-') && prod(a)).take(1).cloned().collect()
            }
            "push" => {
                let mut t: Vec<String> = args
                    .iter()
                    .filter_map(|a| {
                        let a = a.trim_start_matches('+');
                        let a = a.rsplit(':').next().unwrap_or(a);
                        let a = a.strip_prefix("refs/tags/").unwrap_or(a);
                        prod(a).then(|| a.to_string())
                    })
                    .collect();
                if args.iter().any(|a| a == "--tags") {
                    t.push("--tags".into());
                }
                t
            }
            _ => vec![],
        };
        out.extend(tags.into_iter().map(|tag| TagCut { tag, dir: dir.clone(), leased: leased.clone() }));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags() -> Vec<String> {
        vec!["rel-v*".into(), "rel.v*".into()]
    }

    #[test]
    fn pushes_prs_and_merges_are_touches() {
        let t = touches("cd ../app && git push -u origin item-1-x", "/w/landing");
        assert_eq!(t, vec![Touch { what: "push", repo: None, dir: Some("/w/landing/../app".into()), pr: None }]);
        let t = touches("gh pr create -R acme/acme-landing --fill", "/w");
        assert_eq!(t[0].repo.as_deref(), Some("acme/acme-landing"));
        let t = touches("scripts/merge-when-green.sh acme/acme-landing 87", "/w");
        let url = Some("https://github.com/acme/acme-landing/pull/87".to_string());
        assert_eq!(t, vec![Touch { what: "merge", repo: Some("acme/acme-landing".into()), dir: None, pr: url }]);
        assert!(touches("git status && git log", "/w").is_empty());
    }

    #[test]
    fn prod_tags_are_cut_by_tag_and_push() {
        let t = release_tags("git tag rel-v0.1.19 && git push origin rel-v0.1.19", "/c/cm", &tags());
        assert_eq!(t.iter().map(|t| t.tag.as_str()).collect::<Vec<_>>(), vec!["rel-v0.1.19", "rel-v0.1.19"]);
        assert_eq!(release_tags("git push origin refs/tags/rel-v0.3.22", "/c", &tags())[0].tag, "rel-v0.3.22");
        assert_eq!(release_tags("git -C /c/app push --tags", "/c", &tags())[0].dir.as_deref(), Some("/c/app"));
        assert!(release_tags("git tag -l 'rel-v*'", "/c", &tags()).is_empty());
        assert!(release_tags("git tag v1.2", "/c", &tags()).is_empty());
        assert!(release_tags("git push origin main", "/c", &tags()).is_empty());
        let leased = release_tags("loom lock run release:cm -- git push origin rel-v0.1.19", "/c", &tags());
        assert_eq!(leased.iter().filter_map(|t| t.leased.as_deref()).collect::<Vec<_>>(), vec!["release:cm"]);
    }
}
