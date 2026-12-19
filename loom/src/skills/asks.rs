//! The owner asking for a skill, only in the ways that name it unmistakably: `/name` or `/plugin:name`, `$name`
//! (Codex's mention), or "use the name skill". A name said in passing, or a verb near it ("run x", "do an x"), is no
//! ask; neither is one negated within the two words before it in its clause ("don't use the x skill", "never run
//! /x"). Every ask in a prompt counts, each skill once.

use std::collections::BTreeSet;

use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AskHow {
    /// `/name` or `/plugin:name` inside a sentence (typed alone at the start it is an invocation, not an ask).
    Slash,
    /// `$name`, Codex's mention.
    Dollar,
    /// "use the name skill", "use name skill".
    Phrase,
}

/// One ask in a prompt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asked {
    /// The skill's short name, as installed.
    pub name: String,
    /// The plugin he named (`/plugin:name`), which only that plugin's skill answers.
    pub plugin: Option<String>,
    pub how: AskHow,
}

const NEGATIONS: &[&str] = &["don't", "dont", "not", "never", "no"];
/// How many words before an ask a negation still negates it.
const NEGATION_REACH: usize = 2;

/// Every ask in `prompt` for one of `names` (short names, as installed).
pub fn asks_in(prompt: &str, names: &BTreeSet<String>) -> Vec<Asked> {
    let text = prompt.to_ascii_lowercase().split_whitespace().collect::<Vec<_>>().join(" ");
    let lower: BTreeSet<(String, &String)> = names.iter().map(|n| (n.to_ascii_lowercase(), n)).collect();
    let installed = |n: &str| lower.iter().find(|(l, _)| l == n).map(|(_, n)| (*n).clone());
    let mut out: Vec<Asked> = Vec::new();
    let mut push = |a: Asked| {
        if !out.iter().any(|b| b.name == a.name && b.plugin == a.plugin) {
            out.push(a);
        }
    };
    for (at, mark) in text.match_indices(['/', '$']) {
        if !text[..at].chars().next_back().is_none_or(|c| c.is_whitespace() || "(\"'`".contains(c)) {
            continue;
        }
        let rest = &text[at + 1..];
        let len = rest.find(|c: char| !(c.is_ascii_alphanumeric() || "-_:.".contains(c))).unwrap_or(rest.len());
        if rest[len..].starts_with('/') {
            continue;
        }
        let token = rest[..len].trim_end_matches(['.', ':']);
        let (plugin, short) = match token.rsplit_once(':') {
            Some((p, n)) if mark == "/" && !p.is_empty() => (Some(p.to_string()), n),
            Some(_) => continue,
            None => (None, token),
        };
        let how = if mark == "/" { AskHow::Slash } else { AskHow::Dollar };
        if negated(&text[..at]) {
            continue;
        }
        if let Some(name) = installed(short) {
            push(Asked { name, plugin, how });
        }
    }
    for (l, name) in &lower {
        let spoken = l.replace(['-', '_'], " ");
        for form in [l.as_str(), spoken.as_str()] {
            for phrase in [format!("use the {form} skill"), format!("use {form} skill")] {
                if phrase_at(&text, &phrase) {
                    push(Asked { name: (*name).clone(), plugin: None, how: AskHow::Phrase });
                }
            }
        }
    }
    out
}

/// `phrase` stands in `text` as whole words, not after a negation.
fn phrase_at(text: &str, phrase: &str) -> bool {
    text.match_indices(phrase).any(|(at, _)| {
        let before = &text[..at];
        let after = &text[at + phrase.len()..];
        let whole = before.chars().next_back().is_none_or(|c| !c.is_alphanumeric())
            && after.chars().next().is_none_or(|c| !c.is_alphanumeric());
        whole && !negated(before)
    })
}

/// A negation stands within `NEGATION_REACH` words at the end of `before`, in the same clause.
fn negated(before: &str) -> bool {
    for word in before.split_whitespace().rev().take(NEGATION_REACH) {
        if word.ends_with([',', '.', ';', ':', '!', '?']) {
            return false;
        }
        if NEGATIONS.contains(&word.trim_matches(|c: char| !c.is_alphanumeric() && c != '\'')) {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::{AskHow, Asked, asks_in};

    fn names() -> BTreeSet<String> {
        ["alpha-review", "gestures", "demo"].iter().map(|s| s.to_string()).collect()
    }

    fn how(prompt: &str) -> Vec<(String, AskHow)> {
        asks_in(prompt, &names()).into_iter().map(|a| (a.name, a.how)).collect()
    }

    #[test]
    fn only_explicit_asks_count() {
        let alpha = |h| vec![("alpha-review".to_string(), h)];
        assert_eq!(how("please use the alpha-review skill on this"), alpha(AskHow::Phrase));
        assert_eq!(how("Use the Alpha Review skill"), alpha(AskHow::Phrase));
        assert_eq!(how("run /alpha-review on it"), alpha(AskHow::Slash));
        assert_eq!(how("try $alpha-review."), alpha(AskHow::Dollar));
        assert_eq!(how("no, run /alpha-review instead"), alpha(AskHow::Slash), "the negation ends with its clause");
        for none in [
            "do an alpha review of the PR",
            "run alpha-review",
            "the alpha review found two bugs",
            "use gestures here",
            "read ~/.claude/skills/alpha-review/SKILL.md",
            "don't use the alpha-review skill",
            "use the alpha-reviewer skill",
            "/alpha-review/notes",
            "don't run /alpha-review",
            "never $alpha-review here",
            "please don't ever use the alpha-review skill",
        ] {
            assert!(how(none).is_empty(), "{none}");
        }
    }

    #[test]
    fn every_plugin_ask_in_a_prompt_counts() {
        let got = asks_in("load /acme:demo and /other:demo, then /demo", &names());
        let plugin = |p: Option<&str>| Asked { name: "demo".into(), plugin: p.map(str::to_string), how: AskHow::Slash };
        assert_eq!(got, [plugin(Some("acme")), plugin(Some("other")), plugin(None)]);
    }
}
