use serde_json::json;

use crate::domain::event::ty;
use crate::domain::model::*;
use crate::error::{Error, Result};
use crate::store::{DecisionQuery, Reader, Tx};

use super::{Ctx, emit, need_work};

/// The PR URL a sync-opened merge gate names at the end of its `unblocks`: on github.com or a GitHub Enterprise
/// Server, read by the shared PR URL parser (CER-783 review round 2, S1). Only a PR loom synced has a head to approve.
pub fn pr_of(unblocks: &str) -> Option<&str> {
    let inner = unblocks.trim_end().strip_suffix(')')?;
    let start = inner.rfind('(')?;
    let url = &inner[start + 1..];
    crate::gh::parse_pr_url(url).is_ok().then_some(url)
}

/// Why a gate was dropped when its PR closed without merging. It releases the merge only while the PR stays closed:
/// reopened, the same gate holds again and is not asked twice (third review B2, `dropped_but_holding`).
pub const CLOSED_PR_GATE: &str = "its PR was closed without merging";

/// CER-583: a PR closed without merging leaves its gates moot: they are dropped, so no next step points at a
/// review of a PR that is gone.
pub fn retire_closed_pr(tx: &mut dyn Tx, ctx: &Ctx, url: &str) -> Result<()> {
    let q = DecisionQuery { states: vec![DecisionState::Open], gates_only: true, ..Default::default() };
    let gates: Vec<Decision> = tx.decisions(&q)?.into_iter().filter(|d| pr_of(&d.unblocks) == Some(url)).collect();
    if gates.is_empty() {
        return Ok(());
    }
    let loom = loom_ctx(tx, ctx)?;
    for d in gates {
        let ev = loom.event(crate::domain::event::ty::DECISION_DROPPED).decision(&d.id).work(d.work_id.as_deref());
        super::emit(tx, &loom, ev.data(serde_json::json!({"reason": CLOSED_PR_GATE})))?;
    }
    Ok(())
}

/// Re-review NEW-B1: loom's own gate drops (moot, PR closed) are recorded as `service:loom`'s, whoever's command led to
/// them, so a drop's reason releases a merge gate only when loom itself gave it, never on its words alone.
pub fn loom_ctx<'a>(tx: &mut dyn Tx, ctx: &Ctx<'a>) -> Result<Ctx<'a>> {
    let actor = super::overlap::service();
    if tx.actor(&actor.id)?.is_none() {
        tx.upsert_actor(&actor)?;
    }
    Ok(Ctx { actor, session_id: None, run_id: None, grant: None, on_behalf_of: None, ..ctx.clone() })
}

/// CER-726 review S3: the team hub as an actor, for what a teammate did on the team board (a card cancelled there
/// cancels its item here): never recorded as this laptop's owner's act.
pub fn hub_ctx<'a>(tx: &mut dyn Tx, ctx: &Ctx<'a>) -> Result<Ctx<'a>> {
    let actor = Actor {
        id: "service:hub".to_string(),
        kind: ActorKind::Service,
        name: Some("team hub".to_string()),
        gh_login: None,
        linear_id: None,
        is_self: false,
    };
    if tx.actor(&actor.id)?.is_none() {
        tx.upsert_actor(&actor)?;
    }
    Ok(Ctx { actor, session_id: None, run_id: None, grant: None, on_behalf_of: None, ..ctx.clone() })
}

/// A gate whose PR is closed without merging: moot, whatever its state says (gates from before CER-583).
pub fn on_closed_pr(r: &dyn Reader, d: &Decision) -> Result<bool> {
    let Some(url) = pr_of(&d.unblocks) else { return Ok(false) };
    Ok(r.pr(url)?.is_some_and(|p| p.state == PrState::Closed))
}

/// The gates that hold the transition: on the item (for a merge, only those for `pr` or naming no PR), and for a
/// merge of `pr` those of every item the PR delivers and every merge gate that names it on any item (re-review
/// NEW-B2: moving the PR to another item with `work link`/`unlink` or a retitle leaves its gates holding).
pub fn holding(r: &dyn Reader, ctx: &Ctx, work: Option<&str>, pr: Option<&str>, before: GateFor) -> Result<Vec<Decision>> {
    // D-1023: with merge gates the owner's alone, only the owner's own yes (the board, a terminal) passes one; an
    // agent's, the council's or a rule's answer recorded before (or with the setting off) still holds the merge, and
    // so does a drop while the PR is open: only loom's own drop as moot lets it go (one for a closed PR, while it stays closed).
    let owner_only = before == GateFor::Merge && super::settings::gates_owner_only(r, ctx.cfg)?;
    let mut states = vec![DecisionState::Open, DecisionState::Answered, DecisionState::Done];
    // A dropped merge gate may hold still (`dropped_but_holding`: the owner's alone, or its closed PR reopened).
    if before == GateFor::Merge {
        states.push(DecisionState::Dropped);
    }
    // Third review S2: for a merge of `pr`, the gates of every item the PR delivers (its first and each further one),
    // so a retitle that puts another item first leaves the old item's gates holding.
    let mut items: Vec<String> = work.map(str::to_string).into_iter().collect();
    if let (GateFor::Merge, Some(url)) = (before, pr)
        && let Some(p) = r.pr(url)?
    {
        for w in p.work_id.iter().chain(&p.also_work) {
            if !items.contains(w) {
                items.push(w.clone());
            }
        }
    }
    // CER-626: a gate answered with anything but a yes ("Hold", "explain the changes and ask again") still holds.
    let mut found: Vec<Decision> = Vec::new();
    let add = |found: &mut Vec<Decision>, d: Decision| {
        if !found.iter().any(|f| f.id == d.id) {
            found.push(d);
        }
    };
    for w in &items {
        let q = DecisionQuery {
            work_id: Some(w.clone()),
            states: states.clone(),
            gate_for: Some(before),
            ..Default::default()
        };
        for d in r.decisions(&q)? {
            add(&mut found, d);
        }
    }
    if let (GateFor::Merge, Some(url)) = (before, pr) {
        let q = DecisionQuery { states, gate_for: Some(GateFor::Merge), unblocks_pr: Some(url.to_string()), ..Default::default() };
        for d in r.decisions(&q)?.into_iter().filter(|d| pr_of(&d.unblocks) == Some(url)) {
            add(&mut found, d);
        }
    }
    let mut open = Vec::new();
    for d in found {
        let holds = match d.state {
            DecisionState::Open => true,
            DecisionState::Dropped => dropped_but_holding(r, ctx, &d)?,
            _ => {
                let approved = d.answer.as_deref().is_some_and(|a| super::decide::gate_approves(d.kind, &d.options, a));
                !approved || (owner_only && !answered_by_owner(&d)) || super::proven::head_moved(r, &d)?
            }
        };
        if holds {
            open.push(d);
        }
    }
    // Sync opens a merge gate per PR (`unblocks` ends in "(<url>)"); another synced PR's gate on the same item is
    // about that PR's changes, not this one's. A link loom never synced (a partner's PR named in a work-wide gate's
    // explanation) says nothing of which PR the gate is for, so that gate holds.
    if let (GateFor::Merge, Some(url)) = (before, pr) {
        let mut mine = Vec::with_capacity(open.len());
        for d in open {
            let other_pr = match pr_of(&d.unblocks) {
                Some(other) if other != url => r.pr(other)?.is_some(),
                _ => false,
            };
            if !other_pr {
                mine.push(d);
            }
        }
        open = mine;
    }
    Ok(open)
}

/// Open gate decisions for the transition; `ok` is false while any is open (the CLI exits 5).
pub fn check(r: &dyn Reader, ctx: &Ctx, work_id: Option<&str>, pr: Option<&str>, before: GateFor) -> Result<GateCheck> {
    let work = match (work_id, pr) {
        (Some(w), _) => Some(need_work(r, w)?.id),
        (None, Some(url)) => r.pr(url)?.ok_or_else(|| Error::not_found("PR", url))?.work_id,
        (None, None) => return Err(Error::usage("gate check needs --work or --pr")),
    };
    let open = holding(r, ctx, work.as_deref(), pr, before)?;
    let claimed_by = match (before, pr) {
        (GateFor::Merge, Some(url)) => super::claim::owner(r, ctx.now, ClaimKind::Pr, url)?
            .filter(|o| !ctx.is_human() && ctx.session_id.as_deref() != Some(o.claim.session_id.as_str())),
        _ => None,
    };
    let council = match (before, pr) {
        (GateFor::Merge, Some(url)) => super::council::recheck(r, ctx.cfg, url)?,
        _ => None,
    };
    let ok = open.is_empty() && claimed_by.is_none() && council.as_ref().is_none_or(|v| v.passed);
    let waiting = match (before, pr) {
        (GateFor::Merge, Some(url)) => waiting_on(r, ctx, &open, url)?,
        _ => Vec::new(),
    };
    Ok(GateCheck { work_id: work, pr: pr.map(str::to_string), before, ok, open, claimed_by, council, waiting })
}

/// Why sync drops a domain gate the PR's own change no longer needs.
pub const MOOT_GATE: &str = "the PR's own change no longer touches these paths (judged against its fork point)";
/// Why an item's open gates are dropped once it shipped or was cancelled (never a merge gate whose PR is open).
pub const SHIPPED_GATE: &str = "the item shipped; its gate is moot";

/// D-1023: a merge gate dropped (by the owner, an agent, a rule) while its PR is still open, with merge gates the
/// owner's alone: it still holds the merge until the owner's own Approve. Only loom's own drops release one: moot
/// (GitHub's file list for the PR no longer touches its paths) recorded by a `service:*` actor; the reason's words
/// alone release nothing. Its item shipping or being cancelled never does (re-review NEW-B1, Mori). A gate loom
/// dropped because its PR closed holds again once the PR is reopened, whatever the setting: the drop only stood for
/// the PR being closed (third review B2).
pub fn dropped_but_holding(r: &dyn Reader, ctx: &Ctx, d: &Decision) -> Result<bool> {
    let _ = ctx;
    dropped_holds(r, d)
}

fn dropped_holds(r: &dyn Reader, d: &Decision) -> Result<bool> {
    if d.state != DecisionState::Dropped || d.gate_for != Some(GateFor::Merge) || !pr_open_for(r, d)? {
        return Ok(false);
    }
    if dropped_for_closed_pr(r, &d.id)? {
        return Ok(true);
    }
    if !super::settings::owner_only_stored(r)? {
        return Ok(false);
    }
    Ok(!dropped_by_loom(r, d)?)
}

/// CER-654: whether a merge gate holds its merge now, as `holding` judges each gate (open; answered with anything but
/// a yes, or under D-1023 by anyone but the owner; dropped but holding): what the team hub must show as waiting on
/// the owner. From the store alone, for the link, which has no Ctx.
pub fn merge_gate_holds(r: &dyn Reader, d: &Decision) -> Result<bool> {
    if d.gate_for != Some(GateFor::Merge) {
        return Ok(false);
    }
    Ok(match d.state {
        DecisionState::Open => true,
        DecisionState::Dropped => dropped_holds(r, d)?,
        _ => {
            let approved = d.answer.as_deref().is_some_and(|a| super::decide::gate_approves(d.kind, &d.options, a));
            let owner_only = super::settings::owner_only_stored(r)?;
            (!approved || (owner_only && !answered_by_owner(d)) || super::proven::head_moved(r, d)?)
                && pr_open_for(r, d)?
        }
    })
}

/// The gate's latest drop, if any.
fn latest_drop(r: &dyn Reader, id: &str) -> Result<Option<Event>> {
    let q = crate::store::EventQuery {
        decision_id: Some(id.to_string()),
        kinds: vec![ty::DECISION_DROPPED.into()],
        newest_first: true,
        limit: Some(1),
        ..Default::default()
    };
    Ok(r.events(&q)?.into_iter().next())
}

fn loom_dropped(e: &Event, reason: &str) -> bool {
    e.actor_id.starts_with("service:") && e.data.get("reason").and_then(|v| v.as_str()) == Some(reason)
}

/// The gate's latest drop was loom's own because its PR closed without merging.
pub fn dropped_for_closed_pr(r: &dyn Reader, id: &str) -> Result<bool> {
    Ok(latest_drop(r, id)?.is_some_and(|e| loom_dropped(&e, CLOSED_PR_GATE)))
}

/// The gate's latest drop was loom's own and still releases it: as moot, or for a closed PR only while that PR is
/// not open (a reopened PR's gate holds again, third review B2).
pub fn dropped_by_loom(r: &dyn Reader, d: &Decision) -> Result<bool> {
    let Some(e) = latest_drop(r, &d.id)? else { return Ok(false) };
    Ok(loom_dropped(&e, MOOT_GATE) || (loom_dropped(&e, CLOSED_PR_GATE) && !pr_open_for(r, d)?))
}

/// The path patterns a sync-opened path gate was opened with (`decision.asked` `data.paths`); None for a gate from
/// before they were kept.
pub fn opened_paths(r: &dyn Reader, id: &str) -> Result<Option<Vec<String>>> {
    let q = crate::store::EventQuery {
        decision_id: Some(id.to_string()),
        kinds: vec![ty::DECISION_ASKED.into()],
        limit: Some(1),
        ..Default::default()
    };
    Ok(r.events(&q)?.first().and_then(|e| {
        e.data.get("paths")?.as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
    }))
}

/// The PR a merge gate is for is still open: the one its `unblocks` names, else (an agent-asked gate) any open PR on
/// its item.
pub fn pr_open_for(r: &dyn Reader, d: &Decision) -> Result<bool> {
    let open = |p: &Pr| matches!(p.state, PrState::Open | PrState::Draft);
    match pr_of(&d.unblocks) {
        Some(url) => Ok(r.pr(url)?.is_some_and(|p| open(&p))),
        None => match d.work_id.as_deref() {
            Some(w) => Ok(r
                .prs(&crate::store::PrQuery { work_id: Some(w.to_string()), ..Default::default() })?
                .iter()
                .any(open)),
            None => Ok(false),
        },
    }
}

/// The gate's answer is the owner's own: given on the board or in a terminal (or imported), never an agent's, the
/// council's or a rule's, and not an agent acting on the owner's behalf.
pub fn answered_by_owner(d: &Decision) -> bool {
    match &d.answer_from {
        Some(f) => matches!(f.via, AnswerVia::Board | AnswerVia::Terminal | AnswerVia::Import) && d.answered_grant.is_none(),
        None => d.answered_grant.is_none() && d.answered_by.as_deref().is_some_and(|b| !b.starts_with("service:") && !b.starts_with("agent:")),
    }
}

/// Two spellings of one commit: equal, or one a prefix (7 or more characters) of the other.
pub fn same_sha(a: &str, b: &str) -> bool {
    let n = a.len().min(b.len());
    n >= 7 && a[..n].eq_ignore_ascii_case(&b[..n])
}

pub fn short(sha: &str) -> &str {
    &sha[..sha.len().min(7)]
}

/// `ref` names a PR other than `url` (a PR link with `/files` or `#...` after it is the same PR).
pub fn names_other_pr(reference: Option<&str>, url: &str) -> bool {
    let Some(r) = reference.map(str::trim) else { return false };
    r.contains("/pull/") && r != url && !r.starts_with(&format!("{url}/")) && !r.starts_with(&format!("{url}#"))
}

/// The item's open gates that have a stage, with the PR each is for.
fn staged(r: &dyn Reader, work_id: &str) -> Result<Vec<(Decision, String)>> {
    Ok(r.decisions(&DecisionQuery {
        work_id: Some(work_id.to_string()),
        states: vec![DecisionState::Open],
        gates_only: true,
        ..Default::default()
    })?
    .into_iter()
    .filter(|d| d.stage.is_some())
    .filter_map(|d| pr_of(&d.unblocks).map(str::to_string).map(|url| (d, url)))
    .collect())
}

/// A review of `reviewed` holds on the PR's head: the same commit, or a head that only merged its base in since
/// (the same patch, CER-308: "update branch" no longer sends a reviewed gate back).
fn covers(cfg: &crate::config::Config, pr: &Pr, reviewed: &str, head: &str) -> bool {
    same_sha(reviewed, head) || crate::gh::heads::PrClone::open(&cfg.gh, pr).is_some_and(|c| c.carries(reviewed))
}

/// The latest review evidence about the PR, on any item it delivers, says it passed at `head` (or a head it
/// carries to).
fn evidence_passes(r: &dyn Reader, ctx: &Ctx, work_id: &str, pr: &Pr, head: &str) -> Result<bool> {
    let latest = super::council::pr_evidence(r, pr, work_id)?
        .into_iter()
        .rfind(|e| e.kind == EvidenceKind::Review && !super::council::about_other_pr(ctx.cfg, e, &pr.url));
    Ok(latest.is_some_and(|e| e.ok && e.revision.as_deref().is_some_and(|rev| covers(ctx.cfg, pr, rev, head))))
}

/// Records review evidence on each staged gate of the PRs it names (all the item's when it names none) and restages
/// them, and the same for the gates of the other items those PRs deliver (a grouped PR's gate sits on its first
/// item). A passing review is for the head it names; a failing one clears what an earlier review recorded.
pub fn record_review(tx: &mut dyn Tx, ctx: &Ctx, e: &Evidence, data: serde_json::Value) -> Result<()> {
    let named = super::council::named_prs(ctx.cfg, e);
    let mut items: Vec<(String, Option<String>)> = Vec::new();
    let q = crate::store::PrQuery {
        work_id: Some(e.work_id.clone()),
        states: vec![PrState::Open, PrState::Draft],
        ..Default::default()
    };
    for p in tx.prs(&q)?.into_iter().filter(|p| named.is_empty() || named.contains(&p.url)) {
        for w in p.work_id.iter().chain(&p.also_work).filter(|w| **w != e.work_id) {
            items.push((w.clone(), Some(p.url.clone())));
        }
    }
    items.push((e.work_id.clone(), None));
    for (work, only) in items {
        for (d, url) in staged(&*tx, &work)? {
            if only.as_deref().is_some_and(|u| u != url) || (!named.is_empty() && !named.contains(&url)) {
                continue;
            }
            // A passing review is for the head it names, never the PR's current one (review S7).
            let head = match e.ok {
                false => None,
                true => match head_for(ctx.cfg, e, &url) {
                    Some(h) => Some(h),
                    None => continue,
                },
            };
            reviewed(tx, ctx, &d, &url, head.as_deref(), e.ok, data.clone())?;
        }
        restage(tx, ctx, &work, None)?;
    }
    Ok(())
}

/// The head a review read on the PR at `url`: its `<pr>@<sha>` for that PR, else its revision.
fn head_for(cfg: &crate::config::Config, e: &Evidence, url: &str) -> Option<String> {
    let annotated = super::evidence::annotated_heads(e.reference.as_deref());
    annotated
        .iter()
        .find(|(target, _)| super::proof::pr_url(cfg, target).as_deref() == Some(url))
        .map(|(_, sha)| sha.clone())
        .or_else(|| e.revision.clone())
}

/// One gate's `decision.reviewed`: the head its review was for, none when the review failed.
pub fn reviewed(
    tx: &mut dyn Tx,
    ctx: &Ctx,
    d: &Decision,
    url: &str,
    head: Option<&str>,
    ok: bool,
    mut data: serde_json::Value,
) -> Result<()> {
    data["head"] = json!(head);
    data["ok"] = json!(ok);
    let ev = ctx.event(ty::DECISION_REVIEWED).decision(&d.id).work(d.work_id.as_deref()).subject(url.to_string());
    emit(tx, ctx, ev.data(data))?;
    Ok(())
}

/// The council's merge checks on the PR's head that fail (the owner's own checks don't: those are what the owner
/// decides once the gate is ready).
pub fn council_failing(r: &dyn Reader, ctx: &Ctx, pr: &Pr, work_id: &str) -> Result<Vec<super::council::CheckResult>> {
    if ctx.cfg.council.check.is_empty() {
        return Ok(Vec::new());
    }
    let Some(work) = r.work(work_id)? else { return Ok(Vec::new()) };
    let v = super::council::evaluate(r, ctx.cfg, pr, &work, super::council::When::Merge)?;
    Ok(v.checks.into_iter().filter(|c| c.mark == super::council::Mark::Fail).collect())
}

/// Moves each open sync-opened gate on the item (only those for `pr` when given) to the stage its PR earns:
/// ready when the checks on the PR's current head are green (or there are none), a review passed for that head and
/// no council check fails; waiting on review otherwise. Each move is a `decision.staged` event that says why. Then the council
/// settles: a ready gate whose PR's checks all pass with none for the owner passes on its own.
pub fn restage(tx: &mut dyn Tx, ctx: &Ctx, work_id: &str, pr: Option<&str>) -> Result<()> {
    for (d, url) in staged(&*tx, work_id)? {
        if pr.is_some_and(|p| p != url) {
            continue;
        }
        let Some(p) = tx.pr(&url)?.filter(|p| p.state == PrState::Open) else { continue };
        let w = waiting(&*tx, ctx, &d, &p, work_id)?;
        if d.stage == Some(w.stage) {
            continue;
        }
        let why = match w.stage {
            GateStage::Ready => format!("ready for the owner: {}", w.why.join("; ")),
            _ => format!("back to waiting on review: {}", w.why.join("; ")),
        };
        let data = json!({"from": d.stage, "to": w.stage, "why": why, "head": p.head_sha});
        let ev = ctx.event(ty::DECISION_STAGED).decision(&d.id).work(Some(work_id)).subject(url.clone());
        emit(tx, ctx, ev.data(data))?;
    }
    super::council::settle(tx, ctx, work_id, pr)
}

/// Where a sync-opened gate stands on its PR's current head, and why: the stage it earns, the reasons, and the
/// council checks that fail with what clears each.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Waiting {
    pub decision: String,
    pub stage: GateStage,
    pub why: Vec<String>,
    pub failing: Vec<super::council::CheckResult>,
}

pub fn waiting(r: &dyn Reader, ctx: &Ctx, d: &Decision, p: &Pr, work_id: &str) -> Result<Waiting> {
    let label = format!("{}#{}", p.repo.rsplit('/').next().unwrap_or(&p.repo), p.number);
    let head = p.head_sha.as_deref();
    let reviewed_here = |h: &str| d.reviewed_head.as_deref().is_some_and(|rv| covers(ctx.cfg, p, rv, h));
    let reviewed = match head {
        Some(h) => reviewed_here(h) || evidence_passes(r, ctx, work_id, p, h)?,
        None => false,
    };
    let skipped = super::skip_ci::approved_for(r, p)?;
    let green = matches!(p.ci, CiState::Success | CiState::None) || skipped.is_some();
    let failing = council_failing(r, ctx, p, work_id)?;
    let stage = if reviewed && green && failing.is_empty() { GateStage::Ready } else { GateStage::AwaitingReview };
    let at = head.map(short).unwrap_or("its head");
    let mut why = Vec::new();
    if stage == GateStage::Ready {
        let checks = match (&skipped, p.ci) {
            (_, CiState::Success) => "checks green".to_string(),
            (Some(d), _) => format!("checks {} but the owner chose to merge before CI finishes ({d})", p.ci),
            _ => "no checks".to_string(),
        };
        why.push(format!("reviewed at {at}, {checks}"));
    } else {
        match d.reviewed_head.as_deref() {
            Some(old) if !reviewed => why.push(format!("new commits on {label} ({at}) since the review at {}", short(old))),
            None if !reviewed => why.push(format!(
                "no passing review for {at}: `loom evidence add --work {work_id} --kind review --revision {at} --ref {label}`, \
                 or `loom decide ready {}`",
                d.id
            )),
            _ => {}
        }
        if !green {
            why.push(format!("checks {} on {at}", p.ci));
        }
        if !failing.is_empty() {
            let checks: Vec<String> = failing.iter().map(|c| format!("{} ({})", c.name, c.why)).collect();
            why.push(format!("council: {}", checks.join(", ")));
        }
    }
    Ok(Waiting { decision: d.id.clone(), stage, why, failing })
}

/// The open sync-opened gates of `pr`, each with where it stands.
pub fn waiting_on(r: &dyn Reader, ctx: &Ctx, open: &[Decision], url: &str) -> Result<Vec<Waiting>> {
    let Some(p) = r.pr(url)? else { return Ok(Vec::new()) };
    let mut out = Vec::new();
    for d in open.iter().filter(|d| d.stage.is_some() && pr_of(&d.unblocks) == Some(url)) {
        if let Some(w) = d.work_id.as_deref() {
            out.push(waiting(r, ctx, d, &p, w)?);
        }
    }
    Ok(out)
}

/// An item past the point its gates guard: in prod or cancelled. Its open gates are moot.
pub fn item_shipped(r: &dyn Reader, work: Option<&str>) -> Result<bool> {
    let Some(w) = work.map(|w| r.work(w)).transpose()?.flatten() else { return Ok(false) };
    Ok(matches!(w.stage, Stage::InProd | Stage::Cancelled))
}

/// Drops the open gates of an item that shipped or was cancelled, with why; the next fact can open new ones. A merge
/// gate whose PR is still open stays: only its PR closing or the owner's own answer clears it (re-review NEW-B1).
pub fn close_shipped(tx: &mut dyn Tx, ctx: &Ctx, work_id: &str) -> Result<()> {
    if !item_shipped(&*tx, Some(work_id))? {
        return Ok(());
    }
    let q = DecisionQuery {
        work_id: Some(work_id.into()),
        states: vec![DecisionState::Open],
        gates_only: true,
        ..Default::default()
    };
    let mut moot = Vec::new();
    for d in tx.decisions(&q)? {
        if d.gate_for == Some(GateFor::Merge) && pr_open_for(&*tx, &d)? {
            continue;
        }
        moot.push(d);
    }
    if moot.is_empty() {
        return Ok(());
    }
    let loom = loom_ctx(tx, ctx)?;
    for d in moot {
        let ev = loom.event(crate::domain::event::ty::DECISION_DROPPED).decision(&d.id).work(Some(work_id));
        super::emit(tx, &loom, ev.data(serde_json::json!({"reason": SHIPPED_GATE})))?;
    }
    Ok(())
}

/// `work` and every item with an open gate naming the PR at `url` (a PR moved to another item keeps its gates).
pub fn items_gating(r: &dyn Reader, work: Option<&str>, url: &str) -> Result<Vec<String>> {
    let mut out: Vec<String> = work.map(str::to_string).into_iter().collect();
    let q = DecisionQuery { states: vec![DecisionState::Open], gates_only: true, ..Default::default() };
    for d in r.decisions(&q)?.into_iter().filter(|d| pr_of(&d.unblocks) == Some(url)) {
        if let Some(w) = d.work_id
            && !out.contains(&w)
        {
            out.push(w);
        }
    }
    Ok(out)
}

/// Re-review NEW-B1: the item's open PRs that a merge gate still holds (the gates, per PR). An agent cancelling or
/// unlinking such an item would leave the gate behind its PR; the owner decides that.
pub fn held_prs(r: &dyn Reader, ctx: &Ctx, work_id: &str) -> Result<Vec<(String, Vec<String>)>> {
    let q = crate::store::PrQuery { work_id: Some(work_id.to_string()), states: vec![PrState::Open, PrState::Draft], ..Default::default() };
    let mut out = Vec::new();
    for p in r.prs(&q)? {
        let gates: Vec<String> = holding(r, ctx, Some(work_id), Some(&p.url), GateFor::Merge)?.into_iter().map(|d| d.id).collect();
        if !gates.is_empty() {
            out.push((p.url, gates));
        }
    }
    Ok(out)
}
