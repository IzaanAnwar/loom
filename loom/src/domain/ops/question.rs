//! What every owner question carries: what it is and where it comes from, the situation now, why it
//! matters, and what each option does. `decide ask` and the AskUserQuestion bridge refuse a question without them,
//! and `decide reword` lets any session improve an open question instead of asking a copy. Cheap checks only: word
//! counts and ids, no model calls.

use serde::Serialize;
use serde_json::{Value, json};

use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::item_key::ItemKeys;
use crate::domain::model::*;
use crate::error::{Error, Result};
use crate::store::{EventQuery, Reader, Tx};

use super::{Ctx, emit, need_decision, settings};

pub const MIN_WORDS_KEY: &str = "cockpit.min_question_words";

/// Whether `text` says where a question comes from: an item id (`ITEM-12`), a decision (`D-12`), a Jira key
/// (`OPS-7`), a PR (`app#526`, a `/pull/` URL) or "from <Session>".
pub fn names_origin(keys: &ItemKeys, text: &str) -> bool {
    let lower = text.to_lowercase();
    let words: Vec<&str> =
        text.split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | ',' | ';' | ':')).collect();
    let pr = lower.split(|c: char| !(c.is_alphanumeric() || matches!(c, '-' | '#' | '/' | '.'))).any(|w| {
        w.split_once('#').is_some_and(|(r, n)| !r.is_empty() && n.starts_with(|c: char| c.is_ascii_digit()))
            || w.contains("/pull/")
    });
    let item_or_pr = pr || !keys.find(text).is_empty();
    // A decision or a Jira key: upper-case letters, a dash and a number (`D-12`, `OPS-7`).
    let key = text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-')).any(|w| {
        w.split_once('-').is_some_and(|(k, n)| {
            !k.is_empty()
                && k.len() <= 10
                && k.chars().all(|c| c.is_ascii_uppercase())
                && !n.is_empty()
                && n.chars().all(|c| c.is_ascii_digit())
        })
    });
    let from_session = words.windows(2).any(|p| {
        p[0].eq_ignore_ascii_case("from")
            && p[1].trim_matches(|c: char| !c.is_alphanumeric()).starts_with(char::is_uppercase)
    });
    item_or_pr || key || from_session
}

/// The parts of a `decide ask` as given, before the checks.
#[derive(Clone, Debug, Default)]
pub struct Parts {
    pub what: String,
    pub ask: String,
    pub why: String,
    pub situation: Option<String>,
    pub options: Vec<String>,
    pub does: Vec<String>,
    pub work: Option<String>,
}

const EXAMPLE: &str = "Example: loom decide ask \"From Hikari, ITEM-300 item 7: HSTS scope for the landing site\" \
\"Which names should HSTS cover now?\" \"Hikari's ITEM-300 PR waits on it\" --situation \"HSTS makes browsers always \
use HTTPS; one subdomain is HTTP-only by design\" --option \"Just the two names\" --does \"Adds the header to api and \
the site; nothing breaks\" --option \"All subdomains\" --does \"Also covers the HTTP-only one, which then stops \
working\"";

/// What a `decide ask` from an agent lacks of the four parts, one line each; empty when it has them all.
pub fn gaps(keys: &ItemKeys, p: &Parts) -> Vec<String> {
    let mut out = Vec::new();
    if p.what.trim().is_empty() {
        out.push("what this is and where it comes from (<WHAT>, or a `What:` section)".to_string());
    } else if p.work.is_none() && !names_origin(keys, &format!("{} {}", p.what, p.ask)) {
        out.push(
            "where it comes from: name its item (<KEY>-n), its PR (repo#n) or \"from <your session>\", or pass --work"
                .to_string(),
        );
    }
    if p.ask.trim().is_empty() {
        out.push("the question itself (<ASK>, or a `Question:` section)".to_string());
    }
    if p.situation.as_deref().is_none_or(|s| s.trim().is_empty()) {
        out.push("the situation now, in plain words (--situation, or a `Situation:` section)".to_string());
    }
    if p.why.trim().is_empty() {
        out.push(
            "why it matters: what breaks or waits (<UNBLOCKS>, --why, or a `Why it matters:` section)".to_string(),
        );
    }
    // The owner reads the what and the why; commands and loom's words go elsewhere (the situation or a
    // message to agents).
    for (part, text) in [("what", &p.what), ("why it matters", &p.why)] {
        let found = super::ask_card::lint(text);
        if !found.is_empty() {
            out.push(format!("plain words in {part}: it carries {}", found.join(", ")));
        }
    }
    if !p.options.is_empty() && (p.does.len() != p.options.len() || p.does.iter().any(|d| d.trim().is_empty())) {
        out.push(format!(
            "what each option does in practice: one --does after each --option ({} options, {} descriptions), or \
             `- <label>: <what it does>` lines under `Options:`",
            p.options.len(),
            p.does.iter().filter(|d| !d.trim().is_empty()).count()
        ));
    }
    out
}

/// The refusal for `gaps`.
pub fn missing_text(gaps: &[String]) -> String {
    format!("an owner question needs its context; missing: {}. {EXAMPLE}", gaps.join("; "))
}

/// A `--body-file` for a decision: labelled sections, each `Label:` at the start of a line, its text up to the next
/// label. `What:`, `Situation:`, `Why it matters:` (or `Why:`), `Question:` (or `Ask:`) and `Options:` with one
/// `- <label>: <what it does>` line per option.
pub fn parse_sections(body: &str, p: &mut Parts) {
    let mut current: Option<&str> = None;
    let mut buf: Vec<(String, String)> = Vec::new();
    for line in body.lines() {
        let head = line.split_once(':').map(|(h, rest)| (h.trim().to_lowercase(), rest.trim()));
        let label = head.as_ref().and_then(|(h, _)| match h.as_str() {
            "what" => Some("what"),
            "situation" => Some("situation"),
            "why it matters" | "why" => Some("why"),
            "question" | "ask" => Some("ask"),
            "options" => Some("options"),
            _ => None,
        });
        if let (Some(l), Some((_, rest))) = (label, head.as_ref()) {
            current = Some(l);
            buf.push((l.to_string(), rest.to_string()));
            continue;
        }
        if let (Some(_), Some(last)) = (current, buf.last_mut()) {
            last.1.push('\n');
            last.1.push_str(line);
        }
    }
    for (label, text) in buf {
        let text = text.trim().to_string();
        match label.as_str() {
            "what" if p.what.trim().is_empty() => p.what = text,
            "situation" if p.situation.is_none() => p.situation = Some(text),
            "why" if p.why.trim().is_empty() => p.why = text,
            "ask" if p.ask.trim().is_empty() => p.ask = text,
            "options" if p.options.is_empty() => {
                for l in text.lines().map(str::trim).filter_map(|l| l.strip_prefix(['-', '*'])) {
                    let (label, does) = l.split_once(':').unwrap_or((l, ""));
                    p.options.push(label.trim().to_string());
                    p.does.push(does.trim().to_string());
                }
            }
            _ => {}
        }
    }
}

/// Below this many words a pop-up question is refused; from here up to `cockpit.min_question_words` it is only
/// warned.
pub const WORD_FLOOR: u64 = 15;

/// What a pop-up question lacks: enough words to carry its context, and a description per option. Where it comes
/// from is loom's to say: the decision records the asking session's handle and its item.
pub fn pop_up_gaps(q: &super::cockpit::Question) -> Vec<String> {
    let n = pop_up_words(q);
    let mut out = Vec::new();
    if n < WORD_FLOOR {
        out.push(format!(
            "context: the question has {n} words, at least {WORD_FLOOR} carry what it is, the situation now and why \
             it matters"
        ));
    }
    let bare: Vec<&str> = q.options.iter().filter(|(_, d)| d.trim().is_empty()).map(|(l, _)| l.as_str()).collect();
    if !bare.is_empty() {
        out.push(format!("what each option does in practice (no description: \"{}\")", bare.join("\", \"")));
    }
    out
}

/// A pop-up question asked with fewer words than `min_words`: a note that the owner may need more, never a refusal.
pub fn pop_up_warning(min_words: u64, q: &super::cockpit::Question) -> Option<String> {
    let n = pop_up_words(q);
    (n >= WORD_FLOOR && n < min_words).then(|| {
        format!(
            "\"{}\" has {n} words; the owner usually needs about {min_words} (the situation now and why it matters)",
            q.question.chars().take(60).collect::<String>()
        )
    })
}

fn pop_up_words(q: &super::cockpit::Question) -> u64 {
    format!("{} {}", q.header.as_deref().unwrap_or(""), q.question).split_whitespace().count() as u64
}

pub fn pop_up_refusal(gaps: &[String]) -> String {
    format!(
        "loom: ask again with the context the owner needs; missing: {}. Example: \"From Hikari, ITEM-300 item 7 \
         (landing#131): HSTS makes browsers always use HTTPS. api and the site can take it now; one subdomain is \
         HTTP-only by design, so covering all of them would break it. Which names should it cover?\", and each \
         option's description says what happens if the owner picks it.",
        gaps.join("; ")
    )
}

/// The context of one decision as last worded: the situation and each option's description, from its asked and
/// reworded events.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Brief {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub situation: Option<String>,
    /// Each option's description (empty when none was given).
    pub descriptions: Vec<String>,
    /// Asked through AskUserQuestion rather than `loom decide ask`.
    pub from_pop_up: bool,
    /// The asking session's room handle at the time.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub handle: Option<String>,
    /// The decisions it follows (`--follows`, "follow-up to D-n"), and those it named or looked like.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub follows: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<String>,
    /// Each rewording, oldest first: who, when, and the text it replaced.
    pub rewordings: Vec<Rewording>,
    /// A task's structured values (a DNS record's name, type and value), each with its own Copy.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<Field>,
    /// The text before and after the change an approval is about, shown side by side.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diff: Option<Diff>,
    /// How the asking agent checks a task once the owner says Done (`decide ask --verify`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verify: Option<String>,
    /// The asking agent's check of a done task (`decide check`), the latest one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub check: Option<Check>,
    /// When the owner asked for a plainer explanation, until a rewording answers it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub explain_asked: Option<Ts>,
}

#[derive(Clone, Debug, PartialEq, Serialize, serde::Deserialize)]
pub struct Field {
    pub name: String,
    pub value: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, serde::Deserialize)]
pub struct Diff {
    pub before: String,
    pub after: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, serde::Deserialize)]
pub struct Check {
    pub passed: bool,
    pub note: String,
    pub by: String,
    pub at: Ts,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Rewording {
    pub at: Ts,
    pub by: String,
    pub before: Value,
}

fn text_of(v: &Value, k: &str) -> Option<String> {
    v.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
}

fn descriptions_of(v: &Value) -> Option<Vec<String>> {
    v.get("descriptions")
        .and_then(Value::as_array)
        .map(|a| a.iter().map(|x| x.as_str().unwrap_or("").to_string()).collect())
}

pub fn brief(r: &dyn Reader, id: &str) -> Result<Brief> {
    let events = r.events(&EventQuery {
        decision_id: Some(id.to_string()),
        kinds: vec![
            ty::DECISION_ASKED.into(),
            ty::DECISION_REWORDED.into(),
            ty::DECISION_CHECKED.into(),
            ty::DECISION_EXPLAIN.into(),
        ],
        ..Default::default()
    })?;
    let mut b = Brief::default();
    for e in events {
        if e.kind == ty::DECISION_EXPLAIN {
            b.explain_asked = Some(e.ts);
            continue;
        }
        if e.kind == ty::DECISION_REWORDED {
            b.explain_asked = None;
        }
        if e.kind == ty::DECISION_CHECKED {
            b.check = Some(Check {
                passed: e.data.get("passed").and_then(Value::as_bool).unwrap_or(false),
                note: text_of(&e.data, "note").unwrap_or_default(),
                by: text_of(&e.data, "handle").unwrap_or_else(|| e.actor_id.clone()),
                at: e.ts,
            });
            continue;
        }
        if e.kind == ty::DECISION_ASKED {
            b.fields = e.data.get("fields").cloned().and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default();
            b.diff = e.data.get("diff").cloned().and_then(|v| serde_json::from_value(v).ok());
            b.verify = text_of(&e.data, "verify");
            b.from_pop_up = e.data.get("via").and_then(Value::as_str) == Some("ask_tool");
            b.handle = text_of(&e.data, "handle");
            let ids = |k: &str| -> Vec<String> {
                e.data.get(k).cloned().and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default()
            };
            b.follows = ids("follows");
            b.links = ids("links");
        } else {
            let by = text_of(&e.data, "handle").unwrap_or_else(|| e.actor_id.clone());
            b.rewordings.push(Rewording { at: e.ts, by, before: e.data.get("before").cloned().unwrap_or_default() });
        }
        if e.data.get("situation").is_some() {
            b.situation = text_of(&e.data, "situation");
        }
        if let Some(d) = descriptions_of(&e.data) {
            b.descriptions = d;
        }
    }
    Ok(b)
}

/// What `decide reword` changes; unset fields stay as they are, and the option labels and any answer never change.
#[derive(Clone, Debug, Default)]
pub struct Reword {
    pub what: Option<String>,
    pub ask: Option<String>,
    pub why: Option<String>,
    pub situation: Option<String>,
    pub does: Vec<String>,
}

fn may_reword(r: &dyn Reader, ctx: &Ctx, d: &Decision) -> Result<bool> {
    if ctx.actor.kind != ActorKind::Agent || ctx.grant.is_some() {
        return Ok(true);
    }
    let Some(me) = ctx.session_id.as_deref() else { return Ok(false) };
    if super::cockpit::asked_or_joined(r, ctx.now, d, Some(me))? {
        return Ok(true);
    }
    let waits = r.events(&EventQuery {
        kinds: vec![ty::DECISION_WAITING.into()],
        decision_id: Some(d.id.clone()),
        session_id: Some(me.to_string()),
        limit: Some(1),
        ..Default::default()
    })?;
    let lead = r.session(me)?.is_some_and(|s| s.is_orchestrator)
        || super::room::supervisor(r, ctx.now)?.is_some_and(|s| s.session_id == me);
    Ok(!waits.is_empty() || lead)
}

/// Improves an open question's words and context in place: what a supervisor does instead of asking a
/// copy. Its asker, a session that joined or waits on it, the orchestrator or the supervisor may (final review F3:
/// not any session); the old text stays in the decision's history (`decision.reworded`).
pub fn reword(tx: &mut dyn Tx, ctx: &Ctx, id: &str, w: &Reword) -> Result<Decision> {
    let d = need_decision(&*tx, id)?;
    if !may_reword(&*tx, ctx, &d)? {
        return Err(Error::refused(format!(
            "{id} isn't this session's question: its asker, a session waiting on it, the orchestrator or the \
             supervisor rewords it. Tell them what to improve: `loom room say --to <who> \"...\"`"
        )));
    }
    if d.state != DecisionState::Open {
        return Err(Error::refused(format!("{id} is {}: only an open question is reworded", d.state)));
    }
    if d.gate_for.is_some() {
        return Err(Error::refused(format!(
            "{id} is a {} gate: loom writes its text from the PR and its checks",
            d.gate_for.map(|g| g.to_string()).unwrap_or_default()
        )));
    }
    let set = |v: &Option<String>| v.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    let flags = [("--what", &w.what), ("--ask", &w.ask), ("--why", &w.why), ("--situation", &w.situation)];
    let mut said: Vec<(&str, &str)> = flags.into_iter().filter_map(|(f, t)| t.as_deref().map(|t| (f, t))).collect();
    said.extend(w.does.iter().map(|x| ("--does", x.as_str())));
    super::decide::check_said(&said)?;
    if !w.does.is_empty() && w.does.len() != d.options.len() {
        return Err(Error::usage(format!(
            "{id} has {} options ({}); give one --does per option, in that order",
            d.options.len(),
            d.options.join(" · ")
        )));
    }
    let before = brief(&*tx, id)?;
    let (what, ask, why) = (set(&w.what), set(&w.ask), set(&w.why));
    let situation = set(&w.situation);
    if what.is_none() && ask.is_none() && why.is_none() && situation.is_none() && w.does.is_empty() {
        return Err(Error::usage("nothing to reword: give --what, --ask, --why, --situation or --does"));
    }
    // Review r1/r2 S6: the reworded question must carry its whole context on its own, a pop-up's header included.
    let does_after: Vec<String> = if w.does.is_empty() {
        before.descriptions.clone()
    } else {
        w.does.iter().map(|x| x.trim().to_string()).collect()
    };
    let will = Shape {
        pop_up: before.from_pop_up,
        what: what.clone().unwrap_or(d.what.clone()),
        ask: ask.clone().unwrap_or(d.ask.clone()),
        why: why.clone().unwrap_or(d.unblocks.clone()),
        situation: situation.clone().or(before.situation.clone()),
        options: d.options.clone(),
        does: does_after,
        work: d.work_id.clone(),
    };
    let missing = shape_gaps(&ItemKeys::load(ctx.cfg, &*tx)?, &will);
    if !missing.is_empty() {
        return Err(Error::usage(format!(
            "{id} reworded would lack its context, so it is not recorded: {}",
            missing.join("; ")
        )));
    }
    let handle = super::reask::handle_of(&*tx, ctx.session_id.as_deref())?;
    let mut data = json!({
        "what": what.clone().unwrap_or(d.what.clone()),
        "ask": ask.clone().unwrap_or(d.ask.clone()),
        "unblocks": why.clone().unwrap_or(d.unblocks.clone()),
        "handle": handle,
        "before": {"what": d.what, "ask": d.ask, "unblocks": d.unblocks, "situation": before.situation,
                   "descriptions": before.descriptions},
    });
    if let Some(s) = situation {
        data["situation"] = s.into();
    }
    if !w.does.is_empty() {
        data["descriptions"] = json!(w.does.iter().map(|x| x.trim()).collect::<Vec<_>>());
    }
    let mut ev = ctx.event(ty::DECISION_REWORDED).decision(&d.id).work(d.work_id.as_deref()).data(data);
    let asker = d.asked_by_session.as_deref();
    if asker.is_some() && asker != ctx.session_id.as_deref() {
        ev = ev.notify(asker);
    }
    emit(tx, ctx, ev)?;
    need_decision(&*tx, id)
}

/// A question's words and context, as the checks read them.
struct Shape {
    pop_up: bool,
    what: String,
    ask: String,
    why: String,
    situation: Option<String>,
    options: Vec<String>,
    does: Vec<String>,
    work: Option<String>,
}

/// A pop-up decision's header, from its `what` ("<header>: <the question, clipped>"); none when `what` is only the
/// clipped question. A `what` that is neither (a rewording's) counts as the header.
pub(crate) fn pop_up_header(what: &str, ask: &str) -> Option<String> {
    let clipped = |t: &str| t.trim_end_matches('…').trim_end().to_string();
    if let Some((h, rest)) = what.split_once(": ")
        && ask.starts_with(&clipped(rest))
    {
        return Some(h.to_string());
    }
    (!ask.starts_with(&clipped(what))).then(|| what.to_string())
}

fn shape_gaps(keys: &ItemKeys, s: &Shape) -> Vec<String> {
    if s.pop_up {
        let options =
            s.options.iter().enumerate().map(|(i, l)| (l.clone(), s.does.get(i).cloned().unwrap_or_default()));
        let q = super::cockpit::Question {
            question: s.ask.clone(),
            header: pop_up_header(&s.what, &s.ask),
            options: options.collect(),
            multi: false,
        };
        return pop_up_gaps(&q);
    }
    let p = Parts {
        what: s.what.clone(),
        ask: s.ask.clone(),
        why: s.why.clone(),
        situation: s.situation.clone(),
        options: s.options.clone(),
        does: s.does.clone(),
        work: s.work.clone(),
    };
    gaps(keys, &p)
}

/// The minimum words a pop-up question carries (`cockpit.min_question_words`).
pub fn min_words(r: &dyn Reader, cfg: &crate::config::Config) -> Result<u64> {
    settings::count(r, cfg, MIN_WORDS_KEY)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_origin_is_an_item_a_pr_or_a_session() {
        assert!(names_origin(&ItemKeys::new(["ITEM"]), "ITEM-300 item 7: HSTS"));
        assert!(names_origin(&ItemKeys::new(["ITEM"]), "landing#131 needs it"));
        assert!(names_origin(&ItemKeys::new(["ITEM"]), "see https://github.com/o/r/pull/12"));
        assert!(names_origin(&ItemKeys::new(["ITEM"]), "From Hikari: HSTS scope"));
        assert!(!names_origin(&ItemKeys::new(["ITEM"]), "from the board: which scope?"));
        assert!(!names_origin(&ItemKeys::new(["ITEM"]), "Which scope should HSTS cover?"));
        // A decision or a Jira key says where it comes from too.
        assert!(names_origin(&ItemKeys::new(["ITEM"]), "After D-12, which scope?"));
        assert!(names_origin(&ItemKeys::new(["ITEM"]), "OPS-7 asks: which scope?"));
    }

    #[test]
    fn a_body_file_gives_the_parts_as_labelled_sections() {
        let mut p = Parts::default();
        parse_sections(
            "What: From Sora, ITEM-12: the renewal notice\nSituation: auto-renew is off;\nthe log shows red.\n\
             Why it matters: customers think it failed\nQuestion: What should they see?\nOptions:\n\
             - Calm notice: replaces the red entry\n- Keep it: nothing changes\n",
            &mut p,
        );
        assert_eq!(p.what, "From Sora, ITEM-12: the renewal notice");
        assert_eq!(p.situation.as_deref(), Some("auto-renew is off;\nthe log shows red."));
        assert_eq!(p.ask, "What should they see?");
        assert_eq!(p.options, ["Calm notice", "Keep it"]);
        assert_eq!(p.does, ["replaces the red entry", "nothing changes"]);
        assert!(gaps(&ItemKeys::new(["ITEM"]), &p).is_empty(), "{:?}", gaps(&ItemKeys::new(["ITEM"]), &p));
    }

    #[test]
    fn every_missing_part_is_named() {
        let p =
            Parts { what: "Merge it".into(), ask: "Merge?".into(), options: vec!["Yes".into()], ..Default::default() };
        let g = gaps(&ItemKeys::new(["ITEM"]), &p).join(" | ");
        for part in ["where it comes from", "situation now", "why it matters", "what each option does"] {
            assert!(g.contains(part), "{part}: {g}");
        }
    }
}

const NAME_CHARS: usize = 60;

/// The ids `text` names bare (an item, a decision), each with what it is. An id is described when "(" follows
/// it, it sits inside parentheses after its description, or its own title follows it ("ITEM-5 Billing export").
/// Ids in `code` are commands, not prose, and are skipped.
pub fn bare_ids(r: &dyn Reader, text: &str) -> Result<Vec<(String, String)>> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for part in text.split('`').step_by(2) {
        for id in super::channel::mentions(part) {
            if seen.contains(&id) {
                continue;
            }
            seen.push(id.clone());
            let what = match r.work(&id)? {
                Some(w) => w.title,
                None => match r.decision(&id)? {
                    Some(d) => d.what,
                    None => continue,
                },
            };
            let what: String = what.split_whitespace().collect::<Vec<_>>().join(" ");
            if what.is_empty() || described(part, &id, &what) {
                continue;
            }
            let short = match what.char_indices().nth(NAME_CHARS) {
                Some((i, _)) => format!("{}…", what[..i].trim_end()),
                None => what,
            };
            out.push((id, short));
        }
    }
    Ok(out)
}

/// Every place `id` stands as a word in `text` already says what it is.
fn described(text: &str, id: &str, what: &str) -> bool {
    let head: String = what.chars().take(20).collect::<String>().to_lowercase();
    let mut any = false;
    for at in word_starts(text, id) {
        any = true;
        let before = text[..at].chars().next_back();
        let after = text[at + id.len()..].trim_start_matches([' ', ':', ']']);
        let titled = after.to_lowercase().starts_with(&head);
        if !after.starts_with('(') && before != Some('(') && !titled {
            return false;
        }
    }
    any
}

fn word_starts<'a>(text: &'a str, id: &'a str) -> impl Iterator<Item = usize> + 'a {
    text.match_indices(id).map(|(at, _)| at).filter(move |&at| {
        let before = text[..at].chars().next_back();
        let after = text[at + id.len()..].chars().next();
        !before.is_some_and(|c| c.is_alphanumeric() || c == '-') && !after.is_some_and(|c| c.is_ascii_digit())
    })
}

/// `text` with what each bare id is put next to it, once per id, outside `code`.
pub fn named(r: &dyn Reader, text: &str) -> Result<String> {
    let bare = bare_ids(r, text)?;
    if bare.is_empty() {
        return Ok(text.to_string());
    }
    let mut done: Vec<&str> = Vec::new();
    let mut out = String::with_capacity(text.len() + bare.len() * 40);
    for (i, part) in text.split('`').enumerate() {
        if i > 0 {
            out.push('`');
        }
        if i % 2 == 1 {
            out.push_str(part);
            continue;
        }
        let mut rest = part;
        loop {
            let next = bare
                .iter()
                .filter(|(id, _)| !done.contains(&id.as_str()))
                .filter_map(|(id, what)| word_starts(rest, id).next().map(|at| (at, id, what)))
                .min_by_key(|(at, _, _)| *at);
            let Some((at, id, what)) = next else { break };
            let end = at + id.len();
            out.push_str(&rest[..end]);
            out.push_str(&format!(" ({what})"));
            done.push(id);
            rest = &rest[end..];
        }
        out.push_str(rest);
    }
    Ok(out)
}
