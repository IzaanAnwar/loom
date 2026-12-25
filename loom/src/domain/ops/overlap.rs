//! File overlaps across open branches. ITEM-168 and ITEM-159 both changed result-tabs.tsx in two sessions and
//! nobody knew until the second rebase. GitHub says "conflicts" only once a merge can't apply, per PR; Graphite
//! stacks a branch on another so their overlap is expected. loom warns earlier and across sessions: two open branches
//! of one repo changing the same file (from the PR files sync stores, and from a worktree's own diff once the hooks
//! see a commit or push there), unless one is stacked on the other, both are one person's or one session's own
//! series, one already contains the other, or a PR has been idle past `[coord] overlap_idle`. A branch whose PR
//! merged or closed takes no part. Both sessions hear it once per pair, in the room, only when it really conflicts:
//! `git merge-tree` of the two heads stops, or both add one migration number (26 Nov); the board shows every overlap
//! that holds now with what git says.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::claim::{self, CLAIM_TTL};
use super::{Ctx, emit};
use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::model::*;
use crate::error::Result;
use crate::gh::glob::glob_match;
use crate::store::{EventQuery, PrQuery, Reader, Tx};

const LOCAL: &str = "files.";
pub(crate) const ACTOR: &str = "service:loom";
/// Files named in a warning; the rest is a count.
const NAMED: usize = 3;

/// What a worktree's branch changes against its base, as the hooks last read it (meta `files.<repo>.<branch>`).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct LocalBranch {
    pub repo: String,
    pub branch: String,
    pub base: Option<String>,
    pub files: Vec<String>,
    pub session_id: Option<String>,
    pub head: Option<String>,
    pub at: Ts,
}

/// One open branch and who has it.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Side {
    pub branch: String,
    pub base: Option<String>,
    pub pr: Option<String>,
    pub pr_label: Option<String>,
    pub work_id: Option<String>,
    pub session_id: Option<String>,
    /// The session's room handle, or the teammate who opened the PR.
    pub holder: Option<String>,
    #[serde(skip)]
    pub files: BTreeSet<String>,
    #[serde(skip)]
    pub head: Option<String>,
}

impl Side {
    fn label(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        parts.extend(self.pr_label.clone());
        parts.extend(self.work_id.clone());
        match parts.is_empty() {
            true => self.branch.clone(),
            false => format!("{} ({})", self.branch, parts.join(", ")),
        }
    }
}

/// What landing both branches would do, as git tells it (26 Nov: notices on files that merged cleanly were noise;
/// only a real conflict or a migration clash is worth a session's turn).
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Conflict {
    /// `git merge-tree` of the two heads stops on a conflict.
    Merge,
    /// Both add a migration with one number under different names.
    Migration,
    /// The heads merge cleanly.
    Clean,
    /// git can't tell (no clone, or a head it lacks): shown on the board, never a notice.
    #[default]
    Unchecked,
}

impl Conflict {
    /// Whether the pair is worth a notice in the room.
    pub fn real(self) -> bool {
        matches!(self, Conflict::Merge | Conflict::Migration)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Overlap {
    pub repo: String,
    pub a: Side,
    pub b: Side,
    pub files: Vec<String>,
    #[serde(default)]
    pub conflict: Conflict,
    /// The migration numbers both add under different names.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub migrations: Vec<u64>,
    /// Acknowledged (`loom coord ack`): shown as settled, never noticed again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub acked: bool,
}

/// The files `session`'s worktrees change in `repo`, as the hooks last read them; empty when none were read.
pub fn session_files(r: &dyn Reader, session: &str, repo: &str) -> Result<BTreeSet<String>> {
    let mut out = BTreeSet::new();
    for (_, v) in r.meta_prefix(LOCAL)? {
        if let Ok(l) = serde_json::from_str::<LocalBranch>(&v)
            && l.session_id.as_deref() == Some(session)
            && short_repo(&l.repo) == short_repo(repo)
        {
            out.extend(l.files);
        }
    }
    Ok(out)
}

pub fn record_local(tx: &mut dyn Tx, b: &LocalBranch) -> Result<()> {
    tx.set_meta(&format!("{LOCAL}{}.{}", b.repo, b.branch), &serde_json::to_string(b)?)
}

/// A worktree's branch whose PR merged or closed is done with: its record is from before the merge, or its head is
/// the head that merged. New commits on the branch after that are new work.
fn merged_away(l: &LocalBranch, pr: &Pr) -> bool {
    let finished = match pr.state {
        PrState::Merged => pr.merged_at,
        PrState::Closed => pr.detail.updated_at.or(Some(pr.synced_at)),
        _ => return false,
    };
    l.branch == pr.branch.as_deref().unwrap_or_default()
        && super::hold::repo_is(&pr.repo, short_repo(&l.repo))
        && (l.head.is_some() && l.head == pr.head_sha || finished.is_some_and(|at| l.at <= at))
}

fn finished_prs(r: &dyn Reader, branch: &str) -> Result<Vec<Pr>> {
    r.prs(&PrQuery {
        states: vec![PrState::Merged, PrState::Closed],
        branch: Some(branch.to_string()),
        ..Default::default()
    })
}

/// A merged or closed PR retires the worktree records of its branch, as it releases the branch's holds.
pub fn retire_pr(tx: &mut dyn Tx, url: &str) -> Result<u32> {
    let Some(pr) = tx.pr(url)? else { return Ok(0) };
    let mut n = 0;
    for (k, v) in tx.meta_prefix(LOCAL)? {
        if serde_json::from_str::<LocalBranch>(&v).is_ok_and(|l| merged_away(&l, &pr)) {
            tx.delete_meta(&k)?;
            n += 1;
        }
    }
    Ok(n)
}

pub(super) fn ignored(cfg: &crate::config::Config, f: &str) -> bool {
    cfg.coord.overlap_ignore.iter().any(|g| glob_match(g, f))
}

pub(super) fn short_repo(repo: &str) -> &str {
    repo.rsplit('/').next().unwrap_or(repo)
}

pub(super) fn holder(r: &dyn Reader, session: Option<&str>, pr: Option<&Pr>) -> Result<Option<String>> {
    if let Some(s) = session {
        return Ok(Some(super::msg::handle(r, &super::msg::Member::main(s))?));
    }
    let Some(pr) = pr else { return Ok(None) };
    if let Some(a) = pr.author_id.as_deref().map(|a| r.actor(a)).transpose()?.flatten() {
        return Ok(a.name.or(a.gh_login).or(Some(a.id)));
    }
    Ok(pr.detail.author_login.clone())
}

/// Every open branch with files: open and draft PRs, and worktree diffs whose session was alive in the last 12 h.
pub fn sides(r: &dyn Reader, ctx: &Ctx) -> Result<BTreeMap<String, Vec<Side>>> {
    sides_where(r, ctx, None)
}

/// The open branches of one repo (its short name), as `sides` reads them; the other repos' cost no git call.
pub fn sides_in(r: &dyn Reader, ctx: &Ctx, repo: &str) -> Result<Vec<Side>> {
    Ok(sides_where(r, ctx, Some(short_repo(repo)))?.into_values().flatten().collect())
}

fn sides_where(r: &dyn Reader, ctx: &Ctx, only: Option<&str>) -> Result<BTreeMap<String, Vec<Side>>> {
    let wanted = |repo: &str| only.is_none_or(|o| short_repo(repo) == o);
    let mut by_repo: BTreeMap<String, BTreeMap<String, Side>> = BTreeMap::new();
    let prs = r.prs(&PrQuery { states: vec![PrState::Open, PrState::Draft], ..Default::default() })?;
    for pr in prs.iter().filter(|p| wanted(&p.repo)) {
        if let Some(side) = pr_side(r, ctx, pr)? {
            by_repo.entry(short_repo(&pr.repo).to_string()).or_default().insert(side.branch.clone(), side);
        }
    }
    let keys = crate::domain::item_key::ItemKeys::load(ctx.cfg, r)?;
    for (_, v) in r.meta_prefix(LOCAL)? {
        let Ok(l) = serde_json::from_str::<LocalBranch>(&v) else { continue };
        if !wanted(&l.repo) || ctx.now.secs_since(l.at) >= CLAIM_TTL.as_secs() as i64 {
            continue;
        }
        if let Some(s) = &l.session_id
            && claim::session_live(r, s, ctx.now)?.is_none()
        {
            continue;
        }
        if finished_prs(r, &l.branch)?.iter().any(|pr| merged_away(&l, pr)) || gone_or_landed(ctx.cfg, &l) {
            continue;
        }
        let files: BTreeSet<String> = l.files.iter().filter(|f| !ignored(ctx.cfg, f)).cloned().collect();
        let repo = by_repo.entry(short_repo(&l.repo).to_string()).or_default();
        match repo.get_mut(&l.branch) {
            Some(side) => {
                side.files.extend(files);
                if l.head.is_some() {
                    side.head = l.head.clone();
                }
                if side.session_id.is_none() {
                    side.session_id = l.session_id.clone();
                    side.holder = holder(r, l.session_id.as_deref(), None)?.or(side.holder.take());
                }
            }
            None => {
                let work_id = keys.from_branch(&l.branch);
                let side = Side {
                    branch: l.branch.clone(),
                    base: l.base.clone(),
                    pr: None,
                    pr_label: None,
                    work_id,
                    holder: holder(r, l.session_id.as_deref(), None)?,
                    session_id: l.session_id.clone(),
                    files,
                    head: l.head.clone(),
                };
                repo.insert(l.branch.clone(), side);
            }
        }
    }
    Ok(by_repo.into_iter().map(|(k, v)| (k, v.into_values().collect())).collect())
}

/// A worktree record whose branch is gone from the clone (deleted, never pushed), or whose every
/// patch is already in its base (merged by content after a rebase, `git cherry`), takes no part. Without the clone
/// nothing can be told, and the record stays.
fn gone_or_landed(cfg: &crate::config::Config, l: &LocalBranch) -> bool {
    let Ok(dir) = cfg.gh.clone_dir(short_repo(&l.repo)) else { return false };
    if !dir.join(".git").exists() {
        return false;
    }
    let git = |args: &[&str]| crate::gh::release::git(&dir, args);
    if git(&["rev-parse", "--verify", "--quiet", &format!("refs/heads/{}", l.branch)]).is_err() {
        return true;
    }
    let Some(base) = l.base.as_deref() else { return false };
    let upstream = ["origin/", ""]
        .iter()
        .map(|p| format!("{p}{base}"))
        .find(|b| git(&["rev-parse", "--verify", "--quiet", b]).is_ok());
    let Some(upstream) = upstream else { return false };
    git(&["cherry", &upstream, &format!("refs/heads/{}", l.branch)])
        .is_ok_and(|out| out.lines().all(|line| line.starts_with('-')))
}

/// An open PR as a side: `None` for a shared branch, a stale or idle PR, or one whose file list GitHub cut short.
pub(super) fn pr_side(r: &dyn Reader, ctx: &Ctx, pr: &Pr) -> Result<Option<Side>> {
    let Some(branch) = pr.branch.clone().filter(|b| !claim::SHARED_BRANCHES.contains(&b.as_str())) else {
        return Ok(None);
    };
    let idle_since = ctx.now.minus(ctx.cfg.coord.overlap_idle()?);
    if pr.awaiting == PrAwaiting::Stale
        || pr.detail.updated_at.or(pr.opened_at).is_some_and(|t| t < idle_since)
        || pr.detail.changed_files.is_some_and(|n| n as usize > pr.detail.files.len())
    {
        return Ok(None);
    }
    let owner = claim::owner(r, ctx.now, ClaimKind::Pr, &pr.url)?;
    let session = owner.map(|o| o.claim.session_id);
    let side = Side {
        branch: branch.clone(),
        base: pr.base.clone(),
        pr: Some(pr.url.clone()),
        pr_label: Some(super::proof::label(ctx.cfg, pr)),
        work_id: pr.work_id.clone(),
        holder: holder(r, session.as_deref(), Some(pr))?,
        session_id: session,
        // A rename's old path is the PR's too: a change to it meets the rename.
        files: pr
            .detail
            .files
            .iter()
            .chain(&pr.detail.previous_files)
            .filter(|f| !ignored(ctx.cfg, f))
            .cloned()
            .collect(),
        head: pr.head_sha.clone(),
    };
    Ok(Some(side))
}

/// Each open PR's head branch and the base it targets.
pub type Bases = BTreeMap<String, String>;

/// How far down a stack of open PRs a landing is followed.
const STACK_DEPTH: usize = 10;

/// A ref as a branch name: `refs/heads/`, `refs/remotes/<remote>/` and `origin/` stripped.
pub fn branch_name(r: &str) -> &str {
    if let Some(b) = r.strip_prefix("refs/heads/") {
        return b;
    }
    if let Some(rest) = r.strip_prefix("refs/remotes/") {
        return rest.split_once('/').map_or(rest, |(_, b)| b);
    }
    r.strip_prefix("origin/").unwrap_or(r)
}

/// Where a change into `base` finally lands: down its stack while each base is another open PR's head. `None` for a
/// stack deeper than `STACK_DEPTH` or a cycle.
fn landing_of<'a>(bases: &'a Bases, base: &'a str) -> Option<&'a str> {
    let mut at = branch_name(base);
    for _ in 0..STACK_DEPTH {
        match bases.get(at) {
            Some(next) => at = branch_name(next),
            None => return Some(at),
        }
    }
    None
}

/// The one rule for whether two changes, into bases `a` and `b`, can collide: only when they land on one branch,
/// each followed down its stack of open PRs. A change whose landing is unknown (no PR) may land on either. Claims,
/// the merge gate and overlaps all ask this.
pub(super) fn land_together(bases: &Bases, a: Option<&str>, b: Option<&str>) -> bool {
    match (a.and_then(|x| landing_of(bases, x)), b.and_then(|y| landing_of(bases, y))) {
        (Some(x), Some(y)) => x == y,
        _ => true,
    }
}

/// The open PRs' bases among `sides`.
fn side_bases(sides: &[Side]) -> Bases {
    sides.iter().filter(|s| s.pr.is_some()).filter_map(|s| Some((s.branch.clone(), s.base.clone()?))).collect()
}

/// The base a side's open PR targets; none for a branch with no PR.
fn pr_base(s: &Side) -> Option<&str> {
    s.pr.as_ref().and(s.base.as_deref())
}

fn stacked(a: &Side, b: &Side) -> bool {
    a.base.as_deref() == Some(b.branch.as_str()) || b.base.as_deref() == Some(a.branch.as_str())
}

/// One person's or one session's own branches: a series they cut, not a collision.
fn same_holder(a: &Side, b: &Side) -> bool {
    match (&a.session_id, &b.session_id) {
        (Some(x), Some(y)) => x == y,
        (None, None) => a.holder.is_some() && a.holder == b.holder,
        _ => false,
    }
}

/// One branch already holds the other's head (a combined branch and a branch it merged in): by design, not a
/// collision. Read from the repo's clone; without it, or without both heads, no.
fn contains(clone: Option<&Path>, a: &Side, b: &Side) -> bool {
    let (Some(ha), Some(hb), Some(dir)) = (a.head.as_deref(), b.head.as_deref(), clone) else { return false };
    let ancestor = |x: &str, y: &str| crate::gh::release::git(dir, &["merge-base", "--is-ancestor", x, y]).is_ok();
    ancestor(hb, ha) || ancestor(ha, hb)
}

/// Whether `dir` is the top of a clone with a working tree, the only place `merges` runs git: in a bare clone or a
/// plain folder, git would read whichever repository encloses it.
pub fn is_working_clone(dir: &Path) -> bool {
    dir.join(".git").exists()
}

/// Whether git merges the two heads cleanly: `merge-tree --write-tree` prints the merged tree and exits 0 on a clean
/// merge, 1 on a conflict. It also exits 1 on a head it can't read, so both heads must be commits in the clone and a
/// conflict must print its tree; anything else (no clone, a head the clone lacks) is unknown.
fn merges(clone: Option<&Path>, a: &Side, b: &Side) -> Option<bool> {
    let (ha, hb) = (a.head.as_deref()?, b.head.as_deref()?);
    let dir = clone.filter(|d| is_working_clone(d))?;
    let git = |args: &[&str]| crate::gh::cmd::git(dir, args, crate::gh::cmd::GIT_DEADLINE).ok();
    for h in [ha, hb] {
        git(&["cat-file", "-e", &format!("{h}^{{commit}}")]).filter(|o| o.status.success())?;
    }
    let out = git(&["merge-tree", "--write-tree", "--name-only", "--no-messages", ha, hb])?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    let tree = stdout.lines().next().is_some_and(|l| l.len() >= 40 && l.chars().all(|c| c.is_ascii_hexdigit()));
    match (out.status.code(), tree) {
        (Some(0), true) => Some(true),
        (Some(1), true) => Some(false),
        _ => None,
    }
}

/// The migration numbers both sides add under different file names (the `[domain.schema]` paths when set, else
/// any numbered file under a folder named for migrations).
fn migration_clash(cfg: &crate::config::Config, a: &Side, b: &Side) -> Vec<u64> {
    let schema: Vec<&String> = cfg.domain.get("schema").map(|d| d.paths.iter().collect()).unwrap_or_default();
    let numbered = |s: &Side| -> Vec<(u64, String)> {
        s.files
            .iter()
            .filter(|f| match schema.is_empty() {
                true => f.to_ascii_lowercase().contains("migration"),
                false => schema.iter().any(|g| glob_match(g, f)),
            })
            .filter_map(|f| super::council::migration_number(f).map(|n| (n, f.clone())))
            .collect()
    };
    let theirs = numbered(b);
    let mut out: Vec<u64> = numbered(a)
        .into_iter()
        .filter(|(n, f)| theirs.iter().any(|(m, g)| m == n && g != f))
        .map(|(n, _)| n)
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// Every pair of open branches of one repo that change a file in common or add one migration number, files
/// sorted, each with what git says landing both would do.
pub fn find(r: &dyn Reader, ctx: &Ctx) -> Result<Vec<Overlap>> {
    let mut out = Vec::new();
    for (repo, sides) in sides(r, ctx)? {
        let clone = ctx.cfg.gh.clone_dir(&repo).ok();
        for mut o in pairs(ctx.cfg, &repo, clone.as_deref(), &sides) {
            o.acked = r.has_dedupe(&ack_key(&o.repo, &o.a.branch, &o.b.branch))?;
            out.push(o);
        }
    }
    Ok(out)
}

/// The detector itself, on any branches of one repo: the pairs that change a file in common or add one migration
/// number, unless stacked, one holder's own series, landing on different branches or one inside the other,
/// each with what git says landing both would do. Who holds a branch decides only `same_holder`, so branches nobody
/// holds (a controlled run's arm, `loom replay conflicts`) are judged as any others.
pub fn pairs(cfg: &crate::config::Config, repo: &str, clone: Option<&Path>, sides: &[Side]) -> Vec<Overlap> {
    let bases = side_bases(sides);
    let mut out = Vec::new();
    for (i, a) in sides.iter().enumerate() {
        for b in &sides[i + 1..] {
            if stacked(a, b) || same_holder(a, b) || !land_together(&bases, pr_base(a), pr_base(b)) {
                continue;
            }
            let files: Vec<String> = a.files.intersection(&b.files).cloned().collect();
            let migrations = migration_clash(cfg, a, b);
            if (files.is_empty() && migrations.is_empty()) || contains(clone, a, b) {
                continue;
            }
            let conflict = match (migrations.is_empty(), merges(clone, a, b)) {
                (false, _) => Conflict::Migration,
                (true, Some(false)) => Conflict::Merge,
                (true, Some(true)) => Conflict::Clean,
                (true, None) => Conflict::Unchecked,
            };
            let (a, b) = (a.clone(), b.clone());
            out.push(Overlap { repo: repo.into(), a, b, files, conflict, migrations, acked: false });
        }
    }
    out
}

/// Overlaps touching `session`'s branches.
pub fn for_session(r: &dyn Reader, ctx: &Ctx, session: &str) -> Result<Vec<Overlap>> {
    Ok(find(r, ctx)?
        .into_iter()
        .filter(|o| o.a.session_id.as_deref() == Some(session) || o.b.session_id.as_deref() == Some(session))
        .collect())
}

fn named(files: &[String]) -> String {
    let shown = files.iter().take(NAMED).cloned().collect::<Vec<_>>().join(", ");
    match files.len().saturating_sub(NAMED) {
        0 => shown,
        n => format!("{shown} (+{n} more)"),
    }
}

/// The warning `mine` reads about `other`.
pub fn text(o: &Overlap, mine: &Side, other: &Side) -> String {
    let who = other.holder.as_deref().map(|h| format!("{h}'s ")).unwrap_or_default();
    let ask = match (&other.session_id, &other.holder) {
        (Some(_), Some(h)) => format!("`loom room say --to {h} \"...\"`"),
        _ => "the PR".to_string(),
    };
    let what = match o.conflict {
        Conflict::Migration => {
            let n: Vec<String> = o.migrations.iter().map(u64::to_string).collect();
            format!("both add migration {} under different names", n.join(", "))
        }
        _ => format!("conflict in {} (git can't merge them cleanly)", named(&o.files)),
    };
    format!(
        "loom: overlap in {}: your branch {} and {who}{} {what}. Agree who lands first and rebase the other ({ask}); \
         then settle it: `loom coord ack {} {} {} --why \"...\"`.",
        o.repo,
        mine.label(),
        other.label(),
        o.repo,
        mine.branch,
        other.branch,
    )
}

/// One notice per pair of branches: a file more in common later is on the board, not a new message.
/// The dedupe key of an acknowledgement of the overlap between two branches, in either order.
/// The one key an ack is stored and found under (K8): the repo's short name, as overlaps name repos, whichever form
/// (`owner/name`, a configured name) the caller holds. So an ack of two branches settles them in every repo of that
/// name, two owners' included: overlaps can't tell those apart either, and keying by owner would orphan the acks
/// already stored.
pub(super) fn ack_key(repo: &str, a: &str, b: &str) -> String {
    let (x, y) = if a <= b { (a, b) } else { (b, a) };
    format!("overlap-ack:{}:{x}|{y}", short_repo(repo))
}

/// Settles an overlap between two branches (who lands first is agreed, or it is no real clash): recorded with
/// why, shown as acknowledged on the board, and never noticed again. Either session or the owner may say it.
pub fn ack(tx: &mut dyn Tx, ctx: &Ctx, repo: &str, a: &str, b: &str, why: &str) -> Result<bool> {
    use crate::error::Error;
    if why.trim().is_empty() {
        return Err(Error::usage("say why it is settled: --why \"who lands first\""));
    }
    // An overlap that exists now, or a change a claim or the merge gate refused between the two (`file_claim`),
    // settled by the owner or one of its two sessions.
    let pair = |x: &str, y: &str| (x == a && y == b) || (x == b && y == a);
    let found = find(&*tx, ctx)?;
    let existing = found.iter().find(|o| short_repo(&o.repo) == short_repo(repo) && pair(&o.a.branch, &o.b.branch));
    let sessions = match existing {
        Some(o) => [o.a.session_id.clone(), o.b.session_id.clone()],
        None => match refused_between(&*tx, repo, &pair)? {
            Some(sessions) => sessions,
            None => return Err(Error::refused(format!("{a} and {b} in {repo} don't overlap now: nothing to settle"))),
        },
    };
    let party = sessions.iter().any(|s| s.is_some() && *s == ctx.session_id);
    if !ctx.is_human() && !party {
        return Err(Error::refused(format!(
            "only the owner or the sessions holding {a} and {b} settle their overlap; tell them in the room"
        )));
    }
    // Keyed by the repo's short name, as `find` and `file_claim` read it back, whatever spelling was typed.
    let repo = short_repo(repo);
    let ev = ctx
        .event(ty::OVERLAP_ACKED)
        .subject(repo.to_string())
        .data(json!({"a": a, "b": b, "why": why.trim()}))
        .dedupe(ack_key(repo, a, b));
    Ok(emit(tx, ctx, ev)?.is_some())
}

/// The two sessions of the newest change a claim or the merge gate refused between the branches `pair` matches in
/// `repo`.
fn refused_between(
    r: &dyn Reader,
    repo: &str,
    pair: &dyn Fn(&str, &str) -> bool,
) -> Result<Option<[Option<String>; 2]>> {
    let q = EventQuery { kinds: vec![ty::CLAIM_REFUSED.into()], newest_first: true, ..Default::default() };
    for e in r.events(&q)? {
        let at = |k: &str| e.data.pointer(k).and_then(Value::as_str);
        let (Some(mine), Some(theirs)) = (at("/branch"), at("/theirs/branch")) else { continue };
        if at("/repo").is_some_and(|x| short_repo(x) == short_repo(repo)) && pair(mine, theirs) {
            return Ok(Some([e.session_id.clone(), at("/theirs/session").map(str::to_string)]));
        }
    }
    Ok(None)
}

fn key(o: &Overlap) -> String {
    let (x, y) = if o.a.branch <= o.b.branch { (&o.a, &o.b) } else { (&o.b, &o.a) };
    format!("overlap:{}:{}|{}", o.repo, x.branch, y.branch)
}

/// `ctx` as loom itself, the service: what it records and sends in its own name, whichever session's hook ran it.
pub(crate) fn as_loom<'a>(tx: &mut dyn Tx, ctx: &Ctx<'a>) -> Result<Ctx<'a>> {
    if tx.actor(ACTOR)?.is_none() {
        tx.upsert_actor(&service())?;
    }
    Ok(Ctx { actor: service(), session_id: None, run_id: None, grant: None, on_behalf_of: None, ..ctx.clone() })
}

pub(crate) fn service() -> Actor {
    Actor {
        id: ACTOR.to_string(),
        kind: ActorKind::Service,
        name: Some("loom".to_string()),
        gh_login: None,
        linear_id: None,
        is_self: false,
    }
}

/// Records each overlap that really conflicts (a merge git can't do cleanly, or a migration number taken twice) and
/// wasn't told before (`overlap.found`), and tells each session side in the room. A clean or unchecked overlap is on
/// the board only. Returns the new ones.
pub fn warn(tx: &mut dyn Tx, ctx: &Ctx) -> Result<Vec<Overlap>> {
    let found = find(&*tx, ctx)?;
    let mut fresh = Vec::new();
    let worth =
        |o: &Overlap| o.conflict.real() && !o.acked && (o.a.session_id.is_some() || o.b.session_id.is_some());
    for o in found.into_iter().filter(worth) {
        let k = key(&o);
        if tx.has_dedupe(&k)? {
            continue;
        }
        let loom = as_loom(tx, ctx)?;
        let data = json!({
            "a": {"branch": o.a.branch, "pr": o.a.pr, "work": o.a.work_id, "session": o.a.session_id},
            "b": {"branch": o.b.branch, "pr": o.b.pr, "work": o.b.work_id, "session": o.b.session_id},
            "files": o.files,
        });
        let ev = loom.event(ty::OVERLAP_FOUND).subject(o.repo.clone()).data(data).dedupe(k);
        if emit(tx, &loom, ev)?.is_none() {
            continue;
        }
        let mut told = BTreeSet::new();
        for (mine, other) in [(&o.a, &o.b), (&o.b, &o.a)] {
            let Some(s) = mine.session_id.clone() else { continue };
            if !told.insert(s.clone()) {
                continue;
            }
            let post = super::msg::Post {
                to: Some(s),
                text: text(&o, mine, other),
                work: mine.work_id.clone().filter(|w| tx.work(w).ok().flatten().is_some()),
                ..Default::default()
            };
            super::msg::post(tx, &loom, &post)?;
        }
        fresh.push(o);
    }
    Ok(fresh)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn side(branch: &str, base: &str, holder: &str) -> Side {
        Side {
            branch: branch.into(),
            base: Some(base.into()),
            pr: None,
            pr_label: None,
            work_id: None,
            session_id: Some(holder.into()),
            holder: Some(holder.into()),
            files: BTreeSet::new(),
            head: None,
        }
    }

    #[test]
    fn a_landing_follows_the_stack_and_gives_up_on_a_cycle() {
        let pairs = [("item-2-b", "item-0"), ("item-0", "origin/main"), ("a", "b"), ("b", "a")];
        let bases: Bases = pairs.iter().map(|(x, y)| (x.to_string(), y.to_string())).collect();
        assert_eq!(landing_of(&bases, "item-2-b"), Some("main"));
        assert_eq!(landing_of(&bases, "refs/heads/release"), Some("release"));
        assert_eq!(landing_of(&bases, "a"), None, "a cycle lands nowhere known");
        assert!(land_together(&bases, Some("item-0"), Some("refs/remotes/origin/main")));
        assert!(!land_together(&bases, Some("item-2-b"), Some("release")));
        assert!(land_together(&bases, Some("a"), Some("release")), "unknown may land anywhere");
        let deep: Bases = (0..=STACK_DEPTH).map(|n| (format!("s{n}"), format!("s{}", n + 1))).collect();
        assert_eq!(landing_of(&deep, "s0"), None, "deeper than the cap");
    }

    #[test]
    fn a_stack_is_not_an_overlap_and_the_text_names_both() {
        assert!(stacked(&side("item-2-b", "item-1-a", "Kaze"), &side("item-1-a", "release", "Kaze")));
        assert!(!stacked(&side("item-2-b", "release", "Kaze"), &side("item-1-a", "release", "Hikari")));
        let teammate = |b: &str, who: &str| Side { session_id: None, ..side(b, "release", who) };
        assert!(same_holder(&teammate("feat/mail-1", "Cy"), &teammate("feat/mail-2", "Cy")), "her own series");
        assert!(!same_holder(&teammate("feat/mail-1", "Cy"), &teammate("feat/rdds", "Ana")));
        assert!(same_holder(&side("item-1-a", "release", "Kaze"), &side("item-2-b", "release", "Kaze")));
        assert!(
            !same_holder(&teammate("feat/x", "Kaze"), &side("item-2-b", "release", "Kaze")),
            "a session and a person"
        );
        let files: Vec<String> = ["a.tsx", "b.ts", "c.ts", "d.ts"].iter().map(|s| s.to_string()).collect();
        let (a, b) = (side("item-168-tabs", "release", "Kaze"), side("item-159-tabs", "release", "Hikari"));
        let o = Overlap {
            acked: false,
            repo: "acme-app".into(),
            a: a.clone(),
            b: b.clone(),
            files,
            conflict: Conflict::Merge,
            migrations: vec![],
        };
        let t = text(&o, &a, &b);
        assert!(
            t.contains("your branch item-168-tabs and Hikari's item-159-tabs conflict in a.tsx, b.ts, c.ts (+1 more)"),
            "{t}"
        );
        assert!(t.contains("loom room say --to Hikari"), "{t}");
        assert_eq!(key(&o), key(&Overlap { a: b, b: a, ..o.clone() }), "one key per pair whatever the order");
    }
}
