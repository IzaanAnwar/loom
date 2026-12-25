//! Fold by subject: asks about the same release tag, PR or item arrive as one row, the others inside it. Subjects are
//! the references an ask names (a tag like `mon.v0.1.9`, a PR, an item id) or the PR it is recorded about, never
//! how alike its words read.

use super::Row;
use crate::config::Config;
use crate::domain::item_key::ItemKeys;

/// The subjects `text` names: PRs as their canonical URL, release tags and item ids.
pub(super) fn refs(cfg: &Config, keys: &ItemKeys, text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for word in text.split(|c: char| c.is_whitespace() || ",;()[]{}\"'`<>".contains(c)) {
        let w = word.trim_matches(|c: char| ".:!?*".contains(c));
        if w.is_empty() {
            continue;
        }
        let found = if w.contains('#') || w.starts_with("https://") {
            cfg.gh.pr_url(w).ok()
        } else if is_tag(w) {
            Some(format!("tag:{}", w.to_lowercase()))
        } else {
            keys.parse(w)
        };
        if let Some(f) = found.filter(|f| !out.contains(f)) {
            out.push(f);
        }
    }
    out
}

/// A release tag: `v1.2.3`, or a service's `mon.v0.1.9`.
fn is_tag(w: &str) -> bool {
    let version = |v: &str| {
        let parts: Vec<&str> = v.split('.').collect();
        parts.len() >= 2 && parts.iter().all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
    };
    match w.find(".v").map(|i| (&w[..i], &w[i + 2..])) {
        Some((name, v)) if !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') => {
            version(v)
        }
        _ => w.strip_prefix('v').is_some_and(|v| version(v) && v.split('.').count() == 3),
    }
}

/// Moves each top-level row that shares a subject with an earlier one inside it (`same`), keeping the earlier,
/// more blocking row first. Returns the rows left at the top.
pub(super) fn fold(rows: Vec<Row>) -> Vec<Row> {
    let mut out: Vec<Row> = Vec::new();
    for row in rows {
        let into = out.iter().position(|top| top.subjects.iter().any(|s| row.subjects.contains(s)));
        match into {
            Some(i) => {
                let top = &mut out[i];
                for s in &row.subjects {
                    if !top.subjects.contains(s) {
                        top.subjects.push(s.clone());
                    }
                }
                top.waiting.absorb(&row.waiting);
                top.stakes = top.stakes.min(row.stakes);
                top.same.push(row);
            }
            None => out.push(row),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_are_versions_with_or_without_a_service() {
        for t in ["mon.v0.1.9", "v1.2.3", "obs-api.v2.10"] {
            assert!(is_tag(t), "{t}");
        }
        for t in ["v1", "config.toml", "D-12", "1.2.3", "mon.vx"] {
            assert!(!is_tag(t), "{t}");
        }
    }
}
