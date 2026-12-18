//! Merging without asking. A PR is ready when loom's merge checks pass on its current head (`council::evaluate`);
//! nobody approves it. Who presses merge is the owner's setting per repo, or one PR he hands to its agent (`who`); a
//! ready PR the owner merges is one Needs-you line with the command. A PR with a check that is his gets his one look
//! (`look`), and his own merge may go without green CI (`waiver`).

mod look;
mod old_gates;
mod waiver;
mod who;

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::council::{self, CheckKind, Mark, Verdict, When};
use super::{Ctx, emit};
use crate::config::Config;
use crate::domain::event::ty;
use crate::domain::input::DecisionAsk;
use crate::domain::model::*;
use crate::error::Result;
use crate::store::{DecisionQuery, Reader, Tx};

pub use look::{LOOK, LOOK_FIRST, answer_look, guard_look, look_confirmation, look_needs_proof, looked, refuse_copy};
pub use old_gates::{GATES_GONE, drop_old_gates};
pub use waiver::Pin;
pub use who::{
    AGENT_REPOS, GrantIds, Handover, RepoIds, canonical_repos, grant_ids, hand_over, handed_to, handover, ids_in,
    merger, synced_repo_ids,
};

/// The Needs-you line of a ready PR the owner merges.
pub const READY: &str = "Ready to merge: ";

/// Who presses merge on a ready PR.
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
/// `ci_waived` is the owner's own waiver covering the PR's CI as the latest sync read it (`waiver::ci_waiver`), never
/// an agent's.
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

/// Before a merge of `pr` by the caller, from one read: refused (`refusal`), or where it stands at exactly the head
/// and base the merge pins, with the owner's own CI waiver when he merges (`waiver`). `Ok(Err(why))` is a refusal no
/// wait clears.
pub fn check(r: &dyn Reader, ctx: &Ctx, pr: &Pr, pin: &Pin) -> Result<std::result::Result<Readiness, String>> {
    if let Some(why) = refusal(r, ctx, pr, pin)? {
        return Ok(Err(why));
    }
    let (merger, waiver) = match ctx.is_human() {
        true => (Merger::Owner, waiver::ci_waiver(pr, pin)),
        false => (Merger::Agent, Ok(false)),
    };
    let mut ready = readiness(r, ctx.cfg, pr, merger, waiver == Ok(true))?;
    ready.missing.extend(waiver.err());
    ready.missing.extend(pin_mismatches(pr, pin));
    ready.ready = ready.missing.is_empty();
    Ok(Ok(ready))
}

/// Why the caller may not merge `pr` at all: someone else's PR; for an agent, a PR the owner merges or handed to
/// another session, or a merge without green CI.
fn refusal(r: &dyn Reader, ctx: &Ctx, pr: &Pr, pin: &Pin) -> Result<Option<String>> {
    if let Err(e) = who::refuse_others(ctx.cfg, pr) {
        return Ok(Some(e.message));
    }
    if ctx.is_human() {
        return Ok(None);
    }
    let full = format!("{}#{}", pr.repo, pr.number);
    if merger(r, ctx.cfg, pr)? == Merger::Owner {
        let label = super::proof::label(ctx.cfg, pr);
        match handed_to(r, pr)? {
            Some(s) if ctx.session_id.as_deref() == Some(s.as_str()) => {}
            Some(s) => {
                return Ok(Some(format!(
                    "the owner handed {full} to another session ({s}): only it merges, unless he hands it to you"
                )));
            }
            None => {
                return Ok(Some(format!(
                    "the owner merges {full} ({AGENT_REPOS}): once ready it waits on Needs you as \"{READY}{label}\". \
                     If he said to merge it: `loom pr merge {label} --relayed --context \"<his words, where>\"`, which \
                     he confirms with his system check"
                )));
            }
        }
    }
    if pin.no_ci || pin.early {
        return Ok(Some(format!("an agent never merges {full} without green CI on its head; the owner may, himself")));
    }
    Ok(None)
}

/// The head and base the merge pins that differ from those loom checked: it merges only what it checked.
fn pin_mismatches(pr: &Pr, pin: &Pin) -> Vec<String> {
    let short = |s: Option<&str>| s.map(super::gate::short).unwrap_or("none").to_string();
    let mut out = Vec::new();
    if let Some(h) =
        pin.head.as_deref().filter(|h| !pr.head_sha.as_deref().is_some_and(|x| super::gate::same_sha(x, h)))
    {
        out.push(format!(
            "loom checked head {} but the merge pins {}: it merges only the head it checked",
            short(pr.head_sha.as_deref()),
            short(Some(h))
        ));
    }
    if let Some(b) = pin.base.as_deref().filter(|b| pr.base.as_deref() != Some(*b)) {
        out.push(format!(
            "loom checked base {} but the merge pins {b}: it merges only into the base it checked",
            pr.base.as_deref().unwrap_or("none")
        ));
    }
    out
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
    let merger = who::line_merger(&*tx, ctx.cfg, &pr)?;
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
    let Some(this) = look::LookedAt::of(&pr) else { return Ok(()) };
    let mut asked = false;
    for d in lines(&*tx, url, LOOK, &[DecisionState::Open, DecisionState::Answered, DecisionState::Done])? {
        let for_this = look::look_of(&*tx, &d)?.as_ref() == Some(&this);
        asked |= for_this;
        if !for_this && d.state == DecisionState::Open {
            let ev = loom.event(ty::DECISION_DROPPED).decision(&d.id).work(d.work_id.as_deref());
            emit(tx, &loom, ev.data(json!({"reason": "another PR took this URL"})))?;
        }
    }
    if merger == Merger::Agent && look_waits && others_pass && pr.state == PrState::Open && !asked {
        ask_line(tx, &loom, &pr, &work, look::look_line(&pr, &r), this.fact())?;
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
