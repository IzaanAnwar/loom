//! Reservations as the log holds them: each `claim.take` of a file, settled by `claim.held` or `claim.cleared`. Per
//! holder, worktree and file the newest landed reservation holds, and so does every pending one newer than it: a
//! pending take never hides a landed one, since its tool may yet fail. No timer ends a reservation. It ends through
//! its own settlement (its tool's or commit's, or its holder's next change finding the checkout dropped it), when its
//! holder ends (the session ended or left the claim window, a subagent's run ended or was judged lost), or when its
//! branch's PR finished after it was taken. `active` is the one predicate both the guard and `room.now` use.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Ctx, claim_events, subject};
use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::model::{Event, Pr, PrState};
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
    /// Its place in the log: what `hold_id` names it by.
    pub seq: i64,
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
    /// The worktree's own git folder (`.git/worktrees/<name>`, or the repo's for its main worktree).
    pub gitdir: Option<PathBuf>,
    pub objects: PathBuf,
    pub head: String,
    pub tree: String,
    pub blob: Option<String>,
    /// Its git mode (`100644`, `100755`, `120000`), when the take recorded one.
    pub mode: Option<String>,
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

    /// Whether its worktree is still there: where it was made, or where `git worktree move` put it, as the
    /// worktree's git folder records. A folder loom can't look at counts as there.
    pub fn worktree_there(&self) -> bool {
        let gone =
            |p: &Path| matches!(std::fs::symlink_metadata(p), Err(e) if e.kind() == std::io::ErrorKind::NotFound);
        if !gone(Path::new(&self.dir)) {
            return true;
        }
        let Some(admin) = &self.gitdir else { return false };
        match std::fs::read_to_string(admin.join("gitdir")) {
            Ok(link) => !gone(Path::new(link.trim())),
            Err(e) => e.kind() != std::io::ErrorKind::NotFound,
        }
    }
}

/// Every holder's current reservations of `path` in `repo`.
pub fn on(r: &dyn Reader, repo: &str, path: &str) -> Result<Vec<Reservation>> {
    Ok(fold(&r.events(&claim_events(repo, path))?))
}

/// Reservations from one file's claim events, oldest first: per holder and worktree the newest landed one and every
/// pending one newer than it.
pub fn fold(events: &[Event]) -> Vec<Reservation> {
    let takes = takes(events);
    // A commit's reservation and an edit's are kept apart: a commit never hides the unstaged rest of an edit (P7).
    let key = |t: &Reservation| (t.holder.clone(), t.dir.clone(), t.path.clone(), t.by == "commit");
    let mut newest_held: BTreeMap<(Holder, String, String, bool), Ts> = BTreeMap::new();
    for t in takes.iter().filter(|t| t.state == State::Held) {
        let at = newest_held.entry(key(t)).or_insert(t.at);
        *at = (*at).max(t.at);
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

/// Every take in one file's claim events with how it settled so far, in log order.
fn takes(events: &[Event]) -> Vec<Reservation> {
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
    for t in &mut takes {
        if let Some((state, commit)) = settled.get(t.id.as_str()) {
            t.state = *state;
            t.commit = commit.clone().or(t.commit.take());
        }
    }
    takes
}

/// A take as reserved: pending, or landed already when a commit made it (P5: one event per path, not two).
pub fn parse(e: &Event) -> Option<Reservation> {
    let s = |k: &str| e.data.get(k).and_then(Value::as_str).map(str::to_string);
    let commit = s("commit");
    Some(Reservation {
        id: e.id.clone(),
        seq: e.seq,
        holder: Holder::of_event(e)?,
        repo: s("repo")?,
        path: s("path")?,
        renamed_to: s("renamed_to"),
        by: s("by").unwrap_or_default(),
        branch: s("branch"),
        work: s("work"),
        dir: s("dir")?,
        gitdir: s("gitdir").map(PathBuf::from),
        objects: PathBuf::from(s("objects")?),
        head: s("head")?,
        tree: s("tree")?,
        blob: s("blob"),
        mode: s("mode"),
        tool_use: s("tool_use"),
        state: if commit.is_some() { State::Held } else { State::Pending },
        commit,
        at: e.ts,
    })
}

/// Whether a reservation still holds its file: not cleared, its holder live (`Holder::live`), and its branch not
/// released by a PR. A PR of its branch that merged or closed (`merged_at`, else its last update) at or after it was
/// taken releases it; one that closed before it, or whose finish loom doesn't know, says nothing of it. A merged
/// branch's leftover worktree holds nothing either: a reservation taken after its PR merged, with no open PR of the
/// branch now, is released while it sits on the merged head (taken there, and not since landed in a new commit). That
/// is judged by the PR state loom syncs, not by ancestry, which a squash merge leaves out. Work that goes on past the
/// merged head is new work and holds, so a branch that lives on after a merge (a long-lived one, or one reused) keeps
/// its later edits held. A closed PR's finish is GitHub's `closedAt` (S29); its last update stands in only for a PR
/// synced before loom kept it.
pub fn active(r: &dyn Reader, ctx: &Ctx, res: &Reservation) -> Result<bool> {
    active_among(r, ctx, res, &mut BTreeMap::new())
}

/// The PRs of each (repo, branch) read so far, so judging many reservations reads each branch's PRs once.
type BranchPrs = BTreeMap<(String, String), Vec<Pr>>;

/// `active`, reading each branch's PRs once across calls that share `seen`.
fn active_among(r: &dyn Reader, ctx: &Ctx, res: &Reservation, seen: &mut BranchPrs) -> Result<bool> {
    if res.state == State::Cleared || !res.holder.live(r, ctx.now)? {
        return Ok(false);
    }
    let Some(branch) = &res.branch else { return Ok(true) };
    let key = (res.repo.clone(), branch.clone());
    if !seen.contains_key(&key) {
        let q = PrQuery { branch: Some(branch.clone()), ..Default::default() };
        let prs = r.prs(&q)?.into_iter().filter(|pr| super::repo_of_slug(ctx, &pr.repo) == res.repo).collect();
        seen.insert(key.clone(), prs);
    }
    let prs = &seen[&key];
    let finished = prs.iter().filter(|pr| matches!(pr.state, PrState::Merged | PrState::Closed)).any(|pr| {
        let ended = pr.merged_at.or(pr.detail.closed_at).or(pr.detail.updated_at);
        ended.is_some_and(|t| t >= res.at)
    });
    let open = prs.iter().any(|pr| matches!(pr.state, PrState::Open | PrState::Draft));
    let leftover = !open && prs.iter().any(|pr| pr.state == PrState::Merged && at_merged_head(res, pr));
    Ok(!finished && !leftover)
}

/// Whether `res` sits on `pr`'s merged head: taken there, and landed (if it has) in that commit, not a newer one.
fn at_merged_head(res: &Reservation, pr: &Pr) -> bool {
    let Some(merged) = pr.head_sha.as_deref() else { return false };
    res.head == merged && res.commit.as_deref().is_none_or(|c| c == merged)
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

/// The id a file hold is listed and dropped by (`loom coord`, `loom claim drop`): its take's place in the log.
pub fn hold_id(res: &Reservation) -> String {
    format!("FH-{}", res.seq)
}

/// The take's place in the log a file hold's id names; `None` for any other id.
pub fn seq_of(id: &str) -> Option<i64> {
    let id = id.trim();
    id.strip_prefix("FH-").or_else(|| id.strip_prefix("fh-"))?.parse().ok()
}

/// A file hold as `loom coord` lists it: what is held, where, by whom, and the id that drops it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FileHold {
    pub id: String,
    pub repo: String,
    pub path: String,
    pub branch: Option<String>,
    /// The worktree it was made in.
    pub dir: String,
    /// What made it: `edit`, `patch` or `commit`.
    pub by: String,
    /// Landed (`held`) or still pending its tool.
    pub landed: bool,
    pub work: Option<String>,
    pub session_id: String,
    pub run_id: Option<String>,
    /// The holder's room handle.
    pub holder: String,
    pub held_at: Ts,
}

/// Every live file hold, the caller's own included, oldest first: each live session's reservations still in force
/// (`active`).
pub fn live(r: &dyn Reader, ctx: &Ctx) -> Result<Vec<FileHold>> {
    let mut files: Vec<(String, String)> = Vec::new();
    for s in r.live_sessions()? {
        if session_live(r, &s.id, ctx.now)?.is_none() {
            continue;
        }
        let q = EventQuery { kinds: vec![ty::CLAIM_TAKE.into()], session_id: Some(s.id.clone()), ..Default::default() };
        for e in r.events(&q)? {
            let at = |k: &str| e.data.get(k).and_then(Value::as_str).map(str::to_string);
            if let (Some(repo), Some(path)) = (at("repo"), at("path"))
                && !files.contains(&(repo.clone(), path.clone()))
            {
                files.push((repo, path));
            }
        }
    }
    let (mut out, mut seen) = (Vec::new(), BranchPrs::new());
    for (repo, path) in files {
        for res in on(r, &repo, &path)? {
            if active_among(r, ctx, &res, &mut seen)? {
                out.push(FileHold {
                    id: hold_id(&res),
                    holder: res.holder.handle(r)?,
                    landed: res.state == State::Held,
                    repo: res.repo,
                    path: res.path,
                    branch: res.branch,
                    dir: res.dir,
                    by: res.by,
                    work: res.work,
                    session_id: res.holder.session,
                    run_id: res.holder.run,
                    held_at: res.at,
                });
            }
        }
    }
    out.sort_by(|a, b| (a.held_at, &a.id).cmp(&(b.held_at, &b.id)));
    Ok(out)
}

/// Drops the file hold `id` (`FH-n`), and for a landed one its holder's older versions of the file in that worktree,
/// so none comes back in its place: its holder's session or the owner may (exit 3 for anyone else while it holds). A hold no
/// longer in force is answered as it is, nothing written.
pub fn drop(tx: &mut dyn Tx, ctx: &Ctx, id: &str, why: Option<&str>) -> Result<FileHold> {
    use crate::error::Error;
    let seq = seq_of(id).ok_or_else(|| Error::not_found("file hold", id))?;
    let take = tx.event(seq)?.filter(|e| e.kind == ty::CLAIM_TAKE).ok_or_else(|| Error::not_found("file hold", id))?;
    let res = parse(&take).ok_or_else(|| Error::not_found("file hold", id))?;
    let all = takes(&tx.events(&claim_events(&res.repo, &res.path))?);
    let now = all.iter().find(|t| t.id == res.id).cloned().unwrap_or(res);
    let view = FileHold {
        id: hold_id(&now),
        holder: now.holder.handle(&*tx)?,
        landed: now.state == State::Held,
        repo: now.repo.clone(),
        path: now.path.clone(),
        branch: now.branch.clone(),
        dir: now.dir.clone(),
        by: now.by.clone(),
        work: now.work.clone(),
        session_id: now.holder.session.clone(),
        run_id: now.holder.run.clone(),
        held_at: now.at,
    };
    if now.state == State::Cleared {
        return Ok(view);
    }
    if !ctx.is_human() && ctx.session_id.as_deref() != Some(now.holder.session.as_str()) {
        return Err(Error::refused(format!(
            "{id} is {}'s; only its session or the owner drops it. Ask them in the room (`loom room ask --to {} \"...\"`)",
            view.holder,
            crate::domain::ops::home::shell_quote(&view.holder)
        )));
    }
    let why = format!("dropped: {}", why.map(str::trim).filter(|w| !w.is_empty()).unwrap_or("by hand"));
    // A landed hold hides its holder's older versions of the file there (`fold`): they go with it. A pending one
    // goes alone; the landed one before it is listed, and dropped, by its own id.
    let same = |t: &Reservation| {
        t.id == now.id
            || (now.state == State::Held
                && t.holder == now.holder
                && t.dir == now.dir
                && (t.by == "commit") == (now.by == "commit")
                && t.at <= now.at)
    };
    for t in all.iter().filter(|t| t.state != State::Cleared && same(t)) {
        let once = match t.state {
            State::Held => format!("claim-dropped:{}", t.id),
            _ => format!("claim-settled:{}", t.id),
        };
        let ev =
            ctx.event(ty::CLAIM_CLEARED).subject(subject(&t.repo, &t.path)).data(json!({"take": t.id, "why": why}));
        emit(tx, ctx, ev.dedupe(once))?;
    }
    Ok(view)
}
