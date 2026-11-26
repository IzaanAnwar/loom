use std::collections::{BTreeMap, BTreeSet};

use crate::domain::model::*;
use crate::error::Result;
use crate::store::{PrQuery, Reader, RunQuery, Tx, WorkQuery};

use super::{Ctx, capacity, claim, live_states};

/// `next` in the caller's scope (CER-507: the list was scoped to the repo, the claim was not), then a work claim
/// for the caller's session on the first item that can start now and that no other live session owns: one
/// transaction, so two sessions never take the same item. An empty scope (`--all`) is the whole queue.
pub fn claim_next(tx: &mut dyn Tx, ctx: &Ctx, n: usize, scope: &Scope) -> Result<NextClaimed> {
    let session = ctx
        .session_id
        .clone()
        .ok_or_else(|| crate::error::Error::usage("next --claim runs inside a Claude Code session"))?;
    let Scoped { mut next, .. } = scoped(&*tx, ctx, usize::MAX, scope)?;
    let mut claimed = None;
    // A slot free: the first item in scope no other live session owns, walking past those that are taken.
    for it in next.items.iter().filter(|_| next.free_slots > 0) {
        let owner = claim::owner(&*tx, ctx.now, ClaimKind::Work, &it.work_id)?;
        if owner.is_some_and(|o| o.claim.session_id != session) {
            continue;
        }
        claimed = claim::claim(tx, ctx, ClaimKind::Work, &it.work_id, ClaimHow::Explicit, Some(&session))?;
        break;
    }
    next.items.truncate(n.max(1));
    Ok(NextClaimed { next, claimed })
}

/// Items with a child still open: a parent closes on its own evidence once its children are finished, so it isn't
/// started before then.
pub(super) fn open_parents(r: &dyn Reader) -> Result<BTreeSet<String>> {
    let open = vec![WorkState::Backlog, WorkState::Todo, WorkState::InProgress, WorkState::InReview];
    Ok(r.works(&WorkQuery { states: open, ..Default::default() })?.into_iter().filter_map(|w| w.parent_id).collect())
}

/// What is broken first (CER-507: an urgent item red on CI was missing from its repo's `next`): open items on now
/// whose open or merged PR (the owner's or an agent's; teammates own theirs) is red on CI, that haven't shipped and
/// that no other live session claims, held back like any other item; then urgent work, then queued work (queue order),
/// then runnable work by priority, resume before ready, the owner's rank and age. The first `free_slots` items can
/// start now; `held_by` names the limit when none can.
pub fn next(r: &dyn Reader, ctx: &Ctx, n: usize) -> Result<Next> {
    let busy: BTreeSet<String> = r
        .runs(&RunQuery { states: live_states(), ..Default::default() })?
        .into_iter()
        .filter_map(|r| r.work_id)
        .collect();
    let queued =
        r.runs(&RunQuery { states: vec![ExecState::Queued], kind: Some(RunKind::Builder), ..Default::default() })?;
    let mut items = Vec::new();
    let mut seen = BTreeSet::new();
    let window_start = ctx.now.minus(ctx.cfg.retry_window()?);
    let parents = open_parents(r)?;
    // Held back the same way for every item offered: blocked, running, an open parent, or failed too often lately.
    let held = |w: &Work| -> Result<Option<Vec<Run>>> {
        if w.blocked || busy.contains(&w.id) || parents.contains(&w.id) {
            return Ok(None);
        }
        let runs = r.runs(&RunQuery { work_id: Some(w.id.clone()), ..Default::default() })?;
        let failures = runs
            .iter()
            .filter(|r| matches!(r.exec_state, ExecState::Failed | ExecState::Lost) && r.started_at >= window_start)
            .count() as u32;
        Ok((failures < ctx.cfg.capacity.retry.max_failures).then_some(runs))
    };
    let red = r.prs(&PrQuery { states: vec![PrState::Open, PrState::Draft, PrState::Merged], ..Default::default() })?;
    let teammate = |a: &str| a != ctx.cfg.me.id && ctx.cfg.team.members.iter().any(|m| m.id == a);
    let ours = |p: &Pr| super::people::pr_author(ctx.cfg, p).is_none_or(|a| !teammate(&a));
    let mut fixes = Vec::new();
    for id in
        red.iter().filter(|p| p.ci == CiState::Failure && ours(p)).flat_map(|p| p.work_id.iter().chain(&p.also_work))
    {
        let Some(w) = r.work(id)? else { continue };
        let open = w.horizon == Horizon::Now
            && !matches!(w.stage, Stage::InProd | Stage::Cancelled)
            && w.state != WorkState::Cancelled;
        let taken = claim::owner(r, ctx.now, ClaimKind::Work, &w.id)?
            .is_some_and(|o| ctx.session_id.as_deref() != Some(o.claim.session_id.as_str()));
        if open && !taken && !seen.contains(&w.id) && held(&w)?.is_some() {
            seen.insert(w.id.clone());
            fixes.push(item(&w, "red CI", None));
        }
    }
    fixes.sort_by(|a, b| (a.priority, a.created_at, &a.work_id).cmp(&(b.priority, b.created_at, &b.work_id)));
    for q in &queued {
        let Some(w) = q.work_id.as_deref().map(|w| r.work(w)).transpose()?.flatten() else { continue };
        if seen.insert(w.id.clone()) {
            items.push(item(&w, "queued", Some(q.id.clone())));
        }
    }
    let review_full = capacity::refusal(r, ctx, None, &[])?
        .is_some_and(|e| e.details.get("limit").and_then(|l| l.as_str()) == Some("review.owner"));
    let mut rank = BTreeMap::new();
    let mut rest = Vec::new();
    let works = r.works(&WorkQuery {
        states: vec![WorkState::Todo, WorkState::InProgress],
        horizons: vec![Horizon::Now],
        ..Default::default()
    })?;
    for w in works {
        if seen.contains(&w.id) {
            continue;
        }
        let Some(runs) = held(&w)? else { continue };
        let resumable = runs.iter().rev().find(|r| {
            r.resumed_by.is_none()
                && r.kind == RunKind::Builder
                && matches!(
                    r.exec_state,
                    ExecState::Lost | ExecState::Interrupted | ExecState::Failed | ExecState::Killed
                )
        });
        let entry = match (w.state, resumable) {
            (WorkState::InProgress, Some(run)) if !review_full => item(&w, "resume", Some(run.id.clone())),
            (WorkState::Todo, _) if !review_full => item(&w, "ready", None),
            _ => continue,
        };
        rank.insert(w.id.clone(), w.plan_rank.unwrap_or(f64::INFINITY));
        rest.push(entry);
    }
    rest.sort_by(|a, b| {
        (a.priority, a.reason != "resume")
            .cmp(&(b.priority, b.reason != "resume"))
            .then(rank[&a.work_id].total_cmp(&rank[&b.work_id]))
            .then((a.created_at, &a.work_id).cmp(&(b.created_at, &b.work_id)))
    });
    let account = super::usage::account_of(r, ctx)?;
    let usage_hold = usage_forecast(r, ctx.now, account.as_deref())?;
    if usage_hold.is_some() {
        rest.retain(|it| !matches!(it.priority, Priority::Low | Priority::None));
    }
    items.extend(rest);
    let (urgent, others): (Vec<NextItem>, Vec<NextItem>) =
        items.into_iter().partition(|it| it.priority == Priority::Urgent);
    let mut items: Vec<NextItem> = fixes.into_iter().chain(urgent).chain(others).collect();
    items.truncate(n);
    let live =
        r.runs(&RunQuery { kind: Some(RunKind::Builder), states: live_states(), ..Default::default() })?.len() as u32;
    let mut free = super::capacity::builders_limit(r, ctx.cfg)?.saturating_sub(live);
    let held = capacity::refusal(r, ctx, None, &[])?;
    let held_by = match &held {
        Some(e) if e.details.get("limit").and_then(|l| l.as_str()) != Some("review.owner") => {
            free = 0;
            Some(e.message.clone())
        }
        Some(e) => Some(e.message.clone()),
        None => None,
    };
    Ok(Next { items, free_slots: free, held_by, usage_hold })
}

/// Whose items `loom next` shows (CER-503: a domains developer was offered staff login, dunning and trademark
/// items). `repo`: only items in that repo, the one the caller runs in. `person`: only items accountable to them or
/// claimed by `session`. Empty is the whole queue, as the scheduler and Home read it.
#[derive(Clone, Debug, Default)]
pub struct Scope {
    pub repo: Option<String>,
    pub person: Option<String>,
    pub session: Option<String>,
}

impl Scope {
    /// The caller's scope: the repo it runs in, and a teammate's own items (the owner's agents act for the owner,
    /// so the owner and agents see every item).
    pub fn of_caller(ctx: &Ctx, repo: Option<String>) -> Scope {
        let teammate = ctx.is_human() && ctx.actor.id != ctx.cfg.me.id;
        Scope {
            repo,
            person: teammate.then(|| ctx.actor.id.clone()),
            session: ctx.session_id.clone(),
        }
    }

    pub fn is_all(&self) -> bool {
        self.repo.is_none() && self.person.is_none()
    }

    fn fits(&self, r: &dyn Reader, ctx: &Ctx, it: &NextItem) -> Result<bool> {
        let Some(w) = r.work(&it.work_id)? else { return Ok(false) };
        let key = |name: &str| ctx.cfg.gh.resolve(name).map(|(k, _)| k).unwrap_or_else(|| name.to_string());
        if let Some(repo) = &self.repo
            && w.repo.as_deref().map(key) != Some(key(repo))
        {
            return Ok(false);
        }
        if let Some(person) = &self.person {
            let claimed = match &self.session {
                Some(s) => claim::owner(r, ctx.now, ClaimKind::Work, &w.id)?.is_some_and(|o| o.claim.session_id == *s),
                None => false,
            };
            return Ok(w.accountable_id.as_deref() == Some(person.as_str()) || claimed);
        }
        Ok(true)
    }
}

/// `next` for one caller: the queue in the scheduler's order, only the items in `scope`, how many it left out, and
/// which of the shown items can start now: the scope's first `free_slots`, the items `next --claim` in the same
/// scope takes, so a scoped list never marks "now" what a claim would skip (CER-503 review N1).
pub fn scoped(r: &dyn Reader, ctx: &Ctx, n: usize, scope: &Scope) -> Result<Scoped> {
    let mut all = next(r, ctx, usize::MAX)?;
    let before = all.items.len();
    let mut kept = Vec::new();
    for it in all.items {
        if scope.fits(r, ctx, &it)? {
            kept.push(it);
        }
    }
    let hidden = before - kept.len();
    kept.truncate(n);
    let now = kept.iter().take(all.free_slots as usize).map(|it| it.work_id.clone()).collect();
    all.items = kept;
    Ok(Scoped { next: all, hidden, now })
}

pub struct Scoped {
    pub next: Next,
    pub hidden: usize,
    /// The shown items that can start now.
    pub now: BTreeSet<String>,
}

/// How far back the burn rate of the weekly window is measured.
const BURN_WINDOW: std::time::Duration = std::time::Duration::from_secs(12 * 3600);

/// CER-488: why low-priority builder work waits, when the weekly usage window, burning at its rate over the last 12
/// hours, would pass 100% before it resets. Needs two samples of the same reset an hour or more apart.
/// Only `account`'s samples when the caller's account is known.
pub fn usage_forecast(r: &dyn Reader, now: crate::clock::Ts, account: Option<&str>) -> Result<Option<String>> {
    let samples = r.usage_since("seven_day", account, now.minus(BURN_WINDOW))?;
    let (Some(last), Some(reset)) = (samples.last(), samples.last().and_then(|s| s.resets_at)) else { return Ok(None) };
    let Some(first) = samples.iter().find(|s| s.resets_at == Some(reset)) else { return Ok(None) };
    let hours = last.ts.secs_since(first.ts) as f64 / 3600.0;
    let left = reset.secs_since(now) as f64 / 3600.0;
    if hours < 1.0 || left <= 0.0 {
        return Ok(None);
    }
    let rate = (last.pct - first.pct) / hours;
    let at_reset = last.pct + rate * left;
    if rate <= 0.0 || at_reset < 100.0 {
        return Ok(None);
    }
    let out_in = ((100.0 - last.pct) / rate).max(0.0);
    Ok(Some(format!(
        "weekly usage is {:.0}% and rising {:.1} points an hour: it runs out in about {:.0}h, {:.0}h before it resets, \
         so low-priority builder work waits",
        last.pct,
        rate,
        out_in,
        left - out_in
    )))
}

fn item(w: &Work, reason: &str, run_id: Option<String>) -> NextItem {
    NextItem {
        work_id: w.id.clone(),
        title: w.title.clone(),
        state: w.state,
        priority: w.priority,
        risk: w.risk,
        created_at: w.created_at,
        reason: reason.to_string(),
        run_id,
    }
}
