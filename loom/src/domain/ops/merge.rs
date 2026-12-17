//! Merging without asking. A PR is ready when loom's merge checks pass on its current head (`council::evaluate`);
//! nobody approves it. Who presses merge is the owner's setting per repo (`merge.agent_repos`), or one PR the owner
//! hands to its agent in his own words. A ready PR the owner merges is one Needs-you line with the command.

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::council::{self, CheckKind, Mark, Verdict, When};
use super::proven::Proven;
use super::{Ctx, Outcome, emit};
use crate::config::Config;
use crate::domain::event::ty;
use crate::domain::input::DecisionAsk;
use crate::domain::model::*;
use crate::error::{Error, Result};
use crate::store::{DecisionQuery, EventQuery, Reader, Tx};

/// The repos (keys or names, comma separated; `*` for all) whose ready PRs the agent that owns them merges. Every
/// other repo's ready PR waits for the owner to merge it.
pub const AGENT_REPOS: &str = "merge.agent_repos";
/// The Needs-you line of a ready PR the owner merges.
pub const READY: &str = "Ready to merge: ";
/// The owner's one look at a PR with an owner check that an agent merges.
pub const LOOK: &str = "Look at this before it merges: ";
/// Why loom drops the merge gates still open from before merges stopped asking.
pub const GATES_GONE: &str = "merge approvals are gone; this PR merges when its checks pass";
/// How a line's ask starts when the owner looks at the PR's screenshots before it merges.
pub const LOOK_FIRST: &str = "Look at the screenshots";
const LOOK_OPTIONS: [&str; 2] = ["Looks good", "Not yet"];
const CONTEXT_CHARS: usize = 500;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Merger {
    Owner,
    Agent,
}

/// Where a PR stands for a merge by `merger`, on its current head.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Readiness {
    pub pr: String,
    pub label: String,
    pub merger: Merger,
    pub ready: bool,
    /// What is still missing, in plain words, each with what clears it.
    pub missing: Vec<String>,
    /// The PR has a check only the owner's look passes (UI customers see, money or pricing UI).
    pub owner_look: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub council: Option<Verdict>,
}

/// Who presses merge on `pr`: its agent in a repo the owner gave agents, or for a PR he handed over; else the owner.
pub fn merger(r: &dyn Reader, cfg: &Config, pr: &Pr) -> Result<Merger> {
    let repos = super::settings::get(r, cfg, AGENT_REPOS)?;
    let key = super::proof::service_of(cfg, pr);
    let name = pr.repo.rsplit('/').next().unwrap_or(&pr.repo);
    let given = repos.split(',').map(str::trim).any(|x| x == "*" || x == name || key.as_deref() == Some(x));
    Ok(if given || handover(r, &pr.url)?.is_some() { Merger::Agent } else { Merger::Owner })
}

/// The owner's words handing this one PR to its agent, recorded once.
pub fn handover(r: &dyn Reader, url: &str) -> Result<Option<Event>> {
    let q = EventQuery {
        kinds: vec![ty::PR_HANDED_OVER.into()],
        subject: Some(url.to_string()),
        limit: Some(1),
        ..Default::default()
    };
    Ok(r.events(&q)?.into_iter().next())
}

/// loom's words for the owner's proof of a handover, naming who asks and which PR: "Let Kaze merge app#41 when its
/// checks pass". Refused when loom can't tell which session asks: the owner is never shown words that don't say.
pub fn handover_prompt(r: &dyn Reader, ctx: &Ctx, url: &str) -> Result<String> {
    let pr = r.pr(url)?.ok_or_else(|| Error::not_found("PR", url))?;
    let label = super::proof::label(ctx.cfg, &pr);
    if ctx.is_human() {
        return Ok(format!("Let the agent that owns {label} merge it when its checks pass"));
    }
    let known = match ctx.session_id.as_deref() {
        Some(sid) => r.session(sid)?.is_some(),
        None => false,
    };
    let who = match (known, super::msg::me(r, ctx)?) {
        (true, Some(m)) => super::msg::handle(r, &m)?,
        _ => String::new(),
    };
    if who.trim().is_empty() {
        return Err(Error::refused(format!(
            "loom can't tell which session asks to merge {label}, so it shows the owner nothing to confirm: run it \
             from a session loom knows (`loom room who`)"
        )));
    }
    Ok(format!("Let {who} merge {label} when its checks pass"))
}

/// Records the owner's "merge it" for the PR at `url`: its agent merges it once ready, whatever new commits come.
/// An agent's handover counts only with the owner's proof of `handover_prompt` (`proven`), recorded as his act; his
/// words (`context`) go with it.
pub fn hand_over(
    tx: &mut dyn Tx,
    ctx: &Ctx,
    url: &str,
    context: &str,
    proven: Option<&Proven>,
) -> Result<Option<Event>> {
    let context = context.trim();
    if context.chars().count() > CONTEXT_CHARS {
        return Err(Error::usage(format!("--context is at most {CONTEXT_CHARS} characters")));
    }
    let pr = tx.pr(url)?.ok_or_else(|| Error::not_found("PR", url))?;
    if !matches!(pr.state, PrState::Open | PrState::Draft) {
        return Err(Error::refused(format!("{url} is {}: nothing to hand over", pr.state)));
    }
    refuse_others(ctx.cfg, &pr)?;
    let owner = owner_proved(ctx, proven, &handover_prompt(&*tx, ctx, url)?)?;
    let ev = owner.event(ty::PR_HANDED_OVER).work(pr.work_id.as_deref()).subject(url.to_string());
    let data = json!({"context": context, "proof": proven.map(Proven::prompt)});
    let recorded = emit(tx, &owner, ev.dedupe(format!("{}:{url}", ty::PR_HANDED_OVER)).data(data))?;
    settle(tx, ctx, url)?;
    Ok(recorded)
}

/// The owner's context for an act he confirmed: the owner himself, or an agent's command with his proof of
/// `words`. Relayed words alone never stand in for him.
fn owner_proved<'a>(ctx: &Ctx<'a>, proven: Option<&Proven>, words: &str) -> Result<Ctx<'a>> {
    if ctx.is_human() {
        return Ok(ctx.clone());
    }
    match proven {
        Some(p) if p.prompt() == words => {
            Ok(Ctx { actor: super::self_actor(ctx.cfg), grant: None, on_behalf_of: None, ..ctx.clone() })
        }
        Some(p) => Err(Error::refused(format!(
            "the owner confirmed \"{}\", not \"{words}\": nothing was recorded",
            p.prompt()
        ))),
        None => Err(Error::refused(format!(
            "only the owner's own confirmation counts here, never relayed words alone: run the command where he can \
             confirm \"{words}\" with his system check, or he does it on the board"
        ))),
    }
}

/// Someone else's PR is theirs to merge, in every mode.
fn refuse_others(cfg: &Config, pr: &Pr) -> Result<()> {
    if pr.author_id.as_deref() == Some(cfg.me.id.as_str()) {
        return Ok(());
    }
    Err(Error::refused(format!(
        "{} was written by {}: read-only here, loom never merges it",
        pr.url,
        pr.author_id.as_deref().unwrap_or("someone else")
    )))
}

/// The owner's yes to the look at `pr`: the look decision, answered by the owner himself or by an agent relaying
/// his words with where he said them.
pub fn looked(r: &dyn Reader, pr: &Pr) -> Result<Option<String>> {
    let yes = |d: &Decision| {
        let owners = d
            .answer_from
            .as_ref()
            .is_some_and(|f| matches!(f.via, AnswerVia::Board | AnswerVia::Terminal | AnswerVia::Prompt));
        let approves = d.answer.as_deref().is_some_and(|a| super::decide::gate_approves(d.kind, &d.options, a));
        matches!(d.state, DecisionState::Answered | DecisionState::Done) && owners && approves
    };
    Ok(lines(r, &pr.url, LOOK, &[DecisionState::Answered, DecisionState::Done])?.into_iter().find(yes).map(|d| d.id))
}

fn is_look(d: &Decision) -> bool {
    d.gate_for.is_none() && d.what.starts_with(LOOK)
}

/// An agent's yes to the owner's look, which counts only with his proof (`answer_look`).
pub fn look_needs_proof(ctx: &Ctx, d: &Decision, answer: &str) -> bool {
    ctx.actor.kind == ActorKind::Agent && is_look(d) && super::decide::gate_approves(d.kind, &d.options, answer)
}

/// loom's words for the owner's proof of his look, from the PR and the asking session.
pub fn look_prompt(r: &dyn Reader, ctx: &Ctx, d: &Decision) -> Result<String> {
    let url = super::gate::pr_of(&d.unblocks).ok_or_else(|| Error::usage(format!("{} names no PR", d.id)))?;
    Ok(format!("It looks good: {}", handover_prompt(r, ctx, url)?))
}

/// The owner's look, answered at an agent's command with his proof of `look_prompt`: recorded as his own answer.
pub fn answer_look(tx: &mut dyn Tx, ctx: &Ctx, id: &str, answer: &str, proven: &Proven) -> Result<Outcome<Decision>> {
    let d = super::need_decision(&*tx, id)?;
    if !is_look(&d) {
        return Err(Error::usage(format!("{id} is not the owner's look at a PR")));
    }
    let owner = owner_proved(ctx, Some(proven), &look_prompt(&*tx, ctx, &d)?)?;
    let how = super::decide::How {
        relayed: false,
        context: Some(format!("the owner's proof at an agent's command: {}", proven.prompt())),
        head: None,
    };
    super::decide::answer_with(tx, &owner, id, answer, &how)
}

/// The look is the owner's. An agent's yes counts only with his proof (`answer_look`); any other answer it records
/// relays his words with where he said them.
pub fn guard_look(ctx: &Ctx, d: &Decision, answer: &str, relayed: bool, context: Option<&str>) -> Result<()> {
    if ctx.actor.kind != ActorKind::Agent || !is_look(d) {
        return Ok(());
    }
    if look_needs_proof(ctx, d, answer) {
        return Err(Error::refused(format!(
            "{} is the owner's look: an agent's yes counts only with his own confirmation, never relayed words. Run \
             `loom decide answer {} \"{}\"` (no --relayed) where he can confirm it with his system check, or he answers on \
             the board",
            d.id,
            d.id,
            answer.trim()
        )));
    }
    if relayed && context.is_some_and(|c| !c.trim().is_empty()) {
        return Ok(());
    }
    Err(Error::refused(format!(
        "{} is the owner's look: relay his words, `loom decide answer {} \"<his words>\" --relayed --context \"<where>\"`",
        d.id, d.id
    )))
}

/// loom's lines (`READY`, `LOOK`) about the PR at `url` in `states`.
fn lines(r: &dyn Reader, url: &str, what: &str, states: &[DecisionState]) -> Result<Vec<Decision>> {
    let q = DecisionQuery { states: states.to_vec(), unblocks_pr: Some(url.to_string()), ..Default::default() };
    Ok(r.decisions(&q)?
        .into_iter()
        .filter(|d| d.gate_for.is_none() && d.what.starts_with(what) && super::gate::pr_of(&d.unblocks) == Some(url))
        .collect())
}

/// Where `pr` stands for a merge by `merger`: ready once it is open and every merge check passes on its head. A
/// check only the owner's look passes holds an agent's merge until he looked; the owner looks when he merges.
pub fn readiness(r: &dyn Reader, cfg: &Config, pr: &Pr, merger: Merger) -> Result<Readiness> {
    let mut missing = Vec::new();
    match pr.state {
        PrState::Open => {}
        PrState::Draft => missing.push("the PR is a draft: mark it ready for review".to_string()),
        s => missing.push(format!("the PR is {s}")),
    }
    let work = pr.work_id.as_deref().map(|w| r.work(w)).transpose()?.flatten();
    let council = match &work {
        Some(w) => Some(council::evaluate(r, cfg, pr, w, When::Merge)?),
        None => {
            missing.push(
                "no loom item: name one in the branch (`cer-n-...`) or a `Work: CER-n` line in the PR body".into(),
            );
            None
        }
    };
    let checks = council.as_ref().map(|v| v.checks.as_slice()).unwrap_or_default();
    let owner_look = checks.iter().any(|c| c.kind == CheckKind::Owner);
    for c in checks {
        let holds = match c.mark {
            Mark::Pass => false,
            Mark::Fail => true,
            Mark::Owner => merger == Merger::Agent,
        };
        if holds {
            let fix = c.fix.as_deref().map(|f| format!("; to clear: {f}")).unwrap_or_default();
            missing.push(format!("{}: {}{fix}", c.name, c.why));
        }
    }
    let label = super::proof::label(cfg, pr);
    Ok(Readiness { pr: pr.url.clone(), label, merger, ready: missing.is_empty(), missing, owner_look, council })
}

/// Before a merge of `pr` by the caller: refused for someone else's PR, for another live session's, and for an agent
/// on a PR the owner merges; otherwise where it stands. `Ok(Err(why))` is a refusal no wait clears.
pub fn check(r: &dyn Reader, ctx: &Ctx, pr: &Pr) -> Result<std::result::Result<Readiness, String>> {
    if let Err(e) = refuse_others(ctx.cfg, pr) {
        return Ok(Err(e.message));
    }
    let merger = merger(r, ctx.cfg, pr)?;
    if !ctx.is_human() && merger == Merger::Owner {
        let label = super::proof::label(ctx.cfg, pr);
        return Ok(Err(format!(
            "the owner merges {label} ({AGENT_REPOS}): once ready it waits on Needs you as \"{READY}{label}\". If he \
             said to merge it: `loom pr merge {label} --relayed --context \"<his words, where>\"`, which he confirms \
             with his system check"
        )));
    }
    let as_merger = if ctx.is_human() { Merger::Owner } else { Merger::Agent };
    Ok(Ok(readiness(r, ctx.cfg, pr, as_merger)?))
}

/// After a sync of the owner's PR or new evidence on its item: records its merge council, and keeps its one owner
/// line true. A ready PR the owner merges gets "Ready to merge"; one its agent merges whose owner check waits gets
/// the look once its other checks pass.
pub fn settle(tx: &mut dyn Tx, ctx: &Ctx, url: &str) -> Result<()> {
    let Some(pr) = tx.pr(url)? else { return Ok(()) };
    let (Some(work), true) = (pr.work_id.clone(), pr.author_id.as_deref() == Some(ctx.cfg.me.id.as_str())) else {
        return Ok(());
    };
    if !matches!(pr.state, PrState::Open | PrState::Draft) {
        return Ok(());
    }
    let merger = merger(&*tx, ctx.cfg, &pr)?;
    let r = readiness(&*tx, ctx.cfg, &pr, merger)?;
    if let Some(v) = &r.council {
        council::record(tx, ctx, &work, v)?;
    }
    let loom = super::gate::loom_ctx(tx, ctx)?;
    let open_ready = lines(&*tx, url, READY, &[DecisionState::Open])?;
    if merger == Merger::Owner && r.ready {
        if open_ready.is_empty() {
            ask_line(tx, &loom, &pr, &work, ready_line(&pr, &r))?;
        }
    } else {
        let why = match merger {
            Merger::Agent => "its agent merges it".to_string(),
            Merger::Owner => format!("not ready: {}", r.missing.join("; ")),
        };
        for d in open_ready {
            let ev = loom.event(ty::DECISION_DROPPED).decision(&d.id).work(d.work_id.as_deref());
            emit(tx, &loom, ev.data(json!({"reason": why})))?;
        }
    }
    let others_pass = r.council.as_ref().is_some_and(|v| v.checks.iter().all(|c| c.mark != Mark::Fail));
    let look_waits = r
        .council
        .as_ref()
        .is_some_and(|v| v.checks.iter().any(|c| c.kind == CheckKind::Owner && c.mark == Mark::Owner));
    let asked =
        !lines(&*tx, url, LOOK, &[DecisionState::Open, DecisionState::Answered, DecisionState::Done])?.is_empty();
    if merger == Merger::Agent && look_waits && others_pass && pr.state == PrState::Open && !asked {
        ask_line(tx, &loom, &pr, &work, look_line(&pr, &r))?;
    }
    Ok(())
}

fn ready_line(pr: &Pr, r: &Readiness) -> DecisionAsk {
    let title = pr.title.as_deref().unwrap_or_default();
    let how = match r.owner_look {
        true => format!("{LOOK_FIRST} on {}, then merge", pr.url),
        false => format!("Merge it ({})", pr.url),
    };
    DecisionAsk {
        kind: DecisionKind::Command,
        what: format!("{READY}{} ({title})", r.label),
        ask: format!("{how}: `loom pr merge {}`", r.label),
        unblocks: String::new(),
        options: Vec::new(),
        gate_for: None,
        work_id: None,
    }
}

fn look_line(pr: &Pr, r: &Readiness) -> DecisionAsk {
    let title = pr.title.as_deref().unwrap_or_default();
    let why: Vec<&str> = r
        .council
        .iter()
        .flat_map(|v| &v.checks)
        .filter(|c| c.kind == CheckKind::Owner)
        .map(|c| c.why.as_str())
        .collect();
    DecisionAsk {
        kind: DecisionKind::Review,
        what: format!("{LOOK}{} ({title})", r.label),
        ask: format!(
            "{LOOK_FIRST} on {} ({}); its checks pass and its agent merges it once you say it looks good",
            pr.url,
            why.join("; ")
        ),
        unblocks: String::new(),
        options: LOOK_OPTIONS.iter().map(|o| o.to_string()).collect(),
        gate_for: None,
        work_id: None,
    }
}

/// Opens one of loom's lines about `pr` on `work`, naming the PR at the end of its `unblocks` (`gate::pr_of`).
fn ask_line(tx: &mut dyn Tx, loom: &Ctx, pr: &Pr, work: &str, ask: DecisionAsk) -> Result<()> {
    let ask = DecisionAsk { unblocks: format!("{work} merge ({})", pr.url), work_id: Some(work.to_string()), ..ask };
    super::decide::ask(tx, loom, &ask).map(|_| ())
}

/// The PR merged or closed: its open lines go. A Ready line is done once the PR merged.
pub fn retire(tx: &mut dyn Tx, ctx: &Ctx, url: &str, merged: bool) -> Result<()> {
    let open = [DecisionState::Open];
    let mut found = lines(&*tx, url, READY, &open)?;
    found.extend(lines(&*tx, url, LOOK, &open)?);
    if found.is_empty() {
        return Ok(());
    }
    let loom = super::gate::loom_ctx(tx, ctx)?;
    for d in found {
        let ev = match merged && d.what.starts_with(READY) {
            true => loom.event(ty::DECISION_DONE).decision(&d.id).work(d.work_id.as_deref()),
            false => {
                let why = if merged { "the PR merged" } else { "the PR closed without merging" };
                loom.event(ty::DECISION_DROPPED).decision(&d.id).work(d.work_id.as_deref()).data(json!({"reason": why}))
            }
        };
        emit(tx, &loom, ev)?;
    }
    Ok(())
}

/// Drops every merge gate still open, as loom's own act: merges no longer ask the owner.
pub fn drop_old_gates(tx: &mut dyn Tx, ctx: &Ctx) -> Result<()> {
    let q = DecisionQuery { states: vec![DecisionState::Open], gate_for: Some(GateFor::Merge), ..Default::default() };
    let gates = tx.decisions(&q)?;
    if gates.is_empty() {
        return Ok(());
    }
    let loom = super::gate::loom_ctx(tx, ctx)?;
    for d in gates {
        let ev = loom.event(ty::DECISION_DROPPED).decision(&d.id).work(d.work_id.as_deref());
        emit(tx, &loom, ev.data(json!({"reason": GATES_GONE})))?;
    }
    Ok(())
}
