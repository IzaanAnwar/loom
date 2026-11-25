//! A card's human section (CER-507): the brief of a grouped piece of work, written for people and management, whose
//! parts are loom items. The sections follow how epics and one-pagers are written (Atlassian's epics, stories and
//! acceptance criteria, INVEST, Given/When/Then, epic design reviews and initiative one-pagers): what it is, the
//! problem, scope in and out, when it is done, its parts, who does what, the target date, risks and dependencies,
//! open questions, setup and links. Each section appears only when loom has something true to say. The item's own
//! sections are mapped by heading and kept whole; only secrets, internal hosts, addresses and emails are masked.

use super::about::{done_when, is_address, is_email, prose_why, sentences, trailing};
use crate::domain::mask::for_export;

/// The whole section's size before it is cut, with a note that the full text is in loom.
pub const MAX_CHARS: usize = 10_000;

/// One part of the piece: a loom item under it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Part {
    pub id: String,
    pub title: String,
    /// "Being built", "Live since Tue 24 Nov".
    pub stage: String,
    pub repo: Option<String>,
    pub body: String,
    pub links: Vec<String>,
}

/// What loom knows about the piece beyond its own text.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts {
    pub id: String,
    pub parts: Vec<Part>,
    /// "Ana (person): accountable", one line per person.
    pub team: Vec<String>,
    pub target: Option<String>,
    pub risks: Vec<String>,
    pub links: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Summary,
    Problem,
    Scope,
    ScopeIn,
    ScopeOut,
    Done,
    Team,
    Risks,
    Questions,
    Setup,
    Links,
    Other,
}

/// A body heading's section, by its name (any case; synonyms).
fn kind(name: &str) -> Kind {
    match name {
        "outcome" | "what" | "what this is" | "summary" | "overview" | "goal" => Kind::Summary,
        "why" | "problem" | "context" | "context and constraints" | "background" | "motivation" | "problem and why" => {
            Kind::Problem
        }
        "scope" => Kind::Scope,
        "in scope" | "goals" => Kind::ScopeIn,
        "out of scope" | "non-goals" | "non goals" | "no-gos" | "no gos" => Kind::ScopeOut,
        "proof" | "done when" | "acceptance" | "acceptance criteria" | "success criteria" | "definition of done" => {
            Kind::Done
        }
        "who" | "owners" | "who does what" | "team" => Kind::Team,
        "risks" | "blockers" | "risks and blockers" | "dependencies" | "risks and dependencies" | "rabbit holes" => {
            Kind::Risks
        }
        "open questions" | "questions" => Kind::Questions,
        "setup" | "install" | "installation" | "how to" | "getting started" | "how to try it" => Kind::Setup,
        "links" | "resources" => Kind::Links,
        _ => Kind::Other,
    }
}

struct Section {
    kind: Kind,
    /// What follows the heading's colon ("# Outcome: <this>").
    inline: String,
    lines: Vec<String>,
}

/// The body's headings (any level, outside code) with the lines under each; text before the first heading is a
/// section of kind Other.
fn sections(body: &str) -> Vec<Section> {
    let mut out = vec![Section { kind: Kind::Other, inline: String::new(), lines: Vec::new() }];
    let mut fenced = false;
    for line in body.lines() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
        }
        let heading = !fenced && line.starts_with('#') && line.trim_start_matches('#').starts_with(' ');
        if !heading {
            if let Some(last) = out.last_mut() {
                last.lines.push(line.to_string());
            }
            continue;
        }
        let text = line.trim_start_matches('#').trim();
        let (name, inline) = text.split_once(':').unwrap_or((text, ""));
        let name = name.split('(').next().unwrap_or(name).trim().to_lowercase();
        out.push(Section { kind: kind(&name), inline: inline.trim().to_string(), lines: Vec::new() });
    }
    out
}

/// One word as a reader outside the network may see it: emails and internal hosts or addresses masked.
fn mask_word(w: &str) -> String {
    match () {
        _ if is_email(w) => format!("an email address{}", trailing(w)),
        _ if is_address(w) => format!("an internal host{}", trailing(w)),
        _ => w.to_string(),
    }
}

/// A line of prose for Jira: emphasis and code marks dropped, words masked, then the export mask.
fn inline(text: &str) -> String {
    let words: Vec<String> = text.replace("**", "").replace('`', "").split_whitespace().map(mask_word).collect();
    for_export(&words.join(" "))
}

/// A code line kept as written, its words masked in place.
fn code_line(line: &str) -> String {
    let masked: String = line
        .split_inclusive(char::is_whitespace)
        .map(|w| {
            let word = w.trim_end();
            format!("{}{}", mask_word(word), &w[word.len()..])
        })
        .collect();
    for_export(&masked)
}

fn placeholder(line: &str) -> bool {
    line.trim_start_matches(['-', '*', ' ']).trim_start_matches("[ ] ").starts_with('<')
}

/// The metadata lines of the item template (`**Repo:** …`): loom's, not the reader's.
fn metadata(line: &str) -> bool {
    let t = line.trim();
    t.starts_with("**") && t.contains(":**")
}

fn list_item(line: &str) -> Option<&str> {
    let t = line.trim_start();
    for p in ["- [ ] ", "- [x] ", "- [X] ", "- ", "* "] {
        if let Some(rest) = t.strip_prefix(p) {
            return Some(rest);
        }
    }
    let digits = t.len() - t.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    (digits > 0).then(|| t[digits..].strip_prefix(". ")).flatten()
}

/// A section's lines as the card's lines: paragraphs joined, list items as `- `, a list item's indented lines added
/// to it, fenced code kept between ``` lines, placeholders and template metadata left out.
fn render(lines: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut para: Vec<String> = Vec::new();
    let mut code = false;
    let flush = |para: &mut Vec<String>, out: &mut Vec<String>| {
        if !para.is_empty() {
            out.push(inline(&para.join(" ")));
            para.clear();
        }
    };
    for raw in lines {
        let t = raw.trim_end();
        if t.trim_start().starts_with("```") {
            flush(&mut para, &mut out);
            out.push("```".into());
            code = !code;
            continue;
        }
        if code {
            out.push(code_line(t));
            continue;
        }
        if t.trim().is_empty() {
            flush(&mut para, &mut out);
        } else if placeholder(t) || metadata(t) || t.trim_start().starts_with("|-") || t.trim_start().starts_with("|--")
        {
            continue;
        } else if let Some(item) = list_item(t) {
            flush(&mut para, &mut out);
            out.push(format!("- {}", inline(item)));
        } else if raw.starts_with([' ', '\t']) && para.is_empty() && out.last().is_some_and(|l| l.starts_with("- ")) {
            let last = out.last_mut().expect("a list item");
            last.push(' ');
            last.push_str(&inline(t));
        } else if t.starts_with('|') || t.starts_with('#') {
            flush(&mut para, &mut out);
            out.push(inline(t.trim_start_matches('#').trim()));
        } else {
            para.push(t.trim().to_string());
        }
    }
    flush(&mut para, &mut out);
    if code {
        out.push("```".into());
    }
    out
}

/// The first sentence of a part's fix (its outcome) or problem (its why), for one line under it.
fn first_sentence(text: &str) -> Option<String> {
    let t = inline(text);
    sentences(&t).into_iter().next().filter(|s| !s.is_empty())
}

fn part_lines(p: &Part) -> Vec<String> {
    let mut head = format!("- {} {} · {}", p.id, inline(&p.title), p.stage);
    if let Some(r) = &p.repo {
        head.push_str(&format!(" · {r}"));
    }
    let mut out = vec![head];
    let secs = sections(&p.body);
    let fix = secs.iter().find(|s| s.kind == Kind::Summary).and_then(|s| {
        let lines: Vec<String> = s.lines.iter().filter(|l| !metadata(l) && !placeholder(l)).cloned().collect();
        let own = lines.join(" ");
        first_sentence(if s.inline.is_empty() || s.inline.starts_with('<') { &own } else { &s.inline })
    });
    let problem = secs.iter().find(|s| s.kind == Kind::Problem).and_then(|s| {
        first_sentence(&s.lines.iter().filter(|l| !placeholder(l)).cloned().collect::<Vec<_>>().join(" "))
    });
    if let Some(p) = problem {
        out.push(format!("  Problem: {p}"));
    }
    if let Some(f) = fix {
        out.push(format!("  Fix: {f}"));
    }
    if !p.links.is_empty() {
        out.push(format!("  {}", p.links.join(" · ")));
    }
    out
}

/// The URLs in a text whose host is public.
pub fn public_urls(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for w in text.split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | '<' | '>' | '[' | ']' | '"' | '`')) {
        let w = w.trim_end_matches(['.', ',', ';', ':']);
        if (w.starts_with("https://") || w.starts_with("http://")) && !is_address(w) && !out.iter().any(|o| o == w) {
            out.push(w.to_string());
        }
    }
    out
}

fn push_section(out: &mut Vec<String>, heading: &str, lines: Vec<String>) {
    if !lines.is_empty() {
        out.push(format!("## {heading}"));
        out.extend(lines);
    }
}

/// The card's human section as lines (`## ` a heading, `- ` a list item, two spaces a further line of the item
/// before it, ``` fenced code, anything else a paragraph).
pub fn brief(title: &str, body: &str, f: &Facts) -> Vec<String> {
    let secs = sections(body);
    let of = |k: Kind| -> Vec<String> { secs.iter().filter(|s| s.kind == k).flat_map(|s| render(&s.lines)).collect() };
    let has = |k: Kind| secs.iter().any(|s| s.kind == k);
    let mut out = Vec::new();

    // The template's prose under its outcome heading is the problem when the body has no section for it.
    let summary = secs.iter().find(|s| s.kind == Kind::Summary);
    let headline = summary.map(|s| s.inline.as_str()).filter(|i| !i.is_empty() && !i.starts_with('<')).unwrap_or(title);
    let (said, mut problem) =
        if has(Kind::Problem) { (of(Kind::Summary), of(Kind::Problem)) } else { (Vec::new(), of(Kind::Summary)) };
    push_section(&mut out, "Summary", std::iter::once(inline(headline)).chain(said).collect());
    if problem.is_empty() && !has(Kind::Problem) {
        problem.extend(prose_why(body));
    }
    push_section(&mut out, "Problem", problem);

    let mut scope = of(Kind::Scope);
    let within = of(Kind::ScopeIn);
    if !within.is_empty() {
        scope.push("In scope:".into());
        scope.extend(within);
    }
    let outside = of(Kind::ScopeOut);
    if !outside.is_empty() {
        scope.push("Out of scope:".into());
        scope.extend(outside);
    }
    push_section(&mut out, "Scope", scope);

    let mut done = of(Kind::Done);
    if done.is_empty() && !has(Kind::Done) {
        done.extend(done_when(body).into_iter().map(|d| format!("- {d}")));
    }
    push_section(&mut out, "Done when", done);

    push_section(&mut out, "Parts", f.parts.iter().flat_map(part_lines).collect());
    let team = if has(Kind::Team) { of(Kind::Team) } else { f.team.iter().map(|t| format!("- {t}")).collect() };
    push_section(&mut out, "Who does what", team);
    push_section(&mut out, "Target date", f.target.iter().cloned().collect());

    let mut risks: Vec<String> = f.risks.iter().map(|r| format!("- {}", inline(r))).collect();
    risks.extend(of(Kind::Risks));
    risks.dedup();
    push_section(&mut out, "Risks and dependencies", risks);
    push_section(&mut out, "Open questions", of(Kind::Questions));
    push_section(&mut out, "Setup", of(Kind::Setup));

    let mut links: Vec<String> = f.links.clone();
    for u in public_urls(body) {
        if !links.contains(&u) {
            links.push(u);
        }
    }
    let mut link_lines: Vec<String> = links.iter().map(|l| format!("- {l}")).collect();
    link_lines.extend(of(Kind::Links).into_iter().filter(|l| !links.iter().any(|u| l.contains(u.as_str()))));
    push_section(&mut out, "Links", link_lines);
    capped(out, &f.id)
}

/// At most `MAX_CHARS`, cut at a line, an open code block closed, with a note where the full text is.
fn capped(lines: Vec<String>, id: &str) -> Vec<String> {
    if lines.iter().map(|l| l.chars().count() + 1).sum::<usize>() <= MAX_CHARS {
        return lines;
    }
    let mut out = Vec::new();
    let mut used = 0;
    let mut code = false;
    for l in lines {
        used += l.chars().count() + 1;
        if used > MAX_CHARS - 200 {
            break;
        }
        code ^= l == "```";
        out.push(l);
    }
    if code {
        out.push("```".into());
    }
    out.push(format!("The full text is in loom: {id}."));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(id: &str, title: &str, body: &str) -> Part {
        Part {
            id: id.into(),
            title: title.into(),
            stage: "Being built".into(),
            repo: Some("app".into()),
            body: body.into(),
            links: vec![format!("https://github.com/acme/app/pull/{}", &id[4..])],
        }
    }

    /// A parent with three parts: every section loom has something true for, in order, the item's own sections
    /// whole and item ids kept.
    #[test]
    fn a_parent_with_three_parts_reads_as_a_brief() {
        let body = "# Outcome: customers see expiring certificates before they lapse\n\n\
                    **Repo:** acme/app\n\n\
                    ## Why\nSupport answered 40 tickets last month about lapsed certificates (see ENG-7). The email \
                    went to ops@example.com only.\n\n\
                    ## Scope\n- In: the alert, the settings page\n- Out: SMS\n\n\
                    ## Proof\n- [ ] Given a certificate 14 days from expiry, when the daily check runs, then the owner \
                    gets one alert\n- [ ] <placeholder>\n\n\
                    ## Risks\n- The mail provider rate-limits bursts\n\n\
                    ## Checkpoints\n1. internal only\n";
        let f = Facts {
            id: "ENG-1".into(),
            parts: vec![
                part(
                    "ENG-2",
                    "Daily expiry check",
                    "# Outcome: the daily check finds certificates near expiry\n\n## Why\nNothing looks today. More text.\n",
                ),
                part("ENG-3", "Alert email", "# Outcome: <placeholder>\n"),
                part("ENG-4", "Settings page", ""),
            ],
            team: vec!["Ana (person): accountable".into(), "Bo (person): ENG-3, ENG-4".into()],
            target: Some("Ready to ship likely Thu 3 Dec, at the latest Mon 7 Dec".into()),
            risks: vec!["sub-item \"Alert email\" (ENG-3) waits on \"Mail provider\" (ENG-9), held by Bo".into()],
            links: vec!["https://github.com/acme/app/pull/2".into()],
        };
        let b = brief("Expiry alerts", body, &f);
        let headings: Vec<&str> = b.iter().filter_map(|l| l.strip_prefix("## ")).collect();
        assert_eq!(
            headings,
            [
                "Summary",
                "Problem",
                "Scope",
                "Done when",
                "Parts",
                "Who does what",
                "Target date",
                "Risks and dependencies",
                "Links"
            ]
        );
        assert_eq!(b[1], "customers see expiring certificates before they lapse");
        assert!(
            !b.iter().any(|l| l.contains("Repo") || l.contains("internal only") || l.contains("placeholder")),
            "{b:#?}"
        );
        assert!(b.iter().any(|l| l.contains("(see ENG-7). The email went to an email address only.")), "{b:#?}");
        assert!(
            b.contains(
                &"- Given a certificate 14 days from expiry, when the daily check runs, then the owner gets one alert"
                    .to_string()
            )
        );
        assert!(b.contains(&"- ENG-2 Daily expiry check · Being built · app".to_string()));
        assert!(
            b.contains(&"  Problem: Nothing looks today.".to_string())
                && b.contains(&"  Fix: the daily check finds certificates near expiry".to_string())
        );
        assert!(b.contains(&"- Bo (person): ENG-3, ENG-4".to_string()));
        assert!(b.contains(&"- The mail provider rate-limits bursts".to_string()));
        assert_eq!(b.iter().filter(|l| l.contains("pull/2")).count(), 2, "once under its part, once in Links: {b:#?}");
    }

    #[test]
    fn a_setup_section_keeps_its_code_block_and_masks_inside_it() {
        let body = "## Setup\nRun it locally:\n```sh\ndocker compose up -d\ncurl http://10.0.0.5:8080/health\n```\nThen open the page.\n";
        let b = brief("Self-hosted install", body, &Facts { id: "ENG-1".into(), ..Default::default() });
        let at = b.iter().position(|l| l == "## Setup").unwrap();
        assert_eq!(
            &b[at + 1..],
            ["Run it locally:", "```", "docker compose up -d", "curl an internal host", "```", "Then open the page."]
        );
    }

    #[test]
    fn a_long_body_is_cut_with_a_note() {
        let body = format!("## Why\n{}", "A sentence that explains why. ".repeat(600));
        let b = brief("t", &body, &Facts { id: "ENG-1".into(), ..Default::default() });
        assert!(b.iter().map(|l| l.chars().count() + 1).sum::<usize>() <= MAX_CHARS);
        assert_eq!(b.last().unwrap(), "The full text is in loom: ENG-1.");
    }

    #[test]
    fn free_prose_still_gives_its_why_and_done_when() {
        let body = "The start page hides the checks a search runs, and visitors leave before they see them.\n\n\
                    Done when: the new start page ships with phone screenshots.\n";
        let b = brief("A start page that shows the checks", body, &Facts::default());
        assert_eq!(&b[..2], ["## Summary", "A start page that shows the checks"]);
        assert_eq!(b[2], "## Problem");
        assert!(b.contains(&"- the new start page ships with phone screenshots.".to_string()), "{b:#?}");
    }
}
