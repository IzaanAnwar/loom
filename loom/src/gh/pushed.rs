//! What this clone itself last pushed to a branch of a GitHub repository, read from git alone: the remote-tracking
//! ref of every remote that names the repository, when its newest reflog entry is `update by push`. Every worktree
//! of the clone shares those refs, so a push from a sibling worktree, a detached HEAD, a push without `-u` or one to a
//! remote not named `origin` all show; a push from another clone does not.

use std::path::Path;

use crate::clock::Ts;
use crate::domain::ops::wait::LocalPush;

use super::cmd::{GIT_DEADLINE, git};

/// What git writes in a remote-tracking ref's reflog when a push moved it.
const BY_PUSH: &str = "update by push";

/// The newest push this clone made to `branch` of `repo` (`owner/name`, any case), from any of its remotes that name
/// `repo`; `None` outside a clone, without such a remote, or when the ref's newest entry is not a push (a fetch since,
/// or no reflog).
pub fn recent_push(dir: &Path, repo: &str, branch: &str) -> Option<LocalPush> {
    let remotes = run(dir, &["config", "--get-regexp", r"^remote\..*\.(url|pushurl)$"])?;
    let mut names: Vec<&str> = remotes
        .lines()
        .filter_map(|line| {
            let (key, url) = line.split_once(' ')?;
            let name = key.strip_prefix("remote.")?.rsplit_once('.')?.0;
            names_repo(url, repo).then_some(name)
        })
        .collect();
    names.sort_unstable();
    names.dedup();
    names.into_iter().filter_map(|remote| pushed_to(dir, remote, branch)).max_by_key(|p| p.at)
}

/// The commit of `refs/remotes/<remote>/<branch>` and when this clone pushed it, if its newest reflog entry is a push.
fn pushed_to(dir: &Path, remote: &str, branch: &str) -> Option<LocalPush> {
    let tracking = format!("refs/remotes/{remote}/{branch}");
    let entry = run(
        dir,
        &["reflog", "show", "-n1", "--date=unix", "--format=%H%x09%gd%x09%gs", "--end-of-options", &tracking],
    )?;
    let mut fields = entry.trim().splitn(3, '\t');
    let (sha, selector, message) = (fields.next()?, fields.next()?, fields.next()?);
    if message != BY_PUSH {
        return None;
    }
    let secs: i64 = selector.rsplit_once("@{")?.1.strip_suffix('}')?.parse().ok()?;
    Some(LocalPush { sha: sha.to_string(), at: Ts::from_unix_ms(secs * 1000) })
}

/// Whether a remote URL (https, ssh or scp-like, with or without `.git`) names `repo`, ignoring case and host.
fn names_repo(url: &str, repo: &str) -> bool {
    let path = url.trim().trim_end_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let path = match path.split_once("://") {
        Some((_, rest)) => rest.split_once('/').map_or("", |(_, p)| p),
        None => path.split_once(':').map_or(path, |(_, p)| p),
    };
    let mut parts = path.rsplit('/');
    match (parts.next(), parts.next()) {
        (Some(name), Some(owner)) => format!("{owner}/{name}").eq_ignore_ascii_case(repo),
        _ => false,
    }
}

fn run(dir: &Path, args: &[&str]) -> Option<String> {
    let out = git(dir, args, GIT_DEADLINE).ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_remote_url_names_its_repository_in_any_form() {
        for url in [
            "https://github.com/acme/acme-app.git",
            "https://github.com/Acme/Acme-App",
            "https://github.com/acme/acme-app/",
            "git@github.com:acme/acme-app.git",
            "ssh://git@github.com/acme/acme-app.git",
            "ssh://git@github.com:22/acme/acme-app",
        ] {
            assert!(names_repo(url, "acme/acme-app"), "{url}");
        }
        for url in ["https://github.com/fork/acme-app.git", "git@github.com:acme/acme-api.git", "acme-app", ""] {
            assert!(!names_repo(url, "acme/acme-app"), "{url}");
        }
    }
}
