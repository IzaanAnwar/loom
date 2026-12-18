//! The owner asking for a skill in his own words: `/name` or `$name` in a sentence, "use the name skill", "run name".
//! A request to not use it ("don't use name") is no request, and a name said in passing ("the loom work command",
//! "remove name-a, name-b") is no request either: on real history a bare name was a request about one time in five.

use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AskHow {
    /// `/name` inside a sentence (a typed slash command at the start is an invocation, not an ask).
    Slash,
    /// `$name`, Codex's mention.
    Dollar,
    /// A verb before it ("use", "run", "load", …) or the word "skill" next to it.
    Phrase,
}

/// Verbs that ask for a skill when they come up to `VERB_REACH` words before its name.
const VERBS: &[&str] = &["use", "using", "run", "load", "invoke", "apply", "follow", "trigger", "do", "with", "via"];
/// Verbs too common to ask for a one-word name ("do animate" is not a request; "with gestures" is prose).
const LOOSE_VERBS: &[&str] = &["do", "with", "via"];
const VERB_REACH: usize = 3;
const NEGATIONS: &[&str] = &["don't", "dont", "not", "never", "without", "skip", "avoid"];

/// One place a prompt asks for a skill.
#[derive(Debug, PartialEq, Eq)]
pub struct Asked {
    pub how: AskHow,
    /// The byte offset in the prompt where it names the skill.
    pub at: usize,
    /// The plugin he named (`/plugin:name`), which only that plugin's skill answers.
    pub plugin: Option<String>,
}

/// How `prompt` asks for the skill called `name` (its short name, without a plugin prefix).
pub fn asked(prompt: &str, name: &str) -> Option<Asked> {
    // ASCII lowering keeps every byte offset, so the offset points into `prompt` itself.
    let text = prompt.to_ascii_lowercase();
    let name = name.to_ascii_lowercase();
    let spoken = name.replace(['-', '_'], " ");
    let many_words = spoken.contains(' ');
    for form in [name.as_str(), spoken.as_str()] {
        for (at, _) in text.match_indices(form) {
            let before = &text[..at];
            let after = &text[at + form.len()..];
            if after.chars().next().is_some_and(|c| c.is_alphanumeric() || c == '-' || c == '_') {
                continue;
            }
            let plugin = before.ends_with(':').then(|| plugin_slash(before)).flatten();
            let how = match before.chars().next_back() {
                Some('/') if mid_sentence_slash(before) => AskHow::Slash,
                Some(':') if plugin.is_some() => AskHow::Slash,
                Some('$') => AskHow::Dollar,
                Some(c) if c.is_alphanumeric() || "-_/.~:".contains(c) => continue,
                _ if phrase(before, after, many_words) => AskHow::Phrase,
                _ => continue,
            };
            if !negated(before) {
                return Some(Asked { how, at, plugin: plugin.map(str::to_string) });
            }
        }
    }
    None
}

/// `/plugin:name`: the plugin's name (returned) and its slash before the colon, the slash mid-sentence.
fn plugin_slash(before: &str) -> Option<&str> {
    let upto = &before[..before.len() - 1];
    let rest = upto.trim_end_matches(|c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    let plugin = &upto[rest.len()..];
    (!plugin.is_empty() && rest.ends_with('/') && mid_sentence_slash(rest)).then_some(plugin)
}

/// `/name` after a space or at a line start, not inside a path (`skills/name`).
fn mid_sentence_slash(before: &str) -> bool {
    let b = &before[..before.len() - 1];
    b.chars().next_back().is_none_or(|c| c.is_whitespace() || "(\"'`".contains(c))
}

fn bare(w: &str) -> &str {
    w.trim_matches(|c: char| !c.is_alphanumeric())
}

fn phrase(before: &str, after: &str, many_words: bool) -> bool {
    let words_before: Vec<&str> = before.split_whitespace().rev().take(VERB_REACH).map(bare).collect();
    let next = bare(after.split_whitespace().next().unwrap_or(""));
    if next.starts_with("skill") || words_before.first() == Some(&"skill") {
        return true;
    }
    words_before.iter().any(|w| VERBS.contains(w) && (many_words || !LOOSE_VERBS.contains(w)))
}

fn negated(before: &str) -> bool {
    let mut words = before.split_whitespace().rev().take(VERB_REACH + 1);
    words.any(|w| NEGATIONS.contains(&w.trim_matches(|c: char| !c.is_alphanumeric() && c != '\'')))
}

/// The line of `prompt` that holds byte `at`.
pub fn line_at(prompt: &str, at: usize) -> &str {
    let start = prompt[..at].rfind('\n').map_or(0, |i| i + 1);
    let end = prompt[at..].find('\n').map_or(prompt.len(), |i| at + i);
    &prompt[start..end]
}

#[cfg(test)]
mod tests {
    use super::{AskHow, asked, line_at};

    fn how(prompt: &str, name: &str) -> Option<AskHow> {
        asked(prompt, name).map(|a| a.how)
    }

    #[test]
    fn asks_and_mentions() {
        assert_eq!(how("please use the alpha-review skill on this", "alpha-review"), Some(AskHow::Phrase));
        assert_eq!(how("run /alpha-review on it", "alpha-review"), Some(AskHow::Slash));
        assert_eq!(how("try $alpha-review", "alpha-review"), Some(AskHow::Dollar));
        assert_eq!(how("do an alpha review of the PR", "alpha-review"), Some(AskHow::Phrase));
        assert_eq!(how("Use the Alpha-Review skill", "alpha-review"), Some(AskHow::Phrase));
        assert_eq!(how("the alpha review found two bugs", "alpha-review"), None, "said in passing");
        assert_eq!(how("remove beta-polish, alpha-review", "alpha-review"), None);
        assert_eq!(how("use gestures here", "gestures"), Some(AskHow::Phrase));
        assert_eq!(how("with gestures the sheet moves", "gestures"), None);
        assert_eq!(how("read ~/.claude/skills/alpha-review/SKILL.md", "alpha-review"), None);
        assert_eq!(how("don't use the alpha-review skill", "alpha-review"), None);
        assert_eq!(how("alpha-reviewer is a person", "alpha-review"), None);
        assert_eq!(how("load /plugin:alpha-review", "alpha-review"), Some(AskHow::Slash));
    }

    #[test]
    fn keeps_the_plugin_an_ask_names() {
        let plugin = |p: &str| asked(p, "alpha-review").and_then(|a| a.plugin);
        assert_eq!(plugin("load /Acme:alpha-review now"), Some("acme".to_string()));
        assert_eq!(plugin("load /alpha-review now"), None);
    }

    #[test]
    fn points_at_the_line_that_asks() {
        let p = "Ünïcode first line\nthen use the alpha-review skill\nlast";
        let a = asked(p, "alpha-review").unwrap();
        assert_eq!(line_at(p, a.at), "then use the alpha-review skill");
    }
}
