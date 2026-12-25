//! A row's effect: what acting on it unblocks, said in words. Ids, links and "merge" alone say nothing.

/// Words that carry no effect on their own.
const EMPTY_WORDS: [&str; 16] =
    ["the", "a", "an", "of", "for", "to", "and", "this", "it", "its", "merge", "link", "pr", "item", "next", "step"];

/// Whether `text` names an effect in plain words: a word besides ids (`ITEM-12`, `D-3`), PRs (`app#41`), links and
/// filler.
pub fn has_effect(text: &str) -> bool {
    text.split(|c: char| c.is_whitespace() || "()[]{},;:\"'`<>".contains(c))
        .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()))
        .filter(|w| !w.is_empty())
        .any(|w| !is_reference(w) && !EMPTY_WORDS.contains(&w.to_lowercase().as_str()))
}

/// An id, a PR or a link: `KEY-12`, `repo#41`, `#41`, `https://…`, or a bare number.
fn is_reference(word: &str) -> bool {
    let lower = word.to_lowercase();
    if lower.starts_with("http") || lower.contains('#') || lower.contains('/') {
        return true;
    }
    if word.chars().all(|c| c.is_ascii_digit()) {
        return true;
    }
    match word.rsplit_once('-') {
        Some((key, n)) => !key.is_empty() && !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()),
        None => false,
    }
}

/// Why `decide ask` refuses an ask whose why names no effect.
pub fn no_effect_refusal(why: &str) -> String {
    format!(
        "why it matters names no effect (\"{why}\"): say in plain words what waits or breaks until the owner acts, \
         such as \"the billing fix can't ship\" or \"two builders stay blocked\""
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_links_and_merge_alone_are_no_effect() {
        for empty in ["ITEM-939 merge (https://github.com/acme/app/pull/4)", "app#41", "the merge", "D-12", ""] {
            assert!(!has_effect(empty), "{empty}");
        }
        for said in ["the billing fix can't ship", "ITEM-9 stays blocked", "the release"] {
            assert!(has_effect(said), "{said}");
        }
    }
}
