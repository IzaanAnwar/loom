//! Reservations as the log holds them: each `claim.take` of a file, settled by `claim.held` or `claim.cleared`. Per
//! holder, worktree and file the newest landed reservation holds, and so does every pending one newer than it: a
//! pending take never hides a landed one, since its tool may yet fail. No timer ends a reservation. It ends through
//! its own settlement (its tool's or commit's, or its holder's next change finding the checkout dropped it), when its
//! holder ends (the session ended or left the claim window, a subagent's run ended or was judged lost), or when its
//! branch's PR finished after it was taken. `active` is the one predicate both the guard and `room.now` use.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde_json::{Value, json};

use super::{Ctx, claim_events, subject};
use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::model::{Event, PrState};
use crate::domain::ops::claim::session_live;
use crate::domain::ops::emit;
use crate::domain::ops::msg::Member;
use crate::error::Result;
use crate::store::{EventQuery, PrQuery, Reader, Tx};

/// Who holds a reservation: a session's main agent, or one run (a subagent) in it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Holder {
    pub session: String,
    pub run: Option<String>,
}

impl Holder {
    /// The caller as a holder; `None` for a caller with no session (the owner's own terminal).
    pub fn of(ctx: &Ctx) -> Option<Holder> {
        Some(Holder { session: ctx.session_id.clone()?, run: ctx.run_id.clone() })
    }

    fn of_event(e: &Event) -> Option<Holder> {
        Some(Holder { session: e.session_id.clone()?, run: e.run_id.clone() })
    }

    /// Its room handle: the session's, or `session/agent` for a subagent.
    pub fn handle(&self, r: &dyn Reader) -> Result<String> {
        let agent = match &self.run {
            Some(run) => r.run(run)?.and_then(|x| x.agent_id),
            None => None,
        };
        crate::domain::ops::msg::handle(r, &Member { session: self.session.clone(), agent })
    }

    /// Still working: its session neither ended nor out of the claim window (`session_live`, the rule every claim
    /// uses), and for a subagent its run neither ended nor judged lost (`run::sweep`: a dead process, or no sign of
    /// life for `runs.lost_after`).
    pub fn live(&self, r: &dyn Reader, now: Ts) -> Result<bool> {
        if session_live(r, &self.session, now)?.is_none() {
            return Ok(false);
        }
        Ok(match &self.run {
            Some(run) => r.run(run)?.is_some_and(|x| x.ended_at.is_none() && !x.exec_state.is_ended()),
            None => true,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Pending,
    Held,
    Cleared,
}

/// One file reserved by one holder in one worktree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reservation {
    /// The `claim.take` event's id.
    pub id: String,
    pub holder: Holder,
    pub repo: String,
    pub path: String,
    /// The path it was renamed to, for the old path of a rename (reserved as deleted).
    pub renamed_to: Option<String>,
    /// What made it: `edit`, `patch` or `commit`.
    pub by: String,
    pub branch: Option<String>,
    pub work: Option<String>,
    pub dir: String,
    pub objects: PathBuf,
    pub head: String,
    pub tree: String,
    pub blob: Option<String>,
    pub tool_use: Option<String>,
    /// The commit git recorded it in, once a commit landed it: the rival's merge base from then on.
    pub commit: Option<String>,
    pub at: Ts,
    pub state: State,
}

impl Reservation {
    /// The commit its change sits on for a merge: the one git recorded it in, else the HEAD it was made on.
    pub fn base(&self) -> &str {
        self.commit.as_deref().unwrap_or(&self.head)
    }
}

/// Every holder's current reservations of `path` in `repo`.
pub fn on(r: &dyn Reader, repo: &str, path: &str) -> Result<Vec<Reservation>> {
    Ok(fold(&r.events(&claim_events(repo, path))?))
}

/// Reservations from one file's claim events, oldest first: per holder and worktree the newest landed one and every
/// pending one newer than it.
pub fn fold(events: &[Event]) -> Vec<Reservation> {
    let mut takes: Vec<Reservation> = Vec::new();
    let mut settled: BTreeMap<&str, (State, Option<String>)> = BTreeMap::new();
    for e in events {
        let take_id = e.data.get("take").and_then(Value::as_str);
        let commit = e.data.get("commit").and_then(Value::as_str).map(str::to_string);
        match (e.kind.as_str(), take_id) {
            (ty::CLAIM_TAKE, _) => takes.extend(parse(e)),
            (ty::CLAIM_HELD, Some(id)) => {
                settled.insert(id, (State::Held, commit));
            }
            (ty::CLAIM_CLEARED, Some(id)) => {
                settled.insert(id, (State::Cleared, None));
            }
            _ => {}
        }
    }
    // A commit's reservation and an edit's are kept apart: a commit never hides the unstaged rest of an edit (P7).
    let key = |t: &Reservation| (t.holder.clone(), t.dir.clone(), t.path.clone(), t.by == "commit");
    let mut newest_held: BTreeMap<(Holder, String, String, bool), Ts> = BTreeMap::new();
    for t in &mut takes {
        if let Some((state, commit)) = settled.get(t.id.as_str()) {
            t.state = *state;
            t.commit = commit.clone().or(t.commit.take());
        }
        if t.state == State::Held {
            let at = newest_held.entry(key(t)).or_insert(t.at);
            *at = (*at).max(t.at);
        }
    }
    let mut out: Vec<Reservation> = takes
        .into_iter()
        .filter(|t| {
            let newest = newest_held.get(&key(t));
            match t.state {
                State::Cleared => false,
                State::Held => newest == Some(&t.at),
                State::Pending => newest.is_none_or(|at| t.at > *at),
            }
        })
        .collect();
    out.sort_by_key(|r| r.at);
    out
}

/// A take as reserved: pending, or landed already when a commit made it (P5: one event per path, not two).
pub fn parse(e: &Event) -> Option<Reservation> {
    let s = |k: &str| e.data.get(k).and_then(Value::as_str).map(str::to_string);
    let commit = s("commit");
    Some(Reservation {
        id: e.id.clone(),
        holder: Holder::of_event(e)?,
        repo: s("repo")?,
        path: s("path")?,
        renamed_to: s("renamed_to"),
        by: s("by").unwrap_or_default(),
        branch: s("branch"),
        work: s("work"),
        dir: s("dir")?,
        objects: PathBuf::from(s("objects")?),
        head: s("head")?,
        tree: s("tree")?,
        blob: s("blob"),
        tool_use: s("tool_use"),
        state: if commit.is_some() { State::Held } else { State::Pending },
        commit,
        at: e.ts,
    })
}

/// Whether a reservation still holds its file: not cleared, its holder live (`Holder::live`), and no PR of its branch
/// merged or closed (`merged_at`, else its last update) at or after it was taken: one that finished before it, or
/// whose finish loom doesn't know, says nothing of it. A closed PR's finish is GitHub's `closedAt` (S29); its last
/// update stands in only for a PR synced before loom kept it.
pub fn active(r: &dyn Reader, ctx: &Ctx, res: &Reservation) -> Result<bool> {
    if res.state == State::Cleared || !res.holder.live(r, ctx.now)? {
        return Ok(false);
    }
    let Some(branch) = &res.branch else { return Ok(true) };
    let q =
        PrQuery { states: vec![PrState::Merged, PrState::Closed], branch: Some(branch.clone()), ..Default::default() };
    let finished = r.prs(&q)?.iter().any(|pr| {
        let ended = pr.merged_at.or(pr.detail.closed_at).or(pr.detail.updated_at);
        super::repo_of_slug(ctx, &pr.repo) == res.repo && ended.is_some_and(|t| t >= res.at)
    });
    Ok(!finished)
}

/// How a reservation settles: landed (with the commit git recorded it in, for a commit), or cleared and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Settle {
    Land(Option<String>),
    Clear(&'static str),
}

/// Records how `res` settled: a pending reservation lands or clears once, and a landed one is dropped once.
pub fn settle(tx: &mut dyn Tx, ctx: &Ctx, res: &Reservation, how: &Settle) -> Result<()> {
    let (kind, data) = match how {
        Settle::Land(commit) => (ty::CLAIM_HELD, json!({"take": res.id, "commit": commit})),
        Settle::Clear(why) => (ty::CLAIM_CLEARED, json!({"take": res.id, "why": why})),
    };
    let once = match res.state {
        State::Held => format!("claim-dropped:{}", res.id),
        State::Pending | State::Cleared => format!("claim-settled:{}", res.id),
    };
    let ev = ctx.event(kind).subject(subject(&res.repo, &res.path)).data(data);
    emit(tx, ctx, ev.dedupe(once))?;
    Ok(())
}

/// The dedupe key of the take of `path` by the tool call `tool_use` (one call changes one worktree): how its
/// PostToolUse finds it.
pub fn take_key(tool_use: &str, path: &str) -> String {
    format!("claim-take:{tool_use}:{path}")
}

/// The reservation the take `key` made, while it is pending.
pub fn pending_by_key(r: &dyn Reader, key: &str) -> Result<Option<Reservation>> {
    let q = EventQuery { dedupe: Some(key.to_string()), limit: Some(1), ..Default::default() };
    let Some(take) = r.events(&q)?.into_iter().next() else { return Ok(None) };
    if r.has_dedupe(&format!("claim-settled:{}", take.id))? {
        return Ok(None);
    }
    Ok(parse(&take))
}

/// The caller's reservations in the worktree `dir` that are still in force: each file's current ones
/// (`fold`), from the caller's own takes.
pub fn mine_in(r: &dyn Reader, ctx: &Ctx, dir: &str) -> Result<Vec<Reservation>> {
    let Some(me) = Holder::of(ctx) else { return Ok(Vec::new()) };
    let q =
        EventQuery { kinds: vec![ty::CLAIM_TAKE.into()], session_id: Some(me.session.clone()), ..Default::default() };
    let mut files: Vec<(String, String)> = Vec::new();
    for e in r.events(&q)? {
        let Some(res) = parse(&e) else { continue };
        if res.holder == me && res.dir == dir && !files.contains(&(res.repo.clone(), res.path.clone())) {
            files.push((res.repo, res.path));
        }
    }
    let mut out = Vec::new();
    for (repo, path) in files {
        out.extend(on(r, &repo, &path)?.into_iter().filter(|x| x.holder == me && x.dir == dir));
    }
    Ok(out)
}
