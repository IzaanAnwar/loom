//! Merging without asking. A PR is ready when loom's merge checks pass on its current head (`council::evaluate`);
//! nobody approves it. Who presses merge is the owner's setting per repo, or one PR he hands to its agent (`who`); a
//! ready PR the owner merges is one Needs-you Merge row with its button. A PR with a check that is his gets his one look
//! (`look`), and his own merge may go without green CI (`waiver`).

mod lines;
mod look;
mod old_gates;
mod waiver;
mod who;

use serde::{Deserialize, Serialize};

use super::Ctx;
use super::council::{self, CheckKind, Mark, Verdict, When};
use crate::config::Config;
use crate::domain::model::*;
use crate::error::Result;
use crate::store::Reader;

pub use lines::{Line, LineMark, READY, line_mark, retire, settle, warm};
pub use look::{
    LOOK, LOOK_OPTIONS, LOOKS_GOOD, answer_look, guard_look, is_look, look_confirmation, look_needs_proof, looked,
    refuse_copy,
};
pub use old_gates::{GATES_GONE, drop_old_gates};
pub use waiver::{MERGED_BEFORE_GREEN, Pin};
pub use who::{
    ANOTHER_REPO, AGENT_REPOS, GrantIds, Handover, RepoIds, canonical_repos, change_words, grant_ids, hand_over, handed_to, handover,
    line_merger, merger, repo_count, repo_name, synced_repo_ids,
};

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
    /// Of `missing`, what no wait clears (all but checks still running on the head), each led by who clears it: a
    /// merge stops at once on these instead of waiting.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stuck: Vec<String>,
    /// The PR has a check only the owner's look passes (UI customers see, money or pricing UI).
    pub owner_look: bool,
    /// CI on the head passes on local proof: GitHub couldn't start it, and the repo's checks passed on the head's tree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_proof: Option<super::local_proof::LocalProof>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub council: Option<Verdict>,
}

/// Where `pr` stands for a merge by `merger`: ready once it is open and every merge check passes on its head. A
/// check only the owner's look passes holds an agent's merge until he looked, unless full throttle covers the PR
/// (`throttled`) and it is a plain look (`throttle_drops`); the owner looks when he merges.
/// `ci_waived`: the merge may go without green CI on this head (`waiver::ci_waiver`).
pub fn readiness(
    r: &dyn Reader,
    cfg: &Config,
    pr: &Pr,
    merger: Merger,
    ci_waived: bool,
    throttled: bool,
) -> Result<Readiness> {
    let (mut missing, mut stuck) = (Vec::new(), Vec::new());
    let look = match merger {
        Merger::Agent => open_look(r, pr)?,
        Merger::Owner => None,
    };
    let mut hold = |why: String, who: Option<String>| {
        if let Some(who) = who {
            stuck.push(format!("{who}: {why}"));
        }
        missing.push(why);
    };
    match pr.state {
        PrState::Open => {}
        PrState::Draft => hold("the PR is a draft: mark it ready for review".to_string(), Some(AGENT.into())),
        s => hold(format!("the PR is {s}"), Some(AGENT.into())),
    }
    let work = pr.work_id.as_deref().map(|w| r.work(w)).transpose()?.flatten();
    let council = match &work {
        Some(w) => Some(council::evaluate(r, cfg, pr, w, When::Merge)?),
        None => {
            let why = "no loom item: name one in the branch (`item-n-...`) or a `Work: ITEM-n` line in the PR body";
            hold(why.into(), Some(AGENT.into()));
            None
        }
    };
    let checks = council.as_ref().map(|v| v.checks.as_slice()).unwrap_or_default();
    let owner_look = checks.iter().any(|c| c.kind == CheckKind::Owner);
    let local_proof = checks.iter().find(|c| c.kind == CheckKind::CiOnHead && c.mark == Mark::Pass);
    let local_proof = local_proof.and_then(|c| c.local_proof.clone());
    for c in checks {
        let holds = match c.mark {
            Mark::Pass => false,
            Mark::Fail => !(ci_waived && c.kind == CheckKind::CiOnHead),
            Mark::Owner => merger == Merger::Agent && !(throttled && throttle_drops(c)),
        };
        if holds {
            let fix = c.fix.as_deref().map(|f| format!("; to clear: {f}")).unwrap_or_default();
            hold(format!("{}: {}{fix}", c.name, c.why), who_clears(c, pr, look.as_deref()));
        }
    }
    let label = super::proof::label(cfg, pr);
    Ok(Readiness {
        pr: pr.url.clone(),
        label,
        merger,
        ready: missing.is_empty(),
        missing,
        stuck,
        owner_look,
        local_proof,
        council,
    })
}

/// Who clears a held check that no wait clears.
const AGENT: &str = "the PR's agent clears it";

/// How long a new head may show no checks before "no checks ran" stops being a wait: checks register within
/// seconds of a push.
const CHECKS_GRACE: std::time::Duration = std::time::Duration::from_secs(180);

/// Who clears held check `c`, or None when it clears on its own: checks still running on the head, or none reported
/// yet on a head pushed (loom's sighting of it, else the PR's opening) less than `CHECKS_GRACE` before its last sync.
/// The owner's look is someone's only once its line (`look`) is open, and names it and how to wait for it; everything
/// else waits on the PR's agent.
fn who_clears(c: &council::CheckResult, pr: &Pr, look: Option<&str>) -> Option<String> {
    use super::local_proof::{CiStart, ci_start};
    let pushed = pr.detail.head_seen_at.or(pr.opened_at);
    let fresh = pushed.is_none_or(|at| pr.synced_at < at.plus(CHECKS_GRACE));
    let clears_alone = match ci_start(pr) {
        CiStart::Running => !pr.detail.ci_blocked,
        CiStart::NoChecks => fresh,
        _ => false,
    };
    match c.kind {
        CheckKind::CiOnHead if clears_alone => None,
        // The look is asked once the other checks pass: until its line is open, waiting on them is the way.
        CheckKind::Owner => look.map(|id| {
            format!("the owner clears it with his look, {id} on Needs you (`loom wait ask {id}`, then merge again)")
        }),
        _ => Some(AGENT.to_string()),
    }
}

/// The open look line loom asked the owner for `pr`, if any.
fn open_look(r: &dyn Reader, pr: &Pr) -> Result<Option<String>> {
    let q = crate::store::DecisionQuery { states: vec![DecisionState::Open], ..Default::default() };
    for d in r.decisions(&q)? {
        if line_mark(r, &d)?.is_some_and(|m| m.line == Line::Look && m.pr == pr.url) {
            return Ok(Some(d.id));
        }
    }
    Ok(None)
}

/// The owner's plain look before a merge: the one check full throttle drops.
pub const PLAIN_LOOK: &str = "customer-ui";

/// Whether full throttle lets an agent merge past check `c`: only the plain look, never any other check.
pub fn throttle_drops(c: &council::CheckResult) -> bool {
    c.kind == CheckKind::Owner && c.id == PLAIN_LOOK
}

/// Before a merge of `pr` by the caller, from one read: why it may never merge it (`refusal`, which no wait clears),
/// and where it stands at exactly the head and base the merge pins, with the owner's own waiver of CI (`waiver`).
/// Both are read, so one answer says everything missing.
pub fn check(r: &dyn Reader, ctx: &Ctx, pr: &Pr, pin: &Pin) -> Result<(Option<String>, Readiness)> {
    let refused = refusal(r, ctx, pr, pin)?;
    let merger = if ctx.is_human() { Merger::Owner } else { Merger::Agent };
    let waiver = waiver::ci_waiver(pr, pin);
    let throttled = super::throttle::covers(r, ctx.cfg, pr, ctx.now)?;
    let mut ready = readiness(r, ctx.cfg, pr, merger, waiver == Ok(true), throttled)?;
    if let Err(why) = waiver {
        ready.stuck.push(format!("the owner clears it: {why}"));
        ready.missing.push(why);
    }
    ready.missing.extend(pin_mismatches(pr, pin));
    ready.ready = ready.missing.is_empty();
    Ok((refused, ready))
}

/// Why the caller may not merge `pr` at all: someone else's PR; for an agent, a PR the owner merges and didn't hand
/// it, or a merge without green CI.
fn refusal(r: &dyn Reader, ctx: &Ctx, pr: &Pr, pin: &Pin) -> Result<Option<String>> {
    if let Some(b) = pr.branch.as_deref().filter(|b| super::yard::is_yard(b)) {
        return Ok(Some(super::yard::local_only(b, "be merged")));
    }
    if let Err(e) = who::refuse_others(ctx.cfg, pr) {
        return Ok(Some(e.message));
    }
    if ctx.is_human() {
        return Ok(None);
    }
    let full = format!("{}#{}", pr.repo, pr.number);
    if merger(r, ctx.cfg, pr, ctx.now)? == Merger::Owner {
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
    if pin.waives_ci() {
        let label = super::proof::label(ctx.cfg, pr);
        return Ok(Some(format!(
            "an agent never merges {full} before CI is green. If the owner wants it merged now, he runs `loom pr merge \
             {label} -- --owner-skip-ci` himself"
        )));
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
