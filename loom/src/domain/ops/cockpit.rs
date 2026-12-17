//! The owner cockpit (v3): every question an agent puts to the owner through Claude Code's AskUserQuestion is a
//! loom decision. One need is one decision (CER-306): a question repeating an open or recently answered one is not
//! asked again (`reask`), and the answer reaches every session that asked, joined or waits on it, whether it was
//! given in the pop-up or on the board's Now page.

use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::input::DecisionAsk;
use crate::domain::model::*;
use crate::error::Result;
use crate::store::{EventQuery, Reader, RunQuery, Tx};

use super::reask::{self, Match, NewAsk};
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

    fn labels(&self) -> Vec<String> {
        self.options.iter().map(|(l, _)| l.clone()).collect()
    }
}

/// What loom did with one question.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "as", rename_all = "snake_case")]
pub enum Asked {
    /// A new decision; `note` says which earlier one it is linked to.
    Opened { decision: String, note: Option<String> },
    /// This session's own open decision, shown again in the pop-up (it asked it with `decide ask`, or before).
    Joined { decision: String },
    /// Already answered by the owner or a rule, to the same question: the pop-up isn't needed.
    Answered { decision: String, answer: String, by: String },
    /// Not asked: it repeats another session's open decision, a gate, or one answered recently. Nothing was
    /// created; `reason` names the decision and the next step, `at` the question's place in the call. When one
    /// question of a call is refused, only the refusals are returned.
    Refused { decision: String, reason: String, at: usize },
}

impl Asked {
    pub fn decision(&self) -> &str {
        match self {
            Asked::Opened { decision, .. }
            | Asked::Joined { decision }
            | Asked::Answered { decision, .. }
            | Asked::Refused { decision, .. } => decision,
        }
    }
}

/// The item the session's live main run (or the given run) is on.
pub fn session_work(r: &dyn Reader, ctx: &Ctx) -> Result<Option<String>> {
    if let Some(w) = ctx.run_id.as_deref().map(|id| r.run(id)).transpose()?.flatten().and_then(|r| r.work_id) {
        return Ok(Some(w));
    }
    let Some(s) = &ctx.session_id else { return Ok(None) };
    let runs = r.runs(&RunQuery { session_id: Some(s.clone()), states: super::live_states(), ..Default::default() })?;
    Ok(runs.iter().rev().find_map(|r| r.work_id.clone()))
}

/// The pop-up asks (opened or joined) of the last day, newest first.
struct AskRow {
    decision: String,
    session: Option<String>,
    tool_use: Option<String>,
    question: Option<String>,
    opened: bool,
}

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
        .filter(|e| e.data.get("ask_key").is_some())
        .filter_map(|e| {
            Some(AskRow {
                decision: e.decision_id.clone()?,
                session: e.session_id.clone(),
                tool_use: e.data.get("tool_use_id").and_then(Value::as_str).map(str::to_string),
                question: e.data.get("question").and_then(Value::as_str).map(str::to_string),
                opened: e.kind == ty::DECISION_ASKED,
            })
        })
        .collect())
}

/// Whether `session` asked `d` or joined it: its own question, which it may show the owner again.
pub fn asked_or_joined(r: &dyn Reader, d: &Decision, session: Option<&str>) -> Result<bool> {
    let Some(s) = session else { return Ok(false) };
    if d.asked_by_session.as_deref() == Some(s) {
        return Ok(true);
    }
    let joined = r.events(&EventQuery {
        kinds: vec![ty::DECISION_JOINED.into()],
        decision_id: Some(d.id.clone()),
        session_id: Some(s.to_string()),
        limit: Some(1),
        ..Default::default()
    })?;
    Ok(!joined.is_empty())
}

/// What a matched ask does: take the owner's answer, show the session's own open question again, or be refused.
pub enum Verdict {
    Reuse(String),
    /// A new question for the owner: the earlier answer's scope doesn't cover this session.
    Open,
    /// CER-851: a new question linked to the decision it names or looks like, with a note for the asker.
    Link(String),
    Join,
    Refuse(String),
}

/// What a matched ask does. `incoming` is the new ask's own what (a pop-up's header line, `popup_what`) and question.
pub fn verdict(r: &dyn Reader, ctx: &Ctx, m: &Match, pop_up: bool, incoming: (&str, &str)) -> Result<Verdict> {
    let d = &m.decision;
    if m.reuses_answer() {
        // Review PR #106 r1 A-S3, r2 S1: an answer the owner scoped is taken only by a session its scope covers, for
        // the words this ask uses (its header too), not the earlier question's.
        let (what, ask) = incoming;
        return Ok(match super::grant_scope::transfer_refusal(r, &d.id, ctx.session_id.as_deref(), what, ask)? {
            Some(_) => Verdict::Open,
            None => Verdict::Reuse(reask::owner_answer(d).unwrap_or_default()),
        });
    }
    let own = asked_or_joined(r, d, ctx.session_id.as_deref())?;
    // Scopes that overlap but differ only ever refuse (review r3): joining would give the new question's answer to
    // D-n. CER-561/CER-573: the session's own open question (asked, joined, or taken up with `decide present`) named
    // in a pop-up is that question shown to the owner, in whatever words and labels: one approval, one decision.
    let scoped = (m.same_scope && m.how != reask::How::Named) || m.how == reask::How::Named;
    if d.state == DecisionState::Open && own && d.gate_for.is_none() && scoped {
        return Ok(Verdict::Join);
    }
    // CER-851 (D-1644): only a true repeat is refused; naming a decision or looking like one links to it.
    if matches!(m.how, reask::How::Named | reask::How::Alike) {
        return Ok(Verdict::Link(reask::link_note(m)));
    }
    let handle = reask::handle_of(r, d.asked_by_session.as_deref())?;
    Ok(Verdict::Refuse(reask::refusal(m, handle.as_deref(), ctx.now, pop_up, own)))
}

/// The session waits on `d`'s answer (its ask was refused as a copy): the answer reaches it as a message.
pub fn wait_on(tx: &mut dyn Tx, ctx: &Ctx, d: &Decision) -> Result<()> {
    let Some(s) = ctx.session_id.clone() else { return Ok(()) };
    let ev = ctx.event(ty::DECISION_WAITING).decision(&d.id).work(d.work_id.as_deref());
    emit(tx, ctx, ev.dedupe(format!("waiting:{}:{s}", d.id)))?;
    Ok(())
}

/// What one question of a call was compared with: the decisions it says it is distinct from, the one it matched and
/// what that does.
type Compared = (Vec<String>, Option<(Match, Verdict)>);

fn compare(r: &dyn Reader, ctx: &Ctx, questions: &[Question], work: Option<&str>) -> Result<Vec<Compared>> {
    let mut out = Vec::new();
    for q in questions {
        let text = format!("{}\n{}", q.header.as_deref().unwrap_or(""), q.question);
        let new = NewAsk {
            question: q.question.clone(),
            text,
            options: q.labels(),
            work: work.map(str::to_string),
            distinct_from: reask::distinct_from_text(&q.question),
            follows: reask::follows_text(&q.question),
        };
        let matched = match reask::find(r, ctx, &new)? {
            Some(m) => {
                let v = verdict(r, ctx, &m, true, (&popup_what(q), &q.question))?;
                Some((m, v))
            }
            None => None,
        };
        out.push((new.distinct_from, matched));
    }
    Ok(out)
}

/// The item a call's questions belong to: the session's, else (CER-645) the one item their words name, if it is
/// exactly one.
fn asked_on(r: &dyn Reader, ctx: &Ctx, questions: &[Question]) -> Result<Option<String>> {
    if let Some(w) = session_work(r, ctx)? {
        return Ok(Some(w));
    }
    let text: Vec<String> =
        questions.iter().map(|q| format!("{} {}", q.header.as_deref().unwrap_or(""), q.question)).collect();
    super::ask_card::sole_item(r, &ctx.cfg.work.prefix, &text.join(" "))
}

/// The refusals among `compared`; the session waits on each decision they name, whose answer they promise it.
fn refuse(tx: &mut dyn Tx, ctx: &Ctx, compared: &[Compared]) -> Result<Vec<Asked>> {
    let mut out = Vec::new();
    for (at, (_, matched)) in compared.iter().enumerate() {
        if let Some((m, Verdict::Refuse(why))) = matched {
            wait_on(tx, ctx, &m.decision)?;
            out.push(Asked::Refused { decision: m.decision.id.clone(), reason: why.clone(), at });
        }
    }
    Ok(out)
}

/// The questions of a call that `ask` would refuse, for a call sent back for another reason: no decision is made.
pub fn repeats(tx: &mut dyn Tx, ctx: &Ctx, questions: &[Question]) -> Result<Vec<Asked>> {
    let work = asked_on(&*tx, ctx, questions)?;
    let compared = compare(&*tx, ctx, questions, work.as_deref())?;
    refuse(tx, ctx, &compared)
}

/// Records each question of one AskUserQuestion call (PreToolUse). A question repeating another session's open
/// decision, a gate, or one answered recently is refused (and no decision of the call is made); the same question
/// the owner answered takes that answer; this session's own open question is shown again; an owner rule answers what
/// it covers; anything else is a new decision.
pub fn ask(tx: &mut dyn Tx, ctx: &Ctx, questions: &[Question], tool_use_id: Option<&str>) -> Result<Vec<Asked>> {
    let work = asked_on(&*tx, ctx, questions)?;
    let compared = compare(&*tx, ctx, questions, work.as_deref())?;
    let refused = refuse(tx, ctx, &compared)?;
    if !refused.is_empty() {
        return Ok(refused);
    }
    let handle = match super::msg::me(&*tx, ctx)? {
        Some(m) => super::msg::handle(&*tx, &m)?,
        None => "a session".into(),
    };
    let mut out = Vec::new();
    for (q, (distinct, matched)) in questions.iter().zip(compared) {
        let key = q.key();
        let mut links = Vec::new();
        let mut note = None;
        match matched {
            Some((m, Verdict::Link(n))) => {
                links.push(m.decision.id.clone());
                note = Some(n);
            }
            Some((m, Verdict::Reuse(answer))) => {
                let by = m.decision.answer_from.as_ref().map(super::decide::describe).unwrap_or_default();
                join(tx, ctx, &m.decision, tool_use_id, &key, &q.question)?;
                out.push(Asked::Answered { decision: m.decision.id, answer, by });
                continue;
            }
            Some((m, Verdict::Join)) => {
                join(tx, ctx, &m.decision, tool_use_id, &key, &q.question)?;
                out.push(Asked::Joined { decision: m.decision.id });
                continue;
            }
            _ => {}
        }
        let follows = super::decide::existing(&*tx, &reask::follows_text(&q.question))?;
        let d = open(tx, ctx, q, &key, tool_use_id, work.as_deref(), &handle, (&links, &follows))?;
        super::decide::record_distinct(tx, ctx, &d, &distinct)?;
        if let Some((rule, answer)) = super::rule::answering(&*tx, ctx, q, work.as_deref())? {
            let d = super::rule::answer_by(tx, ctx, &d, &rule, &answer)?;
            out.push(Asked::Answered { decision: d.id, answer, by: format!("rule {}", rule.id) });
            continue;
        }
        out.push(Asked::Opened { decision: d.id, note });
    }
    Ok(out)
}

/// The sessions an owner item belongs to: whoever asked or joined it; for one nobody asked (a gate the sync opened,
/// an owner note), the session holding its item.
fn askers(r: &dyn Reader, now: Ts, d: &Decision, with_joined: bool) -> Result<Vec<String>> {
    let mut out: Vec<String> = d.asked_by_session.clone().into_iter().collect();
    if with_joined {
        let joined = r.events(&EventQuery {
            kinds: vec![ty::DECISION_JOINED.into()],
            decision_id: Some(d.id.clone()),
            ..Default::default()
        })?;
        out.extend(joined.into_iter().filter_map(|e| e.session_id));
    }
    if out.is_empty()
        && let Some(w) = d.work_id.as_deref()
        && let Some(o) = super::claim::owner(r, now, ClaimKind::Work, w)?
    {
        out.push(o.claim.session_id);
    }
    Ok(out)
}

/// The owner items that are `session`'s to present or close (CER-306): open ones it asked or joined, answered ones
/// it asked, and those on an item it holds that nobody asked. One whose sessions are all gone has one live presenter
/// (review r1 S4): the live session holding its item, else the orchestrator, else the live session that started
/// first. Every session presenting every item made each one re-ask the others' questions. Returns the session's
/// items and how many of `all` are other sessions'.
pub fn own_items(r: &dyn Reader, now: Ts, session: &str, all: Vec<Decision>) -> Result<(Vec<Decision>, usize)> {
    let mut live = Vec::new();
    for s in r.live_sessions()?.into_iter().filter(|s| !s.is_guest()) {
        if super::claim::session_live(r, &s.id, now)?.is_some() {
            live.push(s);
        }
    }
    let standby = live
        .iter()
        .find(|s| s.is_orchestrator)
        .or_else(|| live.iter().min_by(|a, b| a.started_at.cmp(&b.started_at).then(a.id.cmp(&b.id))))
        .map(|s| s.id.clone());
    let is_live = |s: &str| live.iter().any(|x| x.id == s);
    let (mut mine, mut others) = (Vec::new(), 0);
    for d in all {
        let askers = askers(r, now, &d, d.state == DecisionState::Open)?;
        let own = if askers.iter().any(|s| s == session) {
            true
        } else if askers.iter().any(|s| is_live(s)) {
            false
        } else {
            let holder = match d.work_id.as_deref() {
                Some(w) => super::claim::owner(r, now, ClaimKind::Work, w)?.map(|o| o.claim.session_id),
                None => None,
            };
            holder.filter(|h| is_live(h)).or_else(|| standby.clone()).as_deref() == Some(session)
        };
        if own {
            mine.push(d);
        } else {
            others += 1;
        }
    }
    Ok((mine, others))
}

/// The open owner items a session's turn must present: `own_items`, open only.
pub fn to_present(r: &dyn Reader, now: Ts, session: &str, open: Vec<Decision>) -> Result<Vec<Decision>> {
    let open = open.into_iter().filter(|d| d.state == DecisionState::Open).collect();
    Ok(own_items(r, now, session, open)?.0)
}

fn open(
    tx: &mut dyn Tx,
    ctx: &Ctx,
    q: &Question,
    key: &str,
    tool_use_id: Option<&str>,
    work: Option<&str>,
    handle: &str,
    (links, follows): (&[String], &[String]),
) -> Result<Decision> {
    let what = popup_what(q);
    let input = DecisionAsk {
        kind: DecisionKind::Decision,
        what,
        ask: q.question.clone(),
        // CER-645: a real why, not "X's next step": the item and what waits on it. Review N6: no stage words frozen
        // at the ask; the card says where the item stands when it is shown (`ask_card::placeholder_why`).
        unblocks: match work.map(|w| tx.work(w)).transpose()?.flatten() {
            Some(w) => format!("{} \u{201c}{}\u{201d} waits on this answer", w.id, w.title),
            None => format!("{handle}'s turn waits on this answer"),
        },
        options: q.labels(),
        gate_for: None,
        work_id: work.map(str::to_string),
    };
    let descriptions: Vec<&str> = q.options.iter().map(|(_, d)| d.as_str()).collect();
    let extra = json!({
        "via": "ask_tool", "ask_key": key, "tool_use_id": tool_use_id, "descriptions": descriptions,
        "multi": q.multi, "handle": handle, "question": q.question,
    });
    let mut extra = extra;
    if !links.is_empty() {
        extra["links"] = json!(links);
    }
    if !follows.is_empty() {
        extra["follows"] = json!(follows);
    }
    super::decide::ask_with(tx, ctx, &input, extra)
}

/// `loom decide present D-n` (CER-561): this session takes another session's open question to the owner. It joins
/// it, so the question is this session's to present (its Needs-you block) and a pop-up with its words is D-n, whose
/// answer there answers it. A gate is passed on the board or in a terminal, never presented.
pub fn present(tx: &mut dyn Tx, ctx: &Ctx, id: &str) -> Result<Decision> {
    let d = need_decision(&*tx, id)?;
    if d.state != DecisionState::Open {
        return Err(crate::error::Error::refused(format!("{} is {}: nothing to present", d.id, d.state.as_str())));
    }
    if let Some(g) = d.gate_for {
        return Err(crate::error::Error::refused(format!(
            "{} is a {g} gate: the owner passes it on the board or in a terminal",
            d.id
        )));
    }
    if ctx.session_id.is_none() {
        return Err(crate::error::Error::usage("present a question from inside a session"));
    }
    if !asked_or_joined(&*tx, &d, ctx.session_id.as_deref())? {
        let ev = ctx.event(ty::DECISION_JOINED).decision(&d.id).work(d.work_id.as_deref());
        emit(tx, ctx, ev.data(json!({"presented": true, "question": d.ask})))?;
    }
    Ok(d)
}

fn join(tx: &mut dyn Tx, ctx: &Ctx, d: &Decision, tool_use_id: Option<&str>, key: &str, question: &str) -> Result<()> {
    let ev = ctx.event(ty::DECISION_JOINED).decision(&d.id).work(d.work_id.as_deref());
    emit(tx, ctx, ev.data(json!({"ask_key": key, "tool_use_id": tool_use_id, "question": question})))?;
    Ok(())
}

/// A pop-up question's decision `what`: its header and the question, or the question alone.
pub fn popup_what(q: &Question) -> String {
    match q.header.as_deref().map(str::trim).filter(|h| !h.is_empty()) {
        Some(h) => format!("{h}: {}", clip(&q.question, 160)),
        None => clip(&q.question, 200),
    }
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
    let this_call: Vec<&AskRow> =
        asks.iter().filter(|a| a.tool_use.as_deref() == Some(tool_use_id) && a.session == ctx.session_id).collect();
    let Some(answers) = response.get("answers").and_then(Value::as_object).filter(|a| !a.is_empty()) else {
        // Closed without an answer: the questions this call opened are moot; the agent asks again if it must.
        for a in this_call.iter().filter(|a| a.opened) {
            if need_decision(&*tx, &a.decision)?.state == DecisionState::Open {
                super::decide::drop(tx, ctx, &a.decision, Some("the pop-up closed without an answer"))?;
            }
        }
        return Ok(vec![]);
    };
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
        // The pop-up's words: a joined question may word the decision differently.
        let mut id = None;
        for a in &this_call {
            let d = need_decision(&*tx, &a.decision)?;
            if a.question.as_deref().map(str::trim) == Some(text.trim()) || d.ask == text.trim() {
                id = Some(d.id);
                break;
            }
        }
        let Some(id) = id else { continue };
        let d = need_decision(&*tx, &id)?;
        if d.state != DecisionState::Open || d.gate_for.is_some() || done.contains(&d.id) {
            continue;
        }
        // The owner asked back ("what is cer 469?"): the decision stays open and the asker is told, never dropped.
        if super::decide::is_question_back(&d.options, &answer) {
            super::decide::tell_question_back(tx, ctx, &d, &answer)?;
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

/// Tells every session that joined or waits on `d` its answer, as a room message from loom, so it reaches the
/// session after its next tool call or prompt without it checking (CER-306). The answering session knows.
/// The sessions that joined or waited on `d`, but not its asker (who hears through the decision's own inbox item).
fn waiters(r: &dyn Reader, d: &Decision) -> Result<Vec<String>> {
    let q = EventQuery {
        kinds: vec![ty::DECISION_JOINED.into(), ty::DECISION_WAITING.into()],
        decision_id: Some(d.id.clone()),
        since: Some(d.opened_at),
        limit: Some(200),
        ..Default::default()
    };
    let mut out: Vec<String> = Vec::new();
    for s in r.events(&q)?.into_iter().filter_map(|e| e.session_id) {
        if Some(&s) != d.asked_by_session.as_ref() && !out.contains(&s) {
            out.push(s);
        }
    }
    Ok(out)
}

/// A decision others waited on was dropped, or its answer changed (final review F2): each joined or waiting session
/// is told once per change (once per event, as `after_apply` runs once for it), in fixed words, so none keeps waiting on an answer that won't come or acts on an old one.
pub fn tell_waiters(tx: &mut dyn Tx, ctx: &Ctx, d: &Decision, cause: &Event) -> Result<()> {
    let what = if cause.kind == ty::DECISION_DROPPED { "was dropped" } else { "has a new answer" };
    let text = format!("{} {what}: `loom decide show {}`; ask again if you still need it.", d.id, d.id);
    let loom = Ctx { session_id: None, run_id: None, ..ctx.clone() };
    for s in waiters(&*tx, d)? {
        if Some(&s) == ctx.session_id.as_ref() || tx.session(&s)?.is_none() {
            continue;
        }
        let post = super::msg::Post {
            kind: super::msg::Kind::Fyi,
            to: Some(s.clone()),
            text: text.clone(),
            work: d.work_id.clone(),
            ..Default::default()
        };
        if let Err(e) = super::msg::post(tx, &loom, &post) {
            eprintln!("loom: {} news not sent to {s}: {}", d.id, e.message);
        }
    }
    Ok(())
}

pub fn share_answer(tx: &mut dyn Tx, ctx: &Ctx, d: &Decision) -> Result<()> {
    let Some(answer) = &d.answer else { return Ok(()) };
    // The asker hears through the answer itself (an inbox item the plugin delivers as a prompt).
    let sessions = waiters(&*tx, d)?;
    let by = d.answer_from.as_ref().map(super::decide::describe).unwrap_or_else(|| "the owner".into());
    let mut told = std::collections::BTreeSet::new();
    for s in sessions {
        if Some(&s) == ctx.session_id.as_ref() || Some(&s) == d.asked_by_session.as_ref() || !told.insert(s.clone()) {
            continue;
        }
        let ev = ctx.event(ty::DECISION_SHARED).decision(&d.id).work(d.work_id.as_deref()).subject(s.clone());
        let fresh = emit(tx, ctx, ev.data(json!({"answer": answer})).dedupe(format!("shared:{}:{s}", d.id)))?;
        if fresh.is_none() || tx.session(&s)?.is_none() {
            continue;
        }
        let close = "You asked the same or waited on it: act on the answer; its asker closes it.";
        let text = format!("{} is answered: \"{answer}\" ({by}). It was: {}. {close}", d.id, d.what);
        let text: String = text.chars().take(super::msg::MAX_CHARS).collect();
        let post = super::msg::Post {
            kind: super::msg::Kind::Fyi,
            to: Some(s.clone()),
            text,
            work: d.work_id.clone(),
            ..Default::default()
        };
        let loom = Ctx { session_id: None, run_id: None, ..ctx.clone() };
        if let Err(e) = super::msg::post(tx, &loom, &post) {
            eprintln!("loom: {}'s answer not sent to {s}: {}", d.id, e.message);
        }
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

/// The answers to give Claude Code for these decisions, once every one is answered: one per question, in order.
pub fn answers_for(r: &dyn Reader, questions: &[Question], asked: &[Asked]) -> Result<Option<Vec<String>>> {
    let mut out = Vec::new();
    for a in asked.iter().take(questions.len()) {
        let d = need_decision(r, a.decision())?;
        match (&d.state, reask::owner_answer(&d)) {
            (DecisionState::Answered | DecisionState::Done, Some(ans)) => out.push(ans),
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

/// One card on the Now page: the decision, what each option means, who waits, and the plain-words context. The same
/// card shows the ask everywhere (CER-645): Now, the room, the decision and item pages, Home.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Card {
    #[serde(flatten)]
    pub row: super::home::DecisionRow,
    /// Each option's description, as the asking agent wrote it (empty when it wrote none); a merge gate's say what
    /// Approve and Hold do.
    pub descriptions: Vec<String>,
    /// The situation now, in the asker's words (`decide ask --situation`); a pop-up's question carries its own.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub situation: Option<String>,
    /// Why it matters: what breaks or waits. When the asker gave only a placeholder ("Nami's next step"), what waits
    /// on it from its item.
    pub why: String,
    /// The asker gave a real why (not a placeholder loom filled in).
    pub why_given: bool,
    /// The question as a headline: its topic and the sentence that asks (CER-645).
    pub headline: String,
    /// Where it comes from, out of the headline: "From Nami, CER-607 landing planning · distinct from D-999".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    /// The ask's words with loom commands taken out (they are in `for_agents`).
    pub ask_plain: String,
    /// Loom commands in the ask, its situation or its why: for agents, shown folded.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub for_agents: Vec<String>,
    /// How many times another session improved the question's words in place (`decide reword`).
    pub reworded: usize,
    /// Asked through AskUserQuestion (the session's turn waits on it) rather than `loom decide ask`.
    pub from_pop_up: bool,
    /// Sessions that asked the same question and wait on this answer, besides the asker.
    pub also_waiting: Vec<String>,
    /// One paragraph: who asks, on what, where that item stands.
    pub context: String,
    /// Who asks, by name.
    pub asker: String,
    /// A task's values, each copied on its own (CER-316).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<super::question::Field>,
    /// The text before and after the change it is about, shown side by side.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diff: Option<super::question::Diff>,
    /// How the asker checks a task once the owner says Done.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verify: Option<String>,
    /// A merge gate: what its PR gives you to judge.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gate: Option<super::ask_card::GateFacts>,
    /// A proposed plan: the items that approving it creates.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan: Option<super::proposal::PlanCard>,
    /// When you asked for a plainer explanation ("Explain more"), until the asker reworded it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub explain_asked: Option<Ts>,
    /// Your earlier answers on the same item, or to a decision it names.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub earlier: Vec<super::ask_card::Earlier>,
    /// Whether its asker is still there: "Its asker ended 30 Nov; the answer still reaches CER-525".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub liveness: Option<String>,
    /// Open past `ask_card::STILL_NEEDED_AFTER_SECS`: the card asks whether it is still needed (never a merge gate:
    /// only the owner's answer clears one).
    pub still_needed: bool,
    /// D-1023: a merge gate someone else passed or dropped ("passed by agent:main in s1"): it still waits on the
    /// owner's own answer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub passed_by: Option<String>,
    /// The owner's Hold (or other words) on such a gate, and whether the session behind its PR was told: "You said
    /// “Hold” · the builder was told".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub held: Option<Held>,
}

/// The owner's latest non-yes on a merge gate someone else passed: it stays on Needs you.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Held {
    pub said: String,
    pub at: Ts,
    /// A session was told; false: none holds its PR, so nobody was.
    pub told: bool,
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
    /// Sessions loom can't reach and sessions not answering a request (CER-311).
    pub reach: super::reach::Reach,
}

/// The card for one ask (CER-645): the one shape every page shows.
pub fn card(r: &dyn Reader, ctx: &Ctx, row: &super::home::DecisionRow) -> Result<Card> {
    use super::ask_card as ac;
    let mut row = row.clone();
    let d = row.decision.clone();
    // An ask with no item names one in its words: it is about that item.
    if row.work.is_none()
        && let Some(id) = ac::linked_item(r, &ctx.cfg.work.prefix, &format!("{} {}", d.what, d.ask))?
    {
        row.work = r.work(&id)?.map(|w| WorkRef::from(&w));
    }
    let brief = super::question::brief(r, &d.id)?;
    let joined = r.events(&EventQuery {
        decision_id: Some(d.id.clone()),
        kinds: vec![ty::DECISION_JOINED.into(), ty::DECISION_WAITING.into()],
        limit: Some(50),
        ..Default::default()
    })?;
    let mut also_waiting = Vec::new();
    for e in &joined {
        let Some(s) = e.session_id.as_deref().filter(|s| Some(*s) != d.asked_by_session.as_deref()) else {
            continue;
        };
        let name = r.session(s)?.map(|x| super::msg::session_label(&x)).unwrap_or_else(|| s.chars().take(8).collect());
        if !also_waiting.contains(&name) {
            also_waiting.push(name);
        }
    }
    let who = brief
        .handle
        .clone()
        .or_else(|| row.session_name.clone())
        .unwrap_or_else(|| if d.asked_by.starts_with("service:") { "loom".into() } else { "An agent".into() });
    let on = match &row.work {
        Some(w) => format!(" on {} \u{201c}{}\u{201d} ({})", w.id, w.title, w.stage.words()),
        None => String::new(),
    };
    let waits = if brief.from_pop_up { " and its turn waits on your answer" } else { "" };
    let context = format!("{who} asks{on}{waits}.");
    let gate = ac::gate_facts(r, ctx.cfg, &d)?;
    let given = d.unblocks.trim_end_matches('.').to_string();
    let (why, why_given) = if gate.is_some() {
        let pr = gate.as_ref().map(|g| g.pr_label.clone()).unwrap_or_default();
        let item = row.work.as_ref().map(|w| format!("{} \u{201c}{}\u{201d}", w.id, w.title)).unwrap_or_default();
        (format!("{item} can't merge {pr} until you pass this gate").trim().to_string(), true)
    } else if ac::placeholder_why(&given) {
        (ac::why_from_item(row.work.as_ref(), brief.from_pop_up), false)
    } else {
        (ac::without_commands(&given), true)
    };
    let plan = super::proposal::plan_card(r, ctx, &d)?;
    let (headline, origin) = match (&gate, &plan, &row.work) {
        (Some(g), ..) => (super::ask_card::gate_headline(g), Some(d.what.clone())),
        (None, Some(_), Some(w)) => (format!("Plan for \u{201c}{}\u{201d}", w.title), None),
        _ => ac::headline(&d.what, &d.ask),
    };
    let command = matches!(d.kind, DecisionKind::Command | DecisionKind::Task);
    let mut for_agents = Vec::new();
    for t in [Some(d.ask.as_str()), brief.situation.as_deref(), Some(d.unblocks.as_str())].into_iter().flatten() {
        for c in ac::agent_commands(t) {
            if !for_agents.contains(&c) {
                for_agents.push(c);
            }
        }
    }
    if command {
        for_agents.clear();
    }
    let plain = |t: &str| if command { t.to_string() } else { ac::without_commands(t) };
    let mut descriptions = brief.descriptions.clone();
    if gate.is_some() && descriptions.iter().all(|x| x.trim().is_empty()) {
        descriptions = d
            .options
            .iter()
            .map(|o| match o.to_lowercase().as_str() {
                "approve" => ac::GATE_APPROVE.to_string(),
                "hold" => ac::GATE_HOLD.to_string(),
                _ => String::new(),
            })
            .collect();
    }
    // Review S10: Hold promises the builder is told only when a live session holds the PR.
    if gate.is_some() && super::decide::hold_reaches(r, ctx, &d)?.is_none() {
        for (o, desc) in d.options.iter().zip(descriptions.iter_mut()) {
            if o.eq_ignore_ascii_case("hold") && desc.as_str() == ac::GATE_HOLD {
                *desc = ac::GATE_HOLD_NOBODY.to_string();
            }
        }
    }
    let passed_by = ac::passed_by(r, &d)?;
    let held = match &passed_by {
        Some(_) => r
            .events(&EventQuery {
                decision_id: Some(d.id.clone()),
                kinds: vec![ty::DECISION_NOTED.into()],
                newest_first: true,
                limit: Some(1),
                ..Default::default()
            })?
            .into_iter()
            .find(|e| e.data.get("held").and_then(|v| v.as_bool()) == Some(true))
            .map(|e| Held {
                said: e.data.get("note").and_then(|v| v.as_str()).unwrap_or_default().to_string(),
                at: e.ts,
                told: e.data.get("told").and_then(|v| v.as_bool()).unwrap_or(false),
            }),
        None => owner_held(r, &d)?,
    };
    if d.kind == DecisionKind::Task && descriptions.iter().all(|x| x.trim().is_empty()) {
        descriptions = d.options.iter().map(|o| super::ask_card::task_does(o, brief.verify.as_deref())).collect();
    }
    // A gate's explanation comes in its PR body: a body edited after the ask clears the mark.
    let mut explain_asked = brief.explain_asked;
    if let (Some(at), Some(g), Some(w)) = (explain_asked, &gate, d.work_id.as_deref()) {
        let edited = r.thread(w)?.into_iter().any(|t| t.kind == ThreadKind::PrBody && t.parent == g.pr_url && t.updated_at > at);
        if edited {
            explain_asked = None;
        }
    }
    Ok(Card {
        descriptions,
        situation: brief.situation.as_deref().map(plain),
        why,
        why_given,
        headline,
        origin,
        ask_plain: super::ask_card::without_origin(&plain(&d.ask)),
        for_agents,
        reworded: brief.rewordings.len(),
        from_pop_up: brief.from_pop_up,
        also_waiting,
        context,
        asker: who,
        fields: brief.fields.clone(),
        diff: brief.diff.clone(),
        verify: brief.verify.clone(),
        gate,
        plan,
        explain_asked,
        earlier: ac::earlier(r, &d)?,
        liveness: ac::liveness(r, ctx.now, &d)?,
        still_needed: d.state == DecisionState::Open
            && d.gate_for.is_none()
            && ctx.now.secs_since(d.opened_at) >= ac::STILL_NEEDED_AFTER_SECS,
        passed_by,
        held,
        row,
    })
}

/// The owner's own Hold (or other words that aren't a yes) on a merge gate whose PR is open: the card says so and
/// offers Approve again, no terminal supersede needed.
fn owner_held(r: &dyn Reader, d: &Decision) -> Result<Option<Held>> {
    let held = d.gate_for == Some(GateFor::Merge)
        && matches!(d.state, DecisionState::Answered | DecisionState::Done)
        && super::gate::answered_by_owner(d)
        && !d.answer.as_deref().is_some_and(|a| super::decide::gate_approves(d.kind, &d.options, a));
    let (Some(said), Some(at)) = (d.answer.clone(), d.answered_at) else { return Ok(None) };
    if !held || !super::gate::pr_open_for(r, d)? {
        return Ok(None);
    }
    // The latest of the answer and the owner's later words on it (a second Hold is a note).
    let q = EventQuery {
        decision_id: Some(d.id.clone()),
        kinds: vec![ty::DECISION_ANSWERED.into(), ty::DECISION_NOTED.into()],
        newest_first: true,
        limit: Some(20),
        ..Default::default()
    };
    let latest = r.events(&q)?.into_iter().find(|e| {
        e.kind == ty::DECISION_ANSWERED || e.data.get("held").and_then(|v| v.as_bool()) == Some(true)
    });
    let told = |e: &Event| e.data.get("told").and_then(|v| v.as_bool()).unwrap_or(false);
    Ok(Some(match latest {
        Some(e) if e.kind == ty::DECISION_NOTED => Held {
            said: e.data.get("note").and_then(|v| v.as_str()).unwrap_or_default().to_string(),
            at: e.ts,
            told: told(&e),
        },
        Some(e) => Held { said, at, told: told(&e) },
        None => Held { said, at, told: false },
    }))
}

/// The card for one decision by id, wherever the board shows it.
pub fn card_for(r: &dyn Reader, ctx: &Ctx, id: &str) -> Result<Card> {
    let d = need_decision(r, id)?;
    let work = match d.work_id.as_deref() {
        Some(w) => r.work(w)?.map(|w| WorkRef::from(&w)),
        None => None,
    };
    let session_name = d.asked_by_session.as_deref().map(|s| r.session(s)).transpose()?.flatten().and_then(|s| s.name);
    let owner_confirms = super::proposal::is_relayed(r, ctx, &d)?;
    card(r, ctx, &super::home::DecisionRow { decision: d, work, session_name, owner_confirms })
}

/// The owner's queue: every open ask, oldest first, each answerable where it is shown.
pub fn now(r: &dyn Reader, ctx: &Ctx) -> Result<Now> {
    let needs = super::home::needs_me(r, ctx)?;
    let mut cards = Vec::new();
    for row in &needs.decisions {
        cards.push(card(r, ctx, row)?);
    }
    let sync_stalled = crate::domain::ops::status::sync_stalled(r, ctx.cfg, ctx.now)?;
    let reach = super::reach::reach(r, ctx)?;
    Ok(Now { away: owner_away(r, ctx)?, presence: presence(r)?, cards, needs, sync_stalled, reach })
}
