//! Who a message to `work:<ID>` reaches: the live sessions on the item, from loom's own facts.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::claim::{self, session_live};
use super::{Ctx, file_claim, msg};
use crate::domain::event::ty;
use crate::domain::item_key::{self, ItemKeys};
use crate::domain::model::*;
use crate::error::Result;
use crate::store::{EventQuery, PrQuery, Reader, RunQuery, Tx};

/// The address an item's people are reached by: `work:<ID>`.
pub const PREFIX: &str = "work:";

/// The item an address names: what follows `work:`, in any case; None for any other address.
pub fn item_of(label: &str) -> Option<&str> {
    let head = label.get(..PREFIX.len())?;
    head.eq_ignore_ascii_case(PREFIX).then(|| &label[PREFIX.len()..])
}

/// Why a session counts as on the item, strongest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Why {
    /// It (or one of its subagents) has a live run on the item.
    Runs,
    /// It holds the item's claim.
    Holds,
    /// It holds the claim on the item's open PR.
    Pr,
    /// It holds the item's branch, or has a live run on it.
    Branch,
    /// It holds files reserved for the item.
    Files,
    /// It wrote the item's handoff last.
    Handoff,
    /// It wrote in the item's thread in the last `msg::WAITS_FOR`, among the thread's newest `THREAD_READ` messages.
    Thread,
}

impl Why {
    pub fn words(self) -> &'static str {
        match self {
            Why::Runs => "runs on it",
            Why::Holds => "holds it",
            Why::Pr => "holds its PR",
            Why::Branch => "is on its branch",
            Why::Files => "holds files for it",
            Why::Handoff => "wrote its handoff",
            Why::Thread => "wrote in its thread",
        }
    }
}

/// One session a message on the item reaches, and why.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reached {
    pub session: String,
    /// Its room handle (`room who`).
    pub handle: String,
    pub why: Vec<Why>,
    /// Its strongest reason in words (`Why::words`), so the apps never keep their own copy.
    #[serde(default)]
    pub words: String,
}

/// Who a message on the item would reach now (`room.thread`'s `reaches`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reach {
    /// The address the thread's composer posts to: `work:<ID>`.
    pub to: String,
    /// The live sessions on the item; empty means a message waits for the next session that takes it.
    pub members: Vec<Reached>,
    /// Messages already waiting in the item's mailbox.
    pub waiting: usize,
}

/// How many of the item's newest messages are read for the sessions that wrote in its thread.
const THREAD_READ: usize = 200;

/// Where a message waits while nobody is on the item; no session name holds a `:`.
pub fn mailbox(work_id: &str) -> String {
    format!("{PREFIX}{work_id}")
}

/// What `room.thread` shows its composer: who a message would reach now, and what already waits.
pub fn preview(r: &dyn Reader, ctx: &Ctx, work_id: &str) -> Result<Reach> {
    let work = super::need_work(r, work_id)?.id;
    let cutoff = ctx.now.minus(msg::WAITS_FOR);
    let mut waiting = 0;
    for seq in r.mailbox(&mailbox(&work))? {
        waiting += usize::from(r.event(seq)?.is_some_and(|e| e.ts >= cutoff));
    }
    Ok(Reach { to: mailbox(&work), members: people(r, ctx, &work)?, waiting })
}

/// The events that can put a session among an item's people: each changes something `people()` reads.
pub const JOINS: &[&str] = &[
    ty::RUN_STARTED,
    ty::RUN_BOUND,
    ty::RUN_REVIVED,
    ty::RUN_REOPENED,
    ty::RUN_RESUMED,
    ty::CLAIM_SET,
    ty::CLAIM_TAKE,
    ty::PR_OPENED,
    ty::PR_UPDATED,
    ty::WORK_HANDOFF,
    ty::MSG_SENT,
];

/// The live sessions on `work_id` (its created id), in the order found: strongest reason first.
pub fn people(r: &dyn Reader, ctx: &Ctx, work_id: &str) -> Result<Vec<Reached>> {
    #[cfg(feature = "test-fault")]
    PEOPLE_READS.with(|n| n.set(n.get() + 1));
    let mut out = People { r, ctx, found: Vec::new() };
    consult(&["run", "claim", "pr"]);
    let live_runs = r.runs(&RunQuery { states: super::live_states(), ..Default::default() })?;
    for run in live_runs.iter().filter(|run| run.work_id.as_deref() == Some(work_id)) {
        out.add(run.session_id.as_deref(), Why::Runs)?;
    }
    if let Some(o) = claim::owner(r, ctx.now, ClaimKind::Work, work_id)? {
        out.add(Some(&o.claim.session_id), Why::Holds)?;
    }
    let prs = r.prs(&PrQuery {
        work_id: Some(work_id.to_string()),
        states: vec![PrState::Open, PrState::Draft],
        ..Default::default()
    })?;
    for pr in &prs {
        if let Some(o) = claim::owner(r, ctx.now, ClaimKind::Pr, &pr.url)? {
            out.add(Some(&o.claim.session_id), Why::Pr)?;
        }
    }
    let keys = ItemKeys::load(ctx.cfg, r)?;
    let pr_branches: Vec<&str> = prs.iter().filter_map(|p| p.branch.as_deref()).collect();
    let on_branch = |branch: &str| -> Result<bool> {
        if pr_branches.contains(&branch) {
            return Ok(true);
        }
        Ok(match keys.from_branch(branch.trim_start_matches("refs/heads/")) {
            Some(id) => item_key::resolve(r, &id)?.as_deref() == Some(work_id),
            None => false,
        })
    };
    for c in r.claims(None)?.iter().filter(|c| c.kind == ClaimKind::Branch) {
        if on_branch(&c.target)? {
            out.add(Some(&c.session_id), Why::Branch)?;
        }
    }
    for run in &live_runs {
        if let Some(b) = run.branch.as_deref()
            && on_branch(b)?
        {
            out.add(run.session_id.as_deref(), Why::Branch)?;
        }
    }
    for session in file_holders(r, ctx, work_id)? {
        out.add(Some(&session), Why::Files)?;
    }
    let wrote = |kind: &str, limit: Option<usize>| {
        consult(&[kind]);
        r.events(&EventQuery {
            kinds: vec![kind.to_string()],
            work_id: Some(work_id.to_string()),
            since: Some(ctx.now.minus(msg::WAITS_FOR)),
            newest_first: true,
            limit,
            ..Default::default()
        })
    };
    if let Some(e) = wrote(ty::WORK_HANDOFF, Some(1))?.into_iter().next() {
        out.add(e.session_id.as_deref(), Why::Handoff)?;
    }
    for e in wrote(ty::MSG_SENT, Some(THREAD_READ))? {
        out.add(e.session_id.as_deref(), Why::Thread)?;
    }
    Ok(out.found)
}

/// Sessions holding files for the item, read only from takes for it within the claim window to keep each call cheap.
fn file_holders(r: &dyn Reader, ctx: &Ctx, work_id: &str) -> Result<Vec<String>> {
    consult(&[ty::CLAIM_TAKE, "claim", "pr", "session", "run"]);
    let takes = r.events(&EventQuery {
        kinds: vec![ty::CLAIM_TAKE.to_string()],
        since: Some(ctx.now.minus(claim::CLAIM_TTL)),
        ..Default::default()
    })?;
    let mut files: BTreeSet<(String, String)> = BTreeSet::new();
    for e in &takes {
        let at = |k: &str| e.data.get(k).and_then(serde_json::Value::as_str);
        if let (Some(repo), Some(path)) = (at("repo"), at("path"))
            && take_item(r, e)?.as_deref() == Some(work_id)
        {
            files.insert((repo.to_string(), path.to_string()));
        }
    }
    let mut out: Vec<String> = Vec::new();
    for (repo, path) in files {
        for res in file_claim::held::on(r, &repo, &path)? {
            let item = res.work.as_deref().map(|w| r.resolve_work_id(w)).transpose()?.flatten();
            if item.as_deref() == Some(work_id)
                && !out.contains(&res.holder.session)
                && file_claim::held::active(r, ctx, &res)?
            {
                out.push(res.holder.session);
            }
        }
    }
    Ok(out)
}

/// The item a file take was made for, by its created id.
fn take_item(r: &dyn Reader, take: &Event) -> Result<Option<String>> {
    match take.data.get("work").and_then(serde_json::Value::as_str) {
        Some(w) => r.resolve_work_id(w),
        None => Ok(None),
    }
}

#[cfg(feature = "test-fault")]
thread_local! {
    static PEOPLE_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(feature = "test-fault")]
thread_local! {
    static CONSULTED: std::cell::RefCell<BTreeSet<String>> = const { std::cell::RefCell::new(BTreeSet::new()) };
}

/// Notes what `people()` reads: an event kind, or a family of rows (`run`, `claim`, `pr`, `session`).
fn consult(_what: &[&str]) {
    #[cfg(feature = "test-fault")]
    CONSULTED.with(|c| c.borrow_mut().extend(_what.iter().map(|w| w.to_string())));
}

/// Everything `people()` has read on this thread.
#[cfg(feature = "test-fault")]
#[doc(hidden)]
pub fn consulted() -> BTreeSet<String> {
    CONSULTED.with(|c| c.borrow().clone())
}

/// How many times this thread has worked out an item's people.
#[cfg(feature = "test-fault")]
#[doc(hidden)]
pub fn people_reads() -> usize {
    PEOPLE_READS.with(std::cell::Cell::get)
}

/// Every item a PR is for: its own and those linked to it.
fn pr_items(p: Pr) -> impl Iterator<Item = String> {
    p.work_id.into_iter().chain(p.also_work)
}

struct People<'a> {
    r: &'a dyn Reader,
    ctx: &'a Ctx<'a>,
    found: Vec<Reached>,
}

impl People<'_> {
    fn add(&mut self, session: Option<&str>, why: Why) -> Result<()> {
        let Some(session) = session else { return Ok(()) };
        if let Some(known) = self.found.iter_mut().find(|p| p.session == session) {
            if !known.why.contains(&why) {
                known.why.push(why);
            }
            return Ok(());
        }
        consult(&["session"]);
        match session_live(self.r, session, self.ctx.now)? {
            Some(s) if !s.is_guest() => {
                let handle = msg::handle(self.r, &msg::Member::main(session))?;
                let words = why.words().to_string();
                self.found.push(Reached { session: session.to_string(), handle, why: vec![why], words });
            }
            _ => {}
        }
        Ok(())
    }
}

/// Hands an item's waiting mail to the session an event puts on it.
pub fn on_event(tx: &mut dyn Tx, ctx: &Ctx, e: &Event) -> Result<()> {
    if !JOINS.contains(&e.kind.as_str()) || !mail_waits(tx, ctx)? {
        return Ok(());
    }
    let (items, session) = joined(&*tx, ctx, e)?;
    if let Some(session) = session {
        for work in items {
            deliver_waiting(tx, ctx, &work, &session)?;
        }
    }
    Ok(())
}

/// Hands a session that comes back to life the waiting mail of every item it is on.
pub fn on_revived(tx: &mut dyn Tx, ctx: &Ctx, session: &str) -> Result<()> {
    if !mail_waits(tx, ctx)? {
        return Ok(());
    }
    let waiting: Vec<String> =
        tx.mailbox_names()?.iter().filter_map(|(name, _)| item_of(name).map(str::to_string)).collect();
    for work in waiting {
        deliver_waiting(tx, ctx, &work, session)?;
    }
    Ok(())
}

/// Whether any item has mail waiting, once mail older than `msg::WAITS_FOR` is dropped.
fn mail_waits(tx: &mut dyn Tx, ctx: &Ctx) -> Result<bool> {
    if !tx.mail_held_under(PREFIX)? {
        return Ok(false);
    }
    tx.drop_mail_before(PREFIX, ctx.now.minus(msg::WAITS_FOR))?;
    tx.mail_held_under(PREFIX)
}

/// The items an event ties to a session, and that session.
fn joined(r: &dyn Reader, ctx: &Ctx, e: &Event) -> Result<(BTreeSet<String>, Option<String>)> {
    let mut items: BTreeSet<String> = BTreeSet::new();
    let mut session = e.session_id.clone();
    match e.kind.as_str() {
        ty::CLAIM_TAKE => items.extend(take_item(r, e)?),
        ty::CLAIM_SET => {
            let target = e.subject.as_deref().unwrap_or_default();
            match e.data.get("kind").cloned().and_then(|k| serde_json::from_value(k).ok()) {
                Some(ClaimKind::Work) => items.extend(r.resolve_work_id(target)?),
                Some(ClaimKind::Pr) => items.extend(r.pr(target)?.into_iter().flat_map(pr_items)),
                Some(ClaimKind::Branch) => items.extend(branch_items(r, ctx, target)?),
                None => {}
            }
        }
        // Sync and links write PR facts with no session: the PR's holder is the one they tie.
        ty::PR_OPENED | ty::PR_UPDATED => {
            let url = e.subject.as_deref().unwrap_or_default();
            items.extend(e.work_id.clone());
            items.extend(r.pr(url)?.into_iter().flat_map(pr_items));
            session = claim::owner(r, ctx.now, ClaimKind::Pr, url)?.map(|o| o.claim.session_id);
        }
        ty::RUN_STARTED | ty::RUN_BOUND | ty::RUN_REVIVED | ty::RUN_REOPENED | ty::RUN_RESUMED => {
            items.extend(e.work_id.clone());
            if let Some(run) = e.run_id.as_deref().map(|id| r.run(id)).transpose()?.flatten() {
                items.extend(run.work_id.clone());
                if let Some(b) = run.branch.as_deref() {
                    items.extend(branch_items(r, ctx, b)?);
                }
                session = session.or(run.session_id);
            }
        }
        _ => items.extend(e.work_id.clone()),
    }
    Ok((items, session))
}

/// The items a branch is for: its PRs' items, and the item its name carries.
fn branch_items(r: &dyn Reader, ctx: &Ctx, branch: &str) -> Result<BTreeSet<String>> {
    let mut items: BTreeSet<String> = BTreeSet::new();
    if let Some(id) = ItemKeys::load(ctx.cfg, r)?.from_branch(branch.trim_start_matches("refs/heads/"))
        && let Some(w) = item_key::resolve(r, &id)?
    {
        items.insert(w);
    }
    let q = PrQuery { branch: Some(branch.to_string()), ..Default::default() };
    items.extend(r.prs(&q)?.into_iter().flat_map(pr_items));
    Ok(items)
}

/// Delivers the item's waiting mail to `session` if it is on the item, keeping its own messages waiting.
fn deliver_waiting(tx: &mut dyn Tx, ctx: &Ctx, work_id: &str, session: &str) -> Result<u32> {
    let name = mailbox(work_id);
    let me = msg::Member::main(session);
    let mut mail = Vec::new();
    for seq in tx.mailbox(&name)? {
        if let Some(sent) = tx.event(seq)?
            && msg::sender(&sent).as_ref() != Some(&me)
        {
            mail.push(sent);
        }
    }
    if mail.is_empty() || !people(&*tx, ctx, work_id)?.iter().any(|p| p.session == session) {
        return Ok(0);
    }
    let held = tx.take_mail(&name)?;
    let mut n = 0;
    for seq in held {
        match mail.iter().find(|m| m.seq == seq) {
            Some(sent) => {
                msg::deliver(tx, ctx, sent, &me)?;
                n += 1;
            }
            None => {
                let ts = tx.event(seq)?.map_or(ctx.now, |e| e.ts);
                tx.hold_mail(seq, &name, ts)?;
            }
        }
    }
    Ok(n)
}
