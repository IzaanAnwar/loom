//! What one owner ask shows wherever it appears: the question as a headline with where it comes from on a
//! line of its own, a real "why it matters", the item it is about, what a merge gate's PR holds (title, files,
//! review, checks, a summary and screenshots), the owner's earlier answers on the same item, whether its asker is
//! still there, and the commands that are for agents kept apart from the owner's words. Cheap reads only: no model
//! calls, no network.

use serde::Serialize;

use crate::clock::Ts;
use crate::config::Config;
use crate::domain::model::*;
use crate::error::Result;
use crate::store::{DecisionQuery, Reader};

/// An ask older than this gets a "still needed?" check.
pub const STILL_NEEDED_AFTER_SECS: i64 = 3 * 86_400;
/// An asker with no sign of life this long reads as quiet.
const QUIET_AFTER_SECS: i64 = 86_400;

/// The sentences of a text: cut after `.`, `?` or `!` before a space, and at line ends.
fn sentences(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let chars: Vec<char> = text.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        if c == '\n' {
            out.push(std::mem::take(&mut cur));
            continue;
        }
        cur.push(c);
        let next = chars.get(i + 1).copied();
        if matches!(c, '.' | '?' | '!') && next.is_none_or(char::is_whitespace) {
            out.push(std::mem::take(&mut cur));
        }
    }
    out.push(cur);
    out.into_iter()
        .map(|s| s.trim().trim_start_matches(['-', '*', '#', '>', ' ']).trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

/// A sentence that only says where the ask comes from: "From Nami, CER-607 landing planning, round 1 of 2." or one
/// naming an earlier decision it differs from ("distinct from D-999 ...").
fn is_context(s: &str) -> bool {
    let lower = s.to_lowercase();
    (lower.starts_with("from ") && !s.trim_end().ends_with('?')) || lower.contains("distinct from d-")
}

/// Splits "From Nami, CER-607 (landing): which sections?" into its context and its topic, when it leads with one.
fn split_from(text: &str) -> (Option<String>, String) {
    let t = text.trim();
    if t.to_lowercase().starts_with("from ")
        && let Some((head, rest)) = t.split_once(": ")
        && !rest.trim().is_empty()
    {
        return (Some(head.trim().to_string()), rest.trim().to_string());
    }
    (None, t.to_string())
}

/// Moves a "distinct from D-n …" clause out of a topic into the context.
fn split_distinct(text: &str) -> (String, Option<String>) {
    let lower = text.to_lowercase();
    let Some(at) = lower.find("distinct from d-") else { return (text.to_string(), None) };
    let start = text[..at].rfind(['(', ',', ';', '.']).unwrap_or(at);
    let topic = text[..start].trim().trim_end_matches([',', ';', '(', ' ']).to_string();
    let mut clause = text[start..].trim_start_matches(['(', ',', ';', '.', ' ']).trim().to_string();
    if clause.ends_with(')') && clause.matches(')').count() > clause.matches('(').count() {
        clause.pop();
    }
    (topic, Some(clause))
}

fn clip(s: &str, n: usize) -> String {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    match s.char_indices().nth(n) {
        Some((i, _)) => format!("{}…", s[..i].trim_end()),
        None => s,
    }
}

/// The ask as a headline (its topic and the sentence that asks, ending in "?") and where it comes from as a
/// context line ("From Nami, CER-607 landing planning, round 1 of 2 · distinct from D-999 …"), from the decision's
/// `what` and `ask`. A pop-up's `what` is "<header>: <the question, clipped>".
pub fn headline(what: &str, ask: &str) -> (String, Option<String>) {
    let mut context: Vec<String> = Vec::new();
    // The topic: a pop-up's header, or a `decide ask` what without its "From X, CER-n:" lead.
    let topic = match super::question::pop_up_header(what, ask) {
        Some(h) => h,
        None if ask.starts_with(what.trim_end_matches('…').trim_end()) => String::new(),
        None => what.to_string(),
    };
    let (lead, topic) = split_from(&topic);
    context.extend(lead);
    let (mut topic, distinct) = split_distinct(&topic);
    // A topic that only says where the ask comes from ("From Nami, CER-607 landing planning") is context too.
    if topic.to_lowercase().starts_with("from ") {
        context.push(std::mem::take(&mut topic));
    }
    let mut parts = sentences(ask);
    let mut asking = Vec::new();
    for s in parts.drain(..) {
        if is_context(&s) {
            let (lead, rest) = split_from(&s);
            match lead {
                Some(l) => {
                    context.push(l);
                    asking.push(rest);
                }
                None => context.push(s.trim_end_matches('.').to_string()),
            }
        } else if !s.starts_with(['|', '`']) {
            asking.push(s);
        }
    }
    context.extend(distinct);
    let topic = topic.trim().trim_end_matches(':').to_string();
    // The sentence that asks; with none, the topic alone names it ("Plan for CER-28: 3 items"), else the first line.
    // The first question is the one the ask leads with; later ones are follow-ups.
    let question = match asking.iter().find(|s| s.ends_with('?')) {
        Some(q) => q.clone(),
        None if !topic.is_empty() => String::new(),
        None => asking.first().cloned().unwrap_or_else(|| ask.trim().to_string()),
    };
    let head = if topic.is_empty() || question.to_lowercase().starts_with(&topic.to_lowercase()) {
        question
    } else if topic.ends_with('?') || question.is_empty() {
        topic
    } else if topic.chars().count() + question.chars().count() <= 200 {
        format!("{topic}: {question}")
    } else {
        question
    };
    let mut seen = Vec::new();
    for c in context {
        let c = c.trim().trim_end_matches(['.', ',']).to_string();
        if !c.is_empty() && !seen.contains(&c) {
            seen.push(c);
        }
    }
    (clip(&head, 220), (!seen.is_empty()).then(|| clip(&seen.join(" · "), 240)))
}

/// An ask as a list names it: what it is about, without its "From X, CER-n (…):" lead, as a short name.
pub fn short_name(what: &str) -> String {
    let (_, topic) = split_from(what);
    let first = sentences(&topic).into_iter().next().unwrap_or(topic);
    let name = super::epic_rows::short_name(first.trim_end_matches('.'));
    let mut chars = name.chars();
    chars.next().map(|c| c.to_uppercase().collect::<String>() + chars.as_str()).unwrap_or_default()
}

/// A "why it matters" loom wrote, not the asker: the pop-up's old "Nami's next step (on CER-n)", its "CER-n “…”
/// waits on this answer", or none. The card says it afresh from the item (where it stands now), as no chip.
pub fn placeholder_why(why: &str) -> bool {
    let w = why.trim().trim_end_matches('.').to_lowercase();
    w.is_empty()
        || w == "next step"
        || w.ends_with("'s next step")
        || w.contains("'s next step on ")
        || w.ends_with("waits on this answer")
}

/// Why an ask matters when its asker gave nothing real: what waits on it, from the item it is about.
pub fn why_from_item(work: Option<&WorkRef>, pop_up: bool) -> String {
    match work {
        Some(w) => format!("{} \u{201c}{}\u{201d} ({}) waits on your answer", w.id, w.title, w.stage.words()),
        None if pop_up => "The asking session's turn waits on your answer".to_string(),
        None => "The asking session waits on your answer".to_string(),
    }
}

/// The item ids (`CER-12`) a text names, each once, in order.
fn item_ids(prefix: &str, text: &str) -> Vec<String> {
    let want = format!("{}-", prefix.to_uppercase());
    let mut out: Vec<String> = Vec::new();
    for w in text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-')) {
        let up = w.to_uppercase();
        let Some(n) = up.strip_prefix(&want) else { continue };
        if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) && !out.contains(&up) {
            out.push(up);
        }
    }
    out
}

/// The first item id in `text` (`CER-12`) that exists: what an ask with no item is shown about (display only).
pub fn linked_item(r: &dyn Reader, prefix: &str, text: &str) -> Result<Option<String>> {
    for id in item_ids(prefix, text) {
        if let Some(work) = r.work(&id)? {
            return Ok(Some(work.id));
        }
    }
    Ok(None)
}

/// The item an ask with none bound is recorded on, only when its words name exactly one item and it
/// exists; a text naming two ("unlike CER-3, CER-4 …") is not guessed at.
pub fn sole_item(r: &dyn Reader, prefix: &str, text: &str) -> Result<Option<String>> {
    match item_ids(prefix, text).as_slice() {
        [one] => Ok(r.work(one)?.map(|w| w.id)),
        _ => Ok(None),
    }
}

/// The loom commands in an owner text (`` `loom decide wait D-882` ``): they are for agents, shown apart.
pub fn agent_commands(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find('`') {
        let after = &rest[start + 1..];
        let Some(end) = after.find('`') else { break };
        let code = after[..end].trim();
        if code.starts_with("loom ") && !out.iter().any(|c| c == code) {
            out.push(code.to_string());
        }
        rest = &after[end + 1..];
    }
    out
}

/// An owner text with its loom commands taken out (they show in the "For agents" fold): "wait with `loom decide
/// wait D-1`" reads "wait (a step for agents, below)".
pub fn without_commands(text: &str) -> String {
    let mut out = text.to_string();
    for c in agent_commands(text) {
        // "(`loom …`)" goes away whole; a command inside a sentence leaves a pointer to the fold.
        out = out.replace(&format!(" (`{c}`)"), "").replace(&format!("(`{c}`)"), "");
        out = out.replace(&format!("`{c}`"), "(a step for agents, below)");
    }
    out
}

/// An ask's body without the "From X, CER-n …." sentence it opens with: the card shows that once, as its origin.
pub fn without_origin(ask: &str) -> String {
    let t = ask.trim_start();
    if t.to_lowercase().starts_with("from ")
        && let Some(i) = t.find(". ")
        && !t[..i].contains('?')
        && !t[i + 2..].trim().is_empty()
    {
        return t[i + 2..].trim_start().to_string();
    }
    ask.to_string()
}

/// What each of a task's stock answers does, when its asker gave no words for them.
pub fn task_does(option: &str, verify: Option<&str>) -> String {
    let check = verify.map(|v| format!("; the agent checks it (`{v}`)")).unwrap_or_else(|| "; the agent checks it".into());
    match option.to_lowercase().as_str() {
        "sent" => format!("You sent it{check}"),
        "done" => format!("You did it{check}"),
        "not now" => "It waits; the asker is told you will do it later".to_string(),
        _ => String::new(),
    }
}

/// What an owner-facing text should not carry: loom commands and loom's own words. One line per finding; empty
/// when it reads plainly. `decide ask` refuses a what or why with any.
pub fn lint(text: &str) -> Vec<String> {
    let mut out: Vec<String> = agent_commands(text).into_iter().map(|c| format!("a command for agents (`{c}`)")).collect();
    let words: Vec<String> = text
        .to_lowercase()
        .split(|c: char| !(c.is_alphanumeric() || c == '-'))
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect();
    let has = |phrase: &[&str]| words.windows(phrase.len()).any(|w| w.iter().zip(phrase).all(|(a, b)| a == b));
    // Whole words only ("promoted items" or "the council's checks" are plain words), and a loom command
    // only as one (`loom work show`, not "the loom workflow").
    for jargon in [&["promote", "it"][..], &["proof", "matrix"][..]] {
        let said = jargon.join(" ");
        if has(jargon) && !out.iter().any(|o| o.contains(&said)) {
            out.push(format!("loom's own words (\"{said}\")"));
        }
    }
    for w in words.windows(3).filter(|w| w[0] == "loom") {
        let real = LOOM_SUBCOMMANDS.iter().any(|(cmd, subs)| *cmd == w[1] && subs.contains(&w[2].as_str()));
        let said = w.join(" ");
        if real && !out.iter().any(|o| o.contains(&said)) {
            out.push(format!("a command for agents (\"{said}\")"));
        }
    }
    out
}

/// The loom commands an owner text names in plain words: (command, its subcommands).
pub const LOOM_SUBCOMMANDS: &[(&str, &[&str])] = &[
    (
        "work",
        &[
            "new", "find", "why", "show", "list", "edit", "snooze", "link-shared", "block", "unblock", "order", "cancel",
            "move", "link", "unlink", "link-issue", "unlink-issue", "plan", "jira", "after", "handoff", "decompose",
        ],
    ),
    (
        "decide",
        &[
            "ask", "check", "present", "reword", "wait", "answer", "scope", "suggest", "supersede", "conflicts", "ready",
            "done", "drop", "list", "show",
        ],
    ),
];

/// An earlier answer the owner gave on the same item, or to a decision this ask names.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Earlier {
    pub id: String,
    pub what: String,
    pub answer: String,
    pub at: Option<Ts>,
}

/// The owner's earlier answers that bear on `d`: on its item, or to a D-n its words name, newest first (at most 3).
pub fn earlier(r: &dyn Reader, d: &Decision) -> Result<Vec<Earlier>> {
    let mut found: Vec<Decision> = Vec::new();
    let named: Vec<String> = format!("{} {}", d.what, d.ask)
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
        .filter(|w| w.strip_prefix("D-").is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit())))
        .map(str::to_string)
        .collect();
    for id in named.iter().filter(|x| **x != d.id) {
        if let Some(x) = r.decision(id)? {
            found.push(x);
        }
    }
    if let Some(w) = &d.work_id {
        let q = DecisionQuery {
            work_id: Some(w.clone()),
            states: vec![DecisionState::Answered, DecisionState::Done],
            ..Default::default()
        };
        found.extend(r.decisions(&q)?);
    }
    let mut out: Vec<Earlier> = Vec::new();
    for x in found {
        let owners = x
            .answer_from
            .as_ref()
            .is_some_and(|f| matches!(f.via, AnswerVia::Board | AnswerVia::Terminal | AnswerVia::Prompt));
        let Some(answer) = x.answer.clone().filter(|_| owners && x.id != d.id) else { continue };
        if out.iter().any(|e| e.id == x.id) {
            continue;
        }
        out.push(Earlier { id: x.id.clone(), what: headline(&x.what, &x.ask).0, answer: clip(&answer, 200), at: x.answered_at });
    }
    out.sort_by(|a, b| b.at.cmp(&a.at).then(b.id.cmp(&a.id)));
    out.truncate(3);
    Ok(out)
}

/// "30 Nov" for a timestamp.
fn day_month(t: Ts) -> String {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let s = t.to_string();
    let month: usize = s.get(5..7).and_then(|m| m.parse().ok()).unwrap_or(1);
    let day: u32 = s.get(8..10).and_then(|d| d.parse().ok()).unwrap_or(1);
    format!("{day} {}", MONTHS[month.clamp(1, 12) - 1])
}

/// Whether the ask is still live: its asker ended or went quiet, and where the answer goes then. None while the
/// asker is there, or when nobody asked (a gate the sync opened).
pub fn liveness(r: &dyn Reader, now: Ts, d: &Decision) -> Result<Option<String>> {
    let Some(s) = d.asked_by_session.as_deref().map(|s| r.session(s)).transpose()?.flatten() else { return Ok(None) };
    let reaches = match &d.work_id {
        Some(w) => format!("the answer still reaches {w}"),
        None => "the answer waits for its next session".to_string(),
    };
    if let Some(ended) = s.ended_at {
        return Ok(Some(format!("Its asker ended {}; {reaches}", day_month(ended))));
    }
    let quiet = now.secs_since(s.last_seen_at);
    if quiet >= QUIET_AFTER_SECS {
        let days = quiet / 86_400;
        let span = if days == 1 { "a day".to_string() } else { format!("{days} days") };
        return Ok(Some(format!("Its asker has been quiet {span}; {reaches}")));
    }
    Ok(None)
}

/// What a merge gate's PR gives the owner to judge.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct GateFacts {
    pub pr_url: String,
    /// "app#1048".
    pub pr_label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pr_title: Option<String>,
    /// Why the gate is there, in plain words: "it changes schema files", "it changes the UI".
    pub reason: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub files_changed: Option<u32>,
    /// The changed files that put the PR behind this gate (a domain gate's paths).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub matched: Vec<String>,
    /// The independent review on the PR's head: passed or not, in words.
    pub review: String,
    pub review_ok: bool,
    pub rounds: u32,
    /// The PR's checks on its head: "green", "red", "running", "none".
    pub ci: String,
    /// Up to three lines from the PR body: what it does.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub summary: Vec<String>,
    /// Screenshot paths or links from the item's evidence (UI gates).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub screenshots: Vec<String>,
    /// A UI gate: the screenshots are what to judge.
    pub ui: bool,
    /// A domain gate's domain ("schema", "billing").
    #[serde(skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
}

/// A gate's headline: what the owner approves, on which PR.
pub fn gate_headline(g: &GateFacts) -> String {
    let pr = match &g.pr_title {
        Some(t) => format!("{}: {t}", g.pr_label),
        None => g.pr_label.clone(),
    };
    match (&g.domain, g.ui) {
        (Some(d), _) => format!("Approve the {d} change in {pr}?"),
        (None, true) => format!("Approve the screenshots of {pr}?"),
        (None, false) => format!("Approve merging {pr}?"),
    }
}

/// What each answer to a gate does, in plain words (D-1023).
pub const GATE_APPROVE: &str = "Merges the PR once its checks pass; then it goes to QA";
pub const GATE_HOLD: &str = "Stays unmerged; the builder is told and waits for your note";
/// Hold when no live session holds the PR: nobody is told, and the card says so rather than promise it.
pub const GATE_HOLD_NOBODY: &str = "Stays unmerged; no session holds its PR now, so nobody is told until one picks it up";

fn is_image(s: &str) -> bool {
    let l = s.to_lowercase();
    [".png", ".jpg", ".jpeg", ".gif", ".webp", ".avif"].iter().any(|e| l.ends_with(e))
}

/// Image paths and links named in a text: words ending in an image extension, as written.
pub fn images_in(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for w in text.split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | '<' | '>' | '`' | '"' | '\'' | ',')) {
        let w = w.trim_end_matches(['.', ';', ':']);
        if is_image(w) && (w.starts_with('/') || w.starts_with("~/") || w.starts_with("http")) && !out.iter().any(|o| o == w) {
            out.push(w.to_string());
        }
    }
    out
}

/// Up to three plain lines from a PR body: prose and bullets, not headings, link lines, comments or sign-offs.
pub fn summary_of(body: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut in_comment = false;
    for line in body.lines() {
        let l = line.trim();
        if l.starts_with("<!--") {
            in_comment = !l.contains("-->");
            continue;
        }
        if in_comment {
            in_comment = !l.contains("-->");
            continue;
        }
        let lower = l.to_lowercase();
        let skip = l.is_empty()
            || l.starts_with('#')
            || l.starts_with('|')
            || l.starts_with("```")
            || lower.starts_with("work:")
            || lower.starts_with("closes ")
            || lower.starts_with("fixes ")
            || lower.starts_with("co-authored-by")
            || lower.contains("generated with");
        if skip {
            continue;
        }
        let plain = l.trim_start_matches(['-', '*', '+', ' ']).replace("**", "").trim().to_string();
        if !plain.is_empty() {
            out.push(clip(&plain, 200));
        }
        if out.len() == 3 {
            break;
        }
    }
    out
}

/// The facts a merge gate's card shows; None for anything but a merge gate naming its PR.
pub fn gate_facts(r: &dyn Reader, cfg: &Config, d: &Decision) -> Result<Option<GateFacts>> {
    if d.gate_for != Some(GateFor::Merge) {
        return Ok(None);
    }
    let Some(url) = super::gate::pr_of(&d.unblocks).map(str::to_string) else { return Ok(None) };
    let pr = r.pr(&url)?;
    let label = match &pr {
        Some(p) => super::proof::label(cfg, p),
        // ".../acme/acme-app/pull/9401" reads "acme-app#9401" until the PR row syncs.
        None => match url.split_once("/pull/") {
            Some((repo, n)) => format!("{}#{n}", repo.rsplit('/').next().unwrap_or(repo)),
            None => url.clone(),
        },
    };
    // "Merge gate: app#1 changes schema paths" / "needs screenshot approval (ui)" / "is high risk".
    let tail = d.what.split_once(&format!("{} ", label.split('#').next().unwrap_or(""))).map(|x| x.1).unwrap_or(&d.what);
    let tail = tail.split_once(' ').map(|x| x.1).unwrap_or(tail).to_string();
    let domain = d.what.split_once(" changes ").and_then(|(_, rest)| rest.strip_suffix(" paths")).map(str::to_string);
    let ui = d.what.contains("screenshot approval");
    let reason = match (&domain, ui) {
        (Some(dm), _) => format!("It changes {dm} files, which you approve before they merge"),
        (None, true) => "It changes what people see, so you approve its screenshots before it merges".to_string(),
        (None, false) if d.what.ends_with(" risk") => format!("It is {}, so you approve it before it merges", tail),
        _ => d.what.clone(),
    };
    let mut f = GateFacts { pr_url: url.clone(), pr_label: label, reason, ui, domain: domain.clone(), ..Default::default() };
    if let Some(p) = &pr {
        f.pr_title = p.title.clone();
        f.files_changed = p.detail.changed_files.or((!p.detail.files.is_empty()).then_some(p.detail.files.len() as u32));
        if let Some(dm) = &domain {
            // The paths the gate opened with, as the moot check reads them; today's loom.toml
            // only for a gate from before they were kept.
            let pats = match super::gate::opened_paths(r, &d.id)? {
                Some(p) => p,
                None => cfg.domain.get(dm).map(|x| x.paths.clone()).unwrap_or_default(),
            };
            f.matched = p
                .detail
                .files
                .iter()
                .filter(|file| pats.iter().any(|pat| crate::gh::gate::glob_match(pat, file)))
                .take(8)
                .cloned()
                .collect();
        }
        f.rounds = p.review_rounds;
        f.ci = match p.ci {
            CiState::Success => "green".into(),
            CiState::Failure => "red".into(),
            CiState::Pending => "running".into(),
            CiState::None => "none".into(),
        };
        let evidence = match d.work_id.as_deref().or(p.work_id.as_deref()) {
            Some(w) => r.evidence(w)?,
            None => Vec::new(),
        };
        let (ok, why, _) = super::council::review_on(r, cfg, &evidence, p, p.head_sha.as_deref())?;
        f.review_ok = ok;
        f.review = if ok {
            match p.head_sha.as_deref() {
                Some(h) => format!("Passed on its head ({})", super::gate::short(h)),
                None => "Passed".to_string(),
            }
        } else {
            format!("Not passed on its head yet: {why}")
        };
    } else {
        f.review = "Not synced from GitHub yet".to_string();
        f.ci = "none".into();
    }
    // The PR body and the item's screenshots are read whether or not the PR row has synced.
    if let Some(w) = d.work_id.as_deref().or(pr.as_ref().and_then(|p| p.work_id.as_deref())) {
        let body = r.thread(w)?.into_iter().find(|t| t.kind == ThreadKind::PrBody && t.parent == url);
        if let Some(b) = body {
            f.summary = summary_of(&b.body_md);
        }
        if ui {
            for e in r.evidence(w)?.iter().filter(|e| e.kind == EvidenceKind::Screenshot && e.ok) {
                let text = format!("{} {}", e.reference.clone().unwrap_or_default(), e.body_md);
                for img in images_in(&text) {
                    // A `~/` path is the reader's home; the board loads absolute paths only.
                    let img = match img.strip_prefix("~/") {
                        Some(_) => crate::doc::join(std::path::Path::new("/"), &img).to_string_lossy().into_owned(),
                        None => img,
                    };
                    if !f.screenshots.contains(&img) {
                        f.screenshots.push(img);
                    }
                }
            }
            f.screenshots.truncate(6);
        }
    }
    Ok(Some(f))
}

/// Who passed (or dropped) a merge gate that is not the owner's own answer, so it still waits on the owner:
/// "agent:main in s1, context owner rule R-1". None for an open gate or one the owner answered.
pub fn passed_by(r: &dyn Reader, d: &Decision) -> Result<Option<String>> {
    if d.gate_for != Some(GateFor::Merge) || d.state == DecisionState::Open || super::gate::answered_by_owner(d) {
        return Ok(None);
    }
    if d.state == DecisionState::Dropped {
        // Dropped by loom only because its PR closed: reopened, it is simply open again.
        if super::gate::dropped_for_closed_pr(r, &d.id)? {
            return Ok(None);
        }
        let q = crate::store::EventQuery {
            decision_id: Some(d.id.clone()),
            kinds: vec![crate::domain::event::ty::DECISION_DROPPED.into()],
            newest_first: true,
            limit: Some(1),
            ..Default::default()
        };
        return Ok(r.events(&q)?.first().map(|e| format!("dropped by {}", e.actor_id)));
    }
    Ok(d.answer_from.as_ref().map(super::decide::describe).or(d.answered_by.clone()).map(|b| format!("passed by {b}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_ask_is_named_by_what_it_is_about() {
        for (what, name) in [
            ("From Aki, ENG-298 (Jira OPS-181): run the prod restore drill. The runbook draft is below; everything is in place.", "Run the prod restore drill"),
            ("Cloud credit balance and expiry, from Kai's cost review", "Cloud credit balance and expiry, from Kai's cost review"),
            ("Remove our leftover lock on the preprod state; from Nami, ENG-895 (cookie fix)", "Remove our leftover lock on the preprod state"),
            ("Is the new page right?", "Is the new page right?"),
        ] {
            assert_eq!(short_name(what), name);
        }
    }

    /// D-1014's words: the headline is its header and the sentence that asks; "From Nami, CER-607 …" is context.
    #[test]
    fn a_headline_is_the_question_and_its_origin_goes_to_the_context_line() {
        let ask = "From Nami, CER-607 landing planning, round 1 of 2. All sections are back on localhost:3001. Before \
                   any redesign starts, I need to know exactly what makes the sections below the hero feel generic to \
                   you. Which of these bother you?";
        let what = format!("Generic why: {}", clip(ask, 160));
        let (head, context) = headline(&what, ask);
        assert_eq!(head, "Generic why: Which of these bother you?");
        assert_eq!(context.as_deref(), Some("From Nami, CER-607 landing planning, round 1 of 2"));
    }

    #[test]
    fn a_decide_ask_loses_its_from_lead_and_distinct_clause() {
        let (head, context) = headline(
            "From Mori, CER-645 (board trust audit): which merge gates only you pass, distinct from D-999 (copy)",
            "Which merge gates must you pass yourself?",
        );
        assert_eq!(head, "which merge gates only you pass: Which merge gates must you pass yourself?");
        let c = context.unwrap();
        assert!(c.starts_with("From Mori, CER-645 (board trust audit)"), "{c}");
        assert!(c.contains("distinct from D-999"), "{c}");
        let (head, context) = headline("Approve the reminder email copy", "Approve it, or say what to change");
        assert_eq!(head, "Approve the reminder email copy");
        assert!(context.is_none());
        let (head, _) = headline("Plan for CER-28: 3 items", "| Key | Title |\n|---|---|\n| a | b |");
        assert_eq!(head, "Plan for CER-28: 3 items");
        let (_, context) = headline("From Sora, CER-6 navbar, distinct from D-2 (which layout ships first)", "Which one?");
        assert!(context.unwrap().ends_with("distinct from D-2 (which layout ships first)"));
    }

    /// The first question leads; a later one is a follow-up.
    #[test]
    fn the_headline_is_the_first_question() {
        let (head, _) = headline("", "Ship the CSV export first? If yes, which columns? Reply here.");
        assert_eq!(head, "Ship the CSV export first?");
    }

    #[test]
    fn a_placeholder_why_is_found_and_replaced_by_the_item() {
        assert!(placeholder_why("Nami's next step"));
        assert!(placeholder_why("Nami's next step on CER-607."));
        assert!(!placeholder_why("CER-644 merge (https://github.com/o/r/pull/1)"));
        assert!(placeholder_why("CER-607 \u{201c}Landing plan\u{201d} waits on this answer"));
        assert!(placeholder_why("Nami's turn waits on this answer"));
        let w = WorkRef { id: "CER-607".into(), title: "Landing plan".into(), state: WorkState::InProgress, stage: Stage::Building };
        assert_eq!(why_from_item(Some(&w), true), "CER-607 \u{201c}Landing plan\u{201d} (building) waits on your answer");
    }

    #[test]
    fn the_origin_sentence_is_shown_once() {
        assert_eq!(without_origin("From Nami, CER-1 plan, round 1. All back. Which?"), "All back. Which?");
        assert_eq!(without_origin("Which one?"), "Which one?");
        assert_eq!(without_origin("From Nami: is it ok? Yes."), "From Nami: is it ok? Yes.");
    }

    #[test]
    fn commands_for_agents_are_found_and_taken_out_of_owner_text() {
        let t = "Approve it; agents then run `loom decide wait D-882` and `ls -la`.";
        assert_eq!(agent_commands(t), vec!["loom decide wait D-882"]);
        assert_eq!(without_commands(t), "Approve it; agents then run (a step for agents, below) and `ls -la`.");
        assert_eq!(without_commands("creating the 3 children (`loom work decompose CER-1`)"), "creating the 3 children");
        assert!(lint("CER-507 is waiting for you to promote it")[0].contains("promote it"));
        assert!(lint("The landing page ships tomorrow").is_empty());
        assert!(lint("then run loom work show CER-1 to see it")[0].contains("loom work show"));
        assert!(lint("Loom decide wait D-4 after this").len() == 1);
    }

    /// Whole words and real subcommands only; an ask about the council itself is plain.
    #[test]
    fn plain_words_that_contain_jargon_pass() {
        for ok in [
            "Should the council also check the release notes?",
            "The loom workflow for promoted items changes",
            "Our loom workshop decides nothing (proof matrices aside)",
            "loom work is slow this week",
            "Unpromote it? No: keep the proof-matrix page",
        ] {
            assert!(lint(ok).is_empty(), "{ok}: {:?}", lint(ok));
        }
    }

    #[test]
    fn only_one_named_item_is_recorded() {
        assert_eq!(item_ids("CER", "About cer-12, see CER-12 and CER-9x"), vec!["CER-12"]);
        assert_eq!(item_ids("CER", "unlike CER-3, CER-4 needs it"), vec!["CER-3", "CER-4"]);
    }

    #[test]
    fn a_pr_body_gives_three_plain_lines() {
        let body = "Work: CER-1\n\n## Summary\n<!-- hidden -->\n- Adds the **cart** table\n- Moves prices\n\nThird \
                    line here.\nFourth.\n\n🤖 Generated with tools";
        assert_eq!(summary_of(body), vec!["Adds the cart table", "Moves prices", "Third line here."]);
        assert_eq!(images_in("see /tmp/a.png and https://x.io/b.jpg, not c.png"), vec!["/tmp/a.png", "https://x.io/b.jpg"]);
    }
}
