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
use crate::store::{DecisionQuery, EventQuery, PrQuery, Reader, Tx};

/// The repos (canonical `owner/name`, comma separated; `*` for all) whose ready PRs the agent that owns them merges.
/// Every other repo's ready PR waits for the owner to merge it.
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
/// The key of a look's asked fact that names its PR.
const LOOK_FACT: &str = "look";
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

/// `merge.agent_repos` as the owner confirms and loom stores it: each repo as its canonical `owner/name` and GitHub's
/// id for it (`owner/name@id`, from the PRs loom synced), a key or name resolved through `[gh.repos]` now and never
/// again, or `*`; sorted, without repeats. A later alias change, or another repo taking the name, grants nothing.
pub fn canonical_repos(r: &dyn Reader, cfg: &Config, value: &str) -> Result<String> {
    let mut out: Vec<String> = Vec::new();
    for x in value.split(',').map(str::trim).filter(|x| !x.is_empty()) {
        let entry = match x {
            "*" => x.to_string(),
            _ => {
                let name = x.split('@').next().unwrap_or(x);
                let full = match name.contains('/') {
                    true => cfg.gh.repo_full(name)?,
                    false => {
                        let (key, _) = cfg.gh.resolve(name).ok_or_else(|| {
                            Error::usage(format!("{name} is no repo in [gh.repos]: name it as owner/name"))
                        })?;
                        cfg.gh.repo_full(&cfg.gh.repos[&key])?
                    }
                };
                let id = repo_id(r, &full)?.ok_or_else(|| {
                    Error::usage(format!("loom hasn't read GitHub's id for {full} yet: run `loom sync gh` first"))
                })?;
                format!("{full}@{id}")
            }
        };
        if !out.iter().any(|o| o.eq_ignore_ascii_case(&entry)) {
            out.push(entry);
        }
    }
    out.sort();
    Ok(out.join(","))
}

/// GitHub's id for the repo `full`, as the newest sync of one of its PRs read it.
fn repo_id(r: &dyn Reader, full: &str) -> Result<Option<i64>> {
    let prs = r.prs(&PrQuery::default())?;
    let newest = prs.iter().filter(|p| p.repo.eq_ignore_ascii_case(full) && p.detail.repo_id.is_some());
    Ok(newest.max_by_key(|p| p.synced_at).and_then(|p| p.detail.repo_id))
}

/// Who presses merge on `pr` by the owner's setting: its agent in a repo he gave agents (the same name and the same
/// GitHub repo), else the owner.
pub fn merger(r: &dyn Reader, cfg: &Config, pr: &Pr) -> Result<Merger> {
    let repos = super::settings::get(r, cfg, AGENT_REPOS)?;
    let given = repos.split(',').map(str::trim).any(|x| match x.split_once('@') {
        _ if x == "*" => true,
        Some((name, id)) => {
            name.eq_ignore_ascii_case(&pr.repo) && pr.detail.repo_id.is_some_and(|p| p.to_string() == id)
        }
        None => false,
    });
    Ok(if given { Merger::Agent } else { Merger::Owner })
}

/// The session the owner handed exactly this PR to: the latest handover's.
pub fn handed_to(r: &dyn Reader, url: &str) -> Result<Option<String>> {
    let q = EventQuery {
        kinds: vec![ty::PR_HANDED_OVER.into()],
        subject: Some(url.to_string()),
        newest_first: true,
        limit: Some(1),
        ..Default::default()
    };
    Ok(r.events(&q)?.into_iter().next().and_then(|e| e.data.get("session")?.as_str().map(str::to_string)))
}

/// Who merges `pr` as its owner line sees it: its agent when the setting or a handover gives it one.
fn line_merger(r: &dyn Reader, cfg: &Config, pr: &Pr) -> Result<Merger> {
    match merger(r, cfg, pr)? {
        Merger::Owner if handed_to(r, &pr.url)?.is_none() => Ok(Merger::Owner),
        _ => Ok(Merger::Agent),
    }
}

/// loom's words for the owner's proof of a handover, and the session it binds: they name the session that merges
/// (an agent's own, or the one holding the PR when the owner hands it over himself) and the PR as `owner/name#N`.
/// Refused when loom doesn't know that session: the owner is never shown words that don't say who.
pub fn handover_prompt(r: &dyn Reader, ctx: &Ctx, url: &str) -> Result<(String, String)> {
    let pr = r.pr(url)?.ok_or_else(|| Error::not_found("PR", url))?;
    let full = format!("{}#{}", pr.repo, pr.number);
    let session = match ctx.is_human() {
        true => super::claim::owner(r, ctx.now, ClaimKind::Pr, url)?.map(|o| o.claim.session_id),
        false => ctx.session_id.clone(),
    };
    let known = match session.as_deref() {
        Some(s) => r.session(s)?.is_some(),
        None => false,
    };
    let Some(session) = session.filter(|_| known) else {
        return Err(Error::refused(format!(
            "loom can't tell which session would merge {full}, so it shows the owner nothing to confirm: hand it \
             over from that session (`loom room who`)"
        )));
    };
    let member = match ctx.is_human() {
        true => super::msg::Member { session: session.clone(), agent: None },
        false => super::msg::me(r, ctx)?.unwrap_or(super::msg::Member { session: session.clone(), agent: None }),
    };
    let who = super::msg::handle(r, &member)?;
    let id: String = session.chars().take(8).collect();
    Ok((format!("Let {who} (session {id}) merge {full} when its checks pass"), session))
}

/// Records the owner's "merge it" for the PR at `url`, bound to that PR and the session `handover_prompt` names: that
/// session merges it once ready, whatever new commits come, and no other. It counts only for the words the owner
/// confirmed, compared here, in the write: his own terminal's (`shown`), or his proof of an agent's command
/// (`proven`); a session that changed meanwhile grants nothing. A handover already naming that session adds nothing.
pub fn hand_over(
    tx: &mut dyn Tx,
    ctx: &Ctx,
    url: &str,
    context: &str,
    shown: Option<&str>,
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
    let (words, session) = handover_prompt(&*tx, ctx, &pr.url)?;
    if ctx.is_human() && shown != Some(words.as_str()) {
        return Err(Error::refused(format!(
            "the session that would merge {}#{} changed while you confirmed (now: \"{words}\"): nothing was granted",
            pr.repo, pr.number
        )));
    }
    let owner = owner_proved(ctx, proven, &words)?;
    if handed_to(&*tx, &pr.url)?.as_deref() == Some(session.as_str()) {
        return Ok(None);
    }
    let ev = owner.event(ty::PR_HANDED_OVER).work(pr.work_id.as_deref()).subject(pr.url.clone());
    let data = json!({"context": context, "session": session, "proof": proven.map(Proven::prompt)});
    let recorded = emit(tx, &owner, ev.data(data))?;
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

/// The owner's yes to the look at `pr`: a look loom itself asked for exactly this PR (`look_of`), answered yes as
/// his own answer (the board, a terminal, his typed prompt, or his confirmed proof), never copied or relayed.
pub fn looked(r: &dyn Reader, pr: &Pr) -> Result<Option<String>> {
    for d in lines(r, &pr.url, LOOK, &[DecisionState::Answered, DecisionState::Done])? {
        let owners = d
            .answer_from
            .as_ref()
            .is_some_and(|f| !f.relayed && matches!(f.via, AnswerVia::Board | AnswerVia::Terminal | AnswerVia::Prompt));
        let approves = d.answer.as_deref().is_some_and(|a| super::decide::gate_approves(d.kind, &d.options, a));
        if owners && approves && look_of(r, &d)?.as_deref() == Some(pr.url.as_str()) {
            return Ok(Some(d.id));
        }
    }
    Ok(None)
}

/// The PR a look is for, from the fact loom recorded when it asked it; none for any other decision.
fn look_of(r: &dyn Reader, d: &Decision) -> Result<Option<String>> {
    let q = EventQuery {
        decision_id: Some(d.id.clone()),
        kinds: vec![ty::DECISION_ASKED.into()],
        limit: Some(1),
        ..Default::default()
    };
    let loom = super::overlap::service().id;
    Ok(r.events(&q)?
        .into_iter()
        .next()
        .filter(|e| e.actor_id == loom)
        .and_then(|e| e.data.get(LOOK_FACT)?.as_str().map(str::to_string)))
}

/// A copied answer never stands in for the owner's look.
pub fn refuse_copy(d: &Decision) -> Result<()> {
    match is_look(d) {
        true => Err(Error::refused(format!("{} is the owner's look: only his own answer counts, never a copy", d.id))),
        false => Ok(()),
    }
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
    let url = look_of(r, d)?.ok_or_else(|| Error::refused(format!("{} is no look loom asked for a PR", d.id)))?;
    Ok(format!("It looks good: {}", handover_prompt(r, ctx, &url)?.0))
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
/// `ci_waived` is the owner's own waiver covering the PR's CI as the latest sync read it (`ci_waiver`), never an
/// agent's.
pub fn readiness(r: &dyn Reader, cfg: &Config, pr: &Pr, merger: Merger, ci_waived: bool) -> Result<Readiness> {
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
            Mark::Fail => !(ci_waived && merger == Merger::Owner && c.kind == CheckKind::CiOnHead),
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

/// What a merge pins: the head and base it merges, and the owner's choice to merge without green CI.
#[derive(Clone, Debug, Default)]
pub struct Pin {
    pub head: Option<String>,
    pub base: Option<String>,
    /// The owner merges a PR on which no checks ran.
    pub no_ci: bool,
    /// The owner said "Merge now" before CI finished: checks still running don't hold it, and of failed checks only
    /// those in `accepted_failed`, the ones his question named.
    pub early: bool,
    pub accepted_failed: Vec<String>,
}

/// A check conclusion that counts as failed.
const FAILED: [&str; 6] = ["failure", "error", "cancelled", "timed_out", "action_required", "startup_failure"];

/// The checks that failed on the PR's head as the latest sync read them.
fn failing(pr: &Pr) -> Vec<String> {
    let checks = pr.checks.as_array().into_iter().flatten();
    let failed = checks.filter(|c| c.get("conclusion").and_then(|v| v.as_str()).is_some_and(|x| FAILED.contains(&x)));
    let mut out: Vec<String> = failed.filter_map(|c| c.get("name")?.as_str().map(str::to_string)).collect();
    out.sort();
    out.dedup();
    out
}

/// Whether the owner's waiver covers the PR's CI as the latest sync read it, just before the merge: `--no-ci` only
/// where no checks ran; an early merge over checks still running, and over failed ones only when every check
/// failing now is one he named. Any other failure holds the merge.
fn ci_waiver(pr: &Pr, pin: &Pin) -> bool {
    let named = || failing(pr).iter().all(|f| pin.accepted_failed.contains(f));
    match pr.ci {
        CiState::Success => false,
        CiState::None => pin.no_ci,
        CiState::Pending => pin.early && named(),
        CiState::Failure => pin.early && !failing(pr).is_empty() && named(),
    }
}

/// Before a merge of `pr` by the caller, from one read: refused for someone else's PR, for an agent on a PR the owner
/// merges or handed to another session, and for an agent merging without green CI; otherwise where it stands at
/// exactly the head and base the merge pins (any other is missing). `Ok(Err(why))` is a refusal no wait clears.
pub fn check(r: &dyn Reader, ctx: &Ctx, pr: &Pr, pin: &Pin) -> Result<std::result::Result<Readiness, String>> {
    if let Err(e) = refuse_others(ctx.cfg, pr) {
        return Ok(Err(e.message));
    }
    let full = format!("{}#{}", pr.repo, pr.number);
    if !ctx.is_human() && merger(r, ctx.cfg, pr)? == Merger::Owner {
        let label = super::proof::label(ctx.cfg, pr);
        match handed_to(r, &pr.url)? {
            Some(s) if ctx.session_id.as_deref() == Some(s.as_str()) => {}
            Some(s) => {
                return Ok(Err(format!(
                    "the owner handed {full} to another session ({s}): only it merges, unless he hands it to you"
                )));
            }
            None => {
                return Ok(Err(format!(
                    "the owner merges {full} ({AGENT_REPOS}): once ready it waits on Needs you as \"{READY}{label}\". \
                     If he said to merge it: `loom pr merge {label} --relayed --context \"<his words, where>\"`, which \
                     he confirms with his system check"
                )));
            }
        }
    }
    if (pin.no_ci || pin.early) && !ctx.is_human() {
        return Ok(Err(format!("an agent never merges {full} without green CI on its head; the owner may, himself")));
    }
    let as_merger = if ctx.is_human() { Merger::Owner } else { Merger::Agent };
    let waived = ctx.is_human() && ci_waiver(pr, pin);
    let mut ready = readiness(r, ctx.cfg, pr, as_merger, waived)?;
    let short = |s: Option<&str>| s.map(super::gate::short).unwrap_or("none").to_string();
    if let Some(h) =
        pin.head.as_deref().filter(|h| !pr.head_sha.as_deref().is_some_and(|x| super::gate::same_sha(x, h)))
    {
        ready.missing.push(format!(
            "loom checked head {} but the merge pins {}: it merges only the head it checked",
            short(pr.head_sha.as_deref()),
            short(Some(h))
        ));
    }
    if let Some(b) = pin.base.as_deref().filter(|b| pr.base.as_deref() != Some(*b)) {
        ready.missing.push(format!(
            "loom checked base {} but the merge pins {b}: it merges only into the base it checked",
            pr.base.as_deref().unwrap_or("none")
        ));
    }
    ready.ready = ready.missing.is_empty();
    Ok(Ok(ready))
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
    let merger = line_merger(&*tx, ctx.cfg, &pr)?;
    let r = readiness(&*tx, ctx.cfg, &pr, merger, false)?;
    if let Some(v) = &r.council {
        council::record(tx, ctx, &work, v)?;
    }
    let loom = super::gate::loom_ctx(tx, ctx)?;
    let open_ready = lines(&*tx, url, READY, &[DecisionState::Open])?;
    if merger == Merger::Owner && r.ready {
        if open_ready.is_empty() {
            ask_line(tx, &loom, &pr, &work, ready_line(&pr, &r), json!({}))?;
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
    let mut asked = false;
    for d in lines(&*tx, url, LOOK, &[DecisionState::Open, DecisionState::Answered, DecisionState::Done])? {
        asked |= look_of(&*tx, &d)?.as_deref() == Some(url);
    }
    if merger == Merger::Agent && look_waits && others_pass && pr.state == PrState::Open && !asked {
        ask_line(tx, &loom, &pr, &work, look_line(&pr, &r), json!({LOOK_FACT: pr.url}))?;
    }
    Ok(())
}

/// GitHub merges a pinned head into the base as it is then: only its "Require branches to be up to date" rule refuses a
/// base that moved after loom's last check. The warning for a base without it, from the PR as last synced.
pub fn base_warning(pr: &Pr) -> Option<String> {
    (pr.detail.base_strict != Some(true)).then(|| {
        format!(
            "{} doesn't require branches to be up to date: a push to it in the seconds before the merge lands untested \
             beside this PR",
            pr.base.as_deref().unwrap_or("its base")
        )
    })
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

/// Opens one of loom's lines about `pr` on `work`, naming the PR at the end of its `unblocks` (`gate::pr_of`), with
/// `extra` on its asked fact.
fn ask_line(
    tx: &mut dyn Tx,
    loom: &Ctx,
    pr: &Pr,
    work: &str,
    ask: DecisionAsk,
    extra: serde_json::Value,
) -> Result<()> {
    let ask = DecisionAsk { unblocks: format!("{work} merge ({})", pr.url), work_id: Some(work.to_string()), ..ask };
    super::decide::ask_with(tx, loom, &ask, extra).map(|_| ())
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

/// The meta row set once every closed merge gate was also closed on the team hub.
const HUB_GATES_CLOSED: &str = "merge.hub_gates_closed";

/// Merges ask nobody: every merge gate still open is dropped, as loom's own act. Once, every merge gate already
/// closed here is closed on the team hub too, where an older loom may have left it waiting on the owner; local
/// decisions stay as they were.
pub fn drop_old_gates(tx: &mut dyn Tx, ctx: &Ctx) -> Result<()> {
    let q = DecisionQuery { states: vec![DecisionState::Open], gate_for: Some(GateFor::Merge), ..Default::default() };
    let open = tx.decisions(&q)?;
    let hub_done = tx.meta(HUB_GATES_CLOSED)?.is_some();
    if open.is_empty() && hub_done {
        return Ok(());
    }
    let loom = super::gate::loom_ctx(tx, ctx)?;
    for d in open {
        let ev = loom.event(ty::DECISION_DROPPED).decision(&d.id).work(d.work_id.as_deref());
        emit(tx, &loom, ev.data(json!({"reason": GATES_GONE})))?;
    }
    if hub_done {
        return Ok(());
    }
    let closed = vec![DecisionState::Answered, DecisionState::Done, DecisionState::Dropped];
    let q = DecisionQuery { states: closed, gate_for: Some(GateFor::Merge), ..Default::default() };
    for d in tx.decisions(&q)? {
        let ev = loom.event(ty::HUB_GATE_CLOSED).decision(&d.id).work(d.work_id.as_deref());
        emit(tx, &loom, ev.dedupe(format!("{}:{}", ty::HUB_GATE_CLOSED, d.id)).data(json!({"reason": GATES_GONE})))?;
    }
    tx.set_meta(HUB_GATES_CLOSED, "1")
}
