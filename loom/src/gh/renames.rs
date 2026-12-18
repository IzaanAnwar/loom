//! The old paths of a PR's renamed files. GitHub's GraphQL file list names only a rename's new path; its REST list
//! gives `previous_filename`. `sync::prefetch` reads them before the sync's write transaction and hands them to it
//! (`Renames`), kept only for the head and base GraphQL reported and only when the list is whole and every rename names
//! its old path, so a path check never judges a diff it didn't read. Cost per sync: for each of the owner's open PRs
//! whose GraphQL list has a rename, one REST read of its files (at most 30 pages of 100) and one of the PR; none for
//! any other PR.

use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::Value;

use super::node::PrNode;
use crate::domain::model::Pr;

const DEADLINE: Duration = Duration::from_secs(30);

/// The old paths one sync read, per PR URL, each with the head and base the PR stood at.
#[derive(Debug, Default)]
pub struct Renames(BTreeMap<String, Read>);

#[derive(Debug)]
struct Read {
    head: String,
    base: String,
    paths: Vec<String>,
}

impl Renames {
    /// Reads the old paths of `pr`'s renames from GitHub's REST list, kept only when that list is whole, names every
    /// rename's old path, and was read while the PR stood at `head` on `base` (both read again after it).
    pub fn fetch(&mut self, repo: &str, pr: &Pr, head: &str, base: &str) {
        if !super::heads::network_allowed() {
            return;
        }
        let Ok(read) = super::host::current().pr_files(repo, pr.number, DEADLINE) else { return };
        let whole = pr.detail.changed_files.is_none_or(|n| n as usize <= read.files.len());
        if whole
            && read.head == head
            && read.base == base
            && let Some(paths) = previous_paths(&read.files)
        {
            self.remember(&pr.url, head, base, paths);
        }
    }

    pub fn remember(&mut self, url: &str, head: &str, base: &str, paths: Vec<String>) {
        self.0.insert(url.to_string(), Read { head: head.to_string(), base: base.to_string(), paths });
    }

    /// The old paths read for the PR at `url` at exactly this head and base; None when none were.
    pub fn previous(&self, url: &str, head: &str, base: &str) -> Option<&[String]> {
        self.0.get(url).filter(|r| r.head == head && r.base == base).map(|r| r.paths.as_slice())
    }
}

/// GitHub's list for the PR has a renamed file (a copy's changed path is its new one, which the list names).
pub fn has_rename(n: &PrNode) -> bool {
    n.files.as_ref().is_some_and(|f| f.iter().any(|p| p.change_type.as_deref() == Some("RENAMED")))
}

/// The `previous_filename` of each renamed file in GitHub's REST list; None when a rename names none.
pub fn previous_paths(files: &[Value]) -> Option<Vec<String>> {
    let renamed = files.iter().filter(|f| f.get("status").and_then(Value::as_str) == Some("renamed"));
    renamed.map(|f| f.get("previous_filename")?.as_str().map(str::to_string)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_rename_gives_its_old_path_and_a_copy_none() {
        let files = vec![
            json!({"filename": "docs/new.md", "status": "renamed", "previous_filename": "src/pricing/old.tsx"}),
            json!({"filename": "docs/copy.md", "status": "copied", "previous_filename": "docs/a.md"}),
            json!({"filename": "a.rs", "status": "modified"}),
        ];
        assert_eq!(previous_paths(&files), Some(vec!["src/pricing/old.tsx".to_string()]));
        let missing = vec![json!({"filename": "docs/new.md", "status": "renamed"})];
        assert_eq!(previous_paths(&missing), None, "a rename without its old path keeps the fallback");
        let mut found = Renames::default();
        found.remember("u", "h1", "b1", vec!["x".into()]);
        assert_eq!(found.previous("u", "h1", "b1"), Some(&["x".to_string()][..]));
        assert_eq!(found.previous("u", "h2", "b1"), None, "kept for exactly the head it read");
        assert_eq!(found.previous("u", "h1", "b2"), None, "and the base: a retargeted PR is another diff");
    }
}
