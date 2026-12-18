//! The old paths of a PR's renamed files. GitHub's GraphQL file list names only a rename's new path; its REST list
//! gives `previous_filename`. Read before the sync's write transaction, and kept only for the head and base GraphQL
//! reported and only when the list is whole and every rename names its old path, so a path check never judges a diff
//! it didn't read.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::Duration;

use serde_json::Value;

use super::node::PrNode;
use crate::domain::model::Pr;

/// Per PR URL, the head and base its old paths were read at, and those paths: one entry per PR, the latest read.
static FOUND: Mutex<BTreeMap<String, Read>> = Mutex::new(BTreeMap::new());
const DEADLINE: Duration = Duration::from_secs(30);

struct Read {
    head: String,
    base: String,
    paths: Vec<String>,
}
/// GitHub's list for the PR has a renamed file (a copy's changed path is its new one, which the list names).
pub fn has_rename(n: &PrNode) -> bool {
    n.files.as_ref().is_some_and(|f| f.iter().any(|p| p.change_type.as_deref() == Some("RENAMED")))
}

/// Reads the old paths of `pr`'s renames from GitHub's REST list, kept only when that list is whole, names every
/// rename's old path, and was read while the PR stood at `head` on `base` (both read again after it).
pub fn fetch(repo: &str, pr: &Pr, head: &str, base: &str) {
    if !super::heads::network_allowed() || previous(&pr.url, head, base).is_some() {
        return;
    }
    let Ok(read) = super::host::current().pr_files(repo, pr.number, DEADLINE) else { return };
    let whole = pr.detail.changed_files.is_none_or(|n| n as usize <= read.files.len());
    if whole
        && read.head == head
        && read.base == base
        && let Some(paths) = previous_paths(&read.files)
    {
        remember(&pr.url, head, base, paths);
    }
}

/// The old paths `fetch` read for exactly this head and base; None when it read none.
pub fn previous(url: &str, head: &str, base: &str) -> Option<Vec<String>> {
    let found = FOUND.lock().ok()?;
    found.get(url).filter(|r| r.head == head && r.base == base).map(|r| r.paths.clone())
}

pub(crate) fn remember(url: &str, head: &str, base: &str, paths: Vec<String>) {
    if let Ok(mut found) = FOUND.lock() {
        found.insert(url.to_string(), Read { head: head.to_string(), base: base.to_string(), paths });
    }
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
        remember("u", "h1", "b1", vec!["x".into()]);
        assert_eq!(previous("u", "h1", "b1"), Some(vec!["x".to_string()]));
        assert_eq!(previous("u", "h2", "b1"), None, "kept for exactly the head it read");
        assert_eq!(previous("u", "h1", "b2"), None, "and the base: a retargeted PR is another diff");
    }
}
