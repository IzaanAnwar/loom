use std::collections::BTreeSet;

use serde_json::json;

use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::input::DecisionAsk;
use crate::domain::item_key::ItemKeys;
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
    if input.gate_for == Some(GateFor::Merge) {
        return Err(Error::refused(format!(
            "merges ask nobody: {}. Where a PR stands: `loom gate check --pr <url> --before merge`",
            super::merge::GATES_GONE
        )));
    }
    if let Some(w) = &input.work_id {
        need_work(tx, w)?;
    }
    // An ask with no item is about the one item its words name (only when they name exactly one;
    // otherwise the card links it for display only).
    let work_id = match &input.work_id {
        Some(w) => Some(w.clone()),
        None if input.gate_for.is_none() => {
            super::ask_card::sole_item(&*tx, &ItemKeys::load(ctx.cfg, &*tx)?, &format!("{} {}", input.what, input.ask))?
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
        stage: None,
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

/// What `decide ask` adds to the decision: the situation, each option's description, and the decisions
/// the asker says this is not.
#[derive(Clone, Debug, Default)]
pub struct AskContext {
    pub situation: Option<String>,
    pub does: Vec<String>,
    pub distinct_from: Vec<String>,
    /// The decisions this one follows (`--follows`).
    pub follows: Vec<String>,
    /// A task's values the owner copies.
    pub fields: Vec<super::question::Field>,
    /// How the asker checks the task once the owner says Done.
    pub verify: Option<String>,
    /// The before and after text an approval is about.
    pub diff: Option<super::question::Diff>,
    /// The asker's word that this is critical (`--critical "<why>"`): it waits.
    pub critical: Option<String>,
    /// The code-only kind the asker calls this (`--routine <kind>`, one of `ROUTINE_KINDS`): loom may answer it.
    pub routine: Option<String>,
    /// The text of the ask's body file, scanned with the rest.
    pub body: Option<String>,
    /// About how many minutes the owner needs for it (`--minutes`), shown on Needs you.
    pub minutes: Option<u32>,
    /// What happens while it waits (`--if-waits`), shown on Needs you.
    pub if_waits: Option<String>,
    /// When it stops mattering (`--until`): past this, Needs you closes it as stale.
    pub until: Option<Ts>,
    /// The PR it asks to merge or look at (`--pr`): Needs you shows that PR's readiness on it, folds it into the PR's
    /// Merge row, and closes it once the PR merges or closes.
    pub pr: Option<String>,
    /// A script the owner runs with one button (`--run`): its path, checked to exist; the row runs it under his
    /// Touch ID, only while its contents are what was asked.
    pub run: Option<String>,
    /// A loom setting the owner applies with one button (`--apply key=value`).
    pub apply: Option<String>,
    /// The folder the asker asked from: a `--run` script runs there.
    pub run_cwd: Option<String>,
    /// What else the asker weighed, and why not (`principles.first_principles`).
    pub alternatives: Option<String>,
    /// What stops an agent doing it itself (`principles.no_self_limits`).
    pub why_not_agent: Option<String>,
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

/// The asker's own words are stored and shown on the board, so one that carries a credential is refused, showing it
/// masked. `said`: each flag or argument and its text.
pub(crate) fn check_said(said: &[(&str, &str)]) -> Result<()> {
    for (flag, text) in said {
        if let Some(what) = crate::domain::mask::credential_in(text) {
            let shown = super::mistake::scrub(&crate::domain::mask::mask_command(text), 300);
            return Err(Error::refused(format!(
                "{flag} looks like it carries a credential ({what}): \"{shown}\". loom stores none: say the command \
                 and its error with the secret left out, and name where it lives"
            )));
        }
    }
    Ok(())
}

/// Every text of an ask its asker wrote: its three parts, options and their effects, and the context flags. A
/// task's body is checked where it is stored, with its own wording.
fn said_in<'a>(input: &'a DecisionAsk, extra: &'a AskContext) -> Vec<(&'static str, &'a str)> {
    let mut said = vec![("<what>", input.what.as_str()), ("<why>", input.unblocks.as_str())];
    if input.kind != DecisionKind::Task {
        said.push(("<ask>", input.ask.as_str()));
    }
    said.extend(input.options.iter().map(|o| ("--option", o.as_str())));
    said.extend(extra.does.iter().map(|d| ("--does", d.as_str())));
    let flags = [
        ("--situation", &extra.situation),
        ("--alternatives", &extra.alternatives),
        ("--why-not-agent", &extra.why_not_agent),
        ("--critical", &extra.critical),
        ("--apply", &extra.apply),
    ];
    said.extend(flags.into_iter().filter_map(|(f, t)| t.as_deref().map(|t| (f, t))));
    said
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
/// an error, so the record that the asker waits on that decision commits with it.
pub enum Asked {
    New(Decision),
    Existing(Decision, String),
    Refused(Decision, String),
    /// Not critical: answered at once with its recommended option (`auto_decide`).
    Decided(Decision, String),
}

/// The setting: agents' routine asks are decided at once.
pub const CRITICAL_ONLY: &str = "decide.critical_only";

/// The code-only kinds of ask loom answers for the owner (`--routine <kind>`); any other ask waits for him.
pub const ROUTINE_KINDS: [&str; 9] =
    ["naming", "structure", "style", "tests", "refactor", "perf", "docs", "design", "order"];

/// What each routine kind covers, for the refusal that lists them.
const ROUTINE_KINDS_TEXT: &str = "naming, structure, style, tests, refactor, perf (performance), docs, design \
     (internal code design or approach within the repo) or order (the order of work items)";

/// How `auto_decide`'s answer context starts.
const ROUTINE_WHY: &str = "routine (";

/// The kind the digest shows for an auto-answer recorded before asks named one.
const UNSPECIFIED: &str = "unspecified";

/// The routine kind `label` names, or a usage error listing the kinds.
pub fn routine_kind(label: &str) -> Result<&'static str> {
    let label = label.trim().to_ascii_lowercase();
    ROUTINE_KINDS.into_iter().find(|k| *k == label).ok_or_else(|| {
        Error::usage(format!(
            "--routine takes a code-only kind: {ROUTINE_KINDS_TEXT}. Anything else (people, access, money, \
             messages that leave loom) is --critical \"<why>\""
        ))
    })
}

/// Whole words that make an ask critical.
const CRITICAL_WORDS: &str = "prod drop drops dropping users database databases wipe rebase grant grants everyone \
     ship email emails slack tweet post money pay payout funds funding secret secrets legal vendor vendors \
     admin admins administrator revoke revoked token tokens public publicly subscription subscriptions org orgs \
     organization organisation 2fa mfa sso env firewall cancel seat seats license licence licensing budget buy \
     collaborator collaborators maintainer maintainers ownership nuke bypass archive live open-source gdpr privacy";

/// Stems that make an ask critical at the start of a word.
const CRITICAL_STEMS: &str = "production migrat delet truncat purg destroy irreversib eras backup credential \
     password rotat billing invoice stripe refund pric payment spend charg publish announc permission deploy releas \
     customer contract upload invit force-push purchas offboard";

/// Phrases that make an ask critical.
const CRITICAL_PHRASES: &str = "force push|git log|git history|rewrite history|rewritten history|api key|api keys|\
     api token|access token|private key|ssh key|to main|into main|to master|into master|main branch|go live|to live|\
     on live|live database|live site|admin on|admin access|admin rights|access to|release tag|git tag|public repo|\
     repo public|make it public|write access|read access|push access|from the org|from the team|off the team|\
     to the team|upgrade the plan|downgrade the plan|paid plan|team plan|repo private|make it private|open source|\
     branch protection|dns record|dns records|point dns";

/// The critical word, stem or phrase `text` holds, or a `$` in it, if any.
pub fn critical_stem(text: &str) -> Option<&'static str> {
    if text.contains('$') {
        return Some("$");
    }
    let text = text.to_lowercase();
    let words: Vec<&str> =
        text.split(|c: char| !(c.is_alphanumeric() || c == '-' || c == '_')).filter(|w| !w.is_empty()).collect();
    let joined = format!(" {} ", words.join(" "));
    let word = CRITICAL_WORDS.split_whitespace().find(|c| words.contains(c));
    let stem = || CRITICAL_STEMS.split_whitespace().find(|c| words.iter().any(|w| w.starts_with(c)));
    let phrase = || CRITICAL_PHRASES.split('|').find(|p| joined.contains(&format!(" {p} ")));
    word.or_else(stem).or_else(phrase)
}

/// An ask loom may sort into critical or routine: a decision or approval that gates nothing.
fn sortable(input: &DecisionAsk) -> bool {
    input.gate_for.is_none() && matches!(input.kind, DecisionKind::Decision | DecisionKind::Approval)
}

/// Why an agent's ask waits for the owner, or `None` when loom may decide it. Gates, commands, tasks and notes
/// always wait; a question waits unless the asker names a routine kind and no field holds a critical stem.
pub fn critical_why(input: &DecisionAsk, extra: &AskContext) -> Option<String> {
    if let Some(g) = input.gate_for {
        return Some(format!("a {g} gate"));
    }
    if matches!(input.kind, DecisionKind::Command | DecisionKind::Task | DecisionKind::Note) {
        return Some(format!("a {} for the owner", input.kind));
    }
    if let Some(why) = extra.critical.as_deref().map(str::trim).filter(|w| !w.is_empty()) {
        return Some(format!("marked critical: {why}"));
    }
    if extra.routine.as_deref().is_none_or(|k| routine_kind(k).is_err()) {
        return Some("not one of the routine kinds".into());
    }
    let fields = [&input.what, &input.ask, &input.unblocks].into_iter().map(String::as_str);
    let rest = [&extra.situation, &extra.body].into_iter().flatten().chain(&extra.does).map(String::as_str);
    let text: Vec<&str> = fields.chain(rest).chain(input.options.iter().map(String::as_str)).collect();
    critical_stem(&text.join("\n")).map(|s| format!("it names \"{s}\""))
}

/// Answers a routine ask of `kind` with its first option, as loom, and records it for the owner's digest.
fn auto_decide(tx: &mut dyn Tx, ctx: &Ctx, d: &Decision, kind: &str) -> Result<Decision> {
    let option = d.options.first().cloned().ok_or_else(|| Error::internal("an auto-decided ask has no option"))?;
    let why = format!(
        "{ROUTINE_WHY}{kind}, the asker's word), so its recommended option stands; the owner reads it in the digest"
    );
    let loom = super::gate::loom_ctx(tx, ctx)?;
    let how = How { relayed: false, context: Some(why.clone()), head: None };
    answer_with(tx, &loom, &d.id, &option, &how)??;
    let ev = loom.event(ty::DECISION_AUTO).decision(&d.id).work(d.work_id.as_deref());
    emit(tx, &loom, ev.data(json!({"option": option, "asked_by": d.asked_by, "kind": kind, "why": why})))?;
    need_decision(tx, &d.id)
}

/// One ask loom decided for the owner, for `loom decide digest`.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct AutoDecided {
    pub id: String,
    pub what: String,
    pub option: String,
    /// The routine kind its asker named.
    pub kind: String,
    pub asked_by: String,
    pub at: Ts,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub work_id: Option<String>,
    /// What else the asker weighed, and why not (`--alternatives`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alternatives: Option<String>,
}

/// The `--alternatives` an ask was made with.
fn alternatives_of(r: &dyn Reader, id: &str) -> Result<Option<String>> {
    let q = EventQuery { decision_id: Some(id.into()), kinds: vec![ty::DECISION_ASKED.into()], ..Default::default() };
    Ok(r.events(&q)?.into_iter().find_map(|e| e.data.get("alternatives")?.as_str().map(str::to_string)))
}

/// What loom decided for the owner since `since`, grouped by routine kind in `ROUTINE_KINDS` order, newest first in each.
pub fn digest(r: &dyn Reader, since: Ts) -> Result<Vec<AutoDecided>> {
    let q = EventQuery {
        kinds: vec![ty::DECISION_AUTO.into()],
        since: Some(since),
        newest_first: true,
        ..Default::default()
    };
    let mut out = Vec::new();
    for e in r.events(&q)? {
        let Some(id) = e.decision_id.clone() else { continue };
        let Some(d) = r.decision(&id)? else { continue };
        let kind = e.data.get("kind").and_then(|v| v.as_str()).filter(|k| !k.is_empty());
        out.push(AutoDecided {
            what: d.what,
            option: e.data.get("option").and_then(|v| v.as_str()).unwrap_or_default().to_string(),
            kind: kind.unwrap_or(UNSPECIFIED).to_string(),
            asked_by: d.asked_by,
            at: e.ts,
            work_id: d.work_id,
            alternatives: alternatives_of(r, &id)?,
            id,
        });
    }
    let rank = |k: &str| ROUTINE_KINDS.iter().position(|r| *r == k).unwrap_or(ROUTINE_KINDS.len());
    out.sort_by_key(|a| rank(&a.kind));
    Ok(out)
}

/// An agent's ask that has the owner type is refused: a command ask, a command or pasted script in its words, and a
/// time of day without `--until` (it would go stale on the page).
fn typed_refusals(input: &DecisionAsk, extra: &AskContext) -> Result<()> {
    use super::needs_you::{clock_time, owner_types, typed_refusal, until_refusal};
    if input.kind == DecisionKind::Command {
        return Err(Error::usage(typed_refusal("a command ask is the owner running a command")));
    }
    let body = extra.body.as_deref().unwrap_or_default();
    let said = format!("{}\n{}\n{}\n{body}", input.what, input.ask, input.unblocks);
    if let Some(why) = owner_types(&said) {
        return Err(Error::usage(typed_refusal(&why)));
    }
    if extra.until.is_none()
        && let Some(time) = clock_time(&format!("{}\n{}", input.what, input.ask))
    {
        return Err(Error::usage(until_refusal(&time)));
    }
    Ok(())
}

/// With a principle switch on, an agent's ask names what else it weighed (a question), and why an agent can't do
/// it (a task, or an ask that claims a limit); refused with what is missing otherwise.
fn principle_gaps(r: &dyn Reader, ctx: &Ctx, input: &DecisionAsk, extra: &AskContext) -> Result<()> {
    use super::principles::{self as p, MIN_WORDS};
    let repo = match input.work_id.as_deref() {
        Some(id) => r.work(id)?.and_then(|w| w.repo),
        None => None,
    };
    let thin = |v: &Option<String>| p::is_token(v.as_deref().unwrap_or_default(), MIN_WORDS);
    let mut gaps = Vec::new();
    let question = !matches!(input.kind, DecisionKind::Task | DecisionKind::Note);
    if question && thin(&extra.alternatives) && p::on(r, ctx.cfg, p::FIRST_PRINCIPLES, repo.as_deref())? {
        gaps.push(format!(
            "--alternatives \"<what else you weighed, and why not>\": {} Name the options you set aside",
            p::QUESTION
        ));
    }
    let claims = !p::limit_claims(&format!("{}\n{}", input.what, input.ask)).is_empty();
    let task = input.kind == DecisionKind::Task;
    if (task || claims) && thin(&extra.why_not_agent) && p::on(r, ctx.cfg, p::NO_SELF_LIMITS, repo.as_deref())? {
        gaps.push(
            "--why-not-agent \"<what stops an agent doing it>\": the command you ran and its error with any secret left \
             out (name where it lives), or the rule that makes it the owner's (prod, money, secrets); otherwise do it \
             yourself"
                .to_string(),
        );
    }
    match gaps.is_empty() {
        true => Ok(()),
        false => Err(Error::usage(format!("loom principles: this ask needs {}", gaps.join("; and ")))),
    }
}

/// `decide ask`. An agent's question carries its four parts (what and where from, the situation, why it
/// matters, what each option does) or is refused (usage, exit 2) naming what is missing. A question matching an
/// open or recently answered decision is not asked again: the same question the owner answered (same words, options
/// and scope) hands back that decision; the asker's own open one is handed back; any other match is
/// `Refused` naming it, and the asker waits on it (the caller reports exit 3 once that is committed). Tasks and notes
/// are messages, not questions.
pub fn ask_owner(tx: &mut dyn Tx, ctx: &Ctx, input: &DecisionAsk, extra: &AskContext) -> Result<Asked> {
    check_said(&said_in(input, extra))?;
    let question = !matches!(input.kind, DecisionKind::Task | DecisionKind::Note);
    let agent = ctx.actor.kind == ActorKind::Agent;
    let sorts = agent && sortable(input) && super::settings::flag(&*tx, ctx.cfg, CRITICAL_ONLY)?;
    if sorts && extra.critical.is_none() && extra.routine.is_none() {
        return Err(Error::usage(format!(
            "say which kind of ask this is: --critical \"<why>\" (prod, money, secrets, deletes, access, people, or \
             anything that leaves loom) or --routine <kind> for a code-only ask: {ROUTINE_KINDS_TEXT}"
        )));
    }
    let routine = extra.routine.as_deref().map(routine_kind).transpose()?;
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
        let gaps = super::question::gaps(&ItemKeys::load(ctx.cfg, &*tx)?, &parts);
        if !gaps.is_empty() {
            return Err(Error::usage(super::question::missing_text(&gaps)));
        }
        // A Needs-you row says what acting on it unblocks; ids and links alone say nothing.
        if !super::needs_you::has_effect(&input.unblocks) {
            return Err(Error::usage(super::needs_you::no_effect_refusal(&input.unblocks)));
        }
    }
    if agent {
        typed_refusals(input, extra)?;
    }
    super::needs_you::check_kind(input.kind, extra.run.is_some(), extra.apply.is_some())?;
    if agent {
        principle_gaps(&*tx, ctx, input, extra)?;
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
    for (key, value) in [("alternatives", &extra.alternatives), ("why_not_agent", &extra.why_not_agent)] {
        if let Some(v) = value.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
            data[key] = v.into();
        }
    }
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
    if let Some(m) = extra.minutes {
        data["minutes"] = m.into();
    }
    if let Some(w) = extra.if_waits.as_deref().map(str::trim).filter(|w| !w.is_empty()) {
        data["if_waits"] = w.into();
    }
    if let Some(u) = extra.until {
        data["until"] = u.to_string().into();
    }
    if let Some(pr) = extra.pr.as_deref().map(str::trim).filter(|p| !p.is_empty()) {
        data["pr"] = ctx.cfg.gh.pr_url(pr)?.into();
    }
    let run = extra.run.as_deref().map(str::trim).filter(|p| !p.is_empty());
    if let Some(path) = run {
        data["run"] = super::needs_you::script(path, extra.run_cwd.as_deref())?;
    }
    if let Some(apply) = extra.apply.as_deref() {
        let (key, value) = apply.split_once('=').filter(|(k, _)| !k.trim().is_empty()).ok_or_else(|| {
            Error::usage(format!("--apply takes <key>=<value>, as `loom settings set` does: \"{apply}\""))
        })?;
        let (key, value) = (key.trim(), value.trim());
        // A value its setting would refuse fails now, not on the owner's click.
        super::settings::check_value(&*tx, ctx.cfg, key, value)?;
        data["apply"] = json!({"key": key, "value": value});
    }
    // An agent's routine question is decided now instead of waiting for the owner.
    let decides = sorts && critical_why(input, extra).is_none();
    if decides && input.options.is_empty() {
        return Err(Error::refused(
            "a routine ask with no options isn't put to the owner: decide it yourself and say what you chose in your \
             report, or give options with your recommended one first and loom records it for the owner's digest",
        ));
    }
    let d = ask_with(tx, ctx, input, data)?;
    record_distinct(tx, ctx, &d, &extra.distinct_from)?;
    if let (true, Some(kind)) = (decides, routine) {
        let decided = auto_decide(tx, ctx, &d, kind)?;
        let line = format!(
            "{} is routine, so loom answered it with your recommended option \"{}\": act on it now. The owner \
             reads it in `loom decide digest`.",
            decided.id,
            decided.answer.clone().unwrap_or_default()
        );
        return Ok(Asked::Decided(decided, line));
    }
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

/// Tells the asking session, unless it is the one acting. Another agent closing or dropping it is no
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
    /// The PR head an owner proof was given for, kept with the answer.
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
        // The owner's typing in a session's prompt, as the prompt hook records it.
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

/// The owner asked a question back instead of answering ("what is item 469?"): the whole answer is one sentence that
/// starts with a question word and ends in a question mark, says no yes or no and names none of the options. An
/// answer that states a choice and then asks something ("Sectigo, it is cheaper. Any objection?") is an answer.
/// Never recorded as the answer (D-622's answer was a question).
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

/// The owner asks for a plainer explanation instead of answering ("Explain more"). The ask stays open,
/// marked "explanation asked", and its asker (for a gate, the session holding its PR) is told to reword it in
/// place; the rewording clears the mark. Only the owner asks it.
pub fn explain(tx: &mut dyn Tx, ctx: &Ctx, id: &str, note: Option<&str>) -> Result<Decision> {
    if !ctx.is_human() {
        return Err(Error::refused("only the owner asks for a plainer explanation (the board's Explain more)"));
    }
    let d = need_decision(&*tx, id)?;
    if d.state != DecisionState::Open {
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

/// The words that may stand beside a yes in an answer that passes a gate ("ok, go ahead").
const GATE_FILLER: [&str; 7] = ["it", "ahead", "please", "now", "fine", "good", "this"];

/// An answer that turns a gate down: a no ("Hold", "wait") or "Not now".
fn refuses(text: &str) -> bool {
    polarity(text) == Some(false) || normalized(text).starts_with("not ")
}

/// An answer that passes a gate: a plain yes ("Approve (Recommended)", "ok, go ahead"), one of the gate's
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

/// An answer to an open gate that neither passes it nor turns it down (a request for more) keeps it open.
fn asks_more_on_gate(d: &Decision, answer: &str) -> bool {
    let turned_down = refuses(answer) || pick(&d.options, answer).is_some_and(|i| refuses(&d.options[i]));
    d.state == DecisionState::Open
        && d.gate_for.is_some()
        && !gate_approves(d.kind, &d.options, answer)
        && !turned_down
}

/// Tells the session behind `d`: for a gate, its asker or the session holding its PR, whichever is live; else its
/// asker, else the caller.
/// For a gate, only a live session counts (`hold_reaches`): true means one got the message.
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

/// Whether a second answer that repeats the standing one may turn it around: an opposite yes or no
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
/// and "Update wording, owner via Hikari" say one thing), or the same words but for a typo ("not sure
/// scheck once" relayed as "not sure, check once" was recorded as a conflict).
/// Two answers that say different things: they pick different options, say yes and no, or name different numbers,
/// versions or ids. Other words with none of these are no contradiction.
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
    // Two answers naming different options, or different numbers or ids, are different answers,
    // however close their letters.
    // Two answers that both name numbers, versions or ids name the same ones, even within one option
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
    // "Allow me read-only prod" relayed as "Allow <session> read-only prod checks" picks the same option.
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
/// answer in other words or the standing answer and more (a `decision.noted` note, LOOM-584, F-S1), or a conflict:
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
    if d.state != DecisionState::Open {
        let standing = d.answer.clone().unwrap_or_default();
        // The owner's later yes to his own look, after a "Not yet", replaces it: he looked again.
        let looks_again = d.state == DecisionState::Answered
            && ctx.is_human()
            && gate_approves(d.kind, &d.options, answer)
            && !gate_approves(d.kind, &d.options, &standing);
        if looks_again && super::merge::is_look(&*tx, &d)? {
            return supersede(tx, ctx, id, answer, "the owner looked again", how).map(Ok);
        }
        if d.state == DecisionState::Dropped || d.answer.is_none() {
            return Ok(Err(Error::refused(format!("{id} is already {}", d.state))));
        }
        let worded_alike = normalized(&standing) == normalized(answer) || typo_apart(&standing, answer);
        if same_answer_to(&d.options, &standing, answer) && worded_alike {
            return Ok(Ok(d));
        }
        // LOOM-584, final review F-S1: a note only when the answers clearly agree: the same answer (or option) in other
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
    guard_relay(&*tx, ctx, &d, how)?;
    super::merge::guard_look(&*tx, ctx, &d)?;
    guard_agent_gate(ctx, &d, how, gate_approves(d.kind, &d.options, answer))?;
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
    // A Hold on a gate sync opened (nobody asked it) reaches the session holding its PR; whether a live
    // session got it is kept with the answer, so the card says so.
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

/// One approval, one decision. A relayed answer whose context names another decision this session asked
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

/// An agent's answer to a gate: never a yes (that takes the owner's proof), and anything else says why, so the gate
/// shows it.
fn guard_agent_gate(ctx: &Ctx, d: &Decision, how: &How, approves: bool) -> Result<()> {
    if d.gate_for.is_none() || ctx.actor.kind != ActorKind::Agent {
        return Ok(());
    }
    // An agent's yes to any gate (an approving answer, a copied one, a supersede, a drop) is the
    // owner's only with their own proof, given in `proven::answer`: never on a grant, a rule or relayed words.
    if approves {
        return Err(Error::refused(format!(
            "{id} is a gate: an agent's yes passes it only with the owner's own confirmation, never on a grant or \
             relayed words. Run `loom decide answer {id} Approve` (no --relayed): loom asks the owner's system check \
             showing what it approves. Or the owner passes it on the board",
            id = d.id
        )));
    }
    let said = how.context.as_deref().is_some_and(|c| !c.trim().is_empty());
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

/// The owner's rule: a session asks and answers its own questions. Another session's question is the
/// owner's to answer; an agent answers it only relaying the owner's words, saying where they were said.
fn guard_relay(r: &dyn Reader, ctx: &Ctx, d: &Decision, how: &How) -> Result<()> {
    if ctx.actor.kind != ActorKind::Agent || ctx.grant.is_some() || d.asked_by_session.is_none() {
        return Ok(());
    }
    let said_where = how.context.as_deref().is_some_and(|c| !c.trim().is_empty());
    // A relay that cites a scoped owner answer is checked against its scope, not trusted.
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

/// `decide answer D-n --from D-m`: the owner answered the same question as D-m; D-n takes that answer,
/// marked as copied from its twin. Only when the two are one question (`reask::twins`), D-m's answer is the owner's
/// (or relayed with where they said it), the caller may answer D-n (`guard_relay`), and D-n has none yet: a twin's
/// answer never overrides one D-n already has, and records no conflict.
pub fn answer_from_twin(tx: &mut dyn Tx, ctx: &Ctx, id: &str, twin: &str, how: &How) -> Result<Decision> {
    let d = need_decision(&*tx, id)?;
    let t = need_decision(&*tx, twin)?;
    super::merge::refuse_copy(&*tx, &d)?;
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
    guard_agent_gate(ctx, &d, &copied, gate_approves(d.kind, &d.options, &answer))?;
    // Only the owner's word travels: their own answer, or one relayed with where they said it.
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
    // A scoped answer is copied only to a question its scope covers.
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

/// An answer this long or longer is cut at a word for the owner's list.
const ANSWER_CLIP: usize = 110;

/// Who gave a decision's standing answer and what it was, in the owner's words: "You said “Yes”", "Kaze answered
/// under your grant “Merge”", "loom answered (a routine ask) “By item id”". `me` is the owner's actor id; `name` the
/// answering session's name, when it has one.
pub fn answered_words(d: &Decision, me: &str, name: Option<&str>) -> String {
    let Some(answer) = d.answer.as_deref() else {
        return if d.state == DecisionState::Open { "Not answered yet" } else { "Closed without an answer" }.into();
    };
    format!("{} “{}”", answerer(d, me, name), clip_answer(answer))
}

/// Who answered, as `answered_words` starts.
fn answerer(d: &Decision, me: &str, name: Option<&str>) -> String {
    let from = d.answer_from.as_ref();
    let actor = from.map(|f| f.actor.as_str()).or(d.answered_by.as_deref()).unwrap_or_default();
    let via = from.map(|f| f.via);
    let context = from.and_then(|f| f.context.as_deref()).unwrap_or_default();
    if from.is_some_and(AnswerFrom::is_owners_own) || (from.is_none() && actor == me) {
        return "You said".into();
    }
    if via == Some(AnswerVia::Rule) || actor == "service:rules" {
        let rule = context.split(':').next().filter(|r| r.starts_with("R-"));
        return rule.map_or_else(|| "Answered by an owner rule".into(), |r| format!("Answered by rule {r}"));
    }
    if actor == super::overlap::ACTOR {
        let routine = context.starts_with(ROUTINE_WHY);
        return if routine { "loom answered (a routine ask)" } else { "loom answered" }.into();
    }
    if via == Some(AnswerVia::Council) || actor == "service:council" {
        return "loom’s checks answered".into();
    }
    if via == Some(AnswerVia::Import) {
        return "Imported answer".into();
    }
    if via == Some(AnswerVia::Session) || actor.starts_with("agent:") {
        let who = session_words(from, actor, name);
        if d.answered_grant.is_some() {
            return format!("{who} answered under your grant");
        }
        if from.is_some_and(|f| f.relayed) {
            return format!("{who} passed on your answer");
        }
        return format!("{who} answered");
    }
    if actor.starts_with("service:") {
        return "loom answered".into();
    }
    let mut person = actor.chars();
    match person.next() {
        Some(c) => format!("{}{} answered", c.to_uppercase(), person.as_str()),
        None => "Someone answered".into(),
    }
}

/// The answering session by its room handle or name; a bare session id says nothing to the owner.
fn session_words(from: Option<&AnswerFrom>, actor: &str, name: Option<&str>) -> String {
    let handle = from.and_then(|f| f.handle.as_deref()).filter(|h| !is_bare_session_id(h));
    match handle.or(name.filter(|n| !n.trim().is_empty())) {
        Some(n) => n.to_string(),
        None if actor == "agent:main" || actor.is_empty() => "A session".into(),
        None => "A helper agent".into(),
    }
}

/// An unnamed session's handle: the first 8 hex digits of its id.
fn is_bare_session_id(handle: &str) -> bool {
    handle.len() == 8 && handle.chars().all(|c| c.is_ascii_hexdigit())
}

/// The answer, cut at a word with "…" when it runs past `ANSWER_CLIP` characters.
fn clip_answer(answer: &str) -> String {
    let answer = answer.trim();
    if answer.chars().count() <= ANSWER_CLIP {
        return answer.to_string();
    }
    let head: String = answer.chars().take(ANSWER_CLIP).collect();
    let cut = head.rfind(char::is_whitespace).filter(|&i| i > ANSWER_CLIP / 2).map_or(head.as_str(), |i| &head[..i]);
    format!("{}…", cut.trim_end_matches(|c: char| c.is_whitespace() || c == ',' || c == '.'))
}

/// A decision with its `answered_words`, the session that answered looked up by id for its name.
pub fn answered_row(r: &dyn Reader, me: &str, decision: Decision) -> Result<crate::contract::DecisionRow> {
    let session = decision.answer_from.as_ref().and_then(|f| f.session_id.as_deref());
    let name = match session {
        Some(id) => r.session(id)?.and_then(|s| s.name),
        None => None,
    };
    let answered_words = answered_words(&decision, me, name.as_deref());
    Ok(crate::contract::DecisionRow { decision, answered_words })
}

/// Replaces the standing answer of an answered (or closed) decision, keeping the old one in the log: a decision
/// answered by mistake (the wrong session, the wrong number) or overtaken by the owner's later word. A gate's is the
/// owner's. An agent replaces another agent's answer, or the owner's only when relaying the owner with a context.
pub fn supersede(tx: &mut dyn Tx, ctx: &Ctx, id: &str, answer: &str, reason: &str, how: &How) -> Result<Decision> {
    let d = need_decision(tx, id)?;
    let ctx = &guard_gate(ctx, &d, "supersede")?;
    guard_relay(&*tx, ctx, &d, how)?;
    super::merge::guard_look(&*tx, ctx, &d)?;
    guard_agent_gate(ctx, &d, how, gate_approves(d.kind, &d.options, answer))?;
    match d.state {
        DecisionState::Open => return Err(Error::usage(format!("{id} is open: answer it with `loom decide answer`"))),
        DecisionState::Dropped => return Err(Error::refused(format!("{id} was dropped; ask again instead"))),
        _ => {}
    }
    if answer.trim().is_empty() || reason.trim().is_empty() {
        return Err(Error::usage("supersede needs --answer and --reason"));
    }
    let owners = d.answer_from.as_ref().is_some_and(AnswerFrom::is_owners_own)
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
    // Where each decision was last superseded or dropped, read once instead of per conflict.
    let mut closed_at: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for (i, e) in events.iter().enumerate().filter(|(_, e)| e.kind != ty::DECISION_CONFLICT) {
        if let Some(id) = e.decision_id.as_deref() {
            closed_at.insert(id, i);
        }
    }
    for (i, ev) in events.iter().enumerate().filter(|(_, e)| e.kind == ty::DECISION_CONFLICT) {
        let Some(id) = ev.decision_id.as_deref() else { continue };
        let settled = closed_at.get(id).is_some_and(|&j| j > i);
        // A closed decision was acted on: its old disagreement is history, not something for the owner.
        let Some(d) = r.decision(id)?.filter(|d| !settled && d.state == DecisionState::Answered) else { continue };
        let later = ev.data["answer"].as_str().unwrap_or_default();
        // A later answer that turns the standing one around stays listed, whatever words they share.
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
    // Only the same question on the same item can conflict; compare within those groups, in the order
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

pub fn done(tx: &mut dyn Tx, ctx: &Ctx, id: &str) -> Result<Decision> {
    let d = need_decision(tx, id)?;
    let ctx = &guard_gate(ctx, &d, "close")?;
    if !matches!(d.state, DecisionState::Open | DecisionState::Answered) {
        return Ok(d);
    }
    // An open gate passes or holds by its answer; done would block or pass it without one.
    if d.state == DecisionState::Open && d.gate_for.is_some() {
        return Err(Error::refused(format!("{id} is a gate: answer it (Approve or Hold) instead of marking it done")));
    }
    // Closing a question nobody answered loses it (D-246/247/248 were closed so).
    if d.state == DecisionState::Open && d.kind != DecisionKind::Note && ctx.actor.kind == ActorKind::Agent {
        return Err(Error::refused(format!(
            "{id} has no answer, so it isn't done: record the owner's answer first (`loom decide answer {id} \"...\" \
             --relayed --context \"...\"`), or drop it with why (`loom decide drop {id} --reason \"...\"`)"
        )));
    }
    emit(tx, ctx, owner_event(ctx, &d, ty::DECISION_DONE))?;
    need_decision(tx, id)
}

/// The asking session's check of a task the owner marked done: a pass closes it; a failure stays
/// answered and reaches the owner's desk with what the check saw, so the owner never takes Done for done. Only the
/// session that asked the task checks it (never a session that joined it, never a question or a gate),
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
/// with where it was said: one session never hides another's open question.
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
    // Dropping a gate lets its transition through, so an agent clears the same bar as a yes.
    guard_agent_gate(ctx, &d, how, true)?;
    emit(tx, ctx, owner_event(ctx, &d, ty::DECISION_DROPPED).data(json!({"reason": reason})))?;
    need_decision(tx, id)
}

pub fn get(r: &dyn Reader, id: &str) -> Result<Decision> {
    need_decision(r, id)
}

pub fn list(r: &dyn Reader, q: &DecisionQuery) -> Result<Vec<Decision>> {
    r.decisions(q)
}

/// With a limit, the decisions last answered or closed, latest first; else all of them in loom's order.
pub fn latest(mut decisions: Vec<Decision>, limit: Option<usize>) -> Vec<Decision> {
    let Some(limit) = limit else { return decisions };
    decisions.sort_by_key(|d| std::cmp::Reverse(d.closed_at.or(d.answered_at).unwrap_or(d.opened_at)));
    decisions.truncate(limit);
    decisions
}

#[cfg(test)]
mod tests {
    /// Only a yes passes a gate.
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
        assert!(is_question_back(&opts, "what is item 469?"));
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

    fn answered(answer: &str, by: &str, from: Option<AnswerFrom>) -> Decision {
        Decision {
            id: "D-1".into(),
            kind: DecisionKind::Decision,
            what: "Index the cache".into(),
            ask: "By item id?".into(),
            unblocks: "the cache".into(),
            options: vec![],
            gate_for: None,
            work_id: None,
            run_id: None,
            asked_by_session: None,
            asked_by: "agent:main".into(),
            opened_at: Ts::from_unix_ms(0),
            state: DecisionState::Answered,
            answer: Some(answer.into()),
            answered_by: Some(by.into()),
            answered_grant: None,
            answered_at: None,
            closed_at: None,
            stage: None,
            reviewed_head: None,
            answer_from: from,
        }
    }

    fn from(via: AnswerVia, actor: &str) -> AnswerFrom {
        AnswerFrom {
            via,
            actor: actor.into(),
            session_id: None,
            handle: None,
            relayed: false,
            context: None,
            head: None,
            replaced: None,
            reason: None,
        }
    }

    /// Only the owner's own answer says "You said"; loom, a rule, a grant, a relay and a session are each named.
    #[test]
    fn the_answer_names_who_gave_it() {
        let words = |d: &Decision| answered_words(d, "owner", None);
        assert_eq!(words(&answered("Yes", "owner", Some(from(AnswerVia::Board, "owner")))), "You said “Yes”");
        assert_eq!(words(&answered("Yes", "owner", Some(from(AnswerVia::Terminal, "owner")))), "You said “Yes”");
        assert_eq!(words(&answered("Yes", "owner", None)), "You said “Yes”", "from before loom kept provenance");
        let routine = AnswerFrom {
            context: Some(format!("{ROUTINE_WHY}design, …)")),
            ..from(AnswerVia::Session, "service:loom")
        };
        let auto = answered("By item id", "service:loom", Some(routine));
        assert_eq!(words(&auto), "loom answered (a routine ask) “By item id”");
        let rule =
            AnswerFrom { context: Some("R-3: keep export columns".into()), ..from(AnswerVia::Rule, "service:rules") };
        assert_eq!(words(&answered("Keep them", "service:rules", Some(rule))), "Answered by rule R-3 “Keep them”");
        let kaze = AnswerFrom { handle: Some("Kaze".into()), ..from(AnswerVia::Session, "agent:main") };
        let granted =
            Decision { answered_grant: Some("G-2".into()), ..answered("Merge", "agent:main", Some(kaze.clone())) };
        assert_eq!(words(&granted), "Kaze answered under your grant “Merge”");
        let relay = AnswerFrom { relayed: true, ..kaze.clone() };
        assert_eq!(words(&answered("Later", "agent:main", Some(relay))), "Kaze passed on your answer “Later”");
        assert_eq!(words(&answered("Ship it", "agent:main", None)), "A session answered “Ship it”");
        let bare = AnswerFrom { handle: Some("1a2b3c4d".into()), ..from(AnswerVia::Session, "agent:main") };
        let unnamed = answered("Ship it", "agent:main", Some(bare));
        assert_eq!(words(&unnamed), "A session answered “Ship it”", "a bare id is no name");
        assert_eq!(answered_words(&unnamed, "owner", Some("Nami")), "Nami answered “Ship it”");
        let closed = Decision { answer: None, state: DecisionState::Done, ..answered("x", "owner", None) };
        assert_eq!(words(&closed), "Closed without an answer");
    }

    /// A long answer is cut at a word and marked; a short one is left whole.
    #[test]
    fn a_long_answer_is_clipped_at_a_word() {
        let long = "Keep the hidden columns out of the export, ".repeat(5);
        let clipped = clip_answer(&long);
        assert!(clipped.ends_with('…') && clipped.chars().count() <= ANSWER_CLIP + 1, "{clipped}");
        assert!(long.starts_with(clipped.trim_end_matches('…')), "{clipped}");
        assert_eq!(clip_answer("Yes"), "Yes");
    }
}
