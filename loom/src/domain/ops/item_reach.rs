//! Who an item's thread reaches (`work:<ID>`): the sessions working on the item now, read from loom's own facts,
//! never from what an agent says of itself. A session is on an item when it has a live run on it, holds its claim, a
//! claim on its open PR or its branch, or a file hold made for it, has a run on its branch, wrote its handoff last,
//! or already wrote in its thread. Only live sessions count (`claim::session_live`); a subagent's facts count for its
//! session, which reads the message as it reads all its mail. With nobody on it, a message waits in the item's
//! mailbox (`mailbox`) for the next session that takes the item. It never falls back to everyone.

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

/// The mailbox a message on an item waits in while nobody is on it. A `:` keeps it apart from every name a
/// session can take (`msg::mailbox_name`).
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

/// The sessions holding files reserved for the item: only the files whose takes named it within the claim window
/// (`claim::CLAIM_TTL`, past which a silent session no longer holds anything) are read, not every live hold, since
/// the thread's composer asks this on each refresh.
fn file_holders(r: &dyn Reader, ctx: &Ctx, work_id: &str) -> Result<Vec<String>> {
    let takes = r.events(&EventQuery {
        kinds: vec![ty::CLAIM_TAKE.to_string()],
        since: Some(ctx.now.minus(claim::CLAIM_TTL)),
        ..Default::default()
    })?;
    let for_item = |w: Option<&str>| -> Result<bool> {
        Ok(match w {
            Some(w) => r.resolve_work_id(w)?.as_deref() == Some(work_id),
            None => false,
        })
    };
    let mut files: Vec<(String, String)> = Vec::new();
    for e in &takes {
        let at = |k: &str| e.data.get(k).and_then(serde_json::Value::as_str).map(str::to_string);
        if let (Some(repo), Some(path)) = (at("repo"), at("path"))
            && !files.contains(&(repo.clone(), path.clone()))
            && for_item(at("work").as_deref())?
        {
            files.push((repo, path));
        }
    }
    let mut out: Vec<String> = Vec::new();
    for (repo, path) in files {
        for res in file_claim::held::on(r, &repo, &path)? {
            if for_item(res.work.as_deref())?
                && !out.contains(&res.holder.session)
                && file_claim::held::active(r, ctx, &res)?
            {
                out.push(res.holder.session);
            }
        }
    }
    Ok(out)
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

/// Delivers what waits in `work_id`'s mailbox to `session`, which just took the item (a claim on it, an accepted
/// handoff). The first session to take the item gets it, once.
pub fn deliver_waiting(tx: &mut dyn Tx, ctx: &Ctx, work_id: &str, session: &str) -> Result<u32> {
    take_held(tx, ctx, &mailbox(work_id), session)
}

/// The mail held in an item's mailbox, to `session`: all but its own messages, which keep waiting for another
/// session (one alone on the item that wrote in its thread is no reader of its own words).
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

/// Delivers to `session` what waits for any item it is on now: the facts that put it there (a branch, a file
/// hold, a run) may not have passed through a claim. Read at a session's prompt with the rest of its pending mail.
pub fn deliver_waiting_for(tx: &mut dyn Tx, ctx: &Ctx, session: &str) -> Result<u32> {
    let mut n = 0;
    for (name, _) in tx.mailbox_names()? {
        let Some(work) = name.strip_prefix(PREFIX) else { continue };
        if people(&*tx, ctx, work)?.iter().any(|p| p.session == session) {
            n += take_held(tx, ctx, &name, session)?;
        }
    }
    Ok(n)
}
