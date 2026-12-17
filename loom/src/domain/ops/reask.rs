//! One question per need (CER-306): a new ask for the owner that matches an open decision, or one answered within
//! `cockpit.recent_window`, is not asked again. Only the same question (its words and options) or the same item
//! with the same options takes the earlier answer; any other match is refused, naming the decision and how to
//! read, wait on or reword it. The checks are word counts, no model calls.

use std::collections::BTreeSet;

use crate::domain::event::ty;
use crate::domain::model::*;
use crate::error::Result;
use crate::store::{DecisionQuery, EventQuery, Reader};

use super::{Ctx, settings};

pub const SIMILAR_KEY: &str = "cockpit.similar_pct";
pub const RECENT_KEY: &str = "cockpit.recent_window";
const DISTINCT_KEY: &str = "cockpit.distinct_words";
/// Asks sharing at least this many words are about one thing even when only one of them names its item, PR,
/// version or environment (a reworded copy often drops the id the first one gave).
const STRONG: usize = 8;
/// What naming the same item, or the other ask's session, adds to a likeness.
const SAME_PLACE: u64 = 20;

const STOP: &[&str] = &[
    "the", "and", "for", "this", "that", "with", "from", "are", "was", "will", "you", "your", "not", "does", "can",
    "its", "our", "all", "any", "has", "have", "but", "now", "who", "how", "what", "when", "which", "then", "than",
    "should", "would", "could", "them", "they", "their", "there", "here", "into", "onto", "about", "also", "just",
    "only", "some", "each", "been", "being", "were", "is", "be", "it", "of", "to", "in", "on", "at", "by", "or", "as",
    "an", "if", "so", "do", "we", "us", "me", "my", "am", "yes", "no",
];

/// The same word in its plural or past form: "entries" and "entry", "logged" and "log" stay apart (cheap, not a
/// real stemmer).
fn stem(w: &str) -> String {
    for (suffix, with) in [("ies", "y"), ("ing", ""), ("ed", ""), ("es", ""), ("s", "")] {
        if w.len() > suffix.len() + 3
            && let Some(base) = w.strip_suffix(suffix)
        {
            return format!("{base}{with}");
        }
    }
    w.to_string()
}

/// The words of an ask that carry meaning: ids, amounts and hosts kept whole, short and common words dropped.
pub fn words(t: &str) -> BTreeSet<String> {
    t.to_lowercase()
        .split(|c: char| !(c.is_alphanumeric() || matches!(c, '$' | '.' | '#')))
        .map(|w| w.trim_matches('.'))
        .filter(|w| w.chars().count() > 1 && !STOP.contains(w))
        .map(stem)
        .collect()
}

/// What tells two asks apart, by kind: item ids (a `CER-1/2/3` list is three), PRs (`app#526`), versions
/// (`v1.2.3`), environment words (`cockpit.distinct_words`, as whole words: `team-dev` is no environment), and plain
/// numbers and amounts (`$5`).
fn identity(prefix: &str, distinct: &[String], t: &str, work: Option<&str>) -> [BTreeSet<String>; 5] {
    let mut out: [BTreeSet<String>; 5] = Default::default();
    let item = format!("{}-", prefix.to_lowercase());
    let lower = t.to_lowercase();
    for raw in lower.split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | ',' | '?' | ':' | ';' | '!' | '"')) {
        let w = raw.trim_matches(|c: char| c == '.' || c == '\'' || c == '`');
        if let Some(list) = w.strip_prefix(&item) {
            out[0].extend(
                list.split('/')
                    .filter(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
                    .map(|n| format!("{item}{n}")),
            );
        } else if w
            .split_once('#')
            .is_some_and(|(r, n)| !r.is_empty() && !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
        {
            out[1].insert(w.to_string());
        } else if w
            .strip_prefix('v')
            .is_some_and(|v| v.contains('.') && v.chars().all(|c| c.is_ascii_digit() || c == '.'))
        {
            out[2].insert(w.to_string());
        }
    }
    for w in lower.split(|c: char| !(c.is_alphanumeric() || c == '-' || c == '.')) {
        let w = w.trim_matches('.');
        if distinct.iter().any(|d| d == w) {
            out[3].insert(w.to_string());
        }
    }
    for w in lower.split(|c: char| !(c.is_alphanumeric() || matches!(c, '.' | '-' | '#' | '$'))) {
        let w = w.trim_matches('.');
        let n = w.strip_prefix('$').unwrap_or(w);
        if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit() || c == '.') && n.chars().any(|c| c.is_ascii_digit()) {
            out[4].insert(w.to_string());
        }
    }
    out[0].extend(work.map(str::to_lowercase));
    out
}

/// Option labels as compared: lower case, words only, "(Recommended)" dropped, sorted.
pub fn labels(options: &[String]) -> Vec<String> {
    let mut l: Vec<String> = options
        .iter()
        .map(|o| {
            o.to_lowercase()
                .split(|c: char| !c.is_alphanumeric())
                .filter(|w| !w.is_empty() && *w != "recommended")
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect();
    l.sort();
    l
}

/// One side of a comparison: the ask's words, its options, the item its session is on, and its asker's handle.
#[derive(Clone, Copy, Debug)]
pub struct Side<'a> {
    /// Everything the ask says: where its ids, PRs and names are read.
    pub text: &'a str,
    /// The question alone: what its words are counted from.
    pub question: &'a str,
    pub options: &'a [String],
    pub work: Option<&'a str>,
    pub handle: Option<&'a str>,
}

fn names_word(text: &str, word: &str) -> bool {
    text.split(|c: char| !(c.is_alphanumeric() || c == '-')).any(|w| w.eq_ignore_ascii_case(word))
}

/// Whether `text` names decision `id`, alone or in a list (`D-220/221/222`).
pub fn names_decision(text: &str, id: &str) -> bool {
    let Some(num) = id.strip_prefix("D-") else { return false };
    text.split(|c: char| !(c.is_alphanumeric() || c == '-' || c == '/')).any(|w| {
        let mut parts = w.split('/');
        match parts.next().and_then(|first| first.strip_prefix("D-")) {
            Some(first) => first == num || parts.any(|p| p.strip_prefix("D-").unwrap_or(p) == num),
            None => false,
        }
    })
}

/// How alike two asks are: the mean of their shared words over all words and over the shorter one's words, plus
/// `SAME_PLACE` when they name the same item (twice when one session asks both) or `a` names `b`'s asker, plus a
/// fifth of how alike their options are.
/// Two asks naming different items, PRs, versions or environments are two questions (0); so are two short ones where
/// only one names any (`Approve the merge?`, `Approve merge of CER-14?`), and two that differ in a number.
pub fn likeness(prefix: &str, distinct: &[String], a: Side, b: Side) -> u64 {
    let (wa, wb) = (words(a.question), words(b.question));
    let shared = wa.intersection(&wb).count();
    let (ia, ib) = (identity(prefix, distinct, a.text, a.work), identity(prefix, distinct, b.text, b.work));
    for (k, (x, y)) in ia.iter().zip(&ib).enumerate() {
        let differ = match (x.is_empty(), y.is_empty()) {
            (false, false) => x != y && (k != 4 || shared < STRONG),
            (true, true) => false,
            _ => k != 4 && shared < STRONG,
        };
        if differ {
            return 0;
        }
    }
    let all = wa.union(&wb).count().max(1) as f64;
    let shorter = wa.len().min(wb.len()).max(1) as f64;
    let shared = shared as f64;
    let mut score = (100.0 * shared / all + 100.0 * shared / shorter) / 2.0;
    if !ia[0].is_disjoint(&ib[0]) {
        score += SAME_PLACE as f64;
        // A session asking again on its own item: the likeliest copy (D-253 re-asked D-250 the owner had answered).
        if a.handle.is_some() && a.handle == b.handle {
            score += SAME_PLACE as f64;
        }
    }
    if let (Some(h), mine) = (b.handle, a.handle)
        && mine.is_none_or(|m| !m.eq_ignore_ascii_case(h))
        && names_word(a.text, h)
    {
        score += SAME_PLACE as f64;
    }
    let label_words = |o: &[String]| -> BTreeSet<String> {
        o.iter().flat_map(|l| words(&l.to_lowercase().replace("recommended", ""))).collect()
    };
    let (la, lb) = (label_words(a.options), label_words(b.options));
    if !la.is_empty() && !lb.is_empty() {
        score += 20.0 * la.intersection(&lb).count() as f64 / la.len().min(lb.len()) as f64;
    }
    score as u64
}

/// What an ask is about: the items its text names (else its session's item), and the PRs, versions and environments
/// it names. A session's item counts only when the text names none: a copy often comes from another item's session.
fn scope(prefix: &str, distinct: &[String], s: Side) -> [BTreeSet<String>; 4] {
    let [items, prs, versions, envs, _] = identity(prefix, distinct, s.text, None);
    let items = if items.is_empty() { s.work.map(str::to_lowercase).into_iter().collect() } else { items };
    [items, prs, versions, envs]
}

/// Two asks about different items, PRs, versions or environments: never one question, whatever their words
/// (review r1 S1: QA's answer must not answer prod). Both must name one; items conflict when they share none (a copy
/// often adds its own session's item to the list), the others when they differ at all.
fn scopes_conflict(a: &[BTreeSet<String>; 4], b: &[BTreeSet<String>; 4]) -> bool {
    a.iter()
        .zip(b)
        .enumerate()
        .any(|(k, (x, y))| !x.is_empty() && !y.is_empty() && if k == 0 { x.is_disjoint(y) } else { x != y })
}

/// CER-561: two questions that both offer answers are about one thing only when their answers are alike: two thirds
/// of the shorter list the same (`(Recommended)` aside), or a quarter of all their answers' words shared (a copy that
/// rewords its options keeps some: "Calm notice, hide log" and "Customer: calm note"). Distinct questions with other
/// choices once scored 61 to 83 on their words and were refused, so sessions wrote "distinct from D-n" by hand.
pub fn options_agree(a: &[String], b: &[String]) -> bool {
    if a.is_empty() || b.is_empty() {
        return true;
    }
    let (la, lb) = (labels(a), labels(b));
    let shared = la.iter().filter(|l| lb.contains(l)).count();
    if shared * 3 >= la.len().min(lb.len()) * 2 {
        return true;
    }
    let label_words = |l: &[String]| -> BTreeSet<String> { l.iter().flat_map(|x| words(x)).collect() };
    let (wa, wb) = (label_words(&la), label_words(&lb));
    let union = wa.union(&wb).count();
    union > 0 && wa.intersection(&wb).count() * 4 >= union
}

/// The same item and the same options (`(Recommended)` aside).
fn same_item_and_labels(a: Side, b: Side, sa: &[BTreeSet<String>; 4], sb: &[BTreeSet<String>; 4]) -> bool {
    !a.options.is_empty() && labels(a.options) == labels(b.options) && !sa[0].is_empty() && sa == sb
}

/// The words and options of one question, compared as `key` does.
pub fn same_question(a_text: &str, a_options: &[String], b_text: &str, b_options: &[String]) -> bool {
    let norm = |t: &str| {
        t.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
    };
    let raw = |o: &[String]| {
        let mut l: Vec<String> = o.iter().map(|x| norm(x)).collect();
        l.sort();
        l
    };
    norm(a_text) == norm(b_text) && raw(a_options) == raw(b_options)
}

/// How a new ask matched an earlier decision, strongest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum How {
    /// The same words and options.
    Same,
    /// The same item and the same options.
    SameItem,
    /// It names the decision's id: linked to it (CER-851), or this session's own open question shown again; never
    /// answered from it.
    Named,
    /// Alike at `cockpit.similar_pct` or more: linked to it, never refused (CER-851).
    Alike,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Match {
    pub decision: Decision,
    pub how: How,
    pub score: u64,
    /// Both name the same items, PRs, versions and environments (or neither names any).
    pub same_scope: bool,
    /// CER-485 (B-7): every decision the ask is merely alike to, so one `--distinct-from` names them all and a new
    /// question needs one retry, not one per match (a hero question once needed nine).
    pub alike: Vec<String>,
    /// The new ask's options, as given.
    pub options: Vec<String>,
}

impl Match {
    /// Whether the earlier answer may stand for this ask: the owner's (or an owner rule's), to the same words and
    /// options about exactly the same scope. The same item with the same options in other words is another question
    /// the owner hasn't answered ("Approve the plan?" then "Drop the old table?", both Approve/Hold): it is refused
    /// naming the earlier answer, with `--distinct-from` as the override.
    pub fn reuses_answer(&self) -> bool {
        self.how == How::Same && self.same_scope && owner_answer(&self.decision).is_some()
    }
}

/// The answer a pop-up may take without asking: the owner's (on the board or in a terminal) or an owner rule's.
/// Another agent's answer to the owner's question never stands in for the owner.
pub fn owner_answer(d: &Decision) -> Option<String> {
    let from = d.answer_from.as_ref()?;
    let owners = matches!(from.via, AnswerVia::Board | AnswerVia::Terminal | AnswerVia::Prompt | AnswerVia::Rule);
    (owners && matches!(d.state, DecisionState::Answered | DecisionState::Done)).then(|| d.answer.clone()).flatten()
}

/// A new ask as `find` compares it.
#[derive(Clone, Debug, Default)]
pub struct NewAsk {
    /// The question alone, for `same_question`.
    pub question: String,
    /// Everything it says (its what and its question), for the likeness and the ids it names.
    pub text: String,
    pub options: Vec<String>,
    pub work: Option<String>,
    /// Decisions the asker says this is not (`--distinct-from`, or "distinct from D-n" in a pop-up).
    pub distinct_from: Vec<String>,
    /// Decisions the asker says this follows (`--follows`, or "follows D-n" in a pop-up): never matched unless it
    /// asks the same question again unchanged.
    pub follows: Vec<String>,
}

/// How many answered decisions an ask is compared with at most: the newest in the recent window (review r1 S7).
pub const CANDIDATES: usize = 500;

/// The decisions a new ask is compared with, loaded once: open ones (gates too), and the newest `CANDIDATES`
/// answered within the recent window (the event type and time index). Tasks and notes are messages, not questions.
fn candidates(r: &dyn Reader, ctx: &Ctx) -> Result<Vec<Decision>> {
    let window = settings::duration(r, ctx.cfg, RECENT_KEY)?;
    let mut out: Vec<Decision> =
        r.decisions(&DecisionQuery { states: vec![DecisionState::Open], ..Default::default() })?;
    let answered = r.events(&EventQuery {
        kinds: vec![ty::DECISION_ANSWERED.into(), ty::DECISION_SUPERSEDED.into()],
        since: Some(ctx.now.minus(window)),
        newest_first: true,
        limit: Some(CANDIDATES),
        ..Default::default()
    })?;
    let mut seen: BTreeSet<String> = out.iter().map(|d| d.id.clone()).collect();
    for id in answered.into_iter().filter_map(|e| e.decision_id) {
        if seen.insert(id.clone())
            && let Some(d) = r.decision(&id)?
            && matches!(d.state, DecisionState::Answered | DecisionState::Done)
        {
            out.push(d);
        }
    }
    out.retain(|d| !matches!(d.kind, DecisionKind::Task | DecisionKind::Note));
    Ok(out)
}

/// The asking session's room handle for `session`, when it has one.
pub fn handle_of(r: &dyn Reader, session: Option<&str>) -> Result<Option<String>> {
    Ok(match session {
        Some(s) => r.session(s)?.and_then(|s| s.name),
        None => None,
    })
}

fn distinct_words(r: &dyn Reader, ctx: &Ctx) -> Result<Vec<String>> {
    Ok(settings::get(r, ctx.cfg, DISTINCT_KEY)?
        .split(',')
        .map(|w| w.trim().to_lowercase())
        .filter(|w| !w.is_empty())
        .collect())
}

/// The strongest match for `ask` among the open and recently answered decisions, or `None`.
pub fn find(r: &dyn Reader, ctx: &Ctx, ask: &NewAsk) -> Result<Option<Match>> {
    let min = settings::count(r, ctx.cfg, SIMILAR_KEY)?;
    let distinct = distinct_words(r, ctx)?;
    let prefix = &ctx.cfg.work.prefix;
    let mine = handle_of(r, ctx.session_id.as_deref())?;
    let me = Side {
        text: &ask.text,
        question: &ask.question,
        options: &ask.options,
        work: ask.work.as_deref(),
        handle: mine.as_deref(),
    };
    let mut best: Option<Match> = None;
    let mut alike: Vec<String> = Vec::new();
    let mut handles: std::collections::BTreeMap<String, Option<String>> = Default::default();
    for d in candidates(r, ctx)? {
        if ask.distinct_from.iter().any(|x| x.eq_ignore_ascii_case(&d.id)) {
            continue;
        }
        let asker = match d.asked_by_session.as_deref() {
            Some(s) => match handles.get(s) {
                Some(h) => h.clone(),
                None => {
                    let h = handle_of(r, Some(s))?;
                    handles.insert(s.to_string(), h.clone());
                    h
                }
            },
            None => None,
        };
        let said = format!("{}\n{}", d.what, d.ask);
        let other = Side {
            text: &said,
            question: &d.ask,
            options: &d.options,
            work: d.work_id.as_deref(),
            handle: asker.as_deref(),
        };
        let (sa, sb) = (scope(prefix, &distinct, me), scope(prefix, &distinct, other));
        // Scopes that conflict always win, checked before anything is picked, even when the ask names the decision
        // (review r2 S1: a prod question citing the QA decision is not the QA decision).
        // CER-561: naming the decision with its own options is a reference to it, even when the two texts name
        // different items (a plan's table names its children, the pop-up its parent); other environments, PRs or
        // versions still make it another question.
        let named_plainly = names_decision(&ask.text, &d.id) && labels(&ask.options) == labels(&d.options);
        let beyond_items = |x: &[BTreeSet<String>; 4]| [BTreeSet::new(), x[1].clone(), x[2].clone(), x[3].clone()];
        if scopes_conflict(&sa, &sb) && !(named_plainly && !scopes_conflict(&beyond_items(&sa), &beyond_items(&sb))) {
            continue;
        }
        // CER-584: naming an answered decision while asking something else (other options, or "follow-up to D-n")
        // is the next question, not the same one: it was refused until the asker wrote "distinct from D-n".
        // Review PR #106 r1 A-S8: the same question with the same options stays a re-ask, whatever its title says.
        // Review of #8 round 2, S16: the follow-up note itself ("follows D-n") is not a change to the question.
        let unchanged = same_question(&without_follows(&ask.question), &ask.options, &without_follows(&d.ask), &d.options);
        let follows = ask.follows.iter().any(|x| x.eq_ignore_ascii_case(&d.id));
        if (follows && !unchanged) || follow_up(&ask.text, &d.id, d.state == DecisionState::Open, unchanged) {
            continue;
        }
        // CER-851: a true repeat (the same words, or the same item and options) is one whatever it names.
        let found = if unchanged {
            Some((How::Same, 100))
        } else if same_item_and_labels(me, other, &sa, &sb) {
            Some((How::SameItem, 100))
        } else if names_decision(&ask.text, &d.id) {
            Some((How::Named, 100))
        } else {
            let score = likeness(prefix, &distinct, me, other);
            (score >= min && options_agree(&ask.options, &d.options)).then_some((How::Alike, score))
        };
        let Some((how, score)) = found else { continue };
        if how == How::Alike {
            alike.push(d.id.clone());
        }
        let better = match &best {
            None => true,
            // The stronger kind of match wins (a true repeat over a link, CER-851); then an open decision over an
            // answered one, then the higher score.
            Some(b) => {
                let key = |m: &Match, open: bool| (std::cmp::Reverse(m.how), open, m.score);
                let m = Match {
                    decision: d.clone(),
                    how,
                    score,
                    same_scope: sa == sb,
                    alike: Vec::new(),
                    options: Vec::new(),
                };
                key(&m, d.state == DecisionState::Open) > key(b, b.decision.state == DecisionState::Open)
            }
        };
        if better {
            best =
                Some(Match { decision: d, how, score, same_scope: sa == sb, alike: Vec::new(), options: Vec::new() });
        }
    }
    Ok(best.map(|m| Match { alike, options: ask.options.clone(), ..m }))
}

/// Whether two decisions are one question, strictly (review r1 S2): the same words and options about the same scope.
/// What `decide answer --from` checks before it copies an answer; the same item and options in other words, a named
/// or a merely alike decision is not enough.
pub fn twins(r: &dyn Reader, ctx: &Ctx, a: &Decision, b: &Decision) -> Result<bool> {
    let distinct = distinct_words(r, ctx)?;
    let prefix = &ctx.cfg.work.prefix;
    let (ta, tb) = (format!("{}\n{}", a.what, a.ask), format!("{}\n{}", b.what, b.ask));
    let x = Side { text: &ta, question: &a.ask, options: &a.options, work: a.work_id.as_deref(), handle: None };
    let y = Side { text: &tb, question: &b.ask, options: &b.options, work: b.work_id.as_deref(), handle: None };
    let (sx, sy) = (scope(prefix, &distinct, x), scope(prefix, &distinct, y));
    Ok(sx == sy && same_question(&a.ask, &a.options, &b.ask, &b.options))
}

/// CER-584: a question that names an answered decision as what came before it, in the words people use for that
/// ("follow-up to D-n", "after D-n", "now that D-n", "since D-n", "D-n is answered"). Naming it any other way, or
/// naming an open one, is still a re-ask, and so is one that asks `unchanged` the same question with the same
/// options (review PR #106 r1 A-S8).
pub fn follow_up(text: &str, id: &str, open: bool, unchanged: bool) -> bool {
    if open || unchanged || !names_decision(text, id) {
        return false;
    }
    let t = text.to_lowercase();
    let i = id.to_lowercase();
    ["follow-up to ", "follow up to ", "following ", "after ", "now that ", "since ", "building on "]
        .iter()
        .any(|w| t.contains(&format!("{w}{i}")))
        || t.contains(&format!("{i} is answered"))
        || t.contains(&format!("{i} was answered"))
}

/// "distinct from D-12" (or "distinct from D-12/D-13", "distinct from D-360 to D-375") in a pop-up's text: the asker's
/// word that it is another question, as `--distinct-from` says it on the command line.
pub fn distinct_from_text(text: &str) -> Vec<String> {
    ids_after(text, &["distinct from "])
}

/// CER-851: the decisions a question says it follows ("follow-up to D-12", "follows D-12"), as `--follows` says it.
pub fn follows_text(text: &str) -> Vec<String> {
    ids_after(text, &["follow-up to ", "follow up to ", "follows "])
}

/// `text`'s words without its follow-up notes ("follows D-12", "follow-up to D-3/D-4", "follows D-1 to D-9"), as
/// `same_question` compares words: a question that only adds the note asks the same thing.
fn without_follows(text: &str) -> String {
    let words: Vec<String> =
        text.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(String::from).collect();
    let id_at = |j: usize| words.get(j).is_some_and(|w| w == "d") && words.get(j + 1).is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()));
    let mut out: Vec<&str> = Vec::new();
    let mut i = 0;
    while i < words.len() {
        let lead = if words[i] == "follows" {
            1
        } else if words.get(i..i + 3).is_some_and(|w| w == ["follow", "up", "to"]) {
            3
        } else {
            0
        };
        let mut j = i + lead;
        while lead > 0 && id_at(j) {
            j += 2;
            if words.get(j).is_some_and(|w| w == "to") && id_at(j + 1) {
                j += 1;
            }
        }
        if j > i + lead {
            i = j;
            continue;
        }
        out.push(&words[i]);
        i += 1;
    }
    out.join(" ")
}

/// The longest range "D-a to D-b" is read as: a wider one names its two ends only.
const RANGE_MAX: u64 = 200;

/// The decision ids listed right after any of `leads` ("D-12/D-13", "D-12, D-14", "D-360 to D-375").
fn ids_after(text: &str, leads: &[&str]) -> Vec<String> {
    let lower = text.to_lowercase();
    let mut out: Vec<String> = Vec::new();
    for lead in leads {
        let mut rest = lower.as_str();
        while let Some(at) = rest.find(lead) {
            rest = &rest[at + lead.len()..];
            let list = rest.split(|c: char| !(c.is_alphanumeric() || matches!(c, '-' | '/' | ',' | ' '))).next();
            let words: Vec<&str> = list.unwrap_or("").split(['/', ',', ' ']).map(str::trim).filter(|w| !w.is_empty()).collect();
            let num = |w: &str| w.trim_start_matches("d-").parse::<u64>().ok().filter(|_| w.starts_with("d-") || w.chars().all(|c| c.is_ascii_digit()));
            let mut i = 0;
            while i < words.len() {
                let Some(n) = num(words[i]) else { break };
                match (words.get(i + 1), words.get(i + 2).and_then(|w| num(w))) {
                    (Some(&"to"), Some(end)) if end > n && end - n <= RANGE_MAX => {
                        out.extend((n..=end).map(|k| format!("D-{k}")));
                        i += 3;
                    }
                    (Some(&"to"), Some(end)) => {
                        out.extend([format!("D-{n}"), format!("D-{end}")]);
                        i += 3;
                    }
                    _ => {
                        out.push(format!("D-{n}"));
                        i += 1;
                    }
                }
            }
        }
    }
    out.dedup();
    out
}

/// CER-851: a note for an ask that names an earlier decision or looks like one: it is linked to it, never refused.
pub fn link_note(m: &Match) -> String {
    let d = &m.decision;
    let how = match m.how {
        How::Named => "names",
        _ => "looks like",
    };
    let state = match (&d.state, d.answer.as_deref()) {
        (DecisionState::Open, _) => "open".to_string(),
        (_, Some(a)) => format!("answered \"{a}\""),
        _ => d.state.as_str().to_string(),
    };
    format!("it {how} {} ({state}): \"{}\"; linked to it (`loom decide show {}`)", d.id, d.what, d.id)
}

/// The text a refused ask gets: which decision it repeats, its state or answer, and the commands for the next step.
pub fn refusal(m: &Match, handle: Option<&str>, now: crate::clock::Ts, pop_up: bool, own: bool) -> String {
    let d = &m.decision;
    let who = handle.map(|h| format!(" by {h}")).unwrap_or_default();
    let ago = super::cards::ago(now, d.opened_at);
    let why = match m.how {
        How::Same => "asks the same question".to_string(),
        How::Named => format!("is the decision this names ({})", d.id),
        How::SameItem => "asks about the same item with the same options".to_string(),
        How::Alike => format!("looks like the same question (likeness {})", m.score),
    };
    let ids = if m.how == How::Alike && m.alike.len() > 1 { m.alike.join("/") } else { d.id.clone() };
    let override_hint = if pop_up {
        format!("write \"distinct from {ids}\" in the question")
    } else {
        format!("add `--distinct-from {}`", ids.replace('/', ","))
    };
    let gate = d.gate_for.map(|g| format!(" It is a {g} gate: the owner passes it on the board or in a terminal."));
    // CER-561: an open question another session asked can be put to the owner here instead of refused outright.
    // CER-573: a session that already asked, joined or presents it shows it by naming it, never by `present` again.
    let here = if d.gate_for.is_none() && own {
        format!(" It is this session's own question: to show it to the owner, name {} in the question.", d.id)
    } else if d.gate_for.is_none() {
        format!(
            " To show {id} to the owner in this session, run `loom decide present {id}`: you join it, and the owner's \
             answer here answers it.",
            id = d.id
        )
    } else {
        String::new()
    };
    match d.state {
        DecisionState::Open => format!(
            "Not asked: {} (asked{who} {ago}, open) {why}: \"{}\".{}{here} One question per need: read it (`loom decide \
             show {id}`), wait for its answer (`loom decide wait {id}`; the answer also reaches this session as a \
             message), or improve its wording or context for the owner (`loom decide reword {id} --help`). If yours is \
             a different question, {override_hint}.",
            d.id,
            d.what,
            gate.unwrap_or_default(),
            id = d.id,
        ),
        _ => format!(
            "Not asked: {} {why} and the owner answered it {}: \"{}\". That answer is for that question, not yours: \
             read it (`loom decide show {}`). If yours is a different question, {override_hint}.",
            d.id,
            d.answered_at.map(|t| super::cards::ago(now, t)).unwrap_or_default(),
            d.answer.as_deref().unwrap_or_default(),
            d.id,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_decision_is_named_alone_or_in_a_list() {
        assert!(names_decision("D-234: while renewal is off", "D-234"));
        assert!(names_decision("D-220/221/222: loom v2", "D-221"));
        assert!(names_decision("(Raijin/Sora, D-234/D-237)", "D-237"));
        assert!(!names_decision("D-2345 is another", "D-234"));
        assert!(!names_decision("CER-234 is an item", "D-234"));
    }

    #[test]
    fn distinct_from_names_the_decisions_a_pop_up_says_it_is_not() {
        assert_eq!(distinct_from_text("Ship it? (distinct from D-12/D-13)"), vec!["D-12", "D-13"]);
        // CER-584: a natural follow-up to an answered decision is not refused as the same question.
        assert!(follow_up("Follow-up to D-861: which day should the digest go out?", "D-861", false, false));
        assert!(!follow_up("Follow-up to D-861: which day?", "D-861", false, true), "the same question, unchanged");
        assert!(!follow_up("D-861 picked the digest; which day?", "D-861", false, false), "no follow-up words");
        assert!(!follow_up("D-861 again: which digest?", "D-861", false, false), "no follow-up words");
        assert!(!follow_up("Follow-up to D-861: which day?", "D-861", true, false), "an open one is still a re-ask");
        assert!(distinct_from_text("Ship it?").is_empty());
    }

    /// CER-851: a range of decisions, and the decisions a question follows.
    #[test]
    fn ranges_and_follow_ups_name_each_decision() {
        assert_eq!(distinct_from_text("distinct from D-360 to D-363"), vec!["D-360", "D-361", "D-362", "D-363"]);
        assert_eq!(distinct_from_text("distinct from D-12, D-14 and more"), vec!["D-12", "D-14"]);
        assert_eq!(distinct_from_text("distinct from D-1 to D-9000"), vec!["D-1", "D-9000"], "too wide: its ends");
        assert_eq!(follows_text("Follow-up to D-861: which day?"), vec!["D-861"]);
        assert_eq!(follows_text("This follows D-3/D-4."), vec!["D-3", "D-4"]);
        assert!(follows_text("D-861 picked the digest").is_empty());
    }

    #[test]
    fn plural_and_past_forms_are_one_word() {
        assert_eq!(stem("entries"), "entry");
        assert_eq!(stem("customers"), "customer");
        assert_eq!(stem("skipped"), "skipp");
        assert_eq!(stem("is"), "is");
    }
}
