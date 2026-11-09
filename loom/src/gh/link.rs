//! Which work item a PR or a commit belongs to: the `cer-123-...` branch, a `Work:`/`Closes`/`Part of`
//! line naming the item, or a closing GitHub issue imported as work.

use crate::domain::model::ExtSource;
use crate::error::Result;
use crate::store::Reader;

/// What links a PR to an item (it moves the item to in_review).
pub const PR_KEYWORDS: &[&str] =
    &["work:", "closes", "close", "closed", "fixes", "fix", "fixed", "resolves", "part of"];
/// What says a commit ships an item: only an explicit close or `Work:` line, never a mention such as
/// "fix CER-12 regression" or a partial "Part of".
pub const SHIPPED_KEYWORDS: &[&str] = &["work:", "closes", "close", "closed"];

/// `CER-123` from a branch named `cer-123-...` (any case).
pub fn work_from_branch(branch: &str, prefix: &str) -> Option<String> {
    let lower = branch.to_ascii_lowercase();
    let rest = lower.strip_prefix(&format!("{}-", prefix.to_ascii_lowercase()))?;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    let after = rest[digits.len()..].chars().next();
    (!digits.is_empty() && after.is_none_or(|c| !c.is_ascii_alphanumeric())).then(|| format!("{prefix}-{digits}"))
}

/// The ids of a list that starts at `at` (just past `<prefix>-`): `CER-146/140/147`, `CER-146, CER-147`,
/// `CER-1 and CER-2`. A bare number counts only after `/` or `,`.
fn id_list(lower: &str, at: usize, prefix: &str, needle: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = &lower[at..];
    loop {
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        if digits.is_empty() || rest[digits.len()..].starts_with(|c: char| c.is_ascii_alphanumeric()) {
            break;
        }
        out.push(format!("{prefix}-{digits}"));
        rest = &rest[digits.len()..];
        let after = rest.trim_start_matches([' ', '`', ']', ')']);
        let (sep, next) = match after.chars().next() {
            Some(c @ ('/' | ',' | '&' | '+')) => (Some(c), after[1..].trim_start()),
            _ => match after.strip_prefix("and ") {
                Some(n) => (Some('&'), n.trim_start()),
                None => (None, after),
            },
        };
        if sep.is_none() {
            break;
        }
        let next = next.trim_start_matches(['[', '(', '`']);
        if let Some(n) = next.strip_prefix(needle) {
            rest = n;
        } else if matches!(sep, Some('/' | ',')) && next.starts_with(|c: char| c.is_ascii_digit()) {
            rest = next;
        } else {
            break;
        }
    }
    out
}

pub fn push_new(found: &mut Vec<String>, ids: Vec<String>) {
    for id in ids {
        if !found.contains(&id) {
            found.push(id);
        }
    }
}

/// Every `CER-n` that follows a linking keyword, with the lists they start, in order of appearance.
pub fn work_from_text(text: &str, prefix: &str, keywords: &[&str]) -> Vec<String> {
    let lower = text.to_ascii_lowercase();
    let needle = format!("{}-", prefix.to_ascii_lowercase());
    let mut found = Vec::new();
    for (at, _) in lower.match_indices(&needle) {
        let before = lower[..at].trim_end_matches([' ', '\t', '[', '(', '*', '`']);
        if keywords.iter().any(|k| before.ends_with(k)) {
            push_new(&mut found, id_list(&lower, at + needle.len(), prefix, &needle));
        }
    }
    found
}

/// The items a title names: a leading list (`CER-146/140/147: …`, `[CER-12] …`, `Revert "CER-12: …"`) or a
/// parenthesised one anywhere (`… (CER-159)`). A passing mention in the text doesn't link.
pub fn work_from_title(title: &str, prefix: &str) -> Vec<String> {
    let lower = title.to_ascii_lowercase();
    let needle = format!("{}-", prefix.to_ascii_lowercase());
    let mut found = Vec::new();
    let lead = lower.trim_start().trim_start_matches("revert \"").trim_start_matches(['[', '(', '`']);
    if let Some(rest) = lead.strip_prefix(&needle) {
        let at = lower.len() - rest.len();
        push_new(&mut found, id_list(&lower, at, prefix, &needle));
    }
    for (at, _) in lower.match_indices(&needle) {
        if lower[..at].trim_end_matches(['[', '`']).ends_with('(') {
            push_new(&mut found, id_list(&lower, at + needle.len(), prefix, &needle));
        }
    }
    found
}

/// The first candidate that exists as a work item (the `pr.work_id` foreign key needs one).
pub fn existing_work(
    r: &dyn Reader,
    prefix: &str,
    branch: &str,
    text: &str,
    closing_issues: &[String],
) -> Result<Option<String>> {
    Ok(existing_works(r, prefix, branch, "", text, closing_issues)?.into_iter().next())
}

/// Every item a PR names that exists: its `cer-n-…` branch (GitHub's `revert-<n>-` prefix stripped) first,
/// then its title, its body's linking lines, and the GitHub issues it closes that were imported as work.
/// Names in the title or body win: the branch's item counts only among them, or when they name none
/// (a branch cut before its item was created names another one, CER-239).
pub fn existing_works(
    r: &dyn Reader,
    prefix: &str,
    branch: &str,
    title: &str,
    text: &str,
    closing_issues: &[String],
) -> Result<Vec<String>> {
    let mut named = work_from_title(title, prefix);
    push_new(&mut named, work_from_text(text, prefix, PR_KEYWORDS));
    existing_named(r, prefix, branch, named, closing_issues)
}

/// `existing_works` with the title's and body's names already read (`named`).
pub fn existing_named(
    r: &dyn Reader,
    prefix: &str,
    branch: &str,
    named: Vec<String>,
    closing_issues: &[String],
) -> Result<Vec<String>> {
    let branch = revert_branch(branch).unwrap_or(branch);
    let mut candidates: Vec<String> =
        work_from_branch(branch, prefix).filter(|b| named.is_empty() || named.contains(b)).into_iter().collect();
    push_new(&mut candidates, named);
    let mut out = Vec::new();
    for id in candidates {
        if r.work(&id)?.is_some() {
            out.push(id);
        }
    }
    for issue in closing_issues {
        if let Some(w) = r.work_by_ext(ExtSource::Github, issue)?
            && !out.contains(&w.id)
        {
            out.push(w.id);
        }
    }
    Ok(out)
}

/// `cer-12-x` from GitHub's revert branch `revert-123-cer-12-x`.
fn revert_branch(branch: &str) -> Option<&str> {
    let rest = branch.strip_prefix("revert-")?;
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    (digits > 0).then(|| rest[digits..].trim_start_matches('-'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn branches() {
        assert_eq!(work_from_branch("cer-110-loom-gh-kpi", "CER").as_deref(), Some("CER-110"));
        assert_eq!(work_from_branch("CER-7", "CER").as_deref(), Some("CER-7"));
        assert_eq!(work_from_branch("cer-110x", "CER"), None);
        assert_eq!(work_from_branch("532-dns-free", "CER"), None);
        assert_eq!(work_from_branch("feat/cer-5", "CER"), None);
    }

    #[test]
    fn text_refs_need_a_keyword() {
        let body = "## Linked work\nPart of CER-110\nCloses CER-12, follow-up to CER-9.\nWork: [CER-12]\nfixes cer-3";
        assert_eq!(work_from_text(body, "CER", PR_KEYWORDS), vec!["CER-110", "CER-12", "CER-3"]);
        assert_eq!(work_from_text(body, "CER", SHIPPED_KEYWORDS), vec!["CER-12"]);
        assert!(work_from_text("see CER-4 and CER-44a", "CER", PR_KEYWORDS).is_empty());
    }

    #[test]
    fn lists_after_a_keyword_link_every_item() {
        assert_eq!(work_from_text("Work: CER-146, CER-147", "CER", PR_KEYWORDS), vec!["CER-146", "CER-147"]);
        assert_eq!(
            work_from_text("Work: CER-146/140/147\n", "CER", PR_KEYWORDS),
            vec!["CER-146", "CER-140", "CER-147"]
        );
        assert_eq!(work_from_text("Closes CER-1 and CER-2.", "CER", SHIPPED_KEYWORDS), vec!["CER-1", "CER-2"]);
        assert_eq!(work_from_text("Work: CER-5, see 12 more", "CER", PR_KEYWORDS), vec!["CER-5"]);
    }

    #[test]
    fn titles_name_their_items() {
        assert_eq!(
            work_from_title("CER-146/140/147: landing intent survives", "CER"),
            vec!["CER-146", "CER-140", "CER-147"]
        );
        assert_eq!(work_from_title("CER-146, CER-147: both", "CER"), vec!["CER-146", "CER-147"]);
        assert_eq!(work_from_title("[CER-12] fix", "CER"), vec!["CER-12"]);
        assert_eq!(work_from_title("Front Door routes /tools (CER-159)", "CER"), vec!["CER-159"]);
        assert_eq!(work_from_title("Revert \"CER-12: x\"", "CER"), vec!["CER-12"]);
        assert!(work_from_title("loom: follow-up to CER-154 work", "CER").is_empty());
        assert!(work_from_title("CER-12x thing", "CER").is_empty());
    }

    #[test]
    fn revert_branches_keep_their_item() {
        assert_eq!(revert_branch("revert-123-cer-12-x"), Some("cer-12-x"));
        assert_eq!(revert_branch("cer-12-x"), None);
    }
}
