//! Claims before edits. Overlaps used to be found after both branches had changed a file and pushed (M9:
//! 226 in six weeks, each a rebase someone had to untangle). Now a change is reserved before it is made: the hook
//! turns it into git objects staged beside the caller's own repo (`git`), judges them against every live rival with
//! git's own merge, and takes the reservation in one write transaction that first checks no rival came or changed
//! while it was judged (`claim`). A change git could not merge with a rival's is refused, naming who holds the file
//! and how to settle it; a clean one is reserved, and the next session's change is judged against this one's
//! proposed version, pending or landed. No hook reads another session's worktree: a rival is the tree its
//! reservation names, or an open PR's head.
//!
//! A claim is either enforced or refused, loudly, under its own reason; never let through unjudged. Only a real
//! conflict refuses as `conflict` (26 Nov: notices on overlaps that merged cleanly were noise). A rival git can't read
//! (its objects gone, a PR head this clone lacks, the caller's own store reading another) refuses as `unreadable`,
//! with what fixes it. A change loom can't place, or a git too old to judge it against a rival, refuses as
//! `unjudgeable`. Rivals that kept changing while it was judged, the hook's time gone, or loom's database busy past
//! it: `busy`, retry. A pair settled with `loom coord ack` or ordered with `loom work order` holds nothing, and
//! neither does the caller's own reservation, nor one in the same worktree on the same branch.
//!
//! Commits are judged after the command that made them, from the worktree's own HEAD reflog (`made`), and late for
//! writers outside agents (`late`); the integration gate judges a PR's net change at merge (`late::gate`).

pub mod git;
pub mod held;
pub mod late;
pub mod made;
pub mod own;
pub mod reflog;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{Ctx, emit};
use crate::domain::event::ty;
use crate::domain::model::{Pr, PrState};
use crate::error::Result;
use crate::store::{EventQuery, PrQuery, Reader, RunQuery, Tx};
pub use git::{Budget, Content, NoAnswer, Tree};
pub use held::{Holder, Reservation, Settle, State, active};

/// What one hook may spend judging when its caller set no deadline: under the hooks' 10 s timeout.
pub const BUDGET_TIME: Duration = Duration::from_secs(8);
pub const BUDGET_BYTES: u64 = 4 * 1024 * 1024;
/// Larger files are not judged.
pub const JUDGED_MAX: u64 = 2 * 1024 * 1024;
/// Times the take is retried when rivals changed while it was judged, before it is refused as busy.
pub const RETRIES: usize = 3;
/// The longest a tool call runs in the runtimes loom hooks: a pending reservation younger than this may still be
/// in flight, so its holder's next change leaves it alone. Not a lifetime: an older one is settled from the
/// checkout, never dropped by age.
pub const IN_FLIGHT: Duration = Duration::from_secs(600);
/// What settling the holder's own older reservations may take of a hook's time; past it they wait for its next
/// change, and the change is judged regardless.
pub const SETTLE_TIME: Duration = Duration::from_secs(2);

/// What is about to change the files.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum By {
    /// An edit tool (Write, Edit, MultiEdit).
    Edit,
    /// Codex's patch tool.
    Patch,
    /// A commit an agent's command made, judged after the command from its worktree's HEAD reflog (`made`).
    Commit,
}

/// A change about to be made in one worktree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proposal {
    /// The repository as claims name it (`repo_of_checkout`).
    pub repo: String,
    pub tree: Tree,
    pub by: By,
    /// The tool call it comes from; its PostToolUse settles the reservation.
    pub tool_use: Option<String>,
}

impl Proposal {
    /// Every path the change touches: new paths and the paths renamed away.
    pub fn paths(&self) -> BTreeSet<&str> {
        self.tree.changes.iter().flat_map(|c| [Some(c.path.as_str()), c.was.as_deref()]).flatten().collect()
    }

    fn work(&self, r: &dyn Reader, ctx: &Ctx) -> Option<String> {
        self.tree.branch.as_deref().and_then(|b| work_of(r, ctx, b))
    }
}

/// Who a rival is, for the refusal and the record.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Who {
    pub branch: Option<String>,
    pub pr: Option<String>,
    pub pr_label: Option<String>,
    pub work: Option<String>,
    pub session: Option<String>,
    /// Their room handle, or the teammate who opened the PR.
    pub holder: Option<String>,
    /// A PR's head.
    pub head: Option<String>,
    /// A reservation's object directory.
    pub objects: Option<String>,
    /// A reservation's file hold id (`FH-n`): what `loom claim drop` takes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hold: Option<String>,
}

/// A live rival version of one of the files.
#[derive(Clone, Debug)]
struct Rival {
    /// A reservation's id, or a PR's URL at its head: each judged once per hook.
    key: String,
    who: Who,
    theirs: git::Theirs,
    /// The reservation it is, judged where its version stands now (`current`); `None` for a PR's head.
    res: Option<Reservation>,
    /// A live session or run works in the reservation's worktree.
    occupied: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    Conflict,
    Unreadable,
    Unjudgeable,
    Busy,
}

/// Why a change is refused: git can't merge it with `Who`'s; git can't read `Who`'s; rivals kept changing while it
/// was judged (how many changes came); the hook's time ran out with rivals still to judge; or its objects could not
/// be kept.
#[derive(Clone, Debug)]
enum Why {
    Conflict(Who),
    Unreadable(Who),
    /// The caller's own object store reads another (`objects/info/alternates`).
    OwnStore,
    /// git can't run `merge-tree --write-tree` as loom asks (before 2.40).
    OldGit(Who),
    Moved(usize),
    OutOfTime(usize),
    NotKept,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    Free,
    Refused { reason: Reason, theirs: Option<Box<Who>>, text: String },
}

/// The store as the claim reads and writes it: one read for the rivals, and the write transaction that takes the
/// reservation only if they have not changed since.
pub trait Ledger {
    fn read<T>(&mut self, f: impl FnOnce(&dyn Reader, &Ctx) -> Result<T>) -> Result<T>;
    fn write<T>(&mut self, f: impl FnOnce(&mut dyn Tx, &Ctx) -> Result<T>) -> Result<T>;
}

/// Judges `p` against every live rival and reserves it, or refuses it. The judging (git) runs outside the write
/// lock; the write takes the reservation only when the rivals are the ones judged (no claim event on the files since,
/// every open PR on them judged at its head), so a rival that came meanwhile is judged too before this one lands.
/// The caller's own older reservations in the worktree are settled from its checkout in the same write.
pub fn claim(l: &mut impl Ledger, p: &Proposal, b: &Budget) -> Result<Verdict> {
    let settled = settle_mine(l, p, &b.slice(SETTLE_TIME))?;
    let mut judged: BTreeSet<String> = BTreeSet::new();
    let mut branches = git::Branches::default();
    let mut first: Option<i64> = None;
    for _ in 0..=RETRIES {
        let (rivals, seen) = l.read(|r, ctx| Ok((rivals(r, ctx, p)?, generation(r, p)?)))?;
        first.get_or_insert(seen);
        // The caller's own store reading another: git's answer would rest on objects nobody named (S28).
        if rivals.iter().any(|r| !judged.contains(&r.key)) && git::reads_others(&p.tree.objects) {
            return refuse(l, p, Why::OwnStore);
        }
        for rival in &rivals {
            if judged.contains(&rival.key) {
                continue;
            }
            let theirs = match current(&p.tree, rival, &mut branches, b) {
                Ok(Some(t)) => t,
                Ok(None) => {
                    judged.insert(rival.key.clone());
                    continue;
                }
                Err(NoAnswer::OutOfTime) => return refuse(l, p, Why::OutOfTime(rivals.len())),
                Err(_) => rival.theirs.clone(),
            };
            match git::conflicts(&p.tree, &theirs, b) {
                Ok(true) => return refuse(l, p, Why::Conflict(rival.who.clone())),
                Ok(false) => {}
                Err(NoAnswer::Unreadable) => return refuse(l, p, Why::Unreadable(rival.who.clone())),
                Err(NoAnswer::OldGit) => return refuse(l, p, Why::OldGit(rival.who.clone())),
                Err(NoAnswer::OutOfTime) => return refuse(l, p, Why::OutOfTime(rivals.len())),
            }
            judged.insert(rival.key.clone());
        }
        if p.tree.staged.as_ref().is_some_and(|s| s.keep().is_err()) {
            return refuse(l, p, Why::NotKept);
        }
        let took = l.write(|tx, ctx| {
            if generation(&*tx, p)? != seen || pr_rivals(&*tx, ctx, p)?.iter().any(|r| !judged.contains(&r.key)) {
                return Ok(false);
            }
            for (res, how) in &settled {
                held::settle(tx, ctx, res, how)?;
            }
            take(tx, ctx, p)?;
            Ok(true)
        })?;
        if took {
            return Ok(Verdict::Free);
        }
    }
    let since = first.unwrap_or_default();
    let changed = l.read(|r, _| changes_since(r, p, since))?;
    refuse(l, p, Why::Moved(changed))
}

/// How the caller's own older reservations in `p`'s worktree settle, read from its checkout: a pending one past
/// `IN_FLIGHT` landed when the checkout holds what it reserved, else it never landed. A landed edit is dropped only
/// from a checkout on its own branch whose file is clean at a version it didn't reserve (S25); a commit's
/// reservation ends only with its commit (`made::drop_unheld`, P6). What git can't answer within `b` waits for the
/// next change.
fn settle_mine(l: &mut impl Ledger, p: &Proposal, b: &Budget) -> Result<Vec<(Reservation, Settle)>> {
    let dir = p.tree.dir.display().to_string();
    let (mine, now) = l.read(|r, ctx| Ok((held::mine_in(r, ctx, &dir)?, ctx.now)))?;
    let due: Vec<Reservation> = mine
        .into_iter()
        .filter(|res| res.by != "commit")
        .filter(|res| match res.state {
            State::Held => res.branch.is_some() && res.branch == p.tree.branch,
            State::Pending => now.secs_since(res.at) >= IN_FLIGHT.as_secs() as i64,
            State::Cleared => false,
        })
        .collect();
    if due.is_empty() {
        return Ok(Vec::new());
    }
    let top = &p.tree.dir;
    let mut paths: Vec<&str> = due.iter().map(|r| r.path.as_str()).collect();
    paths.sort_unstable();
    paths.dedup();
    let Ok(checked) = git::checked(top, &paths, b) else { return Ok(Vec::new()) };
    let mut out = Vec::new();
    for res in due {
        let Some(c) = checked.iter().find(|c| c.path == res.path) else { continue };
        let how = match res.state {
            State::Pending => {
                let now = match c.clean {
                    true => c.at_head.clone(),
                    false => match git::blob_now(top, &res.path, b) {
                        Ok(blob) => blob,
                        Err(NoAnswer::OutOfTime) => break,
                        Err(_) => None,
                    },
                };
                Some(if now == res.blob { Settle::Land(None) } else { Settle::Clear("the change did not land") })
            }
            _ => (c.clean && c.at_head != res.blob).then_some(Settle::Clear("its holder's checkout dropped it")),
        };
        out.extend(how.map(|h| (res, h)));
    }
    Ok(out)
}

/// The newest claim event on any of the proposal's files: a take, a landing or a clearing moves it.
fn generation(r: &dyn Reader, p: &Proposal) -> Result<i64> {
    let mut top = 0;
    for path in p.paths() {
        let q = EventQuery { newest_first: true, limit: Some(1), ..claim_events(&p.repo, path) };
        top = top.max(r.events(&q)?.first().map(|e| e.seq).unwrap_or(0));
    }
    Ok(top)
}

fn changes_since(r: &dyn Reader, p: &Proposal, seq: i64) -> Result<usize> {
    let mut n = 0;
    for path in p.paths() {
        n += r.events(&EventQuery { after_seq: Some(seq), ..claim_events(&p.repo, path) })?.len();
    }
    Ok(n)
}

fn claim_events(repo: &str, path: &str) -> EventQuery {
    EventQuery {
        kinds: vec![ty::CLAIM_TAKE.into(), ty::CLAIM_HELD.into(), ty::CLAIM_CLEARED.into()],
        subject: Some(subject(repo, path)),
        ..Default::default()
    }
}

pub fn subject(repo: &str, path: &str) -> String {
    format!("file:{repo}:{path}")
}

/// The repo a GitHub `owner/name` is, as claims name it: the configured repo it is (`[gh.repos]`, matched without
/// regard to case, as GitHub matches it), else `owner/name` itself in lower case. One repo has one name whichever
/// clone or spelling of its remote a session works in, and two owners' repos of one name are two repos for
/// reservations; a settled pair (`overlap::ack_key`) is keyed by the short name, as overlaps name repos.
pub fn repo_of_slug(ctx: &Ctx, slug: &str) -> String {
    match ctx.cfg.gh.resolve(slug) {
        Some((_, name)) => name,
        None => slug.to_ascii_lowercase(),
    }
}

/// The repo a checkout is a clone of: its `origin` on this GitHub (`https://`, `git@host:` or `ssh://` form), else a
/// configured checkout's own repo (`repo_for_path`). `None` when neither says.
pub fn repo_of_checkout(ctx: &Ctx, top: &Path, origin: Option<&str>) -> Option<String> {
    let web = ctx.cfg.gh.web();
    let host = web.trim_start_matches("https://").trim_start_matches("http://");
    match origin.and_then(|url| slug_of_url(url, host)) {
        Some(slug) => Some(repo_of_slug(ctx, &slug)),
        None => ctx.cfg.gh.repo_for_path(&top.display().to_string()),
    }
}

/// `owner/name` from a remote URL on `host`.
pub fn slug_of_url(url: &str, host: &str) -> Option<String> {
    let url = url.trim().trim_end_matches('/');
    let url = url.strip_suffix(".git").unwrap_or(url);
    let rest = match ["https://", "http://", "ssh://"].iter().find_map(|s| url.strip_prefix(s)) {
        Some(r) => r.split_once('@').map_or(r, |(_, r)| r).to_string(),
        None => url.split_once('@')?.1.replacen(':', "/", 1),
    };
    let (at, path) = rest.split_once('/')?;
    let at = at.split(':').next()?;
    let (owner, name) = path.split_once('/')?;
    let ok = at.eq_ignore_ascii_case(host) && !owner.is_empty() && !name.is_empty() && !name.contains('/');
    ok.then(|| format!("{owner}/{name}"))
}

/// Live rivals of the files: reservations by anyone but the caller, and open PRs changing them, less the pairs
/// settled.
fn rivals(r: &dyn Reader, ctx: &Ctx, p: &Proposal) -> Result<Vec<Rival>> {
    let me = Holder::of(ctx);
    rivals_of(r, ctx, p, me.as_ref(), Own::item(me.as_ref().map(|h| h.session.as_str())), None)
}

/// The session a change belongs to, and how much of its own work it passes over.
#[derive(Clone, Copy, Debug, Default)]
struct Own<'a> {
    session: Option<&'a str>,
    /// Every branch of the session, not only those for the change's item: only the gate, for the PR's owner, who
    /// orders its own series. At an edit or a commit, a session's parallel subagents on other items still meet.
    series: bool,
}

impl<'a> Own<'a> {
    fn item(session: Option<&'a str>) -> Own<'a> {
        Own { session, series: false }
    }

    fn is(&self, session: Option<&str>) -> bool {
        self.session.is_some() && session == self.session
    }
}

/// Live rivals of the files for the holder `me`: reservations by anyone else, less those in the same worktree on
/// the same branch (S26: never a rival, whoever holds it; a detached HEAD is no branch, P15), and open PRs changing
/// them, less the pairs settled, the branches `own` passes over and those landing on another branch than the
/// change. The change lands on `lands` when given, else on its branch's open PR's base.
fn rivals_of(
    r: &dyn Reader,
    ctx: &Ctx,
    p: &Proposal,
    me: Option<&Holder>,
    own: Own,
    lands: Option<&str>,
) -> Result<Vec<Rival>> {
    let dir = p.tree.dir.display().to_string();
    let prs = open_prs(r, ctx, &p.repo)?;
    let bases = stack_bases(&prs);
    let ours = lands.or_else(|| p.tree.branch.as_deref().and_then(|b| bases.get(b)).map(String::as_str));
    let elsewhere = |branch: Option<&str>| {
        let theirs = branch.and_then(|b| bases.get(b)).map(String::as_str);
        !super::overlap::land_together(ours, theirs)
    };
    let mut workplaces: Option<Vec<PathBuf>> = None;
    let mut out: Vec<Rival> = Vec::new();
    for path in p.paths() {
        for res in held::on(r, &p.repo, path)? {
            let shared = res.dir == dir && res.branch.is_some() && res.branch == p.tree.branch;
            let skip = Some(&res.holder) == me || shared || elsewhere(res.branch.as_deref());
            if skip || out.iter().any(|x| x.key == res.id) || !active(r, ctx, &res)? {
                continue;
            }
            let who = Who {
                branch: res.branch.clone(),
                pr: None,
                pr_label: None,
                work: res.work.clone(),
                holder: Some(res.holder.handle(r)?),
                session: Some(res.holder.session.clone()),
                head: None,
                objects: Some(res.objects.display().to_string()),
                hold: Some(held::hold_id(&res)),
            };
            let theirs = git::Theirs {
                head: res.base().to_string(),
                tree: res.tree.clone(),
                objects: Some(res.objects.clone()),
            };
            if !settled(r, ctx, p, &who, &bases, own)? {
                let occupied = if res.commit.is_some() && res.branch.is_some() {
                    let places = match &mut workplaces {
                        Some(places) => places,
                        None => workplaces.insert(live_workplaces(r, ctx)?),
                    };
                    places.iter().any(|w| w.starts_with(&res.dir))
                } else {
                    false
                };
                out.push(Rival { key: res.id.clone(), who, theirs, res: Some(res), occupied });
            }
        }
    }
    out.extend(pr_rivals_in(r, ctx, p, &prs, &bases, own, ours)?);
    Ok(out)
}

/// Where live sessions and runs work: their folders, as recorded and as they resolve on disk.
fn live_workplaces(r: &dyn Reader, ctx: &Ctx) -> Result<Vec<PathBuf>> {
    let ttl = crate::domain::ops::claim::CLAIM_TTL.as_secs() as i64;
    let sessions =
        r.live_sessions()?.into_iter().filter(|s| ctx.now.secs_since(s.last_seen_at) < ttl).filter_map(|s| s.cwd);
    let q = RunQuery { states: crate::domain::ops::live_states(), ..Default::default() };
    let runs = r.runs(&q)?.into_iter().filter(|x| x.ended_at.is_none()).filter_map(|x| x.cwd);
    let mut out = Vec::new();
    for dir in sessions.chain(runs).map(PathBuf::from) {
        if let Ok(real) = std::fs::canonicalize(&dir) {
            out.push(real);
        }
        out.push(dir);
    }
    Ok(out)
}

/// The open (and draft) PRs of `repo`.
fn open_prs(r: &dyn Reader, ctx: &Ctx, repo: &str) -> Result<Vec<Pr>> {
    let q = PrQuery { states: vec![PrState::Open, PrState::Draft], ..Default::default() };
    Ok(r.prs(&q)?.into_iter().filter(|pr| repo_of_slug(ctx, &pr.repo) == repo).collect())
}

/// Each open PR's head branch and the base it targets: who is stacked on whom.
type Bases = std::collections::BTreeMap<String, String>;

fn stack_bases(prs: &[Pr]) -> Bases {
    prs.iter().filter_map(|pr| Some((pr.branch.clone()?, pr.base.clone()?))).collect()
}

/// Whether `top` is stacked on `bottom`: an open PR of `top` targets `bottom`, or targets a branch that is.
fn stacked_on(bases: &Bases, top: &str, bottom: &str) -> bool {
    let mut at = top;
    for _ in 0..=bases.len() {
        match bases.get(at) {
            Some(base) if base == bottom => return true,
            Some(base) => at = base,
            None => return false,
        }
    }
    false
}

/// A commit chain judged against every live rival: per path, clean or conflicting (with whom, and the rival's key),
/// or not judged (why).
#[derive(Debug, Default)]
pub struct MadeVerdict {
    pub conflicts: Vec<(String, Who, String)>,
    pub unjudged: Vec<(String, NoAnswer)>,
}

/// What a judgement after the fact passes over: a PR's own head branch and the PR itself (the gate), the other
/// branches of `owner`, the session that holds the PR, and rivals landing on another branch than `base`, the PR's.
/// With `onto`, the commit the PR lands on, each rival is judged as it would stand once it took that commit, so its
/// own conflicts with it stay its own.
#[derive(Clone, Copy, Debug, Default)]
pub struct Skip<'a> {
    pub branch: Option<&'a str>,
    pub pr: Option<&'a str>,
    pub owner: Option<&'a str>,
    pub base: Option<&'a str>,
    pub onto: Option<&'a str>,
}

impl Skip<'_> {
    /// The change's own session and the branches it passes over: a holder's for its item, or at the gate every
    /// branch of the PR's owner.
    fn own<'h>(&'h self, holder: Option<&'h Holder>) -> Own<'h> {
        match holder {
            Some(h) => Own::item(Some(h.session.as_str())),
            None => Own { session: self.owner, series: self.owner.is_some() },
        }
    }
}

/// Whether any live rival (but `skip`'s) holds one of the proposal's files: no git runs without one.
pub fn has_rivals(l: &mut impl Ledger, p: &Proposal, holder: Option<&Holder>, skip: Skip) -> Result<bool> {
    let rivals = l.read(|r, ctx| rivals_of(r, ctx, p, holder, skip.own(holder), skip.base))?;
    Ok(!rivals.iter().all(|r| skipped(r, skip)))
}

fn skipped(r: &Rival, skip: Skip) -> bool {
    skip.branch.is_some_and(|b| r.who.branch.as_deref() == Some(b))
        || skip.pr.is_some_and(|u| r.who.pr.as_deref() == Some(u))
}

/// Judges a change already made (a commit chain held by `holder`, or none for one judged late or at the gate)
/// against the live rivals of its files (§2.5): every rival is judged, so each conflicting path names its first
/// rival; paths git could not judge are listed with why (a commit's are reserved anyway).
pub fn judge_made(
    l: &mut impl Ledger,
    p: &Proposal,
    holder: Option<&Holder>,
    skip: Skip,
    b: &Budget,
) -> Result<MadeVerdict> {
    let mut rivals = l.read(|r, ctx| rivals_of(r, ctx, p, holder, skip.own(holder), skip.base))?;
    rivals.retain(|r| !skipped(r, skip));
    let mut v = MadeVerdict::default();
    let mine: Vec<String> = p.paths().into_iter().map(str::to_string).collect();
    let mut branches = git::Branches::default();
    for rival in &rivals {
        let theirs = match current(&p.tree, rival, &mut branches, b) {
            Ok(None) => continue,
            Ok(Some(theirs)) => Ok(theirs),
            Err(NoAnswer::OutOfTime) => Err(NoAnswer::OutOfTime),
            Err(_) => Ok(rival.theirs.clone()),
        };
        let judged = theirs.and_then(|t| git::conflicted_onto(&p.tree, &t, skip.onto, b));
        match judged {
            Ok(paths) => {
                for path in paths {
                    if !v.conflicts.iter().any(|(x, _, _)| *x == path) {
                        v.conflicts.push((path, rival.who.clone(), rival.key.clone()));
                    }
                }
            }
            Err(why) => {
                for path in &mine {
                    if !v.unjudged.iter().any(|(x, _)| x == path) {
                        v.unjudged.push((path.clone(), why));
                    }
                }
                if why == NoAnswer::OutOfTime {
                    break;
                }
            }
        }
    }
    Ok(v)
}

/// A rival's version as it stands now, from the caller's repo.
///
/// `None` when the caller already has it: the same blob at the path, or the commit it landed in (a stack, however its
/// base was rebased). Otherwise the branch's current tip when [`git::since`] finds one, else the reservation as it
/// was made, while it can still land (`landable`). A PR's head is judged as synced.
fn current(
    ours: &git::Tree,
    rival: &Rival,
    branches: &mut git::Branches,
    b: &Budget,
) -> std::result::Result<Option<git::Theirs>, NoAnswer> {
    let Some(res) = &rival.res else { return Ok(Some(rival.theirs.clone())) };
    let (blob, mode) = (res.blob.as_deref(), res.mode.as_deref());
    let since = git::since(ours, &res.path, blob, mode, res.commit.as_deref(), res.branch.as_deref(), b)?;
    Ok(match since {
        git::Since::Contained => None,
        git::Since::Tip { head, tree } => Some(git::Theirs { head, tree, objects: None }),
        git::Since::Unknown if !landable(ours, rival, res, branches, b)? => None,
        git::Since::Unknown => Some(rival.theirs.clone()),
    })
}

/// Whether a reservation no branch tip carries can still land. An edit can while its worktree is there, where it was
/// or where it was moved. A commit can while its branch exists here or in its own repo, a branch reaches it, or a live
/// session or run works in its worktree; one made on a detached HEAD always can.
fn landable(
    ours: &git::Tree,
    rival: &Rival,
    res: &Reservation,
    branches: &mut git::Branches,
    b: &Budget,
) -> std::result::Result<bool, NoAnswer> {
    match (res.commit.as_deref(), res.branch.as_deref()) {
        (None, _) => Ok(res.worktree_there()),
        (Some(_), None) => Ok(true),
        (Some(commit), Some(branch)) => {
            Ok(rival.occupied || !branches.abandoned(&ours.dir, &res.objects, branch, commit, b)?)
        }
    }
}

/// Open PRs changing one of `p`'s files, each at its head, other than one the caller's session holds, less the
/// pairs settled. Read again inside the take's transaction: a PR that moved since it was judged is judged again.
fn pr_rivals(r: &dyn Reader, ctx: &Ctx, p: &Proposal) -> Result<Vec<Rival>> {
    let prs = open_prs(r, ctx, &p.repo)?;
    let bases = stack_bases(&prs);
    let ours = p.tree.branch.as_deref().and_then(|b| bases.get(b)).map(String::as_str);
    pr_rivals_in(r, ctx, p, &prs, &bases, Own::item(ctx.session_id.as_deref()), ours)
}

/// Open PRs changing one of `p`'s files, but those landing on another branch than `ours`.
fn pr_rivals_in(
    r: &dyn Reader,
    ctx: &Ctx,
    p: &Proposal,
    prs: &[Pr],
    bases: &Bases,
    own: Own,
    ours: Option<&str>,
) -> Result<Vec<Rival>> {
    let paths = p.paths();
    let mut out = Vec::new();
    for pr in prs.iter().filter(|pr| super::overlap::land_together(ours, pr.base.as_deref())) {
        if let Some(rival) = pr_rival(r, ctx, pr, &paths, own.session)?
            && !settled(r, ctx, p, &rival.who, bases, own)?
        {
            out.push(rival);
        }
    }
    Ok(out)
}

fn pr_rival(
    r: &dyn Reader,
    ctx: &Ctx,
    pr: &Pr,
    paths: &BTreeSet<&str>,
    session: Option<&str>,
) -> Result<Option<Rival>> {
    let Some(side) = super::overlap::pr_side(r, ctx, pr)? else { return Ok(None) };
    let mine = side.session_id.is_some() && side.session_id.as_deref() == session;
    if mine || !side.files.iter().any(|f| paths.contains(f.as_str())) {
        return Ok(None);
    }
    let Some(head) = side.head.clone() else { return Ok(None) };
    let who = Who {
        branch: Some(side.branch.clone()),
        pr: side.pr.clone(),
        pr_label: side.pr_label.clone(),
        work: side.work_id.clone(),
        session: side.session_id.clone(),
        holder: side.holder.clone(),
        head: Some(head.clone()),
        objects: None,
        hold: None,
    };
    let theirs = git::Theirs { tree: head.clone(), head: head.clone(), objects: None };
    Ok(Some(Rival { key: format!("{}@{head}", pr.url), who, theirs, res: None, occupied: false }))
}

/// A pair the sessions settled: acknowledged (`loom coord ack`), stacked one on the other (K4: a stack is an order,
/// the upper branch lands after the lower and rebases on it, so at an edit, a commit or the gate neither stops the
/// other), its work ordered either way, or the change's own session's branches: those for its item (it stacks them
/// itself; another session on the item still meets it), and at the gate all of them (`Own::series`).
fn settled(r: &dyn Reader, ctx: &Ctx, p: &Proposal, theirs: &Who, bases: &Bases, own: Own) -> Result<bool> {
    let ours = own.is(theirs.session.as_deref());
    if ours && own.series {
        return Ok(true);
    }
    if let (Some(mine), Some(other)) = (p.tree.branch.as_deref(), theirs.branch.as_deref())
        && (r.has_dedupe(&super::overlap::ack_key(&p.repo, mine, other))?
            || stacked_on(bases, mine, other)
            || stacked_on(bases, other, mine))
    {
        return Ok(true);
    }
    let Some(other) = theirs.work.clone() else { return Ok(false) };
    let Some(mine) = p.work(r, ctx) else { return Ok(false) };
    if mine == other && ours {
        return Ok(true);
    }
    let after = |a: &str| super::work::ordered_after(r, a);
    Ok(after(&mine)?.as_deref() == Some(other.as_str()) || after(&other)?.as_deref() == Some(mine.as_str()))
}

/// Reserves each file of `p`, pending until its tool or commit settles it; the old path of a rename is reserved as
/// deleted, naming where it went.
fn take(tx: &mut dyn Tx, ctx: &Ctx, p: &Proposal) -> Result<()> {
    if Holder::of(ctx).is_none() {
        return Ok(());
    }
    let work = p.work(&*tx, ctx);
    let mut files: Vec<(&str, Option<&git::Blob>, Option<&str>)> = Vec::new();
    for c in &p.tree.changes {
        files.push((&c.path, c.blob.as_ref(), None));
        if let Some(was) = &c.was {
            files.push((was, None, Some(&c.path)));
        }
    }
    let gitdir = reflog::Files::of(&p.tree.dir).map(|f| f.gitdir.display().to_string());
    for (path, blob, renamed_to) in files {
        let data = json!({
            "repo": p.repo, "path": path, "renamed_to": renamed_to, "by": p.by, "branch": p.tree.branch,
            "dir": p.tree.dir.display().to_string(), "gitdir": gitdir, "objects": p.tree.objects.display().to_string(),
            "head": p.tree.head, "tree": p.tree.tree, "blob": blob.map(|b| &b.id), "mode": blob.map(|b| &b.mode),
            "work": work, "tool_use": p.tool_use,
        });
        let mut ev = ctx.event(ty::CLAIM_TAKE).subject(subject(&p.repo, path)).data(data);
        if let Some(call) = &p.tool_use {
            ev = ev.dedupe(held::take_key(call, path));
        }
        emit(tx, ctx, ev)?;
    }
    Ok(())
}

/// The refusal, recorded when the store lets it (never waited on: the refusal stands either way).
fn refuse(l: &mut impl Ledger, p: &Proposal, why: Why) -> Result<Verdict> {
    let (reason, who) = match &why {
        Why::Conflict(w) => (Reason::Conflict, Some(w.clone())),
        Why::Unreadable(w) => (Reason::Unreadable, Some(w.clone())),
        Why::OwnStore => (Reason::Unreadable, None),
        Why::OldGit(w) => (Reason::Unjudgeable, Some(w.clone())),
        Why::Moved(_) | Why::OutOfTime(_) | Why::NotKept => (Reason::Busy, None),
    };
    let _ = l.write(|tx, ctx| {
        if ctx.session_id.is_none() {
            return Ok(());
        }
        for path in p.paths() {
            let data = json!({"repo": p.repo, "branch": p.tree.branch, "path": path, "by": p.by, "reason": reason,
                "theirs": who, "tool_use": p.tool_use});
            emit(tx, ctx, ctx.event(ty::CLAIM_REFUSED).subject(subject(&p.repo, path)).data(data))?;
        }
        Ok(())
    });
    let mine = l.read(|r, ctx| Ok(p.work(r, ctx))).ok().flatten();
    let text = match &why {
        Why::Conflict(w) => refusal(p, w, mine.as_deref()),
        Why::Unreadable(w) => unreadable(p, w),
        Why::OwnStore => own_store(p),
        Why::OldGit(w) => old_git(p, w),
        Why::Moved(n) => busy(p, &format!("{n} rival change(s) to {} came while it was judged", files(p))),
        Why::OutOfTime(n) => busy(p, &format!("loom ran out of time judging it against {n} rival(s)")),
        Why::NotKept => busy(p, "loom could not write its objects to the repo"),
    };
    Ok(Verdict::Refused { reason, theirs: who.map(Box::new), text })
}

/// The item `branch` is named for (`<key>-n-…`, any key the config or the store's ids carry), as its created id
/// whichever of its labels the branch uses (what PRs, reservations and `work order` record); the id as named when no
/// item has it.
pub(super) fn work_of(r: &dyn Reader, ctx: &Ctx, branch: &str) -> Option<String> {
    let id = crate::domain::item_key::ItemKeys::load(&ctx.cfg, r).ok()?.from_branch(branch)?;
    Some(crate::domain::item_key::resolve(r, &id).ok().flatten().unwrap_or(id))
}

fn what(p: &Proposal) -> String {
    let paths: Vec<&str> = p.tree.changes.iter().map(|c| c.path.as_str()).collect();
    match p.by {
        By::Commit => format!("this commit's change to {}", paths.join(", ")),
        By::Edit | By::Patch => format!("your edit of {}", paths.join(", ")),
    }
}

/// A rival as the refused session reads it: `s2's branch item-2-b (#9)`.
pub(super) fn label(theirs: &Who) -> String {
    let who = theirs.holder.as_deref().map(|h| format!("{h}'s ")).unwrap_or_default();
    let what = match (&theirs.branch, &theirs.pr_label) {
        (Some(b), Some(pr)) => format!("branch {b} ({pr})"),
        (Some(b), None) => format!("branch {b}"),
        (None, Some(pr)) => pr.clone(),
        (None, None) => "uncommitted change".to_string(),
    };
    format!("{who}{what}")
}

/// What the refused session reads: whose change it would conflict with, and the ways to settle it, every value in
/// a command quoted for the shell.
fn refusal(p: &Proposal, theirs: &Who, mine: Option<&str>) -> String {
    format!(
        "loom: {} would conflict with {}: git can't merge the two. Nothing was changed. Settle it first: {}.",
        what(p),
        label(theirs),
        settle_ways(p, theirs, mine)
    )
}

/// The ways to settle a conflict between `p` (of item `mine`) and `theirs`, each one a pair the claims and the gate
/// then pass over (`settled`): a stack, an order of the work, or an agreement recorded with `loom coord ack`.
pub(super) fn settle_ways(p: &Proposal, theirs: &Who, mine: Option<&str>) -> String {
    let q = super::home::shell_quote;
    let mut ways = Vec::new();
    if let Some(b) = &theirs.branch {
        ways.push(format!("stack one on the other (`git rebase {}` and your PR into it, or theirs into yours)", q(b)));
    }
    if let (Some(m), Some(t)) = (mine, theirs.work.as_deref()) {
        ways.push(format!("order the work (`loom work order {} --after {}`)", q(m), q(t)));
    }
    let ack = match (&p.tree.branch, &theirs.branch) {
        (Some(m), Some(t)) => {
            format!(" and record it (`loom coord ack {} {} {} --why \"...\"`)", q(&p.repo), q(m), q(t))
        }
        _ => String::new(),
    };
    ways.push(format!("agree who lands first ({}){ack}", talk(theirs)));
    if let Some(id) = &theirs.hold {
        ways.push(format!("if their hold is stale, its holder or the owner drops it (`loom claim drop {id}`)"));
    }
    ways.join(", or ")
}

pub(super) fn talk(theirs: &Who) -> String {
    match (&theirs.session, &theirs.holder) {
        (Some(_), Some(h)) => format!("`loom room ask --to {} \"...\"`", super::home::shell_quote(h)),
        _ => "on the PR".to_string(),
    }
}

/// What the refused session reads when git can't read a rival: what is missing and what fixes it.
fn unreadable(p: &Proposal, theirs: &Who) -> String {
    match &theirs.head {
        Some(head) => format!(
            "loom: can't read {}'s head {head} in this clone, so {} was not judged against it. Nothing was changed. \
             Fetch it (`git fetch origin {}`) and retry.",
            label(theirs),
            what(p),
            super::home::shell_quote(head)
        ),
        None => format!(
            "loom: can't read {}'s reserved change: its objects{} are gone or read other stores, so {} was not judged \
             against it. Nothing was changed. It holds until its holder ends; settle it with them first ({}).",
            label(theirs),
            theirs.objects.as_deref().map(|o| format!(" in {o}")).unwrap_or_default(),
            what(p),
            talk(theirs)
        ),
    }
}

/// The caller's own store reads another (a `clone --reference`): what fixes it.
fn own_store(p: &Proposal) -> String {
    format!(
        "loom: can't judge {}: this clone's object store {} reads another store (objects/info/alternates), so git's \
         answer would rest on objects nobody named. Nothing was changed. Make it whole (`git repack -a -d`, then \
         remove {}) and retry.",
        what(p),
        p.tree.objects.display(),
        p.tree.objects.join("info").join("alternates").display()
    )
}

/// git before 2.40 can't judge a change against a rival (`merge-tree --merge-base`).
fn old_git(p: &Proposal, theirs: &Who) -> String {
    format!(
        "loom: unjudgeable: this git can't judge {} against {}; git 2.40 or later is needed (`git --version`). \
         Nothing was changed. Upgrade git, or settle it with them first ({}).",
        what(p),
        label(theirs),
        talk(theirs)
    )
}

/// A change loom can't place in the worktree (an op of a patch it can't apply, a file it can't read).
pub fn unplaceable(what: &str) -> String {
    format!(
        "loom: unjudgeable: {what}, so the change was not judged against other sessions' reservations. Nothing was \
         changed; make the change with an edit loom can read, or retry."
    )
}

fn files(p: &Proposal) -> String {
    p.paths().into_iter().collect::<Vec<_>>().join(", ")
}

fn busy(p: &Proposal, cause: &str) -> String {
    format!("loom: busy: {cause}, so {} was not judged. Nothing was changed; retry it.", what(p))
}

/// The refusal when loom itself gave no answer in time: its database busy past the hook's deadline, or reading the
/// change took the time.
pub fn busy_unjudged(cause: &str) -> String {
    format!("loom: busy: {cause}, so the change was not judged. Nothing was changed; retry it.")
}
