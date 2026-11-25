//! A new card's human section (CER-511 F): what the item delivers, why, and when it is done, taken once from the
//! item's own text so a person reading Jira sees a proper description above the loom block. After that it is the
//! card's own: loom writes it only into a description that has nothing but its block. Only these three sections of
//! the item leave loom, cleaned for a reader outside engineering: no commands, file paths, addresses or internal host
//! names, and the export mask over all of it.

use crate::domain::mask::for_export;

const WHY_MAX: usize = 600;
const DONE_WHEN_MAX: usize = 8;
const ITEM_MAX: usize = 200;
/// Host suffixes that name machines inside a network, never a public site.
const INTERNAL_HOSTS: [&str; 6] = [".internal", ".local", ".lan", ".corp", ".svc", ".intranet"];

/// The section as lines: `## ` starts a heading, `- ` a list item, anything else a paragraph. `body` follows the
/// item templates (`# Outcome:`, `## Proof`, `## Context and constraints`); a missing part is left out.
pub fn about(title: &str, body: &str) -> Vec<String> {
    let sections = sections(body);
    let outcome = sections
        .iter()
        .find_map(|(h, _)| h.strip_prefix("# Outcome:").map(str::trim))
        .filter(|o| !o.is_empty() && !o.starts_with('<'))
        .unwrap_or(title);
    let mut out = vec!["## Outcome".to_string(), clean(outcome, WHY_MAX)];
    let context = sections.iter().find(|(h, _)| h == "## Context and constraints").map(|(_, b)| prose(b));
    let why = context
        .filter(|t| !t.is_empty())
        .or_else(|| sections.iter().find(|(h, _)| h.starts_with("# ")).map(|(_, body)| prose(body)));
    if let Some(why) = why.map(|t| clean(&t, WHY_MAX)).filter(|t| !t.is_empty()) {
        out.extend(["## Why".to_string(), why]);
    }
    let done: Vec<String> = sections
        .iter()
        .find(|(h, _)| h == "## Proof")
        .map(|(_, body)| {
            body.iter()
                .filter_map(|l| checklist_item(l))
                .map(|i| clean(i, ITEM_MAX))
                .filter(|i| !i.is_empty())
                .take(DONE_WHEN_MAX)
                .collect()
        })
        .unwrap_or_default();
    if !done.is_empty() {
        out.push("## Done when".to_string());
        out.extend(done.into_iter().map(|d| format!("- {d}")));
    }
    out
}

/// The body's `#`/`##` headings with the lines under each, fenced code left out.
fn sections(body: &str) -> Vec<(String, Vec<String>)> {
    let mut out: Vec<(String, Vec<String>)> = vec![(String::new(), Vec::new())];
    let mut fenced = false;
    for line in body.lines() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
        } else if fenced {
        } else if line.starts_with("# ") || line.starts_with("## ") {
            out.push((line.trim().to_string(), Vec::new()));
        } else if let Some(last) = out.last_mut() {
            last.1.push(line.to_string());
        }
    }
    out
}

/// The plain sentences of a section: no metadata lines (`**Repo:** …`), lists, placeholders, tables or quotes.
fn prose(lines: &[String]) -> String {
    let kept: Vec<&str> = lines
        .iter()
        .map(|l| l.trim())
        .filter(|l| !l.starts_with(['*', '<', '|', '>', '-']) && !l.starts_with(|c: char| c.is_ascii_digit()))
        .collect();
    kept.join(" ").split_whitespace().collect::<Vec<_>>().join(" ")
}

fn checklist_item(line: &str) -> Option<&str> {
    let l = line.trim_start();
    ["- [ ] ", "- [x] ", "- [X] "].iter().find_map(|p| l.strip_prefix(p)).map(str::trim).filter(|t| !t.starts_with('<'))
}

/// Text for a reader outside engineering, at most `max` characters: a sentence that gives a command (inline code
/// with a space in it) is left out; other inline code and emphasis lose their marks; file paths read "a file" and
/// addresses "an internal host"; then the export mask.
pub fn clean(text: &str, max: usize) -> String {
    let mut kept = Vec::new();
    for sentence in sentences(&without_code_asides(text)) {
        let code: Vec<&str> = sentence.split('`').skip(1).step_by(2).collect();
        if code.iter().any(|c| c.trim().contains(char::is_whitespace)) {
            continue;
        }
        let words: Vec<String> = sentence
            .replace('`', "")
            .split_whitespace()
            .map(|w| w.trim_matches('*'))
            .filter(|w| !w.is_empty())
            .map(|w| match () {
                _ if is_email(w) => format!("an email address{}", trailing(w)),
                _ if is_path(w) => format!("a file{}", trailing(w)),
                _ if is_address(w) => format!("an internal host{}", trailing(w)),
                _ => w.to_string(),
            })
            .collect();
        kept.push(words.join(" "));
    }
    let text = for_export(kept.join(" ").trim());
    if text.chars().count() <= max {
        return text;
    }
    let cut: String = text.chars().take(max).collect();
    let cut = cut.rsplit_once(' ').map_or(cut.as_str(), |(head, _)| head).trim_end_matches([',', ';', ':']);
    format!("{cut}…")
}

/// `text` without asides that are only inline code, such as "(`make e2e`)".
fn without_code_asides(text: &str) -> String {
    let mut out = text.to_string();
    while let Some(start) = out.find("(`") {
        let Some(len) = out[start..].find("`)") else { break };
        out.replace_range(start..start + len + 2, "");
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ").replace(" .", ".").replace(" ,", ",")
}

/// Sentences end at `.`, `!` or `?` before a space.
fn sentences(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        cur.push(c);
        if matches!(c, '.' | '!' | '?') && chars.peek().is_none_or(|n| n.is_whitespace()) {
            out.push(std::mem::take(&mut cur).trim().to_string());
        }
    }
    if !cur.trim().is_empty() {
        out.push(cur.trim().to_string());
    }
    out
}

fn trailing(word: &str) -> &str {
    let end = word.trim_end_matches(['.', ',', ';', ':', ')']);
    &word[end.len()..]
}

/// A file path rather than a word: rooted, home-relative or dotted, or with a file name after a slash; a URL is not one.
fn is_path(word: &str) -> bool {
    let w = word.trim_matches(|c: char| matches!(c, '(' | ')' | ',' | '.' | ';' | ':' | '"' | '\''));
    if w.contains("://") || !w.contains('/') {
        return false;
    }
    let last = w.rsplit('/').next().unwrap_or_default();
    w.starts_with(['/', '~', '.']) || w.matches('/').count() >= 2 || last.contains('.')
}

fn is_email(word: &str) -> bool {
    let w = word
        .trim_matches(|c: char| matches!(c, '(' | ')' | ',' | ';' | ':' | '"' | '\'' | '<' | '>'))
        .trim_end_matches('.');
    !w.contains("://") && w.split_once('@').is_some_and(|(user, host)| !user.is_empty() && host.contains('.'))
}

/// An IPv4 address (with an optional port or prefix length), or a host inside a network, alone or as a URL's host.
fn is_address(word: &str) -> bool {
    let w = word.trim_matches(|c: char| matches!(c, '(' | ')' | ',' | ';' | '"' | '\'')).trim_end_matches('.');
    let w = w.split_once("://").map_or(w, |(_, rest)| rest);
    let w = w.split_once('@').map_or(w, |(_, host)| host);
    let host = w.split([':', '/']).next().unwrap_or(w);
    let octets: Vec<&str> = host.split('.').collect();
    let ipv4 = octets.len() == 4 && octets.iter().all(|o| !o.is_empty() && o.len() <= 3 && o.parse::<u8>().is_ok());
    ipv4 || INTERNAL_HOSTS.iter().any(|s| host.to_ascii_lowercase().ends_with(s))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_outcome_why_and_proof_of_an_item_read_for_a_person() {
        let body = "# Outcome: a renewal reminder reaches the customer even when the mail provider is down\n\n\
             **Repo:** acme/acme-app\n\n\
             Found during an outage: reminders queued in `src/notify/queue.rs` were lost when the relay at \
             10.0.3.7 and mail.corp were unreachable. Run `loom work show ENG-1` for the history. The health page \
             http://10.0.3.9:8080/health said so; ask ops@example.com.\n\n\
             ## Proof\n- [ ] A reminder sent while the provider is down arrives within 10 minutes (`make e2e`)\n\
             - [x] The retry queue survives a restart\n\n\
             ## Evidence / handoff\nPR https://example.test/pr/1 merged; QA run 42 passed\n";
        let a = about("Fallback", body);
        assert_eq!(
            a[..2],
            ["## Outcome", "a renewal reminder reaches the customer even when the mail provider is down"]
        );
        assert_eq!(
            a[2..4],
            [
                "## Why",
                "Found during an outage: reminders queued in a file were lost when the relay at an internal host and \
                 an internal host were unreachable. The health page an internal host said so; ask an email address."
            ]
        );
        assert_eq!(
            a[4..],
            [
                "## Done when",
                "- A reminder sent while the provider is down arrives within 10 minutes",
                "- The retry queue survives a restart"
            ]
        );
        for gone in ["src/", "10.0.3", "mail.corp", "loom work", "Repo", "make e2e", "QA run", "example", "ops@"] {
            assert!(!a.join("\n").contains(gone), "{gone} in {a:?}");
        }
    }

    #[test]
    fn missing_sections_fall_back_and_a_template_placeholder_is_no_text() {
        assert_eq!(about("Faster search", ""), ["## Outcome", "Faster search"]);
        let t = include_str!("../../../templates/checkpoint.md");
        assert_eq!(about("From the template", t), ["## Outcome", "From the template"], "placeholders say nothing");
        let ctx = "# Outcome: x\n\nprose here\n\n## Context and constraints\nOnly weekdays count.\n";
        assert_eq!(about("t", ctx)[3], "Only weekdays count.", "the context section wins over prose");
    }

    #[test]
    fn long_text_is_cut_at_a_word() {
        let c = clean(&"word ".repeat(400), 50);
        assert!(c.ends_with('…') && c.chars().count() <= 51, "{c}");
    }
}
