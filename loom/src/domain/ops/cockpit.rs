//! The owner cockpit (v3): every question an agent puts to the owner through Claude Code's AskUserQuestion is a
//! loom decision, the same question from several sessions is one decision with many waiters, and the answer
//! reaches every waiter whether it was given in the pop-up or on the board's Now page.

use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::input::DecisionAsk;
use crate::domain::model::*;
use crate::error::Result;
use crate::store::{EventQuery, Reader, RunQuery, Tx};

use super::{Ctx, emit, need_decision, settings};

/// One question of an AskUserQuestion call, as Claude Code sends it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Question {
    pub question: String,
    pub header: Option<String>,
    pub options: Vec<(String, String)>,
    pub multi: bool,
}

impl Question {
    pub fn from_input(input: &Value) -> Vec<Question> {
        let s = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(str::trim).unwrap_or("").to_string();
        input
            .get("questions")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|q| !s(q, "question").is_empty())
            .map(|q| Question {
                question: s(q, "question"),
                header: Some(s(q, "header")).filter(|h| !h.is_empty()),
                options: q
                    .get("options")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .map(|o| (s(o, "label"), s(o, "description")))
                    .filter(|(l, _)| !l.is_empty())
                    .collect(),
                multi: q.get("multiSelect").and_then(Value::as_bool).unwrap_or(false),
            })
            .collect()
    }

    /// The same question asked twice: its words and its options, ignoring case, spacing and punctuation.
    pub fn key(&self) -> String {
        let norm = |t: &str| {
            t.to_lowercase()
                .chars()
                .map(|c| if c.is_alphanumeric() { c } else { ' ' })
                .collect::<String>()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        };
        let mut labels: Vec<String> = self.options.iter().map(|(l, _)| norm(l)).collect();
        labels.sort();
        let digest = Sha256::digest(format!("{}\n{}", norm(&self.question), labels.join("|")).as_bytes());
        digest.iter().take(8).map(|b| format!("{b:02x}")).collect()
    }
}

/// What loom did with one question.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "as", rename_all = "snake_case")]
pub enum Asked {
    /// A new decision.
    Opened { decision: String },
    /// Another session asked the same question first; this session waits on its decision too.
    Joined { decision: String },
    /// Already answered (by the owner, a rule, or for a session that asked first): the pop-up isn't needed.
    Answered { decision: String, answer: String, by: String },
}

impl Asked {
    pub fn decision(&self) -> &str {
        match self {
            Asked::Opened { decision } | Asked::Joined { decision } | Asked::Answered { decision, .. } => decision,
        }
    }
}

/// The item the session's live main run (or the given run) is on.
fn session_work(r: &dyn Reader, ctx: &Ctx) -> Result<Option<String>> {
    if let Some(w) = ctx.run_id.as_deref().map(|id| r.run(id)).transpose()?.flatten().and_then(|r| r.work_id) {
        return Ok(Some(w));
    }
    let Some(s) = &ctx.session_id else { return Ok(None) };
    let runs = r.runs(&RunQuery { session_id: Some(s.clone()), states: super::live_states(), ..Default::default() })?;
    Ok(runs.iter().rev().find_map(|r| r.work_id.clone()))
}

/// The asks (opened or joined) of the last `since`, newest first: (decision, session, tool use, key, opened).
type AskRow = (String, Option<String>, Option<String>, String, bool);

fn recent_asks(r: &dyn Reader, since: Ts) -> Result<Vec<AskRow>> {
    let q = EventQuery {
        kinds: vec![ty::DECISION_ASKED.into(), ty::DECISION_JOINED.into()],
        since: Some(since),
        newest_first: true,
        limit: Some(500),
        ..Default::default()
    };
    Ok(r.events(&q)?
        .into_iter()
        .filter_map(|e| {
            let key = e.data.get("ask_key").and_then(Value::as_str)?.to_string();
            let tool = e.data.get("tool_use_id").and_then(Value::as_str).map(str::to_string);
            let opened = e.kind == ty::DECISION_ASKED;
            Some((e.decision_id?, e.session_id, tool, key, opened))
        })
        .collect())
}

/// Records each question of one AskUserQuestion call (PreToolUse). A rule that answers it, or an earlier answer
/// to the same question inside the merge window, answers it without the pop-up.
pub fn ask(tx: &mut dyn Tx, ctx: &Ctx, questions: &[Question], tool_use_id: Option<&str>) -> Result<Vec<Asked>> {
    let window = settings::duration(&*tx, ctx.cfg, "cockpit.merge_window")?;
    let recent = recent_asks(&*tx, ctx.now.minus(window))?;
    let work = session_work(&*tx, ctx)?;
    let handle = match super::msg::me(&*tx, ctx)? {
        Some(m) => super::msg::handle(&*tx, &m)?,
        None => "a session".into(),
    };
    let mut out = Vec::new();
    for q in questions {
        let key = q.key();
        // Only the same question reuses an answer; a reworded one only joins a decision still open (reworded()).
        let same = match recent.iter().find(|(_, _, _, k, _)| *k == key).map(|(d, ..)| d.clone()) {
            Some(d) => Some(d),
            None => reworded(&*tx, ctx, q, &recent)?,
        };
        if let Some(d) = same.map(|d| need_decision(&*tx, &d)).transpose()? {
            match (d.state, owner_answer(&d)) {
                (DecisionState::Answered | DecisionState::Done, Some(a)) => {
                    let by = d.answer_from.as_ref().map(super::decide::describe).unwrap_or_default();
                    join(tx, ctx, &d, tool_use_id, &key)?;
                    out.push(Asked::Answered { decision: d.id, answer: a, by });
                    continue;
                }
                (DecisionState::Open, _) => {
                    let mine = recent.iter().any(|(id, s, ..)| *id == d.id && *s == ctx.session_id);
                    if !mine || tool_use_id.is_some() {
                        join(tx, ctx, &d, tool_use_id, &key)?;
                    }
                    out.push(Asked::Joined { decision: d.id });
                    continue;
                }
                _ => {}
            }
        }
        if let Some((rule, answer)) = super::rule::answering(&*tx, ctx, q, work.as_deref())? {
            let d = open(tx, ctx, q, &key, tool_use_id, work.as_deref(), &handle)?;
            let d = super::rule::answer_by(tx, ctx, &d, &rule, &answer)?;
            out.push(Asked::Answered { decision: d.id, answer, by: format!("rule {}", rule.id) });
            continue;
        }
        let d = open(tx, ctx, q, &key, tool_use_id, work.as_deref(), &handle)?;
        out.push(Asked::Opened { decision: d.id });
    }
    Ok(out)
}

const SIMILAR_KEY: &str = "cockpit.similar_pct";
const STOP: &[&str] = &[
    "the", "and", "for", "this", "that", "with", "from", "are", "was", "will", "you", "your", "not", "does", "can",
    "its", "our", "all", "any", "has", "have", "but", "now", "who", "how", "what", "when", "which", "then", "than",
];

/// The words of an ask, ids (`CER-12`), amounts and short words kept.
fn words(t: &str) -> std::collections::BTreeSet<String> {
    t.to_lowercase()
        .split(|c: char| !(c.is_alphanumeric() || matches!(c, '$' | '.' | '-' | '#')))
        .map(|w| w.trim_matches(|c| c == '.' || c == '-'))
        .filter(|w| !w.is_empty() && !STOP.contains(w))
        .map(str::to_string)
        .collect()
}

/// What tells two asks apart, by kind: item ids (a `CER-1/2/3` list is three), PRs (`app#526`), versions
/// (`v1.2.3`), environment words (`cockpit.distinct_words`), and plain numbers and amounts (`$5`).
fn identity(prefix: &str, distinct: &[String], t: &str) -> [std::collections::BTreeSet<String>; 5] {
    let mut out: [std::collections::BTreeSet<String>; 5] = Default::default();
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
    for w in lower.split(|c: char| !c.is_alphanumeric()) {
        if distinct.iter().any(|d| d == w) {
            out[3].insert(w.to_string());
        }
    }
    for w in lower.split(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-' | '#' | '$') || c.is_alphabetic())) {
        let w = w.trim_matches('.');
        let n = w.strip_prefix('$').unwrap_or(w);
        if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit() || c == '.') && n.chars().any(|c| c.is_ascii_digit()) {
            out[4].insert(w.to_string());
        }
    }
    out
}

fn labels(options: &[String]) -> Vec<String> {
    let mut l: Vec<String> = options
        .iter()
        .map(|o| {
            o.to_lowercase()
                .split(|c: char| !c.is_alphanumeric())
                .filter(|w| !w.is_empty())
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect();
    l.sort();
    l
}

/// How alike two asks with the same options are: the share of words they have in common, plus 20 points when they
/// name the same item. 100 when one names the other's id.
/// Two asks naming different items, PRs, versions or environments (or only different numbers) are two questions: 0.
pub fn likeness(
    prefix: &str,
    distinct: &[String],
    a: &str,
    a_work: Option<&str>,
    b: &str,
    b_id: &str,
    b_work: Option<&str>,
) -> u64 {
    let item = format!("{prefix}-");
    let named = |t: &str, w: Option<&str>| {
        let mut ids: std::collections::BTreeSet<String> = t
            .split(|c: char| !(c.is_alphanumeric() || c == '-'))
            .filter(|x| x.starts_with(&item))
            .map(str::to_string)
            .collect();
        ids.extend(w.map(str::to_string));
        ids
    };
    if a.split(|c: char| !(c.is_alphanumeric() || c == '-')).any(|w| w == b_id) {
        return 100;
    }
    let (mut ia, mut ib) = (identity(prefix, distinct, a), identity(prefix, distinct, b));
    // A session's item counts as named: "Approve the merge?" from the session on CER-12 is about CER-12.
    ia[0].extend(a_work.map(str::to_lowercase));
    ib[0].extend(b_work.map(str::to_lowercase));
    for (k, (x, y)) in ia.iter().zip(&ib).enumerate() {
        // Ids, PRs, versions and environments differ even when one side names none; numbers only when both have some.
        let differ = if k == 4 { !x.is_empty() && !y.is_empty() && x != y } else { x != y };
        if differ {
            return 0;
        }
    }
    let (wa, wb) = (words(a), words(b));
    let union = wa.union(&wb).count().max(1);
    let mut score = (100 * wa.intersection(&wb).count() / union) as u64;
    if !named(a, a_work).is_disjoint(&named(b, b_work)) {
        score += 20;
    }
    score
}

/// A reworded copy (CER-273): a still open question with the same options and an ask alike enough
/// (`cockpit.similar_pct`). Never an answered one: a near match must not answer for the owner. Few decisions are open at once, so this stays a scan.
fn reworded(r: &dyn Reader, ctx: &Ctx, q: &Question, recent: &[AskRow]) -> Result<Option<String>> {
    let want = labels(&q.options.iter().map(|(l, _)| l.clone()).collect::<Vec<_>>());
    if want.is_empty() {
        return Ok(None);
    }
    let min = settings::count(r, ctx.cfg, SIMILAR_KEY)?;
    let distinct: Vec<String> = settings::get(r, ctx.cfg, "cockpit.distinct_words")?
        .split(',')
        .map(|w| w.trim().to_lowercase())
        .filter(|w| !w.is_empty())
        .collect();
    let work = session_work(r, ctx)?;
    let mut ids: Vec<String> = r
        .decisions(&crate::store::DecisionQuery { states: vec![DecisionState::Open], ..Default::default() })?
        .into_iter()
        .filter(|d| d.kind == DecisionKind::Decision && d.gate_for.is_none())
        .map(|d| d.id)
        .collect();
    for (id, ..) in recent {
        if !ids.contains(id) {
            ids.push(id.clone());
        }
    }
    let mut best: Option<(u64, String)> = None;
    for id in ids {
        let Some(d) = r.decision(&id)? else { continue };
        if d.state != DecisionState::Open || labels(&d.options) != want {
            continue;
        }
        let score = likeness(
            &ctx.cfg.work.prefix,
            &distinct,
            &q.question,
            work.as_deref(),
            &d.ask,
            &d.id,
            d.work_id.as_deref(),
        );
        if score >= min && best.as_ref().is_none_or(|(b, _)| score > *b) {
            best = Some((score, d.id));
        }
    }
    Ok(best.map(|(_, id)| id))
}

/// The owner items a session's turn must present (CER-273): those it asked or joined, a gate on an item it owns,
/// and any whose askers are all gone. Every session presenting every item made each re-ask the others' questions.
pub fn to_present(r: &dyn Reader, now: Ts, session: &str, open: Vec<Decision>) -> Result<Vec<Decision>> {
    let mut out = Vec::new();
    for d in open {
        let mut askers: Vec<String> = d.asked_by_session.clone().into_iter().collect();
        let joined = r.events(&EventQuery {
            kinds: vec![ty::DECISION_JOINED.into()],
            decision_id: Some(d.id.clone()),
            ..Default::default()
        })?;
        askers.extend(joined.into_iter().filter_map(|e| e.session_id));
        if askers.is_empty()
            && let Some(w) = d.work_id.as_deref()
            && let Some(o) = super::claim::owner(r, now, ClaimKind::Work, w)?
        {
            askers.push(o.claim.session_id);
        }
        if askers.iter().any(|s| s == session) {
            out.push(d);
            continue;
        }
        let mut live = false;
        for s in &askers {
            if super::claim::session_live(r, s, now)?.is_some() {
                live = true;
                break;
            }
        }
        if !live {
            out.push(d);
        }
    }
    Ok(out)
}

fn open(
    tx: &mut dyn Tx,
    ctx: &Ctx,
    q: &Question,
    key: &str,
    tool_use_id: Option<&str>,
    work: Option<&str>,
    handle: &str,
) -> Result<Decision> {
    let what = q.header.clone().map(|h| format!("{h}: {}", clip(&q.question, 160))).unwrap_or(clip(&q.question, 200));
    let input = DecisionAsk {
        kind: DecisionKind::Decision,
        what,
        ask: q.question.clone(),
        unblocks: match work {
            Some(w) => format!("{handle}'s next step on {w}"),
            None => format!("{handle}'s next step"),
        },
        options: q.options.iter().map(|(l, _)| l.clone()).collect(),
        gate_for: None,
        work_id: work.map(str::to_string),
    };
    let descriptions: Vec<&str> = q.options.iter().map(|(_, d)| d.as_str()).collect();
    let extra = json!({
        "via": "ask_tool", "ask_key": key, "tool_use_id": tool_use_id, "descriptions": descriptions,
        "multi": q.multi, "handle": handle,
    });
    super::decide::ask_with(tx, ctx, &input, extra)
}

fn join(tx: &mut dyn Tx, ctx: &Ctx, d: &Decision, tool_use_id: Option<&str>, key: &str) -> Result<()> {
    let ev = ctx.event(ty::DECISION_JOINED).decision(&d.id).work(d.work_id.as_deref());
    emit(tx, ctx, ev.data(json!({"ask_key": key, "tool_use_id": tool_use_id})))?;
    Ok(())
}

fn clip(s: &str, n: usize) -> String {
    match s.char_indices().nth(n) {
        Some((i, _)) => format!("{}…", s[..i].trim_end()),
        None => s.to_string(),
    }
}

/// The owner answered the pop-up (PostToolUse): each question's decision is answered in the owner's name, through
/// the terminal, unless the board or a rule answered it first. Only decisions this call asked or joined.
pub fn answered_in_terminal(tx: &mut dyn Tx, ctx: &Ctx, tool_use_id: &str, response: &Value) -> Result<Vec<String>> {
    let asks = recent_asks(&*tx, ctx.now.minus(std::time::Duration::from_secs(86_400)))?;
    let Some(answers) = response.get("answers").and_then(Value::as_object).filter(|a| !a.is_empty()) else {
        // Closed without an answer: the questions this call opened are moot; the agent asks again if it must.
        for (id, ..) in asks
            .iter()
            .filter(|(_, s, t, _, opened)| *opened && t.as_deref() == Some(tool_use_id) && *s == ctx.session_id)
        {
            if need_decision(&*tx, id)?.state == DecisionState::Open {
                super::decide::drop(tx, ctx, id, Some("the pop-up closed without an answer"))?;
            }
        }
        return Ok(vec![]);
    };
    let mut mine: Vec<Decision> = Vec::new();
    for (id, ..) in asks.iter().filter(|(_, s, t, ..)| t.as_deref() == Some(tool_use_id) && *s == ctx.session_id) {
        if !mine.iter().any(|d| &d.id == id) {
            mine.push(need_decision(&*tx, id)?);
        }
    }
    let mut done = Vec::new();
    for (text, answer) in answers {
        let answer = match answer {
            Value::String(s) => s.trim().to_string(),
            Value::Array(a) => a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "),
            _ => continue,
        };
        if answer.is_empty() {
            continue;
        }
        let Some(id) = mine.iter().find(|d| d.ask == text.trim()).map(|d| d.id.clone()) else { continue };
        let d = need_decision(&*tx, &id)?;
        if d.state != DecisionState::Open || d.gate_for.is_some() {
            continue;
        }
        let owner = Ctx { actor: super::self_actor(ctx.cfg), on_behalf_of: None, grant: None, ..ctx.clone() };
        let handle = match super::msg::me(&*tx, ctx)? {
            Some(m) => Some(super::msg::handle(&*tx, &m)?),
            None => None,
        };
        let from = AnswerFrom {
            via: AnswerVia::Terminal,
            actor: owner.actor.id.clone(),
            session_id: ctx.session_id.clone(),
            handle,
            relayed: false,
            context: Some(format!("AskUserQuestion {tool_use_id}")),
            head: None,
            replaced: None,
            reason: None,
        };
        let ev = owner.event(ty::DECISION_ANSWERED).decision(&d.id).work(d.work_id.as_deref());
        emit(tx, &owner, ev.outcome("ok").data(json!({"answer": answer, "from": from})))?;
        done.push(d.id);
    }
    Ok(done)
}

/// The answer a pop-up may take without asking: the owner's (on the board or in a terminal) or an owner rule's.
/// Another agent's answer to the owner's question never stands in for the owner.
fn owner_answer(d: &Decision) -> Option<String> {
    let from = d.answer_from.as_ref()?;
    matches!(from.via, AnswerVia::Board | AnswerVia::Terminal | AnswerVia::Rule).then(|| d.answer.clone()).flatten()
}

/// Tells every other session waiting on `d` its answer (the asker hears through the answer itself).
pub fn share_answer(tx: &mut dyn Tx, ctx: &Ctx, d: &Decision) -> Result<()> {
    let Some(answer) = &d.answer else { return Ok(()) };
    let q = EventQuery {
        kinds: vec![ty::DECISION_JOINED.into()],
        decision_id: Some(d.id.clone()),
        since: Some(d.opened_at),
        limit: Some(50),
        ..Default::default()
    };
    let mut told = std::collections::BTreeSet::new();
    for e in tx.events(&q)? {
        let Some(s) = e.session_id.clone() else { continue };
        if Some(&s) == d.asked_by_session.as_ref() || Some(&s) == ctx.session_id.as_ref() || !told.insert(s.clone()) {
            continue;
        }
        let ev = ctx.event(ty::DECISION_SHARED).decision(&d.id).work(d.work_id.as_deref()).notify(Some(&s));
        emit(tx, ctx, ev.data(json!({"answer": answer})).dedupe(format!("shared:{}:{s}", d.id)))?;
    }
    Ok(())
}

/// Whether the owner counts as away: said so (`loom now away`, the Now page), or no prompt from them in a
/// terminal for `cockpit.away_after`, unless they said they are back since.
pub fn owner_away(r: &dyn Reader, ctx: &Ctx) -> Result<bool> {
    let p = presence(r)?;
    if let Some(until) = p.away_until {
        return Ok(until > ctx.now);
    }
    let after = settings::duration(r, ctx.cfg, "cockpit.away_after")?;
    let last = [p.last_prompt, p.back_at].into_iter().flatten().max();
    Ok(last.is_some_and(|t| t < ctx.now.minus(after)))
}

#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize, Serialize)]
pub struct Presence {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub away_until: Option<Ts>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub back_at: Option<Ts>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_prompt: Option<Ts>,
}

const PRESENCE: &str = "owner.presence";

pub fn presence(r: &dyn Reader) -> Result<Presence> {
    Ok(r.meta(PRESENCE)?.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default())
}

/// The owner typed a prompt in a terminal: they are at the desk.
pub fn saw_owner_prompt(tx: &mut dyn Tx, now: Ts) -> Result<()> {
    let mut p = presence(&*tx)?;
    if p.last_prompt.is_some_and(|t| now.secs_since(t) < 30) && p.away_until.is_none() {
        return Ok(());
    }
    p.last_prompt = Some(now);
    p.away_until = None;
    tx.set_meta(PRESENCE, &serde_json::to_string(&p)?)
}

/// The owner says where to ask them: away (questions wait for the Now page first) until a time, or back.
pub fn set_away(tx: &mut dyn Tx, ctx: &Ctx, until: Option<Ts>) -> Result<Presence> {
    let ctx = ctx.as_owner("only the owner says whether they are away: `loom now away` in a terminal, or the board")?;
    let mut p = presence(&*tx)?;
    match until {
        Some(u) => p.away_until = Some(u),
        None => {
            p.away_until = None;
            p.back_at = Some(ctx.now);
        }
    }
    tx.set_meta(PRESENCE, &serde_json::to_string(&p)?)?;
    emit(tx, &ctx, ctx.event(ty::OWNER_PRESENCE).data(json!({"away_until": until})))?;
    Ok(p)
}

/// The answers to give Claude Code for these decisions, once every one is answered: {question: answer}.
pub fn answers_for(
    r: &dyn Reader,
    questions: &[Question],
    asked: &[Asked],
) -> Result<Option<serde_json::Map<String, Value>>> {
    let mut out = serde_json::Map::new();
    for (q, a) in questions.iter().zip(asked) {
        let d = need_decision(r, a.decision())?;
        match (&d.state, owner_answer(&d)) {
            (DecisionState::Answered | DecisionState::Done, Some(ans)) => {
                out.insert(q.question.clone(), Value::String(ans));
            }
            _ => return Ok(None),
        }
    }
    Ok(Some(out))
}

/// Prompts the module submits for loom itself, which are not the owner typing.
pub fn is_loom_prompt(prompt: &str) -> bool {
    let p = prompt.trim_start();
    ["The owner acted in loom:", "loom: ", "loom message(s) arrived"].iter().any(|m| p.starts_with(m))
        || p.split_once(' ')
            .is_some_and(|(n, rest)| n.parse::<u32>().is_ok() && rest.starts_with("loom message(s) arrived"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(text: &str, opts: &[&str]) -> Question {
        Question {
            question: text.into(),
            header: None,
            options: opts.iter().map(|o| (o.to_string(), String::new())).collect(),
            multi: false,
        }
    }

    #[test]
    fn the_same_question_has_one_key_whatever_its_spacing_case_or_option_order() {
        let a = q("Free disk is 9 GB. Clean the caches?", &["Yes, clean", "No"]);
        let b = q("free disk is 9 GB -- clean the caches", &["No", "yes, clean"]);
        assert_eq!(a.key(), b.key());
        assert_ne!(a.key(), q("Free disk is 9 GB. Clean the caches?", &["Yes"]).key());
    }

    #[test]
    fn questions_come_from_the_tool_input() {
        let input = json!({"questions": [
            {"question": "Merge it?", "header": "Merge", "multiSelect": false,
             "options": [{"label": "Merge", "description": "CI is green"}, {"label": "Wait"}]},
            {"question": "  "}
        ]});
        let qs = Question::from_input(&input);
        assert_eq!(qs.len(), 1);
        assert_eq!(qs[0].header.as_deref(), Some("Merge"));
        assert_eq!(qs[0].options[0], ("Merge".to_string(), "CI is green".to_string()));
    }

    #[test]
    fn loom_s_own_prompts_are_not_the_owner_typing() {
        assert!(is_loom_prompt("The owner acted in loom:\n- D-3 answered"));
        assert!(is_loom_prompt("2 loom message(s) arrived for this session"));
        assert!(!is_loom_prompt("what is the status?"));
    }
}

/// One card on the Now page: the decision, what each option means, who waits, and the plain-words context.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Card {
    #[serde(flatten)]
    pub row: super::home::DecisionRow,
    /// Each option's description, as the asking agent wrote it (empty when it wrote none).
    pub descriptions: Vec<String>,
    /// Asked through AskUserQuestion (the session's turn waits on it) rather than `loom decide ask`.
    pub from_pop_up: bool,
    /// Sessions that asked the same question and wait on this answer, besides the asker.
    pub also_waiting: Vec<String>,
    /// One paragraph: who asks, on what, where that item stands.
    pub context: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Now {
    pub away: bool,
    pub presence: Presence,
    pub cards: Vec<Card>,
    /// The rest of "Needs you": reviews, conflicts and messages, with the one count.
    pub needs: super::home::NeedsMe,
    /// The GitHub sync's stale warning with its cause and fix.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sync_stalled: Option<String>,
}

/// The owner's queue: every open ask, oldest first, each answerable where it is shown.
pub fn now(r: &dyn Reader, ctx: &Ctx) -> Result<Now> {
    let needs = super::home::needs_me(r, ctx)?;
    let mut cards = Vec::new();
    for row in &needs.decisions {
        let d = &row.decision;
        let asked = r.events(&EventQuery {
            decision_id: Some(d.id.clone()),
            kinds: vec![ty::DECISION_ASKED.into(), ty::DECISION_JOINED.into()],
            limit: Some(20),
            ..Default::default()
        })?;
        let first = asked.iter().find(|e| e.kind == ty::DECISION_ASKED);
        let data = first.map(|e| e.data.clone()).unwrap_or_default();
        let descriptions = data
            .get("descriptions")
            .and_then(Value::as_array)
            .map(|a| a.iter().map(|v| v.as_str().unwrap_or("").to_string()).collect())
            .unwrap_or_default();
        let mut also_waiting = Vec::new();
        for e in asked.iter().filter(|e| e.kind == ty::DECISION_JOINED) {
            let Some(s) = e.session_id.as_deref().filter(|s| Some(*s) != d.asked_by_session.as_deref()) else {
                continue;
            };
            let name =
                r.session(s)?.map(|x| super::msg::session_label(&x)).unwrap_or_else(|| s.chars().take(8).collect());
            if !also_waiting.contains(&name) {
                also_waiting.push(name);
            }
        }
        let who = data
            .get("handle")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| row.session_name.clone())
            .unwrap_or_else(|| if d.asked_by.starts_with("service:") { "loom".into() } else { "An agent".into() });
        let on = match &row.work {
            Some(w) => format!(" on {} \u{201c}{}\u{201d} ({})", w.id, w.title, w.stage.words()),
            None => String::new(),
        };
        let waits = if data.get("via").and_then(Value::as_str) == Some("ask_tool") {
            " and its turn waits on your answer"
        } else {
            ""
        };
        let context = format!("{who} asks{on}{waits}. It unblocks {}.", d.unblocks.trim_end_matches('.'));
        cards.push(Card {
            row: row.clone(),
            descriptions,
            from_pop_up: data.get("via").and_then(Value::as_str) == Some("ask_tool"),
            also_waiting,
            context,
        });
    }
    let sync_stalled = crate::gh::pipeline::stale_warning(r, ctx.cfg, ctx.now)?;
    Ok(Now { away: owner_away(r, ctx)?, presence: presence(r)?, cards, needs, sync_stalled })
}
