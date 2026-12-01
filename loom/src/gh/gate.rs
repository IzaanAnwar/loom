//! Policy gates (`[gate.merge]` in loom.toml). Sync opens an owner approval for each gate a PR needs;
//! `loom gate check --before merge` exits 5 while one is open, and merge-when-green.sh runs that first.

use serde::Deserialize;

use crate::config::Config;
use crate::domain::model::{Risk, Work};

#[derive(Clone, Debug, Default, Deserialize)]
pub struct GateConfig {
    #[serde(default)]
    pub merge: MergeGates,
}

#[derive(Clone, Debug, Deserialize)]
pub struct MergeGates {
    /// Changed paths in these domains (`[domain.X] paths`) need owner approval.
    #[serde(default)]
    pub domains: Vec<String>,
    /// Work in these areas needs screenshot approval.
    #[serde(default)]
    pub areas: Vec<String>,
    /// Work at or above this risk needs owner approval.
    pub risk: Option<Risk>,
    /// Long-lived branches a PR's own change is judged against too: a file a PR shows only because its base is
    /// behind one of these (the change is already there) opens no gate.
    #[serde(default = "default_trunks")]
    pub trunks: Vec<String>,
}

fn default_trunks() -> Vec<String> {
    vec!["main".into(), "release".into()]
}

impl Default for MergeGates {
    fn default() -> MergeGates {
        MergeGates { domains: Vec::new(), areas: Vec::new(), risk: None, trunks: default_trunks() }
    }
}

/// One gate a PR needs. `what` is stable, so a rerun finds the decision it opened before.
#[derive(Clone, Debug, PartialEq)]
pub struct Need {
    pub what: String,
    pub ask: String,
    /// The domain whose paths it is for; none for an area or risk gate.
    pub domain: Option<String>,
    /// That domain's path patterns when the gate opened: kept with the gate, so it is judged moot by the PR's files
    /// against these, never because loom.toml changed later (re-review NEW-S2).
    pub paths: Vec<String>,
}

/// `changed` is the PR's file count; when `files` is shorter (GitHub lists 100), every domain is gated,
/// because the unseen files could be in any of them. So is every domain when `renamed` (final review S2): the list
/// has a renamed or copied file whose source path it doesn't give.
pub fn merge_needs(
    cfg: &Config,
    work: &Work,
    pr_label: &str,
    files: &[String],
    changed: Option<u32>,
    renamed: bool,
) -> Vec<Need> {
    let g = &cfg.gate.merge;
    let cut_short = changed.is_some_and(|n| n as usize > files.len());
    let mut needs = Vec::new();
    for domain in &g.domains {
        let patterns = cfg.domain.get(domain).map(|d| d.paths.as_slice()).unwrap_or_default();
        let found = files.iter().find(|f| patterns.iter().any(|p| glob_match(p, f)));
        let ask = match (found, cut_short, renamed) {
            (Some(path), _, _) => format!("Approve the {domain} change before merge (first match: {path})"),
            (None, true, _) => format!(
                "Approve before merge: the PR changes {} files and only the first {} were read, so it may touch {domain}",
                changed.unwrap_or_default(),
                files.len()
            ),
            (None, false, true) => format!(
                "Approve before merge: the PR renames or copies files and GitHub doesn't say where from, so it may \
                 touch {domain}"
            ),
            (None, false, false) => continue,
        };
        needs.push(Need {
            what: format!("Merge gate: {pr_label} changes {domain} paths"),
            ask,
            domain: Some(domain.clone()),
            paths: patterns.to_vec(),
        });
    }
    if let Some(area) = g.areas.iter().find(|a| work.areas.contains(a)) {
        needs.push(Need {
            what: format!("Merge gate: {pr_label} needs screenshot approval ({area})"),
            ask: "Approve the screenshots before merge".to_string(),
            domain: None,
            paths: Vec::new(),
        });
    }
    if g.risk.is_some_and(|min| work.risk >= min) {
        needs.push(Need {
            what: format!("Merge gate: {pr_label} is {} risk", work.risk),
            ask: format!("Approve merging {} risk work", work.risk),
            domain: None,
            paths: Vec::new(),
        });
    }
    needs
}

/// A path gate opened with `paths` still holds for this list of the PR's files: one of them matches, or the list
/// is cut short (`changed` is more than it holds) or has a renamed or copied file (`renamed`, final review S2), so
/// an unseen path could.
pub fn still_touches(paths: &[String], files: &[String], changed: Option<u32>, renamed: bool) -> bool {
    renamed
        || changed.is_some_and(|n| n as usize > files.len())
        || files.iter().any(|f| paths.iter().any(|p| glob_match(p, f)))
}

/// `*` matches within one path segment, `**` any number of segments; everything else is literal.
pub fn glob_match(pattern: &str, path: &str) -> bool {
    let p: Vec<&str> = pattern.split('/').collect();
    let s: Vec<&str> = path.split('/').collect();
    segments(&p, &s)
}

fn segments(p: &[&str], s: &[&str]) -> bool {
    match p.split_first() {
        None => s.is_empty(),
        Some((&"**", rest)) => (0..=s.len()).any(|i| segments(rest, &s[i..])),
        Some((head, rest)) => s
            .split_first()
            .is_some_and(|(first, tail)| segment(head.as_bytes(), first.as_bytes()) && segments(rest, tail)),
    }
}

fn segment(p: &[u8], s: &[u8]) -> bool {
    match p.iter().position(|&c| c == b'*') {
        None => p == s,
        Some(star) => {
            let (pre, post) = (&p[..star], &p[star + 1..]);
            s.starts_with(pre) && (pre.len()..=s.len()).any(|i| segment(post, &s[i..]))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::TEST_CONFIG;
    use crate::domain::model::{Priority, Risk, WorkState, WorkType};

    fn work(areas: &[&str], risk: Risk) -> Work {
        let w = serde_json::json!({
            "id": "CER-1", "title": "t", "type": WorkType::Feature, "repo": null, "areas": areas,
            "priority": Priority::Medium, "risk": risk, "parent_id": null, "accountable_id": null,
            "created_by": "owner", "created_at": "2026-11-03T10:00:00.000Z", "ext_source": null, "ext_ref": null,
            "state": WorkState::InProgress, "state_since": null, "overridden": false, "block_note": null,
            "blocked": false, "blocked_reasons": [], "exec_summary": {"worst": null, "counts": {}}, "released_in": null
        });
        serde_json::from_value(w).unwrap()
    }

    #[test]
    fn gates_follow_paths_area_and_risk() {
        let cfg = Config::parse(TEST_CONFIG, "test").unwrap();
        let files = vec!["src/lib/payments/price.ts".to_string(), "README.md".to_string()];
        let whats = |n: Vec<Need>| n.into_iter().map(|n| n.what).collect::<Vec<_>>();
        assert_eq!(
            whats(merge_needs(&cfg, &work(&[], Risk::Medium), "app#1", &files, Some(2), false)),
            vec!["Merge gate: app#1 changes billing paths"]
        );
        let ui_high = merge_needs(&cfg, &work(&["ui"], Risk::High), "app#1", &["a.md".into()], Some(1), false);
        assert_eq!(
            whats(ui_high),
            vec!["Merge gate: app#1 needs screenshot approval (ui)", "Merge gate: app#1 is high risk"]
        );
        assert!(merge_needs(&cfg, &work(&[], Risk::Medium), "app#1", &["a.md".into()], Some(1), false).is_empty());
    }

    #[test]
    fn a_file_list_cut_short_gates_every_domain() {
        let cfg = Config::parse(TEST_CONFIG, "test").unwrap();
        let files: Vec<String> = (0..100).map(|i| format!("docs/{i}.md")).collect();
        let needs = merge_needs(&cfg, &work(&[], Risk::Low), "app#9", &files, Some(140), false);
        let whats: Vec<_> = needs.iter().map(|n| n.what.as_str()).collect();
        assert_eq!(
            whats,
            vec![
                "Merge gate: app#9 changes billing paths",
                "Merge gate: app#9 changes auth paths",
                "Merge gate: app#9 changes schema paths"
            ]
        );
        assert!(needs[0].ask.contains("140 files and only the first 100"));
        assert!(merge_needs(&cfg, &work(&[], Risk::Low), "app#9", &files, Some(100), false).is_empty());
    }

    #[test]
    fn globs() {
        assert!(glob_match("**/billing/**", "internal/billing/charge.go"));
        assert!(glob_match("**/billing/**", "billing/x"));
        assert!(!glob_match("**/billing/**", "internal/billingx/charge.go"));
        assert!(glob_match("**/*.sql", "loom/schema.sql"));
        assert!(glob_match("**/*.sql", "a.sql"));
        assert!(!glob_match("**/security/**", "src/lib/email-security/x.ts"));
        assert!(glob_match("src/main/resources/db/migration/*", "src/main/resources/db/migration/V140__x.sql"));
        assert!(glob_match("V*__*.sql", "V140__add.sql"));
        assert!(!glob_match("V*__*.sql", "V140_add.sql"));
    }
}
