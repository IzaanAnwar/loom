//! Which work item a PR or a commit belongs to: the `<key>-123-...` branch, a `Work:`/`Closes`/`Part of`
//! line naming the item, or a closing GitHub issue imported as work.

use crate::domain::item_key::{self, ItemKeys};
use crate::domain::model::ExtSource;
use crate::error::Result;
use crate::store::Reader;

/// What links a PR to an item (it moves the item to in_review).
pub const PR_KEYWORDS: &[&str] =
    &["work:", "closes", "close", "closed", "fixes", "fix", "fixed", "resolves", "part of"];
/// What says a commit ships an item: only an explicit close or `Work:` line, never a mention such as
/// "fix ITEM-12 regression" or a partial "Part of".
pub const SHIPPED_KEYWORDS: &[&str] = &["work:", "closes", "close", "closed"];

/// The ids of a list that starts at `at`, an id: `ITEM-146/140/147`, `ITEM-146, OPS-147`, `ITEM-1 and ITEM-2`.
/// A bare number counts only after `/` or `,` in a list of one key; in a list of two keys it ends the list, as
/// `ITEM-1, OPS-2/3` can't say which key 3 is under.
fn id_list(text: &str, at: usize, keys: &ItemKeys) -> Vec<String> {
    let mut out = Vec::new();
    let Some((first, len)) = keys.id_at(&text[at..]) else { return out };
    let key = item_key::key_of(&first).to_string();
    let mut one_key = true;
    out.push(first);
    let mut rest = &text[at + len..];
    loop {
        let after = rest.trim_start_matches([' ', '`', ']', ')']);
        let (sep, next) = match after.chars().next() {
            Some(c @ ('/' | ',' | '&' | '+')) => (Some(c), after[1..].trim_start()),
            _ => match after.get(..4).filter(|w| w.eq_ignore_ascii_case("and ")) {
                Some(_) => (Some('&'), after[4..].trim_start()),
                None => (None, after),
            },
        };
        if sep.is_none() {
            break;
        }
        let next = next.trim_start_matches(['[', '(', '`']);
        if let Some((id, len)) = keys.id_at(next) {
            one_key &= item_key::key_of(&id) == key;
            out.push(id);
            rest = &next[len..];
        } else if one_key && matches!(sep, Some('/' | ',')) && next.starts_with(|c: char| c.is_ascii_digit()) {
            let digits = next.bytes().take_while(u8::is_ascii_digit).count();
            if next.as_bytes().get(digits).is_some_and(u8::is_ascii_alphanumeric) {
                break;
            }
            out.push(format!("{key}-{}", &next[..digits]));
            rest = &next[digits..];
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

/// Where each id in `text` starts, at the start of a word.
fn id_starts<'a>(text: &'a str, keys: &'a ItemKeys) -> impl Iterator<Item = usize> + 'a {
    let b = text.as_bytes();
    (0..b.len()).filter(move |&i| {
        let boundary = i == 0 || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'-' || b[i - 1] == b'_');
        boundary && b[i].is_ascii_alphabetic() && keys.id_at(&text[i..]).is_some()
    })
}

/// Every id that follows a linking keyword, with the lists they start, in order of appearance.
pub fn work_from_text(text: &str, keys: &ItemKeys, keywords: &[&str]) -> Vec<String> {
    let lower = text.to_ascii_lowercase();
    let mut found = Vec::new();
    for at in id_starts(text, keys) {
        let before = lower[..at].trim_end_matches([' ', '\t', '[', '(', '*', '`']);
        if keywords.iter().any(|k| before.ends_with(k)) {
            push_new(&mut found, id_list(text, at, keys));
        }
    }
    found
}

/// The items a title names: a leading list (`ITEM-146/140/147: …`, `[ITEM-12] …`, `Revert "ITEM-12: …"`) or a
/// parenthesised one anywhere (`…`). A passing mention in the text doesn't link.
pub fn work_from_title(title: &str, keys: &ItemKeys) -> Vec<String> {
    let mut found = Vec::new();
    let trimmed = title.trim_start();
    let lead = trimmed.get(..8).filter(|w| w.eq_ignore_ascii_case("revert \"")).map_or(trimmed, |_| &trimmed[8..]);
    let lead = lead.trim_start_matches(['[', '(', '`']);
    if keys.id_at(lead).is_some() {
        push_new(&mut found, id_list(title, title.len() - lead.len(), keys));
    }
    for at in id_starts(title, keys) {
        if title[..at].trim_end_matches(['[', '`']).ends_with('(') {
            push_new(&mut found, id_list(title, at, keys));
        }
    }
    found
}

/// The first candidate that exists as a work item (the `pr.work_id` foreign key needs one), as its id now.
pub fn existing_work(
    r: &dyn Reader,
    keys: &ItemKeys,
    branch: &str,
    text: &str,
    closing_issues: &[String],
) -> Result<Option<String>> {
    Ok(existing_works(r, keys, branch, "", text, closing_issues)?.into_iter().next())
}

/// Every item a PR names that exists, as its id now (an id `loom work rekey` moved names its item): its
/// `<key>-n-…` branch (GitHub's `revert-<n>-` prefix stripped) first, then its title, its body's linking lines, and
/// the GitHub issues it closes that were imported as work. Names in the title or body win: the branch's item counts
/// only among them, or when they name none (a branch cut before its item was created names another one).
pub fn existing_works(
    r: &dyn Reader,
    keys: &ItemKeys,
    branch: &str,
    title: &str,
    text: &str,
    closing_issues: &[String],
) -> Result<Vec<String>> {
    let mut named = work_from_title(title, keys);
    push_new(&mut named, work_from_text(text, keys, PR_KEYWORDS));
    existing_named(r, keys, branch, named, closing_issues)
}

/// `existing_works` with the title's and body's names already read (`named`).
pub fn existing_named(
    r: &dyn Reader,
    keys: &ItemKeys,
    branch: &str,
    named: Vec<String>,
    closing_issues: &[String],
) -> Result<Vec<String>> {
    let branch = revert_branch(branch).unwrap_or(branch);
    let mut candidates: Vec<String> =
        keys.from_branch(branch).filter(|b| named.is_empty() || named.contains(b)).into_iter().collect();
    push_new(&mut candidates, named);
    let mut out = item_key::resolve_all(r, candidates)?;
    for issue in closing_issues {
        if let Some(w) = r.work_by_ext(ExtSource::Github, issue)?
            && !out.contains(&w.id)
        {
            out.push(w.id);
        }
    }
    Ok(out)
}

/// `item-12-x` from GitHub's revert branch `revert-123-item-12-x`.
fn revert_branch(branch: &str) -> Option<&str> {
    let rest = branch.strip_prefix("revert-")?;
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    (digits > 0).then(|| rest[digits..].trim_start_matches('-'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys() -> ItemKeys {
        ItemKeys::new(["ITEM", "OPS"])
    }

    #[test]
    fn text_refs_need_a_keyword() {
        let body =
            "## Linked work\nPart of ITEM-110\nCloses OPS-12, follow-up to ITEM-9.\nWork: [ITEM-12]\nfixes item-3";
        assert_eq!(work_from_text(body, &keys(), PR_KEYWORDS), vec!["ITEM-110", "OPS-12", "ITEM-12", "ITEM-3"]);
        assert_eq!(work_from_text(body, &keys(), SHIPPED_KEYWORDS), vec!["OPS-12", "ITEM-12"]);
        assert!(work_from_text("see ITEM-4 and ITEM-44a", &keys(), PR_KEYWORDS).is_empty());
        assert!(work_from_text("Work: ABC-4", &keys(), PR_KEYWORDS).is_empty(), "a key loom doesn't have");
    }

    #[test]
    fn lists_after_a_keyword_link_every_item() {
        let k = keys();
        assert_eq!(work_from_text("Work: ITEM-146, OPS-147", &k, PR_KEYWORDS), vec!["ITEM-146", "OPS-147"]);
        assert_eq!(work_from_text("Work: OPS-146/140/147\n", &k, PR_KEYWORDS), vec!["OPS-146", "OPS-140", "OPS-147"]);
        assert_eq!(work_from_text("Closes ITEM-1 and OPS-2.", &k, SHIPPED_KEYWORDS), vec!["ITEM-1", "OPS-2"]);
        assert_eq!(work_from_text("Work: ITEM-5, see 12 more", &k, PR_KEYWORDS), vec!["ITEM-5"]);
        assert_eq!(work_from_text("Work: ITEM-5, 6x", &k, PR_KEYWORDS), vec!["ITEM-5"]);
    }

    #[test]
    fn titles_name_their_items() {
        let k = keys();
        assert_eq!(
            work_from_title("ITEM-146/140/147: landing intent survives", &k),
            vec!["ITEM-146", "ITEM-140", "ITEM-147"]
        );
        assert_eq!(work_from_title("ITEM-146, OPS-147: both", &k), vec!["ITEM-146", "OPS-147"]);
        assert_eq!(work_from_title("[OPS-12] fix", &k), vec!["OPS-12"]);
        assert_eq!(work_from_title("Front Door routes /tools (ITEM-159)", &k), vec!["ITEM-159"]);
        assert_eq!(work_from_title("Revert \"ITEM-12: x\"", &k), vec!["ITEM-12"]);
        assert!(work_from_title("loom: follow-up to ITEM-154 work", &k).is_empty());
        assert!(work_from_title("ITEM-12x thing", &k).is_empty());
    }

    #[test]
    fn revert_branches_keep_their_item() {
        assert_eq!(revert_branch("revert-123-item-12-x"), Some("item-12-x"));
        assert_eq!(revert_branch("item-12-x"), None);
    }
}
