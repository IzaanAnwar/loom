use std::collections::BTreeSet;

use serde_json::json;

use crate::domain::event::ty;
use crate::domain::input::DecisionAsk;
use crate::domain::model::*;
use crate::error::{Error, Result};
use crate::store::{DecisionQuery, EventQuery, Reader, Tx};

use super::{Ctx, Outcome, emit, need_decision, need_work};

/// `GET /api/decisions/:id/task`: an owner task as the board shows it, its body rendered (`html`) and as the plain
/// text its Copy button puts on the clipboard (`text`), and its attachments, text ones rendered the same way.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TaskView {
    pub id: String,
    pub html: String,
    pub text: String,
    pub files: Vec<TaskFile>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TaskFile {
    #[serde(flatten)]
    pub artefact: super::artefact::Artefact,
    /// Unset for an image, and for a text file too long to show inline (it downloads instead).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub html: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// The answers a task takes when its asker names none.
pub const TASK_OPTIONS: [&str; 3] = ["Sent", "Done", "Not now"];

pub fn ask(tx: &mut dyn Tx, ctx: &Ctx, input: &DecisionAsk) -> Result<Decision> {
    ask_with(tx, ctx, input, json!({}))
}

/// `ask`, with more fields on its `decision.asked` data (a plan proposal's plan and hash).
pub fn ask_with(tx: &mut dyn Tx, ctx: &Ctx, input: &DecisionAsk, extra: serde_json::Value) -> Result<Decision> {
    for (name, v) in [("what", &input.what), ("ask", &input.ask), ("unblocks", &input.unblocks)] {
        if v.trim().is_empty() {
            return Err(Error::usage(format!("a decision needs `{name}`")));
        }
    }
    if let Some(w) = &input.work_id {
        need_work(tx, w)?;
    }
    // CER-645: an ask with no item is about the one item its words name (review S6: only when they name exactly one;
    // otherwise the card links it for display only).
    let work_id = match &input.work_id {
        Some(w) => Some(w.clone()),
        None if input.gate_for.is_none() => {
            super::ask_card::sole_item(&*tx, &ctx.cfg.work.prefix, &format!("{} {}", input.what, input.ask))?
        }
        None => None,
    };
    let mut options = input.options.clone();
    if input.kind == DecisionKind::Task {
        // The body is copied out of the board and pasted elsewhere, so it is held to what a message may carry.
        if let Some(what) = crate::domain::mask::credential_in(&input.ask) {
            return Err(Error::refused(format!(
                "the task's body looks like it carries a credential ({what}); name where it lives instead"
            )));
        }
        if options.is_empty() {
            options = TASK_OPTIONS.iter().map(|o| o.to_string()).collect();
        }
    }
    let num = tx.max_decision_num()? + 1;
    let d = Decision {
        id: format!("D-{num}"),
        kind: input.kind,
        what: input.what.trim().to_string(),
        ask: input.ask.trim().to_string(),
        unblocks: input.unblocks.trim().to_string(),
        options,
        gate_for: input.gate_for,
        work_id,
        run_id: ctx.run_id.clone(),
        asked_by_session: ctx.session_id.clone(),
        asked_by: ctx.actor.id.clone(),
        opened_at: ctx.now,
        state: DecisionState::Open,
        answer: None,
        answered_by: None,
        answered_grant: None,
        answered_at: None,
        closed_at: None,
        stage: crate::domain::project::initial_stage(&ctx.actor.id, input.gate_for),
        reviewed_head: None,
        answer_from: None,
    };
    tx.insert_decision(&d, num)?;
    let ev = ctx.event(ty::DECISION_ASKED).decision(&d.id).work(d.work_id.as_deref());
    let mut data = json!({"kind": d.kind, "gate_for": d.gate_for});
    if let (Some(data), Some(extra)) = (data.as_object_mut(), extra.as_object()) {
        data.extend(extra.clone());
    }
    emit(tx, ctx, ev.data(data))?;
    let d = need_decision(tx, &d.id)?;
    super::room::route_to_supervisor(tx, ctx, &d)?;
    Ok(d)
}

/// The asker's word that a new decision is another question than `ids` (`--distinct-from`), kept as an event.
pub fn record_distinct(tx: &mut dyn Tx, ctx: &Ctx, d: &Decision, ids: &[String]) -> Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    let ev = ctx.event(ty::DECISION_DISTINCT).decision(&d.id).work(d.work_id.as_deref());
    emit(tx, ctx, ev.data(json!({"distinct_from": ids})))?;
    Ok(())
}

/// What `decide ask` adds to the decision (CER-306): the situation, each option's description, and the decisions
/// the asker says this is not.
#[derive(Clone, Debug, Default)]
pub struct AskContext {
    pub situation: Option<String>,
    pub does: Vec<String>,
    pub distinct_from: Vec<String>,
    /// CER-851: the decisions this one follows (`--follows`).
    pub follows: Vec<String>,
    /// A task's values the owner copies (CER-316).
    pub fields: Vec<super::question::Field>,
    /// How the asker checks the task once the owner says Done.
    pub verify: Option<String>,
    /// The before and after text an approval is about.
    pub diff: Option<super::question::Diff>,
}

const FIELDS_MAX: usize = 12;
const FIELD_CHARS: usize = 2000;
const DIFF_CHARS: usize = 20_000;

/// `NAME=VALUE` pairs, in order: a name is a short label, a value any text up to `FIELD_CHARS`.
pub fn parse_fields(raw: &[String]) -> Result<Vec<super::question::Field>> {
    if raw.len() > FIELDS_MAX {
        return Err(Error::usage(format!("a task carries at most {FIELDS_MAX} fields")));
    }
    raw.iter()
        .map(|f| {
            let (name, value) = f
                .split_once('=')
                .map(|(n, v)| (n.trim(), v.trim()))
                .filter(|(n, v)| !n.is_empty() && !v.is_empty() && n.chars().count() <= 40)
                .ok_or_else(|| {
                    Error::usage(format!("--field takes NAME=VALUE (a name of up to 40 characters), not {f:?}"))
                })?;
            if value.chars().count() > FIELD_CHARS {
                return Err(Error::usage(format!(
                    "the {name:?} field is over {FIELD_CHARS} characters; attach a file"
                )));
            }
            Ok(super::question::Field { name: name.to_string(), value: value.to_string() })
        })
        .collect()
}

/// Fields and a diff are shown on the board as they are, so nothing in them may look like a credential.
fn check_shown(extra: &AskContext) -> Result<()> {
    let texts = extra
        .fields
        .iter()
        .map(|f| format!("{}={}", f.name, f.value))
        .chain(extra.diff.iter().flat_map(|d| [d.before.clone(), d.after.clone()]))
        .chain(extra.verify.clone());
    for t in texts {
        if let Some(what) = crate::domain::mask::credential_in(&t) {
            return Err(Error::refused(format!(
                "a field, the diff or --verify looks like it carries a credential ({what}); the board never shows \
                 secrets. Ask the owner to paste it where it goes: `loom room secret --for <session> \"<what>\"`"
            )));
        }
    }
    if let Some(d) = &extra.diff
        && (d.before.chars().count() > DIFF_CHARS || d.after.chars().count() > DIFF_CHARS)
    {
        return Err(Error::usage(format!("a before/after text is at most {DIFF_CHARS} characters each")));
    }
    Ok(())
}

/// What `decide ask` did: a new decision, the one that already asks this (the asker's own, or the same question
/// the owner answered) with a line saying so, or a refusal naming the decision it repeats. A refusal is a value, not
/// an error, so the record that the asker waits on that decision commits with it (review r1 S3).
pub enum Asked {
    New(Decision),
    Existing(Decision, String),
    Refused(Decision, String),
}

/// `decide ask` (CER-306). An agent's question carries its four parts (what and where from, the situation, why it
/// matters, what each option does) or is refused (usage, exit 2) naming what is missing. A question matching an
/// open or recently answered decision is not asked again: the same question the owner answered (same words, options
/// and scope) hands back that decision; the asker's own open one is handed back; any other match is
/// `Refused` naming it, and the asker waits on it (the caller reports exit 3 once that is committed). Tasks and notes
/// are messages, not questions.
pub fn ask_owner(tx: &mut dyn Tx, ctx: &Ctx, input: &DecisionAsk, extra: &AskContext) -> Result<Asked> {
    let question = !matches!(input.kind, DecisionKind::Task | DecisionKind::Note);
    let agent = ctx.actor.kind == ActorKind::Agent;
    if agent && question {
        let parts = super::question::Parts {
            what: input.what.clone(),
            ask: input.ask.clone(),
            why: input.unblocks.clone(),
            situation: extra.situation.clone(),
            options: input.options.clone(),
            does: extra.does.clone(),
            work: input.work_id.clone(),
        };
        let gaps = super::question::gaps(&ctx.cfg.work.prefix, &parts);
        if !gaps.is_empty() {
            return Err(Error::usage(super::question::missing_text(&gaps)));
        }
    }
    let follows = existing(&*tx, &extra.follows)?;
    if follows.len() < extra.follows.len() {
        let unknown: Vec<&String> = extra.follows.iter().filter(|f| !follows.contains(f)).collect();
        return Err(Error::usage(format!("--follows names no decision: {unknown:?}")));
    }
    let mut links: Vec<String> = Vec::new();
    if agent && question {
        let new = super::reask::NewAsk {
            question: input.ask.clone(),
            text: format!("{}\n{}", input.what, input.ask),
            options: input.options.clone(),
            work: input.work_id.clone().or(super::cockpit::session_work(&*tx, ctx)?),
            distinct_from: extra.distinct_from.clone(),
            follows: follows.clone(),
        };
        if let Some(m) = super::reask::find(&*tx, ctx, &new)? {
            match super::cockpit::verdict(&*tx, ctx, &m, false, (&input.what, &input.ask))? {
                super::cockpit::Verdict::Link(_) => links.push(m.decision.id.clone()),
                super::cockpit::Verdict::Reuse(answer) => {
                    let line = format!("{} already asks this and the owner answered \"{answer}\"", m.decision.id);
                    return Ok(Asked::Existing(m.decision, line));
                }
                super::cockpit::Verdict::Join => {
                    let line = format!(
                        "you already asked this as {}; wait on it: `loom decide wait {}`",
                        m.decision.id, m.decision.id
                    );
                    return Ok(Asked::Existing(m.decision, line));
                }
                super::cockpit::Verdict::Refuse(why) => {
                    super::cockpit::wait_on(tx, ctx, &m.decision)?;
                    return Ok(Asked::Refused(m.decision, why));
                }
                // The earlier answer's scope doesn't cover this session: a question of its own for the owner.
                super::cockpit::Verdict::Open => {}
            }
        }
    }
    check_shown(extra)?;
    let mut data = json!({});
    if let Some(s) = extra.situation.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        data["situation"] = s.into();
    }
    if !extra.fields.is_empty() {
        data["fields"] = json!(extra.fields);
    }
    if let Some(v) = extra.verify.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        data["verify"] = v.into();
    }
    if let Some(d) = &extra.diff {
        data["diff"] = json!(d);
    }
    if !extra.does.is_empty() {
        data["descriptions"] = json!(extra.does.iter().map(|d| d.trim()).collect::<Vec<_>>());
    }
    if let Some(h) = super::reask::handle_of(&*tx, ctx.session_id.as_deref())? {
        data["handle"] = h.into();
    }
    if !links.is_empty() {
        data["links"] = json!(links);
    }
    if !follows.is_empty() {
        data["follows"] = json!(follows);
    }
    let d = ask_with(tx, ctx, input, data)?;
    record_distinct(tx, ctx, &d, &extra.distinct_from)?;
    Ok(Asked::New(d))
}

/// The ids in `ids` that name a decision, upper-cased, in order.
pub fn existing(r: &dyn Reader, ids: &[String]) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for id in ids {
        let id = id.trim().to_uppercase();
        if r.decision(&id)?.is_some() && !out.contains(&id) {
            out.push(id);
        }
    }
    Ok(out)
}

/// A gate is passed only by the owner, or by an agent under full access on the owner's behalf.
fn guard_gate<'a>(ctx: &Ctx<'a>, d: &Decision, verb: &str) -> Result<Ctx<'a>> {
    match d.gate_for {
        Some(gate) => ctx.as_owner(&format!("{} is a {} gate; only the owner can {verb} it", d.id, gate)),
        None => Ok(ctx.clone()),
    }
}

/// Tells the asking session, unless it is the one acting. CER-561: another agent closing or dropping it is no
/// "owner acted" news; the owner's own close is.
fn owner_event(ctx: &Ctx, d: &Decision, kind: &str) -> crate::domain::event::NewEvent {
    let ev = ctx.event(kind).decision(&d.id).work(d.work_id.as_deref());
    let asker = d.asked_by_session.as_deref();
    let closing = matches!(kind, ty::DECISION_DONE | ty::DECISION_DROPPED);
    let news = !closing || ctx.is_human() || ctx.on_behalf_of.is_some();
    if news && ctx.source != Source::Import && asker.is_some() && asker != ctx.session_id.as_deref() {
        ev.notify(asker)
    } else {
        ev
    }
}

const CONTEXT_CHARS: usize = 500;

/// How an answer reached loom beyond who gave it: an agent relaying the owner's words, and where they were said.
#[derive(Clone, Debug, Default)]
pub struct How {
    pub relayed: bool,
    pub context: Option<String>,
    /// CER-745: the PR head an owner proof was given for; that answer passes its merge gate at this head only.
    pub head: Option<String>,
}

pub fn answer(tx: &mut dyn Tx, ctx: &Ctx, id: &str, answer: &str) -> Result<Decision> {
    answer_with(tx, ctx, id, answer, &How::default())?
}

/// The provenance an answer by this caller carries: the surface, the session and its room handle, the context.
pub fn from_caller(tx: &dyn Reader, ctx: &Ctx, how: &How) -> Result<AnswerFrom> {
    let via = match ctx.source {
        Source::Ui => AnswerVia::Board,
        Source::Import => AnswerVia::Import,
        _ if ctx.actor.id == super::council::ACTOR => AnswerVia::Council,
        _ if ctx.actor.id == super::rule::ACTOR => AnswerVia::Rule,
        // CER-728: the owner's typing in a session's prompt, as the prompt hook records it.
        _ if ctx.is_human() && ctx.source == Source::Hook => AnswerVia::Prompt,
        _ if ctx.is_human() => AnswerVia::Terminal,
        _ => AnswerVia::Session,
    };
    let handle = match super::msg::me(tx, ctx)? {
        Some(m) => Some(super::msg::handle(tx, &m)?),
        None => None,
    };
    let context = how.context.as_deref().map(str::trim).filter(|c| !c.is_empty()).map(str::to_string);
    if context.as_ref().is_some_and(|c| c.chars().count() > CONTEXT_CHARS) {
        return Err(Error::usage(format!(
            "a context says where the owner said it: an id (M-n), a link or a short note, at most {CONTEXT_CHARS} \
             characters"
        )));
    }
    Ok(AnswerFrom {
        via,
        actor: ctx.actor.id.clone(),
        session_id: ctx.session_id.clone(),
        handle,
        relayed: how.relayed && !ctx.is_human(),
        context,
        head: how.head.clone(),
        replaced: None,
        reason: None,
    })
}

/// Yes or no, when an answer says one: "Approve", "ok, go" are yes; "Hold", "wait" are no.
pub fn polarity(answer: &str) -> Option<bool> {
    let first: String = answer.split_whitespace().next().unwrap_or_default().to_ascii_lowercase();
    let word = first.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '\'');
    const YES: [&str; 13] =
        ["approve", "approved", "yes", "y", "ok", "okay", "go", "ship", "proceed", "lgtm", "accept", "merge", "sure"];
    const NO: [&str; 12] =
        ["hold", "wait", "no", "n", "stop", "reject", "rejected", "block", "don't", "dont", "pause", "later"];
    if YES.contains(&word) {
        Some(true)
    } else if NO.contains(&word) {
        Some(false)
    } else {
        None
    }
}

/// The owner asked a question back instead of answering ("what is cer 469?"): the whole answer is one sentence that
/// starts with a question word and ends in a question mark, says no yes or no and names none of the options. An
/// answer that states a choice and then asks something ("Sectigo, it is cheaper. Any objection?") is an answer.
/// Never recorded as the answer (CER-503: D-622's answer was a question).
pub fn is_question_back(options: &[String], answer: &str) -> bool {
    const ASKING: [&str; 24] = [
        "what", "which", "why", "how", "who", "whom", "whose", "when", "where", "is", "are", "was", "were", "can",
        "could", "should", "would", "will", "do", "does", "did", "have", "has", "shall",
    ];
    let a = answer.trim();
    let Some(body) = a.strip_suffix('?') else { return false };
    let one_sentence = !body.contains(['.', '!', '?', ';', '\n']);
    let first = body.split_whitespace().next().unwrap_or_default().to_ascii_lowercase();
    one_sentence && ASKING.contains(&first.as_str()) && polarity(a).is_none() && pick(options, a).is_none()
}

/// Tells the session that asked `d` that the owner asked back instead of answering, so it clarifies and asks again;
/// the decision stays open.
pub(super) fn tell_question_back(tx: &mut dyn Tx, ctx: &Ctx, d: &Decision, asked: &str) -> Result<()> {
    let text = format!(
        "The owner asked back on {} instead of answering: \"{}\". It stays open: answer that, then improve the \
         question (`loom decide reword {}`) or ask again.",
        d.id,
        asked.trim(),
        d.id
    );
    tell_asker(tx, ctx, d, text, false).map(|_| ())
}

/// CER-645: the owner asks for a plainer explanation instead of answering ("Explain more"). The ask stays open,
/// marked "explanation asked", and its asker (for a merge gate, the session holding its PR) is told to reword it in
/// place; the rewording clears the mark. Only the owner asks it.
pub fn explain(tx: &mut dyn Tx, ctx: &Ctx, id: &str, note: Option<&str>) -> Result<Decision> {
    if !ctx.is_human() {
        return Err(Error::refused("only the owner asks for a plainer explanation (the board's Explain more)"));
    }
    let d = need_decision(&*tx, id)?;
    let gate_waiting = d.gate_for == Some(GateFor::Merge) && owner_must_pass(&*tx, ctx, &d)?;
    if d.state != DecisionState::Open && !gate_waiting {
        return Err(Error::refused(format!("{id} is {}: nothing to explain", d.state)));
    }
    let note = note.map(str::trim).filter(|n| !n.is_empty());
    let mut data = json!({});
    if let Some(n) = note {
        data["note"] = json!(n);
    }
    emit(tx, ctx, ctx.event(ty::DECISION_EXPLAIN).decision(&d.id).work(d.work_id.as_deref()).data(data))?;
    let said = note.map(|n| format!(" They wrote: \"{n}\".")).unwrap_or_default();
    let text = if d.gate_for.is_some() {
        format!(
            "The owner asked for a plainer explanation of {} before passing it.{said} Put a short plain summary of what \
             the PR changes and why at the top of its body (the gate card shows its first lines), and screenshots for a \
             UI change in the item's evidence; the gate stays open.",
            d.id
        )
    } else {
        format!(
            "The owner asked for a plainer explanation of {} before answering.{said} It stays open: reword it in place, \
             in plain words (what it is, why it matters, what each option does): `loom decide reword {} --what \
             \"...\" --why \"...\" --situation \"...\"`.",
            d.id, d.id
        )
    };
    tell_asker(tx, ctx, &d, text, true)?;
    need_decision(&*tx, id)
}

/// CER-626: the words that may stand beside a yes in an answer that passes a gate ("ok, go ahead").
const GATE_FILLER: [&str; 7] = ["it", "ahead", "please", "now", "fine", "good", "this"];

/// CER-626: an answer that turns a gate down: a no ("Hold", "wait") or "Not now".
fn refuses(text: &str) -> bool {
    polarity(text) == Some(false) || normalized(text).starts_with("not ")
}

/// CER-626: an answer that passes a gate: a plain yes ("Approve (Recommended)", "ok, go ahead"), one of the gate's
/// options word for word that isn't a no ("Publish the fix"), or, for a task, any report that isn't a no ("Done").
/// "Explain the changes and ask again" or "approve, but show me first" pass nothing: a merge waits on a yes.
pub fn gate_approves(kind: DecisionKind, options: &[String], answer: &str) -> bool {
    // A note in brackets ("Approve (owner via M-12)") is no part of the answer.
    let plain = |t: &str| -> String {
        let bare = t.split('(').next().unwrap_or_default();
        normalized(bare).split(' ').filter(|w| *w != "recommended").collect::<Vec<_>>().join(" ")
    };
    let said = plain(answer);
    let yes = |w: &str| polarity(w) == Some(true) || GATE_FILLER.contains(&w);
    let yes_only = said.split(' ').any(|w| polarity(w) == Some(true)) && said.split(' ').all(yes);
    // An approval's options pass only when they say yes; a decision's choices ("Publish the fix") pass unless a no.
    let passing = |o: &String| !refuses(o) && (kind != DecisionKind::Approval || polarity(o) == Some(true));
    let an_option = options.iter().any(|o| passing(o) && plain(o) == said);
    yes_only || an_option || (kind == DecisionKind::Task && !said.is_empty() && !refuses(answer))
}

/// CER-626: an answer to an open gate that neither passes it nor turns it down (a request for more) keeps it open.
fn asks_more_on_gate(d: &Decision, answer: &str) -> bool {
    let turned_down = refuses(answer) || pick(&d.options, answer).is_some_and(|i| refuses(&d.options[i]));
    d.state == DecisionState::Open
        && d.gate_for.is_some()
        && !gate_approves(d.kind, &d.options, answer)
        && !turned_down
}

/// Tells the session behind `d`: for a gate, its asker or the session holding its PR, whichever is live; else its
/// asker, else the caller.
/// For a gate, only a live session counts (`hold_reaches`): true means one got the message (re-review NEW-S1).
fn tell_asker(tx: &mut dyn Tx, ctx: &Ctx, d: &Decision, text: String, not_self: bool) -> Result<bool> {
    let to = match d.gate_for {
        Some(_) => hold_reaches(&*tx, ctx, d)?,
        None => d.asked_by_session.clone().or_else(|| ctx.session_id.clone()),
    };
    let Some(to) = to else { return Ok(false) };
    if (not_self && ctx.session_id.as_deref() == Some(to.as_str())) || tx.session(&to)?.is_none() {
        return Ok(false);
    }
    let loom = Ctx { session_id: None, run_id: None, ..ctx.clone() };
    let post = super::msg::Post {
        kind: super::msg::Kind::Fyi,
        to: Some(to),
        text,
        work: d.work_id.clone(),
        ..Default::default()
    };
    super::msg::post(tx, &loom, &post)?;
    Ok(true)
}

pub fn normalized(text: &str) -> String {
    text.to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Re-review F-S1: whether a second answer that repeats the standing one may turn it around: an opposite yes or no
/// ("No, my earlier yes was a mistake" after "Yes"), a no after a plain instruction, another option, other figures,
/// or a negating word the standing answer didn't say ("Yes was a mistake", "No, use the rewrite"). Words can't tell a
/// reversal from a side remark ("No rush", "not the green one"), so any new negation goes to the owner as a conflict:
/// a false conflict costs one look, a false note hides a changed answer. A yes before the standing words ("Sure, use
/// the blue palette") turns nothing around.
fn reverses(options: &[String], standing: &str, answer: &str) -> bool {
    const REVERSING: [&str; 11] =
        ["no", "not", "don", "dont", "never", "mistake", "instead", "wrong", "cancel", "undo", "unless"];
    let old = normalized(standing);
    let said_before = |w: &str| old.split(' ').any(|o| o == w);
    let words = normalized(answer).split(' ').any(|w| !said_before(w) && REVERSING.contains(&w));
    let flips = match (polarity(standing), polarity(answer)) {
        (Some(x), Some(y)) => x != y,
        (_, Some(false)) => true,
        _ => false,
    };
    let other_option = matches!((pick(options, standing), pick(options, answer)), (Some(x), Some(y)) if x != y);
    let (fa, fb) = (figures(standing), figures(answer));
    words || flips || other_option || (!fa.is_empty() && !fb.is_empty() && fa != fb)
}

/// Two answers that say the same thing: the same yes or no, else the same words.
pub fn same_answer(a: &str, b: &str) -> bool {
    match (polarity(a), polarity(b)) {
        (Some(x), Some(y)) => x == y,
        _ => normalized(a) == normalized(b),
    }
}

/// `same_answer`, or both pick the same one of the decision's options ("Yes, update the wording (Recommended)"
/// and "Update wording, owner via Hikari" say one thing), or the same words but for a typo (CER-561: "not sure
/// scheck once" relayed as "not sure, check once" was recorded as a conflict).
/// Two answers that say different things: they pick different options, say yes and no, or name different numbers,
/// versions or ids. Other words with none of these are no contradiction (CER-584).
pub fn contradicts(options: &[String], a: &str, b: &str) -> bool {
    let (fa, fb) = (figures(a), figures(b));
    if !fa.is_empty() && !fb.is_empty() && fa != fb {
        return true;
    }
    if let (Some(x), Some(y)) = (pick(options, a), pick(options, b)) {
        return x != y;
    }
    if let (Some(x), Some(y)) = (polarity(a), polarity(b)) {
        return x != y;
    }
    // One says yes or no and the other doesn't: a "yes" to an answer that picks an option agrees with it; any other
    // mix (yes after "not sure", no after an option) changes the answer.
    match (polarity(a), polarity(b)) {
        (Some(p), None) => !(p && pick(options, b).is_some()),
        (None, Some(p)) => !(p && pick(options, a).is_some()),
        _ => false,
    }
}

pub fn same_answer_to(options: &[String], a: &str, b: &str) -> bool {
    // Review r1 (F-50): two answers naming different options, or different numbers or ids, are different answers,
    // however close their letters.
    // Review r2: two answers that both name numbers, versions or ids name the same ones, even within one option
    // ("Deploy v1.2.3" and "Deploy v1.2.4"); naming one where the other names none is no clash.
    let (fa, fb) = (figures(a), figures(b));
    if !fa.is_empty() && !fb.is_empty() && fa != fb {
        return false;
    }
    if let (Some(x), Some(y)) = (pick(options, a), pick(options, b)) {
        return x == y;
    }
    if fa != fb {
        return false;
    }
    if let (Some(x), Some(y)) = (polarity(a), polarity(b)) {
        return x == y;
    }
    normalized(a) == normalized(b) || typo_apart(a, b)
}

/// The numbers, versions and ids an answer names, in order (a decision it cites as where the owner said it, `D-n`,
/// aside): these never differ by a typo.
fn figures(s: &str) -> Vec<String> {
    s.to_lowercase()
        .split(|c: char| !(c.is_alphanumeric() || c == '-' || c == '.'))
        .map(|w| w.trim_matches(|c| c == '.' || c == '-'))
        .filter(|w| w.chars().any(|c| c.is_ascii_digit()))
        .filter(|w| !w.strip_prefix("d-").is_some_and(|n| n.chars().all(|c| c.is_ascii_digit())))
        .map(str::to_string)
        .collect()
}

/// The same words in the same order, each equal or one slip apart (two for long words): a typo, not a change of mind.
pub fn typo_apart(a: &str, b: &str) -> bool {
    let (na, nb) = (normalized(a), normalized(b));
    let (wa, wb): (Vec<&str>, Vec<&str>) = (na.split(' ').collect(), nb.split(' ').collect());
    !na.is_empty()
        && wa.len() == wb.len()
        && wa.iter().zip(&wb).all(|(x, y)| {
            let n = x.chars().count().min(y.chars().count());
            x == y || (n >= 4 && edits(x, y) <= if n >= 8 { 2 } else { 1 })
        })
}

/// Levenshtein distance with adjacent swaps (optimal string alignment).
fn edits(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut d = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for j in 0..=b.len() {
        d[0][j] = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            d[i][j] = (d[i - 1][j] + 1).min(d[i][j - 1] + 1).min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                d[i][j] = d[i][j].min(d[i - 2][j - 2] + 1);
            }
        }
    }
    d[a.len()][b.len()]
}

/// The one option an answer names: every word of the option that carries meaning is in the answer, and their
/// yes or no don't disagree.
fn pick(options: &[String], answer: &str) -> Option<usize> {
    // CER-561: "Allow me read-only prod" relayed as "Allow <session> read-only prod checks" picks the same option.
    const FILLER: [&str; 16] =
        ["recommended", "the", "a", "an", "it", "yes", "no", "to", "and", "me", "my", "i", "we", "us", "our", "you"];
    let said: BTreeSet<String> = normalized(answer).split(' ').map(str::to_string).collect();
    let hits: Vec<usize> = options
        .iter()
        .enumerate()
        .filter(|(_, o)| !matches!((polarity(o), polarity(answer)), (Some(x), Some(y)) if x != y))
        .filter(|(_, o)| {
            let words: Vec<String> =
                normalized(o).split(' ').filter(|w| !FILLER.contains(w)).map(str::to_string).collect();
            !words.is_empty() && words.iter().all(|w| said.contains(w))
        })
        .map(|(i, _)| i)
        .collect();
    (hits.len() == 1).then(|| hits[0])
}

/// Answers an open decision. A second answer to one already answered is the same answer (nothing changes), the same
/// answer in other words or the standing answer and more (a `decision.noted` note, CER-584, F-S1), or a conflict:
/// recorded as a `decision.conflict` fact whoever gives it, and refused with the supersede command.
pub fn answer_with(tx: &mut dyn Tx, ctx: &Ctx, id: &str, answer: &str, how: &How) -> Result<Outcome<Decision>> {
    let d = need_decision(tx, id)?;
    if answer.trim().is_empty() {
        return Err(Error::usage("an empty answer"));
    }
    if d.state == DecisionState::Open && is_question_back(&d.options, answer) {
        if ctx.session_id != d.asked_by_session {
            tell_question_back(tx, ctx, &d, answer)?;
        }
        return Ok(Err(Error::refused(format!(
            "\"{}\" is a question, not an answer: {id} stays open and its asker is told, so it can clarify",
            answer.trim()
        ))));
    }
    // D-1023: a merge gate an agent, the council or a rule passed (or dropped) before gates became the owner's alone
    // still holds the merge (`gate::check`) and shows on Needs you; only the owner's own yes there takes its place.
    if owner_must_pass(&*tx, ctx, &d)? {
        return owner_passes(tx, ctx, &d, answer, how);
    }
    if d.state != DecisionState::Open {
        let standing = d.answer.clone().unwrap_or_default();
        if d.state == DecisionState::Dropped || d.answer.is_none() {
            return Ok(Err(Error::refused(format!("{id} is already {}", d.state))));
        }
        let worded_alike = normalized(&standing) == normalized(answer) || typo_apart(&standing, answer);
        if same_answer_to(&d.options, &standing, answer) && worded_alike {
            return Ok(Ok(d));
        }
        // CER-584, final review F-S1: a note only when the answers clearly agree: the same answer (or option) in other
        // words, or the new one saying the standing answer and more. Free text that merely names no other option is
        // a conflict for the owner to settle, not a note filed quietly.
        let says_standing = {
            let new: std::collections::BTreeSet<String> = normalized(answer).split(' ').map(str::to_string).collect();
            let old = normalized(&standing);
            !old.is_empty() && old.split(' ').all(|w| new.contains(w))
        };
        let agrees = same_answer_to(&d.options, &standing, answer) || says_standing;
        if agrees && !reverses(&d.options, &standing, answer) {
            let from = from_caller(&*tx, ctx, how)?;
            let data = json!({"note": answer.trim(), "standing": standing, "from": from});
            emit(tx, ctx, ctx.event(ty::DECISION_NOTED).decision(&d.id).work(d.work_id.as_deref()).data(data))?;
            return Ok(Ok(d));
        }
        let from = from_caller(&*tx, ctx, how)?;
        let data = json!({"answer": answer.trim(), "standing": standing, "standing_from": d.answer_from, "from": from});
        emit(tx, ctx, ctx.event(ty::DECISION_CONFLICT).decision(&d.id).work(d.work_id.as_deref()).data(data))?;
        let by = d.answer_from.as_ref().map(describe).unwrap_or_else(|| d.answered_by.clone().unwrap_or_default());
        return Ok(Err(Error::refused(format!(
            "{id} is already answered \"{standing}\" ({by}); \"{}\" disagrees and is recorded as a conflict. If the \
             owner changed their mind: `loom decide supersede {id} --answer \"{}\" --reason \"...\"`",
            answer.trim(),
            answer.trim()
        ))));
    }
    let ctx = &guard_gate(ctx, &d, "answer")?;
    super::skip_ci::guard_answer(&*tx, ctx, &d)?;
    guard_relay(&*tx, ctx, &d, how)?;
    guard_agent_gate(&*tx, ctx, &d, how, gate_approves(d.kind, &d.options, answer))?;
    if asks_more_on_gate(&d, answer) {
        let text = format!(
            "The owner didn't approve {} (\"{}\"): {}. It stays open: do what was asked, then ask again \
             (`loom decide reword {}`).",
            d.id,
            answer.trim(),
            d.what,
            d.id
        );
        let told =
            if tell_asker(tx, ctx, &d, text, true)? { "the session behind it is told" } else { "no session holds it" };
        return Ok(Err(Error::refused(format!(
            "\"{}\" doesn't approve {id}: the gate stays open and {told}. A yes passes it: answer \"Approve\" and put \
             anything else in --context",
            answer.trim()
        ))));
    }
    // Review S10: a Hold on a gate sync opened (nobody asked it) reaches the session holding its PR; whether a live
    // session got it is kept with the answer, so the card says so (re-review NEW-S1).
    let mut data = json!({"answer": answer.trim(), "from": from_caller(&*tx, ctx, how)?});
    if d.gate_for.is_some() && !gate_approves(d.kind, &d.options, answer) {
        // An asker hears the answer as every asker does (`cockpit::share_answer`) when it is live; otherwise (a gate
        // sync opened, an asker since gone) the session holding its PR is told here, and only one getting it counts
        // (third review S1).
        let asker_live = match d.asked_by_session.as_deref() {
            Some(s) => tx.session(s)?.is_some_and(|x| x.ended_at.is_none()),
            None => false,
        };
        let told = asker_live || {
            let text = format!(
                "The owner answered {} \"{}\": {}. It stays unmerged: wait for their note, or do what was asked.",
                d.id,
                answer.trim(),
                d.what
            );
            tell_asker(tx, ctx, &d, text, true)?
        };
        data["told"] = json!(told);
    }
    emit(tx, ctx, owner_event(ctx, &d, ty::DECISION_ANSWERED).outcome("ok").data(data))?;
    fold_twin(tx, ctx, &d, answer, how)?;
    Ok(Ok(need_decision(tx, id)?))
}

/// A merge gate answered (or dropped while its PR is open), but not by the owner, while merge gates are the owner's
/// alone: the owner's own answer is still needed. Only for the owner themselves (a human caller).
pub fn owner_must_pass(r: &dyn Reader, ctx: &Ctx, d: &Decision) -> Result<bool> {
    if !ctx.is_human() || d.gate_for != Some(GateFor::Merge) {
        return Ok(false);
    }
    if d.state == DecisionState::Dropped {
        return super::gate::dropped_but_holding(r, ctx, d);
    }
    if !matches!(d.state, DecisionState::Answered | DecisionState::Done) {
        return Ok(false);
    }
    // A Hold (the owner's own too) while its PR is open: the owner's Approve on Needs you passes it, no supersede.
    let approved = d.answer.as_deref().is_some_and(|a| gate_approves(d.kind, &d.options, a));
    if !approved && super::gate::pr_open_for(r, d)? {
        return Ok(true);
    }
    Ok(!super::gate::answered_by_owner(d) && super::settings::gates_owner_only(r, ctx.cfg)?)
}

/// Review S1: the owner answers a merge gate someone else passed or dropped. Only a yes replaces that answer and
/// lets the merge through; a question back, a Hold or other words keep the gate on Needs you, recorded as the owner's
/// note, and the session behind its PR is told.
fn owner_passes(tx: &mut dyn Tx, ctx: &Ctx, d: &Decision, answer: &str, how: &How) -> Result<Outcome<Decision>> {
    // Final review B1: every owner answer here (a question back, a Hold or note, a yes) is an owner act: proven
    // (D-648, Touch ID at a terminal; the board by its sign-in) before anything is written.
    let ctx = &guard_gate(ctx, d, "answer")?;
    let id = d.id.as_str();
    if is_question_back(&d.options, answer) {
        tell_question_back(tx, ctx, d, answer)?;
        return Ok(Err(Error::refused(format!(
            "\"{}\" is a question, not an answer: {id} still holds its merge and its PR's session is told",
            answer.trim()
        ))));
    }
    if !gate_approves(d.kind, &d.options, answer) {
        let text = format!(
            "The owner didn't approve {id} (\"{}\"): {}. It stays unmerged and waits on the owner: do what was asked \
             (a plainer PR body, screenshots, a fix), then wait for their Approve.",
            answer.trim(),
            d.what
        );
        let told = tell_asker(tx, ctx, d, text, true)?;
        let from = from_caller(&*tx, ctx, how)?;
        let data = json!({"note": answer.trim(), "standing": d.answer, "from": from, "held": true, "told": told});
        emit(tx, ctx, ctx.event(ty::DECISION_NOTED).decision(id).work(d.work_id.as_deref()).data(data))?;
        return Ok(Ok(need_decision(&*tx, id)?));
    }
    let reason = "the owner's own answer: merge gates are the owner's alone";
    if d.state != DecisionState::Dropped {
        return Ok(Ok(supersede(tx, ctx, id, answer, reason, how)?));
    }
    // A dropped gate has no answer to replace: the owner's yes answers it.
    let mut from = from_caller(&*tx, ctx, how)?;
    from.reason = Some(reason.to_string());
    let data = json!({"answer": answer.trim(), "from": from});
    emit(tx, ctx, owner_event(ctx, d, ty::DECISION_ANSWERED).outcome("ok").data(data))?;
    Ok(Ok(need_decision(&*tx, id)?))
}

/// Who a gate's Hold reaches: its asker, else the session holding its PR (for an agent-asked gate naming none, its
/// item's open PRs), a live one. None: nobody is told.
pub fn hold_reaches(r: &dyn Reader, ctx: &Ctx, d: &Decision) -> Result<Option<String>> {
    // The PR it names, else (an agent-asked gate) its item's open PRs.
    let prs: Vec<String> = match (super::gate::pr_of(&d.unblocks), d.work_id.as_deref()) {
        (Some(url), _) => vec![url.to_string()],
        (None, Some(w)) => r
            .prs(&crate::store::PrQuery {
                work_id: Some(w.to_string()),
                states: vec![PrState::Open, PrState::Draft],
                ..Default::default()
            })?
            .into_iter()
            .map(|p| p.url)
            .collect(),
        (None, None) => Vec::new(),
    };
    let mut holders = Vec::new();
    for url in &prs {
        if let Some(o) = super::claim::owner(r, ctx.now, ClaimKind::Pr, url)? {
            holders.push(o.claim.session_id);
        }
    }
    for s in d.asked_by_session.clone().into_iter().chain(holders) {
        if r.session(&s)?.is_some_and(|x| x.ended_at.is_none()) {
            return Ok(Some(s));
        }
    }
    Ok(None)
}

/// CER-561: one approval, one decision. A relayed answer whose context names another decision this session asked
/// (a pop-up the owner answered) with the same answer closes that one as carried over: the session doesn't close
/// both by hand, and nobody is pinged about the copy.
fn fold_twin(tx: &mut dyn Tx, ctx: &Ctx, d: &Decision, answer: &str, how: &How) -> Result<()> {
    let Some(context) = how.context.as_deref().filter(|_| how.relayed && !ctx.is_human()) else { return Ok(()) };
    let ids: Vec<String> = context
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
        .filter(|w| w.strip_prefix("D-").is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit())))
        .map(str::to_string)
        .collect();
    for id in ids.into_iter().filter(|x| *x != d.id) {
        let Some(t) = tx.decision(&id)? else { continue };
        let owners = super::reask::owner_answer(&t).is_some();
        let same = t
            .answer
            .as_deref()
            .is_some_and(|a| same_answer_to(&t.options, a, answer) || same_answer_to(&d.options, a, answer));
        if t.state == DecisionState::Answered
            && owners
            && same
            && t.asked_by_session == ctx.session_id
            && t.gate_for.is_none()
        {
            let ev = ctx.event(ty::DECISION_DONE).decision(&t.id).work(t.work_id.as_deref());
            emit(tx, ctx, ev.data(json!({"carried_to": d.id})))?;
        }
    }
    Ok(())
}

/// CER-503: an agent passing a gate under full access says why, so the gate shows it: the owner rule that covers it
/// or where the owner said yes (`--context`). A gate whose PR's council needs the owner (money or pricing UI) passes
/// only on the owner's own words relayed (`--relayed --context`), never on the grant alone: on 2026-11-23 three merge
/// gates of a PR whose council said "money and pricing UI is the owner's call" read "Approve (agent:main in Hoshi)".
fn guard_agent_gate(r: &dyn Reader, ctx: &Ctx, d: &Decision, how: &How, approves: bool) -> Result<()> {
    if d.gate_for.is_none() || ctx.actor.kind != ActorKind::Agent {
        return Ok(());
    }
    // CER-745 (D-1392): an agent's yes to any gate (an approving answer, a copied one, a supersede, a drop) is the
    // owner's only with their own proof, given in `proven::answer`: never on a grant, a rule or relayed words.
    if approves {
        return Err(Error::refused(format!(
            "{id} is a gate: an agent's yes passes it only with the owner's own confirmation, never on a grant or \
             relayed words. Run `loom decide answer {id} Approve` (no --relayed): loom asks the owner's system check \
             showing what it approves. Or the owner passes it on the board",
            id = d.id
        )));
    }
    // D-1023: every merge gate comes to the owner. With `gates.owner_only` on (the default) no agent passes one,
    // under full access or relaying: the owner approves it on the board's Needs you page or in a terminal.
    if d.gate_for == Some(GateFor::Merge) && super::settings::gates_owner_only(r, ctx.cfg)? {
        return Err(Error::refused(format!(
            "{id} is a merge gate, and merge gates are the owner's alone ({key} = on): the owner approves it on the \
             board's Needs you page or in a terminal. Wait for it: `loom decide wait {id}`",
            id = d.id,
            key = super::settings::GATES_OWNER_ONLY
        )));
    }
    let said = how.context.as_deref().is_some_and(|c| !c.trim().is_empty());
    if gate_needs_owner(r, ctx.cfg, d)? && !(how.relayed && said) {
        return Err(Error::refused(format!(
            "{id} needs the owner: its PR's council has a check only the owner passes (money or pricing UI). If the \
             owner said yes, relay their words: `loom decide answer {id} \"<the owner's words>\" --relayed --context \
             \"<where they said it>\"`",
            id = d.id
        )));
    }
    if !said {
        return Err(Error::refused(format!(
            "{id} is a gate: an agent passes it only saying why, so the gate shows it: `loom decide answer {id} \
             \"<answer>\" --context \"<the owner rule that covers it, or where the owner said yes>\"` (add \
             --relayed for the owner's own words)",
            id = d.id
        )));
    }
    Ok(())
}

/// The gate's PR has a council check only the owner passes, at its current head.
fn gate_needs_owner(r: &dyn Reader, cfg: &crate::config::Config, d: &Decision) -> Result<bool> {
    let Some(pr) = super::gate::pr_of(&d.unblocks).map(|u| r.pr(u)).transpose()?.flatten() else { return Ok(false) };
    let Some(work) = d.work_id.as_deref().or(pr.work_id.as_deref()).map(|w| r.work(w)).transpose()?.flatten() else {
        return Ok(false);
    };
    Ok(super::council::evaluate(r, cfg, &pr, &work, super::council::When::Merge)?.needs_owner)
}

/// The owner's rule (CER-306): a session asks and answers its own questions. Another session's question is the
/// owner's to answer; an agent answers it only relaying the owner's words, saying where they were said.
fn guard_relay(r: &dyn Reader, ctx: &Ctx, d: &Decision, how: &How) -> Result<()> {
    if ctx.actor.kind != ActorKind::Agent || ctx.grant.is_some() || d.asked_by_session.is_none() {
        return Ok(());
    }
    let said_where = how.context.as_deref().is_some_and(|c| !c.trim().is_empty());
    // CER-588: a relay that cites a scoped owner answer is checked against its scope, not trusted.
    if how.relayed
        && let Some(c) = how.context.as_deref()
        && let Some(refused) = super::grant_scope::relay_refusal(r, d, c)?
    {
        return Err(refused);
    }
    if super::cockpit::asked_or_joined(r, d, ctx.session_id.as_deref())? || (how.relayed && said_where) {
        return Ok(());
    }
    let asker = super::reask::handle_of(r, d.asked_by_session.as_deref())?.unwrap_or_else(|| "another session".into());
    Err(Error::refused(format!(
        "{} is {asker}'s question: only the owner answers it (the board's Now page, or a terminal). If the owner gave \
         you the answer, relay their words: `loom decide answer {id} \"<the owner's words>\" --relayed --context \
         \"<where they said it>\"`. If the owner answered the same question as another decision: `loom decide answer \
         {id} --from D-n`.",
        d.id,
        id = d.id
    )))
}

/// `decide answer D-n --from D-m` (CER-306): the owner answered the same question as D-m; D-n takes that answer,
/// marked as copied from its twin. Only when the two are one question (`reask::twins`), D-m's answer is the owner's
/// (or relayed with where they said it), the caller may answer D-n (`guard_relay`), and D-n has none yet: a twin's
/// answer never overrides one D-n already has, and records no conflict.
pub fn answer_from_twin(tx: &mut dyn Tx, ctx: &Ctx, id: &str, twin: &str, how: &How) -> Result<Decision> {
    let d = need_decision(&*tx, id)?;
    let t = need_decision(&*tx, twin)?;
    let ctx = &guard_gate(ctx, &d, "answer")?;
    guard_relay(&*tx, ctx, &d, how)?;
    // The same gate bar as a direct answer; the twin's own answer is the owner's word, so it is the reason shown.
    let copied = How {
        relayed: true,
        context: how.context.clone().or_else(|| Some(format!("the owner's answer to {twin}"))),
        head: None,
    };
    let (Some(answer), Some(source)) = (t.answer.clone(), t.answer_from.clone()) else {
        return Err(Error::refused(format!("{twin} has no answer to copy")));
    };
    guard_agent_gate(&*tx, ctx, &d, &copied, gate_approves(d.kind, &d.options, &answer))?;
    // Only the owner's word travels (review r1 S2): their own answer, or one relayed with where they said it.
    let owners = t.answered_by.as_deref() == Some(ctx.cfg.me.id.as_str())
        || (source.relayed && source.context.as_deref().is_some_and(|c| !c.trim().is_empty()));
    if !owners {
        return Err(Error::refused(format!(
            "{twin}'s answer \"{answer}\" is not the owner's ({}); only the owner's answer is copied",
            describe(&source)
        )));
    }
    if d.state != DecisionState::Open {
        return match &d.answer {
            Some(a) if same_answer_to(&d.options, a, &answer) => Ok(d),
            Some(a) => Err(Error::refused(format!("{id} already has its own answer \"{a}\"; nothing copied"))),
            None => Err(Error::refused(format!("{id} is already {}", d.state))),
        };
    }
    // Review PR #106 r1 A-S3: a scoped answer is copied only to a question its scope covers.
    if let Some(refused) =
        super::grant_scope::transfer_refusal(&*tx, &t.id, d.asked_by_session.as_deref(), &d.what, &d.ask)?
    {
        return Err(refused);
    }
    if !super::reask::twins(&*tx, ctx, &d, &t)? {
        return Err(Error::refused(format!(
            "{id} and {twin} don't look like the same question; relay the owner's words instead: `loom decide answer \
             {id} \"<the owner's words>\" --relayed --context \"<where they said it>\"`"
        )));
    }
    let mut from = source;
    from.context = Some(format!("copied from {twin}, the same question"));
    from.relayed = !ctx.is_human();
    from.session_id = ctx.session_id.clone();
    let data = json!({"answer": answer, "from": from, "duplicate_of": twin});
    emit(tx, ctx, owner_event(ctx, &d, ty::DECISION_ANSWERED).outcome("ok").data(data))?;
    need_decision(&*tx, id)
}

/// "owner on the board", "agent:main in Kaze (relaying the owner)", "the council at abc1234".
pub fn describe(f: &AnswerFrom) -> String {
    let who = match f.via {
        AnswerVia::Board => format!("{} on the board", f.actor),
        AnswerVia::Terminal => format!("{} in a terminal", f.actor),
        AnswerVia::Prompt => format!("{} typing in a session's prompt", f.actor),
        AnswerVia::Council => match f.head.as_deref() {
            Some(h) => format!("the council at {}", super::gate::short(h)),
            None => "the council".to_string(),
        },
        AnswerVia::Import => format!("{} (imported)", f.actor),
        AnswerVia::Rule => "an owner rule".to_string(),
        AnswerVia::Session => {
            let place = f.handle.clone().or_else(|| f.session_id.as_deref().map(|s| s.chars().take(8).collect()));
            match place {
                Some(p) => format!("{} in {p}", f.actor),
                None => f.actor.clone(),
            }
        }
    };
    let relayed = if f.relayed { " relaying the owner" } else { "" };
    match f.context.as_deref() {
        Some(c) => format!("{who}{relayed}, context {c}"),
        None => format!("{who}{relayed}"),
    }
}

/// Replaces the standing answer of an answered (or closed) decision, keeping the old one in the log: a decision
/// answered by mistake (the wrong session, the wrong number) or overtaken by the owner's later word. A gate's is the
/// owner's. An agent replaces another agent's answer, or the owner's only when relaying the owner with a context.
pub fn supersede(tx: &mut dyn Tx, ctx: &Ctx, id: &str, answer: &str, reason: &str, how: &How) -> Result<Decision> {
    let d = need_decision(tx, id)?;
    let ctx = &guard_gate(ctx, &d, "supersede")?;
    super::skip_ci::guard_answer(&*tx, ctx, &d)?;
    guard_relay(&*tx, ctx, &d, how)?;
    guard_agent_gate(&*tx, ctx, &d, how, gate_approves(d.kind, &d.options, answer))?;
    match d.state {
        DecisionState::Open => return Err(Error::usage(format!("{id} is open: answer it with `loom decide answer`"))),
        DecisionState::Dropped => return Err(Error::refused(format!("{id} was dropped; ask again instead"))),
        _ => {}
    }
    if answer.trim().is_empty() || reason.trim().is_empty() {
        return Err(Error::usage("supersede needs --answer and --reason"));
    }
    let owners = d
        .answer_from
        .as_ref()
        .is_some_and(|f| matches!(f.via, AnswerVia::Board | AnswerVia::Terminal | AnswerVia::Prompt))
        || d.answered_by.as_deref().is_some_and(|a| a == ctx.cfg.me.id);
    if owners && !ctx.is_human() && ctx.on_behalf_of.is_none() && !(how.relayed && how.context.is_some()) {
        return Err(Error::refused(format!(
            "{id} carries the owner's answer; an agent replaces it only relaying the owner's later word: add \
             --relayed --context <M-n or link where the owner said it>"
        )));
    }
    let mut from = from_caller(&*tx, ctx, how)?;
    from.replaced = d.answer.clone();
    from.reason = Some(reason.trim().to_string());
    let data = json!({"answer": answer.trim(), "replaced": d.answer, "reason": reason.trim(), "from": from});
    emit(tx, ctx, owner_event(ctx, &d, ty::DECISION_SUPERSEDED).outcome("ok").data(data))?;
    need_decision(tx, id)
}

/// Two places that disagree about one question: an answer given after the standing one that says otherwise, or two
/// decisions on the same item asking the same thing whose standing answers differ.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Conflict {
    pub kind: ConflictKind,
    pub decision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub other: Option<String>,
    pub what: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_id: Option<String>,
    pub standing: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub standing_from: Option<AnswerFrom>,
    pub other_answer: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub other_from: Option<AnswerFrom>,
    pub at: crate::clock::Ts,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictKind {
    /// A later answer disagreed with the standing one (refused and recorded).
    LaterAnswer,
    /// The same question on the same item answered differently in two decisions.
    SameQuestion,
}

const CONFLICT_DAYS: u64 = 30;

/// The open conflicts: a recorded `decision.conflict` on a decision still answered (not yet acted on) until it is
/// superseded or dropped, and standing answers that disagree on the same question while one is not acted on yet.
/// Newest first.
pub fn conflicts(r: &dyn Reader, now: crate::clock::Ts) -> Result<Vec<Conflict>> {
    let since = now.minus(std::time::Duration::from_secs(CONFLICT_DAYS * 86_400));
    let events = r.events(&EventQuery {
        kinds: vec![ty::DECISION_CONFLICT.into(), ty::DECISION_SUPERSEDED.into(), ty::DECISION_DROPPED.into()],
        since: Some(since),
        ..Default::default()
    })?;
    let mut out = Vec::new();
    // CER-572: where each decision was last superseded or dropped, read once instead of per conflict.
    let mut closed_at: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for (i, e) in events.iter().enumerate().filter(|(_, e)| e.kind != ty::DECISION_CONFLICT) {
        if let Some(id) = e.decision_id.as_deref() {
            closed_at.insert(id, i);
        }
    }
    for (i, ev) in events.iter().enumerate().filter(|(_, e)| e.kind == ty::DECISION_CONFLICT) {
        let Some(id) = ev.decision_id.as_deref() else { continue };
        let settled = closed_at.get(id).is_some_and(|&j| j > i);
        // A closed decision was acted on: its old disagreement is history, not something for the owner (CER-306).
        let Some(d) = r.decision(id)?.filter(|d| !settled && d.state == DecisionState::Answered) else { continue };
        let later = ev.data["answer"].as_str().unwrap_or_default();
        // Re-review r7: a later answer that turns the standing one around stays listed, whatever words they share.
        let agrees = |a: &str| same_answer_to(&d.options, a, later) && !reverses(&d.options, a, later);
        if d.answer.as_deref().is_some_and(agrees) {
            continue;
        }
        out.push(Conflict {
            kind: ConflictKind::LaterAnswer,
            decision: d.id.clone(),
            other: None,
            what: d.what.clone(),
            work_id: d.work_id.clone(),
            standing: d.answer.clone().unwrap_or_default(),
            standing_from: d.answer_from.clone(),
            other_answer: ev.data["answer"].as_str().unwrap_or_default().to_string(),
            other_from: serde_json::from_value(ev.data["from"].clone()).ok(),
            at: ev.ts,
        });
    }
    let answered = r.decisions(&DecisionQuery {
        states: vec![DecisionState::Answered, DecisionState::Done],
        answered_since: Some(since),
        ..Default::default()
    })?;
    let recent: Vec<&Decision> = answered.iter().filter(|d| d.answered_at.is_some_and(|a| a >= since)).collect();
    // CER-572: only the same question on the same item can conflict; compare within those groups, in the order
    // the pairs came before.
    let mut groups: std::collections::HashMap<(Option<&str>, String), Vec<usize>> = std::collections::HashMap::new();
    for (i, d) in recent.iter().enumerate() {
        groups.entry((d.work_id.as_deref(), normalized(&d.what))).or_default().push(i);
    }
    let mut pairs: Vec<(usize, usize)> = Vec::new();
    for idx in groups.values().filter(|v| v.len() > 1) {
        for (k, &i) in idx.iter().enumerate() {
            for &j in &idx[k + 1..] {
                pairs.push((i, j));
            }
        }
    }
    pairs.sort();
    for (i, j) in pairs {
        let (a, b) = (&recent[i], &recent[j]);
        {
            if a.state == DecisionState::Done && b.state == DecisionState::Done {
                continue;
            }
            let same_question = a.work_id == b.work_id && normalized(&a.what) == normalized(&b.what);
            let (Some(x), Some(y)) = (a.answer.as_deref(), b.answer.as_deref()) else { continue };
            if !same_question || same_answer_to(&a.options, x, y) {
                continue;
            }
            let (first, second) = if a.answered_at <= b.answered_at { (a, b) } else { (b, a) };
            out.push(Conflict {
                kind: ConflictKind::SameQuestion,
                decision: second.id.clone(),
                other: Some(first.id.clone()),
                what: second.what.clone(),
                work_id: second.work_id.clone(),
                standing: second.answer.clone().unwrap_or_default(),
                standing_from: second.answer_from.clone(),
                other_answer: first.answer.clone().unwrap_or_default(),
                other_from: first.answer_from.clone(),
                at: second.answered_at.unwrap_or(second.opened_at),
            });
        }
    }
    out.sort_by_key(|c| std::cmp::Reverse(c.at));
    Ok(out)
}

/// A decision's answers oldest first: the first answer and each one that replaced it, with where each came from.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AnswerStep {
    pub answer: String,
    pub by: String,
    pub at: crate::clock::Ts,
    pub from: AnswerFrom,
    pub kind: String,
}

pub fn history(r: &dyn Reader, id: &str) -> Result<Vec<AnswerStep>> {
    let events = r.events(&EventQuery {
        decision_id: Some(id.to_string()),
        kinds: vec![ty::DECISION_ANSWERED.into(), ty::DECISION_SUPERSEDED.into(), ty::DECISION_CONFLICT.into()],
        ..Default::default()
    })?;
    let mut out = Vec::new();
    for ev in events {
        let from = match serde_json::from_value::<AnswerFrom>(ev.data["from"].clone()) {
            Ok(f) => f,
            Err(_) => AnswerFrom {
                via: if ev.source == Source::Ui { AnswerVia::Board } else { AnswerVia::Session },
                actor: ev.actor_id.clone(),
                session_id: ev.session_id.clone(),
                handle: None,
                relayed: false,
                context: None,
                head: None,
                replaced: None,
                reason: None,
            },
        };
        let kind = match ev.kind.as_str() {
            ty::DECISION_SUPERSEDED => "superseded",
            ty::DECISION_CONFLICT => "conflict",
            _ => "answered",
        };
        out.push(AnswerStep {
            answer: ev.data["answer"].as_str().unwrap_or_default().to_string(),
            by: ev.actor_id.clone(),
            at: ev.ts,
            from,
            kind: kind.to_string(),
        });
    }
    Ok(out)
}

/// The orchestrator's word that this gate's PR passed review at its current head (`loom decide ready`): the
/// gate reaches the owner once that head's checks are green too.
pub fn ready(tx: &mut dyn Tx, ctx: &Ctx, id: &str, note: Option<&str>) -> Result<Decision> {
    let d = need_decision(tx, id)?;
    if d.state != DecisionState::Open {
        return Err(Error::refused(format!("{id} is already {}", d.state)));
    }
    let (Some(_), Some(work), Some(url)) = (d.stage, d.work_id.as_deref(), super::gate::pr_of(&d.unblocks)) else {
        return Err(Error::refused(format!("{id} is not a gate the sync opened; it is the owner's already")));
    };
    let Some(head) = tx.pr(url)?.and_then(|p| p.head_sha) else {
        return Err(Error::refused(format!("{url} has no synced head yet; run `loom sync gh --pr {url}` first")));
    };
    let data = json!({"via": "manual", "note": note.map(str::trim).filter(|n| !n.is_empty())});
    super::gate::reviewed(tx, ctx, &d, url, Some(&head), true, data)?;
    super::gate::restage(tx, ctx, work, Some(url))?;
    need_decision(tx, id)
}

pub fn done(tx: &mut dyn Tx, ctx: &Ctx, id: &str) -> Result<Decision> {
    let d = need_decision(tx, id)?;
    let ctx = &guard_gate(ctx, &d, "close")?;
    if !matches!(d.state, DecisionState::Open | DecisionState::Answered) {
        return Ok(d);
    }
    // CER-626: an open gate passes or holds by its answer; done would block or pass it without one.
    if d.state == DecisionState::Open && d.gate_for.is_some() {
        return Err(Error::refused(format!("{id} is a gate: answer it (Approve or Hold) instead of marking it done")));
    }
    // CER-306: closing a question nobody answered loses it (D-246/247/248 were closed so).
    if d.state == DecisionState::Open && d.kind != DecisionKind::Note && ctx.actor.kind == ActorKind::Agent {
        return Err(Error::refused(format!(
            "{id} has no answer, so it isn't done: record the owner's answer first (`loom decide answer {id} \"...\" \
             --relayed --context \"...\"`), or drop it with why (`loom decide drop {id} --reason \"...\"`)"
        )));
    }
    emit(tx, ctx, owner_event(ctx, &d, ty::DECISION_DONE))?;
    need_decision(tx, id)
}

/// The asking session's check of a task the owner marked done (CER-316): a pass closes it; a failure stays
/// answered and reaches the owner's desk with what the check saw, so the owner never takes Done for done. Only the
/// session that asked the task checks it (review S3: never a session that joined it, never a question or a gate),
/// and one answer's result is recorded and told once (S4): the owner hears a failure again only after answering
/// again.
pub fn check(tx: &mut dyn Tx, ctx: &Ctx, id: &str, passed: bool, note: &str) -> Result<Decision> {
    let d = need_decision(tx, id)?;
    let note = note.trim();
    if note.is_empty() {
        return Err(Error::usage("say what the check saw"));
    }
    if d.kind != DecisionKind::Task {
        return Err(Error::refused(format!("{id} is a {}: only a task is checked", d.kind.as_str())));
    }
    if d.gate_for.is_some() {
        return Err(Error::refused(format!("{id} is a gate: only the owner closes it")));
    }
    if ctx.session_id.is_none() || d.asked_by_session != ctx.session_id {
        return Err(Error::refused(format!("{id} is checked only by the session that asked it")));
    }
    if d.state != DecisionState::Answered {
        return Err(Error::usage(format!("{id} is {}: a check follows the owner's answer", d.state.as_str())));
    }
    if let Some(what) = crate::domain::mask::credential_in(note) {
        return Err(Error::refused(format!("the note looks like it carries a credential ({what})")));
    }
    let revision =
        format!("{}|{}", d.answered_at.map(|t| t.to_string()).unwrap_or_default(), d.answer.as_deref().unwrap_or(""));
    let handle = super::reask::handle_of(&*tx, ctx.session_id.as_deref())?;
    let ev = ctx
        .event(ty::DECISION_CHECKED)
        .decision(&d.id)
        .work(d.work_id.as_deref())
        .dedupe(format!("checked:{id}:{passed}:{revision}"))
        .data(
            json!({"passed": passed, "note": note, "handle": handle, "answer": d.answer, "answered_at": d.answered_at}),
        );
    if emit(tx, ctx, ev)?.is_none() {
        return Ok(d);
    }
    if passed {
        emit(tx, ctx, ctx.event(ty::DECISION_DONE).decision(&d.id).work(d.work_id.as_deref()))?;
    } else {
        let text = format!("{id}: my check after your Done failed: {note}");
        super::desk::say(tx, ctx, &text, d.work_id.as_deref(), Vec::new())?;
    }
    need_decision(tx, id)
}

pub fn drop(tx: &mut dyn Tx, ctx: &Ctx, id: &str, reason: Option<&str>) -> Result<Decision> {
    drop_with(tx, ctx, id, reason, &How::default())
}

/// A newer plan replaces the item's earlier ones, whoever proposed them: loom's own step, not a session hiding
/// another's question.
pub(super) fn drop_replaced(tx: &mut dyn Tx, ctx: &Ctx, id: &str, by: &str) -> Result<Decision> {
    let d = need_decision(tx, id)?;
    if !matches!(d.state, DecisionState::Open | DecisionState::Answered) {
        return Ok(d);
    }
    let ctx = &guard_gate(ctx, &d, "drop")?;
    emit(tx, ctx, owner_event(ctx, &d, ty::DECISION_DROPPED).data(json!({"reason": format!("replaced by {by}")})))?;
    need_decision(tx, id)
}

/// Drops a decision. An agent drops only a question its session asked or joined, unless it relays the owner's word
/// with where it was said (final review F3): one session never hides another's open question.
pub fn drop_with(tx: &mut dyn Tx, ctx: &Ctx, id: &str, reason: Option<&str>, how: &How) -> Result<Decision> {
    let d = need_decision(tx, id)?;
    let ctx = &guard_gate(ctx, &d, "drop")?;
    if !matches!(d.state, DecisionState::Open | DecisionState::Answered) {
        return Ok(d);
    }
    if ctx.actor.kind == ActorKind::Agent
        && ctx.grant.is_none()
        && d.asked_by_session.is_some()
        && !super::cockpit::asked_or_joined(&*tx, &d, ctx.session_id.as_deref())?
        && !(how.relayed && how.context.as_deref().is_some_and(|c| !c.trim().is_empty()))
    {
        let asker =
            super::reask::handle_of(&*tx, d.asked_by_session.as_deref())?.unwrap_or_else(|| "another session".into());
        return Err(Error::refused(format!(
            "{id} is {asker}'s question: only its asker, or the owner, drops it. If the owner said to drop it: `loom \
             decide drop {id} --reason \"...\" --relayed --context \"<where they said it>\"`"
        )));
    }
    // CER-626: dropping a gate lets its merge through, so an agent clears the same bar as a yes.
    guard_agent_gate(&*tx, ctx, &d, how, true)?;
    // D-1023: a merge gate's drop while its PR is open releases nothing; say what does instead of recording a no-op.
    if ctx.is_human()
        && d.gate_for == Some(GateFor::Merge)
        && super::settings::gates_owner_only(&*tx, ctx.cfg)?
        && super::gate::pr_open_for(&*tx, &d)?
    {
        return Err(Error::refused(format!(
            "{id} guards the merge of a PR that is still open, so dropping it changes nothing. Approve it to let the \
             merge go, or close the PR to clear this."
        )));
    }
    emit(tx, ctx, owner_event(ctx, &d, ty::DECISION_DROPPED).data(json!({"reason": reason})))?;
    need_decision(tx, id)
}

pub fn get(r: &dyn Reader, id: &str) -> Result<Decision> {
    need_decision(r, id)
}

pub fn list(r: &dyn Reader, q: &DecisionQuery) -> Result<Vec<Decision>> {
    r.decisions(q)
}

#[cfg(test)]
mod tests {
    /// CER-626: only a yes passes a gate.
    #[test]
    fn only_a_yes_passes_a_gate() {
        let opts = vec!["Approve".to_string(), "Hold".to_string()];
        for yes in ["Approve", "Approve (Recommended)", "ok, go ahead", "lgtm", "yes please"] {
            assert!(super::gate_approves(DecisionKind::Approval, &opts, yes), "{yes}");
        }
        for no in ["explain the changes and ask again", "Hold", "approve, but show me first", "show me the diff"] {
            assert!(!super::gate_approves(DecisionKind::Approval, &opts, no), "{no}");
        }
        let choices = ["Publish the fix".to_string(), "Not now".to_string()];
        assert!(super::gate_approves(DecisionKind::Decision, &choices, "Publish the fix"));
        assert!(!super::gate_approves(DecisionKind::Decision, &choices, "Not now"));
        assert!(super::gate_approves(DecisionKind::Task, &[], "Done"));
        assert!(!super::gate_approves(DecisionKind::Task, &[], "Not now"));
        let more = ["Approve".to_string(), "Explain the changes and ask again".to_string()];
        assert!(!super::gate_approves(DecisionKind::Approval, &more, "Explain the changes and ask again"));
        assert!(super::gate_approves(DecisionKind::Approval, &opts, "Approve (owner via M-12)"));
    }

    use super::*;

    /// D-110, 2026-11-07: two sessions relayed the owner's one answer in their own words; the board showed a conflict.
    #[test]
    fn a_question_back_is_not_an_answer() {
        let opts = vec!["Ship now (Recommended)".to_string(), "Wait".to_string()];
        assert!(is_question_back(&opts, "what is cer 469?"));
        assert!(is_question_back(&[], "Which tag does it go out with?"));
        assert!(!is_question_back(&opts, "ok, ship it?"), "a yes with a question mark is still a yes");
        assert!(!is_question_back(&opts, "Ship now?"), "it names an option");
        assert!(!is_question_back(&opts, "hold until Monday"));
        assert!(!is_question_back(&[], "Sectigo, it is cheaper. Any objection?"), "a choice, then a question");
        assert!(!is_question_back(&opts, "Let us hold for Monday, fine?"));
    }

    #[test]
    fn answers_that_pick_the_same_option_agree() {
        let options = vec!["Yes, update the wording (Recommended)".to_string(), "No, leave it".to_string()];
        let relayed = "Update wording (owner via AskUserQuestion to Hikari, 2026-11-07; also relayed via Sora M-89182)";
        assert!(same_answer_to(&options, &options[0], relayed));
        assert!(!same_answer_to(&options, &options[0], "No, leave it as it is"));
        assert!(!same_answer_to(&[], "Update the copy", "Keep the copy"));
    }
}
