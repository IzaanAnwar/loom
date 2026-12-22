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
    /// It already wrote in the item's thread.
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

/// Where a message waits while nobody is on the item; no session name holds a `:`.
pub fn mailbox(work_id: &str) -> String {
    format!("{PREFIX}{work_id}")
}

/// What `room.thread` shows its composer: who a message would reach now, and what already waits.
pub fn preview(r: &dyn Reader, ctx: &Ctx, work_id: &str) -> Result<Reach> {
    let work = super::need_work(r, work_id)?.id;
    Ok(Reach { to: mailbox(&work), members: people(r, ctx, &work)?, waiting: r.mailbox(&mailbox(&work))?.len() })
}

/// The live sessions on `work_id` (its created id), in the order found: strongest reason first.
pub fn people(r: &dyn Reader, ctx: &Ctx, work_id: &str) -> Result<Vec<Reached>> {
    let mut out = People { r, ctx, found: Vec::new() };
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
    for e in wrote(ty::MSG_SENT, Some(200))? {
        out.add(e.session_id.as_deref(), Why::Thread)?;
    }
    Ok(out.found)
}

/// Sessions holding files for the item, found from takes for it within the claim window.
fn file_holders(r: &dyn Reader, ctx: &Ctx, work_id: &str) -> Result<Vec<String>> {
    let takes = r.events(&EventQuery {
        kinds: vec![ty::CLAIM_TAKE.to_string()],
        since: Some(ctx.now.minus(claim::CLAIM_TTL)),
        ..Default::default()
    })?;
    let mut out: Vec<String> = Vec::new();
    for (repo, path) in taken_files(r, &takes, Some(work_id))? {
        for res in holds_on(r, &repo, &path)? {
            if !out.contains(&res.holder.session) && held_item(r, ctx, &res)?.as_deref() == Some(work_id) {
                out.push(res.holder.session);
            }
        }
    }
    Ok(out)
}

/// Items the session still holds files for, from its own takes since it started, at most `msg::WAITS_FOR` back.
fn own_holds(r: &dyn Reader, ctx: &Ctx, session: &str) -> Result<BTreeSet<String>> {
    let window = ctx.now.minus(msg::WAITS_FOR);
    let since = r.session(session)?.map_or(window, |s| s.started_at.max(window));
    let takes = r.events(&EventQuery {
        kinds: vec![ty::CLAIM_TAKE.to_string()],
        session_id: Some(session.to_string()),
        since: Some(since),
        ..Default::default()
    })?;
    let mut out = BTreeSet::new();
    for (repo, path) in taken_files(r, &takes, None)? {
        for res in holds_on(r, &repo, &path)? {
            if res.holder.session == session {
                out.extend(held_item(r, ctx, &res)?);
            }
        }
    }
    Ok(out)
}

/// The files the takes name, only those taken for `work_id` when one is given.
fn taken_files(r: &dyn Reader, takes: &[Event], work_id: Option<&str>) -> Result<BTreeSet<(String, String)>> {
    let mut files = BTreeSet::new();
    for e in takes {
        let at = |k: &str| e.data.get(k).and_then(serde_json::Value::as_str);
        let (Some(repo), Some(path)) = (at("repo"), at("path")) else { continue };
        if let Some(w) = work_id
            && at("work").map(|t| r.resolve_work_id(t)).transpose()?.flatten().as_deref() != Some(w)
        {
            continue;
        }
        files.insert((repo.to_string(), path.to_string()));
    }
    Ok(files)
}

/// The item a reservation holds its file for, while the reservation is still active.
fn held_item(r: &dyn Reader, ctx: &Ctx, res: &file_claim::held::Reservation) -> Result<Option<String>> {
    let Some(item) = res.work.as_deref().map(|w| r.resolve_work_id(w)).transpose()?.flatten() else {
        return Ok(None);
    };
    Ok(file_claim::held::active(r, ctx, res)?.then_some(item))
}

/// A file's hold history; tests count the calls to bound the work.
fn holds_on(r: &dyn Reader, repo: &str, path: &str) -> Result<Vec<file_claim::held::Reservation>> {
    #[cfg(feature = "test-fault")]
    FILES_READ.with(|n| n.set(n.get() + 1));
    file_claim::held::on(r, repo, path)
}

#[cfg(feature = "test-fault")]
thread_local! {
    static FILES_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many file hold histories this thread has read.
#[cfg(feature = "test-fault")]
#[doc(hidden)]
pub fn files_read() -> usize {
    FILES_READ.with(std::cell::Cell::get)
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
        match session_live(self.r, session, self.ctx.now)? {
            Some(s) if !s.is_guest() => {
                let handle = msg::handle(self.r, &msg::Member::main(session))?;
                self.found.push(Reached { session: session.to_string(), handle, why: vec![why] });
            }
            _ => {}
        }
        Ok(())
    }
}

/// Hands the item's waiting mail to `session`, which just took the item.
pub fn deliver_waiting(tx: &mut dyn Tx, ctx: &Ctx, work_id: &str, session: &str) -> Result<u32> {
    take_held(tx, ctx, &mailbox(work_id), session)
}

/// Delivers a mailbox to `session`, keeping its own messages waiting for someone else.
fn take_held(tx: &mut dyn Tx, ctx: &Ctx, name: &str, session: &str) -> Result<u32> {
    let held = tx.mailbox(name)?;
    if held.is_empty() {
        return Ok(0);
    }
    tx.take_mail(name)?;
    let mut n = 0;
    for seq in held {
        let Some(sent) = tx.event(seq)? else { continue };
        if sent.session_id.as_deref() == Some(session) {
            tx.hold_mail(seq, name, sent.ts)?;
            continue;
        }
        msg::deliver(tx, ctx, &sent, &msg::Member::main(session))?;
        n += 1;
    }
    Ok(n)
}

/// Delivers the waiting mail of the items `session` is on now, and drops item mail older than `msg::WAITS_FOR`.
pub fn deliver_waiting_for(tx: &mut dyn Tx, ctx: &Ctx, session: &str) -> Result<u32> {
    if waiting_items(&*tx)?.is_empty() {
        return Ok(0);
    }
    tx.drop_mail_before(PREFIX, ctx.now.minus(msg::WAITS_FOR))?;
    let mut n = 0;
    for work in candidates(&*tx, ctx, session)? {
        if people(&*tx, ctx, &work)?.iter().any(|p| p.session == session) {
            n += take_held(tx, ctx, &mailbox(&work), session)?;
        }
    }
    Ok(n)
}

/// The items with mail waiting.
fn waiting_items(r: &dyn Reader) -> Result<BTreeSet<String>> {
    Ok(r.mailbox_names()?
        .into_iter()
        .filter_map(|(name, _)| {
            name.get(PREFIX.len()..).filter(|_| name[..PREFIX.len()].eq_ignore_ascii_case(PREFIX)).map(str::to_string)
        })
        .collect())
}

/// The waiting items `session` may be on, found from its own facts so each check costs one `people` call.
pub fn candidates(r: &dyn Reader, ctx: &Ctx, session: &str) -> Result<Vec<String>> {
    let waiting = waiting_items(r)?;
    if waiting.is_empty() {
        return Ok(Vec::new());
    }
    let mut mine: BTreeSet<String> = BTreeSet::new();
    let keys = ItemKeys::load(ctx.cfg, r)?;
    let by_branch = |branch: &str, mine: &mut BTreeSet<String>| -> Result<()> {
        if let Some(id) = keys.from_branch(branch.trim_start_matches("refs/heads/"))
            && let Some(w) = item_key::resolve(r, &id)?
        {
            mine.insert(w);
        }
        let q = PrQuery { branch: Some(branch.to_string()), ..Default::default() };
        mine.extend(r.prs(&q)?.into_iter().flat_map(pr_items));
        Ok(())
    };
    let runs = r.runs(&RunQuery {
        session_id: Some(session.to_string()),
        states: super::live_states(),
        ..Default::default()
    })?;
    for run in &runs {
        mine.extend(run.work_id.clone());
        if let Some(b) = run.branch.as_deref() {
            by_branch(b, &mut mine)?;
        }
    }
    for c in r.claims(Some(session))? {
        match c.kind {
            ClaimKind::Work => {
                mine.insert(c.target);
            }
            ClaimKind::Pr => mine.extend(r.pr(&c.target)?.into_iter().flat_map(pr_items)),
            ClaimKind::Branch => by_branch(&c.target, &mut mine)?,
        }
    }
    mine.extend(own_holds(r, ctx, session)?);
    for kind in [ty::WORK_HANDOFF, ty::MSG_SENT] {
        let q = EventQuery {
            kinds: vec![kind.to_string()],
            session_id: Some(session.to_string()),
            since: Some(ctx.now.minus(msg::WAITS_FOR)),
            ..Default::default()
        };
        for e in r.events(&q)? {
            mine.extend(e.work_id.map(|w| r.resolve_work_id(&w)).transpose()?.flatten());
        }
    }
    Ok(mine.into_iter().filter(|w| waiting.contains(w)).collect())
}
