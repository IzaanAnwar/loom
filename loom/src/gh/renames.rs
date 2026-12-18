//! The old paths of a PR's renamed files. GitHub's GraphQL file list names only a rename's new path; its REST list
//! gives `previous_filename`. Read before the sync's write transaction, and kept only for the head GraphQL reported
//! and only when the list is whole, so a path check never judges a head it didn't read.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::Duration;

use serde_json::Value;

use super::node::PrNode;
use crate::domain::model::Pr;

/// The old paths read per (PR URL, head).
static FOUND: Mutex<BTreeMap<(String, String), Vec<String>>> = Mutex::new(BTreeMap::new());
const DEADLINE: Duration = Duration::from_secs(30);

/// GitHub's list for the PR has a renamed file (a copy's changed path is its new one, which the list names).
pub fn has_rename(n: &PrNode) -> bool {
    n.files.as_ref().is_some_and(|f| f.iter().any(|p| p.change_type.as_deref() == Some("RENAMED")))
}

/// Reads the old paths of `pr`'s renames from GitHub's REST list at `head`, kept only when that list is whole and
/// the PR's head read after it is still `head`.
pub fn fetch(repo: &str, pr: &Pr, head: &str) {
    if !super::heads::network_allowed() || previous(&pr.url, head).is_some() {
        return;
    }
    let Ok((files, after)) = super::host::current().pr_files(repo, pr.number, DEADLINE) else { return };
    let whole = pr.detail.changed_files.is_none_or(|n| n as usize <= files.len());
    if whole && after == head {
        remember(&pr.url, head, previous_paths(&files));
    }
}

/// The old paths `fetch` read for exactly this head; None when it read none.
pub fn previous(url: &str, head: &str) -> Option<Vec<String>> {
    FOUND.lock().ok()?.get(&(url.to_string(), head.to_string())).cloned()
}

pub(crate) fn remember(url: &str, head: &str, paths: Vec<String>) {
    if let Ok(mut found) = FOUND.lock() {
        found.insert((url.to_string(), head.to_string()), paths);
    }
}

/// The `previous_filename` of each renamed file in GitHub's REST list.
pub fn previous_paths(files: &[Value]) -> Vec<String> {
    let renamed = files.iter().filter(|f| f.get("status").and_then(Value::as_str) == Some("renamed"));
    renamed.filter_map(|f| f.get("previous_filename")?.as_str().map(str::to_string)).collect()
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
        assert_eq!(previous_paths(&files), vec!["src/pricing/old.tsx"]);
        remember("u", "h1", vec!["x".into()]);
        assert_eq!(previous("u", "h1"), Some(vec!["x".to_string()]));
        assert_eq!(previous("u", "h2"), None, "kept for exactly the head it read");
    }
}
