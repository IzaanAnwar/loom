//! A new card's human section (CER-511 F): what the item delivers, why, and when it is done, taken once from the
//! item's own text so a person reading Jira sees a proper description above the loom block. After that it is the
//! card's own: loom writes it only into a description that has nothing but its block, or once over the bare section an
//! earlier loom wrote. Only these three parts of the item leave loom, cleaned for a reader outside engineering: no
//! commands, file paths, addresses, internal host names, emails or item references, and the export mask over all of it.
//! An item written as free prose gives its first plain paragraph as the why and its "Done when:" line or acceptance
//! list as the done-when.

use crate::domain::mask::for_export;

const WHY_MAX: usize = 600;
/// A why taken from free prose is a short paragraph, cut at a sentence end.
const PROSE_WHY_MAX: usize = 400;
/// Paragraphs that open with one of these (any case) are not the why.
const NOT_WHY: [&str; 9] =
    ["done when", "acceptance", "decided", "decision", "proof", "evidence", "handoff", "run ", "see "];
const DONE_WHEN_MAX: usize = 8;
const ITEM_MAX: usize = 200;
/// Host suffixes that name machines inside a network, never a public site.
const INTERNAL_HOSTS: [&str; 6] = [".internal", ".local", ".lan", ".corp", ".svc", ".intranet"];

/// The section as lines: `## ` starts a heading, `- ` a list item, anything else a paragraph. The template's parts
/// (`from_template`) come first; a why or done-when it lacks is read from the body's free prose.
pub fn about(title: &str, body: &str) -> Vec<String> {
    let mut out = from_template(title, body);
    let has = |out: &[String], h: &str| out.iter().any(|l| l == h);
    if !has(&out, "## Why")
        && let Some(why) = prose_why(body)
    {
        out.splice(2..2, ["## Why".to_string(), why]);
    }
    if !has(&out, "## Done when") {
        let done = done_when(body);
        if !done.is_empty() {
            out.push("## Done when".to_string());
            out.extend(done.into_iter().map(|d| format!("- {d}")));
        }
    }
    out
}

/// The section from the item templates alone (`# Outcome:`, `## Proof`, `## Context and constraints`): what cards
/// got before free prose was read, so a card holding only that can be given the fuller one once.
pub fn from_template(title: &str, body: &str) -> Vec<String> {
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

/// Paragraphs of a body (blank-line separated), fenced code left out.
fn paragraphs(body: &str) -> Vec<Vec<&str>> {
    let mut out: Vec<Vec<&str>> = vec![Vec::new()];
    let mut fenced = false;
    for line in body.lines() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
        } else if fenced {
        } else if line.trim().is_empty() {
            out.push(Vec::new());
        } else if let Some(last) = out.last_mut() {
            last.push(line.trim());
        }
    }
    out.retain(|p| !p.is_empty());
    out
}

/// An item or decision reference such as `ENG-12` or `D-354`.
fn is_ref(word: &str) -> bool {
    let w = word.trim_matches(|c: char| !c.is_alphanumeric());
    w.split_once('-').is_some_and(|(p, n)| {
        !p.is_empty()
            && p.chars().all(|c| c.is_ascii_uppercase())
            && n.split("..").all(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
    })
}

/// `text` without parentheses that name a reference, and without bare references.
fn without_refs(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(open) = rest.find('(') {
        let Some(len) = rest[open..].find(')') else { break };
        let inside = &rest[open + 1..open + len];
        out.push_str(&rest[..open]);
        if !inside.split_whitespace().any(is_ref) {
            out.push_str(&rest[open..=open + len]);
        }
        rest = &rest[open + len + 1..];
    }
    out.push_str(rest);
    let words: Vec<&str> = out.split_whitespace().filter(|w| !is_ref(w)).collect();
    words.join(" ").replace(" ,", ",").replace(" .", ".").replace(" :", ":")
}

/// The first plain paragraph of free prose, a second when the first is short: no headings, lists, labelled blocks
/// ("Decided:", "Done when:"), metadata, quotes, or lines that are only links and references.
pub(super) fn prose_why(body: &str) -> Option<String> {
    let mut picked: Vec<String> = Vec::new();
    for p in paragraphs(body) {
        let first = p[0];
        let lower = first.to_ascii_lowercase();
        if first.starts_with(['#', '-', '*', '>', '|', '<', '['])
            || first.starts_with(|c: char| c.is_ascii_digit())
            || NOT_WHY.iter().any(|w| lower.starts_with(w))
            || (first.ends_with(':') && p.len() == 1)
        {
            continue;
        }
        let lines: Vec<&str> = p.iter().copied().filter(|l| !l.starts_with(['-', '*', '|', '>'])).collect();
        let text = without_refs(&lines.join(" "));
        let words = text.split_whitespace().filter(|w| !w.contains("://")).count();
        if words < 4 {
            continue;
        }
        picked.push(text);
        if picked.iter().map(String::len).sum::<usize>() >= PROSE_WHY_MAX / 2 || picked.len() == 2 {
            break;
        }
    }
    let text = clean(&picked.join(" "), usize::MAX);
    (!text.is_empty()).then(|| to_sentence_end(&text, PROSE_WHY_MAX))
}

/// At most `max` characters, ended at the last sentence end that fits; cut at a word when no sentence fits.
fn to_sentence_end(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut kept = String::new();
    for s in sentences(text) {
        if kept.chars().count() + s.chars().count() + 1 > max {
            break;
        }
        if !kept.is_empty() {
            kept.push(' ');
        }
        kept.push_str(&s);
    }
    if kept.is_empty() { clean(text, max) } else { kept }
}

/// What "done" means when the template's `## Proof` checklist is missing: a "Done when:" line (with the rest of its
/// paragraph), else the items under an acceptance or proof heading or label.
pub(super) fn done_when(body: &str) -> Vec<String> {
    let paras = paragraphs(body);
    for p in &paras {
        let joined = p.join(" ");
        if joined.to_ascii_lowercase().starts_with("done when") {
            let rest = joined["done when".len()..].trim_start_matches([':', ' ']);
            let item = clean(&without_refs(rest), WHY_MAX);
            return if item.is_empty() { Vec::new() } else { vec![item] };
        }
    }
    let mut out = Vec::new();
    let mut under = false;
    for line in body.lines().map(str::trim) {
        let label = line.trim_start_matches('#').trim().trim_end_matches(':').to_ascii_lowercase();
        if line.starts_with('#') || (line.ends_with(':') && !line.starts_with('-')) {
            under = matches!(label.as_str(), "acceptance" | "acceptance criteria" | "proof" | "done when");
            continue;
        }
        if !under {
            continue;
        }
        let item = match line.strip_prefix("- [") {
            Some(_) => checklist_item(line),
            None => line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")).filter(|i| !i.starts_with('<')),
        };
        if let Some(item) = item.map(|i| clean(&without_refs(i), ITEM_MAX)).filter(|i| !i.is_empty()) {
            out.push(item);
        }
    }
    out.truncate(DONE_WHEN_MAX);
    out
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
pub(super) fn sentences(text: &str) -> Vec<String> {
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

pub(super) fn trailing(word: &str) -> &str {
    let end = word.trim_end_matches(['.', ',', ';', ':', ')']);
    &word[end.len()..]
}

/// A file path rather than a word: rooted, home-relative or dotted, or a file name with an extension after a slash;
/// a URL is not one, nor a list such as "tests/lint/build".
fn is_path(word: &str) -> bool {
    let w = word.trim_matches(|c: char| matches!(c, '(' | ')' | ',' | '.' | ';' | ':' | '"' | '\''));
    if w.contains("://") || !w.contains('/') {
        return false;
    }
    let last = w.rsplit('/').next().unwrap_or_default();
    let extension =
        last.rsplit_once('.').is_some_and(|(name, ext)| !name.is_empty() && ext.chars().any(char::is_alphabetic));
    w.starts_with(['/', '~', '.']) || extension
}

pub(super) fn is_email(word: &str) -> bool {
    let w = word
        .trim_matches(|c: char| matches!(c, '(' | ')' | ',' | ';' | ':' | '"' | '\'' | '<' | '>'))
        .trim_end_matches('.');
    !w.contains("://") && w.split_once('@').is_some_and(|(user, host)| !user.is_empty() && host.contains('.'))
}

/// An IPv4 address (with an optional port or prefix length), or a host inside a network, alone or as a URL's host.
pub(super) fn is_address(word: &str) -> bool {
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

    /// CER-511 H: an item written as free prose: its first plain paragraph is the why, its "Done when:" line the
    /// done-when; decisions, references and research links stay out.
    #[test]
    fn free_prose_gives_its_why_and_done_when() {
        let body = "Owner complaint (2026-11-19): the start page doesn't say that a search runs several checks \
                    (price, look-alikes, mail), and the map is hidden behind six cards.\n\n\
                    Decided:\n- Positioning (D-354..356): small teams first.\n- Layout (D-358): the search answers in the \
                    hero.\n- Research: notes/hero-research/REPORT.md\n\n\
                    Done when: the new hero ships on QA with desktop and mobile screenshots, the finish review passes, \
                    tests/typecheck/lint/build are green, and the designer has had a heads-up (the cards are their ENG-19 \
                    work).\n";
        let a = about("A start page that shows the checks", body);
        assert_eq!(a[..2], ["## Outcome", "A start page that shows the checks"]);
        assert_eq!(a[2], "## Why");
        assert_eq!(
            a[3],
            "Owner complaint (2026-11-19): the start page doesn't say that a search runs several checks (price, \
             look-alikes, mail), and the map is hidden behind six cards."
        );
        assert_eq!(
            a[4..],
            [
                "## Done when",
                "- the new hero ships on QA with desktop and mobile screenshots, the finish review passes, \
                 tests/typecheck/lint/build are green, and the designer has had a heads-up."
            ]
        );
        for gone in ["D-35", "ENG-19", "Decided", "REPORT", "Positioning"] {
            assert!(!a.join("\n").contains(gone), "{gone} in {a:?}");
        }
        assert_eq!(from_template("A start page that shows the checks", body), a[..2], "what cards got before");
    }

    #[test]
    fn decisions_alone_give_only_the_outcome_and_an_acceptance_list_is_the_done_when() {
        let decided = "Decided:\n- Keep the old URL (D-12).\n- Ship behind a flag.\n\nSee https://example.test/x\n";
        assert_eq!(about("Old links keep working", decided), ["## Outcome", "Old links keep working"]);
        let accepted = "## Acceptance\n- Old links redirect\n- [ ] New links resolve\n- <placeholder>\n";
        assert_eq!(
            about("Old links keep working", accepted),
            ["## Outcome", "Old links keep working", "## Done when", "- Old links redirect", "- New links resolve"]
        );
    }

    #[test]
    fn a_long_why_ends_at_a_sentence() {
        let body = format!("{}\n", "This sentence explains a little more of the reason. ".repeat(20));
        let why = &about("t", &body)[3];
        assert!(why.ends_with("reason.") && why.chars().count() <= PROSE_WHY_MAX, "{why}");
    }

    #[test]
    fn long_text_is_cut_at_a_word() {
        let c = clean(&"word ".repeat(400), 50);
        assert!(c.ends_with('…') && c.chars().count() <= 51, "{c}");
    }
}
