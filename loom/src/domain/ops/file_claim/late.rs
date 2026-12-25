//! What no agent's command was judged on (plan r7 §3, §4): the store sweep reads every worktree of every repo loom
//! watches, lists commits no open call covered and branch tips that moved with no entry, and judges them late (after
//! `IN_FLIGHT`, so a running command's own check goes first); it ends commit reservations whose commit no ref holds
//! (P6) and judges PRs merged with no gate pass (R11). The merge gate's claims part (`gate`) judges a PR's net change
//! for the head it pins.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde_json::json;

use super::git::{self, Budget, NoAnswer};
use super::held::Holder;
use super::made::{self, Checker, How, Unjudged};
use super::reflog::{self, Entry, Files};
use super::{By, IN_FLIGHT, Ledger, Proposal, Skip, Who, repo_of_slug, subject};
use crate::domain::event::ty;
use crate::domain::model::{ClaimKind, ClaimsVerdict, Pr, PrState};
use crate::domain::ops::{Ctx, emit, msg, overlap};
use crate::error::Result;
use crate::store::{EventQuery, PrQuery, Reader, Tx};

/// When the store was last swept (loom's clock).
pub const SWEEP: &str = "claims.sweep";
const SWEEP_EVERY: i64 = 60;
/// Merged PRs judged afterwards: those merged within this many days.
const MERGED_WITHIN: i64 = 7 * 24 * 3600;
/// How much of each worktree's HEAD log explains a moved branch tip.
const LOG_TAIL: u64 = 64 * 1024;
/// Branch-log messages that move a tip without making a commit; their new values still go through the newness test.
const TIP_MOVES: &[&str] = &["fetch", "pull", "Branch: renamed", "branch: Created from", "branch: Reset to", "push"];

/// The sweep, at most once per `SWEEP_EVERY` seconds per store (`force` runs it now).
pub fn sweep(l: &mut impl Ledger, b: &Budget, force: bool) -> Result<()> {
    // Read first, so a call when the sweep isn't due writes nothing (K10); the write then claims it, once.
    let due = |r: &dyn crate::store::Reader, now: crate::clock::Ts| -> Result<bool> {
        let last = r.meta(SWEEP)?.and_then(|v| v.parse::<crate::clock::Ts>().ok());
        Ok(force || !last.is_some_and(|t| now.secs_since(t) < SWEEP_EVERY && now >= t))
    };
    if !l.read(|r, ctx| due(r, ctx.now))? {
        return Ok(());
    }
    let claimed = l.write(|tx, ctx| {
        if !due(&*tx, ctx.now)? {
            return Ok(false);
        }
        tx.set_meta(SWEEP, &ctx.now.to_string())?;
        Ok(true)
    })?;
    if !claimed {
        return Ok(());
    }
    drop_orphans(l)?;
    for common in commons(l)? {
        if b.left().is_none() {
            break;
        }
        let gitdirs = gitdirs_of(&common);
        let mut main = None;
        let mut after = made::After::default();
        for g in &gitdirs {
            let Some(files) = made::gitdir_files(g) else { continue };
            after.extend(made::check(l, &files, &How::Look, &Checker::default(), b)?.after);
            main.get_or_insert(files);
        }
        if !after.is_empty() {
            l.write(|tx, _| after.apply(tx).map(drop))?;
        }
        let Some(files) = main else { continue };
        moved_tips(l, &files, &gitdirs, b)?;
        judge_late(l, &files, b)?;
        made::drop_unheld(l, &files, b)?;
        post_merge(l, &files, b)?;
    }
    Ok(())
}

/// The cursors and watches of git dirs that are gone (a removed worktree, K1): nothing is left there to judge.
fn drop_orphans(l: &mut impl Ledger) -> Result<()> {
    let keys = l.read(|r, _| {
        let mut out = Vec::new();
        for (key, _) in r.meta_prefix(made::CURSOR)? {
            if !Path::new(&key[made::CURSOR.len()..]).exists() {
                out.push(key);
            }
        }
        for (key, _) in r.meta_prefix(made::WATCH)? {
            let body = &key[made::WATCH.len()..];
            let gone =
                body.rsplit_once('|').is_some_and(|(place, _)| !place.starts_with('@') && !Path::new(place).exists());
            if gone {
                out.push(key);
            }
        }
        Ok(out)
    })?;
    if keys.is_empty() {
        return Ok(());
    }
    l.write(|tx, _| {
        for k in &keys {
            tx.delete_meta(k)?;
        }
        Ok(())
    })
}

/// The repos (by common git dir) loom has a cursor in.
fn commons(l: &mut impl Ledger) -> Result<Vec<PathBuf>> {
    let keys = l.read(|r, _| Ok(r.meta_prefix(made::CURSOR)?))?;
    let mut out: BTreeSet<PathBuf> = BTreeSet::new();
    for (key, _) in keys {
        let gitdir = PathBuf::from(&key[made::CURSOR.len()..]);
        if let Some(f) = made::gitdir_files(&gitdir) {
            out.insert(f.common);
        }
    }
    Ok(out.into_iter().collect())
}

/// Every worktree's git dir of a repo: its own and each linked one.
fn gitdirs_of(common: &Path) -> Vec<PathBuf> {
    let mut out = vec![common.to_path_buf()];
    if let Ok(list) = std::fs::read_dir(common.join("worktrees")) {
        let mut linked: Vec<PathBuf> = list.flatten().map(|e| e.path()).collect();
        linked.sort();
        out.extend(linked);
    }
    out
}

/// Local branch tips that moved since the repo's last snapshot: explained by an entry in some worktree's HEAD log,
/// else by their own log (a fetch, a rename, a reset: moves whose new commits still go through the newness test);
/// a branch with no log, or an entry loom can't read, is a gap (R12).
fn moved_tips(l: &mut impl Ledger, files: &Files, gitdirs: &[PathBuf], b: &Budget) -> Result<()> {
    let common = files.common.display().to_string();
    let Ok(refs) = git::refs(&files.top, b) else { return Ok(()) };
    let (known, now) = l.read(|r, ctx| Ok((made::latest_tips(r, &common)?, ctx.now.to_string())))?;
    let Some(known) = known else {
        return l.write(|tx, _| made::write_tips(tx, &common, &refs).map(drop));
    };
    if known == refs {
        return Ok(());
    }
    let mut seen_new: BTreeSet<String> = BTreeSet::new();
    for g in gitdirs {
        seen_new.extend(reflog::recent(&g.join("logs").join("HEAD"), LOG_TAIL).into_iter().map(|e| e.new));
    }
    let k: BTreeSet<String> = known.values().cloned().collect();
    let mut gaps: Vec<Unjudged> = Vec::new();
    let mut moves: Vec<(String, String)> = Vec::new();
    for (name, sha) in &refs {
        let Some(branch) = name.strip_prefix("refs/heads/") else { continue };
        let old = known.get(name);
        if old == Some(sha) || seen_new.contains(sha) || k.contains(sha) {
            continue;
        }
        let entries = std::fs::read(files.common.join("logs").join(name))
            .map(|bytes| reflog::entries(&bytes, 0, &[]))
            .unwrap_or_default();
        let since: Vec<&Entry> = match old.and_then(|o| entries.iter().rposition(|e| e.new == *o)) {
            Some(i) => entries[i + 1..].iter().collect(),
            None => entries.iter().collect(),
        };
        let readable = !since.is_empty()
            && since.iter().all(|e| {
                let msg = e.msg.as_str();
                TIP_MOVES.iter().any(|m| msg.starts_with(m)) || msg.contains(": Fast-forward")
            });
        match readable {
            true => moves.push((branch.to_string(), sha.clone())),
            false => gaps.push(Unjudged {
                kind: "gap".into(),
                gitdir: files.common.display().to_string(),
                dir: files.top.display().to_string(),
                branch: Some(branch.to_string()),
                from: old.cloned(),
                to: sha.clone(),
                holder: None,
                seen: now.clone(),
            }),
        }
    }
    let mut unknown: Vec<Unjudged> = Vec::new();
    if !moves.is_empty() {
        let news: Vec<String> = moves.iter().map(|(_, s)| s.clone()).collect();
        let known_list: Vec<String> = k.iter().cloned().collect();
        let Ok(list) = git::new_commits(&files.top, &news, &known_list, b) else { return Ok(()) };
        let x = made::fetched(files, &refs);
        let commits: BTreeMap<String, Vec<String>> = list.into_iter().map(|c| (c.sha, c.parents)).collect();
        let mut explained: BTreeSet<String> = BTreeSet::new();
        let mut stack: Vec<String> = x.into_iter().filter(|s| commits.contains_key(s)).collect();
        while let Some(c) = stack.pop() {
            if explained.insert(c.clone()) {
                stack.extend(commits[&c].iter().filter(|p| commits.contains_key(*p)).cloned());
            }
        }
        for (branch, sha) in &moves {
            if commits.contains_key(sha) && !explained.contains(sha) {
                unknown.push(Unjudged {
                    kind: "unknown".into(),
                    gitdir: files.common.display().to_string(),
                    dir: files.top.display().to_string(),
                    branch: Some(branch.clone()),
                    from: known.get(&format!("refs/heads/{branch}")).cloned(),
                    to: sha.clone(),
                    holder: None,
                    seen: now.clone(),
                });
            }
        }
    }
    l.write(|tx, _| {
        let add: Vec<Unjudged> = gaps.iter().chain(&unknown).cloned().collect();
        if !add.is_empty() {
            made::add_unjudged(tx, &common, &add)?;
        }
        made::write_tips(tx, &common, &refs).map(drop)
    })
}

/// The repo a common git dir is a clone of, as claims name it (`made::repo_of_files`).
fn repo_of(l: &mut impl Ledger, files: &Files, b: &Budget) -> Result<Option<String>> {
    made::repo_of_files(l, files, b)
}

/// Judges the repo's late entries first seen at least `IN_FLIGHT` ago: a conflict is reported to the rival and in
/// `claim.late`; a busy entry's live holder takes its clean paths; every judged entry leaves the list. An entry git
/// can't answer for within the budget is tried once more as busy, then left to the merge gate (`claim.unjudged`), so
/// no sweep runs the same failing git again (K7).
fn judge_late(l: &mut impl Ledger, files: &Files, b: &Budget) -> Result<()> {
    let common = files.common.display().to_string();
    let key = made::unjudged_key(&common);
    let (list, now) = l.read(|r, ctx| {
        let list: Vec<Unjudged> = r.meta(&key)?.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default();
        Ok((list, ctx.now))
    })?;
    let due: Vec<Unjudged> =
        list.into_iter().filter(|u| made::older_than(&u.seen, now, IN_FLIGHT.as_secs() as i64)).collect();
    if due.is_empty() {
        return Ok(());
    }
    let Some(repo) = repo_of(l, files, b)? else { return Ok(()) };
    let mut judged: Vec<Unjudged> = Vec::new();
    let mut retry: Vec<Unjudged> = Vec::new();
    let mut gave_up: Vec<Unjudged> = Vec::new();
    let mut reports: Vec<Report> = Vec::new();
    let mut takes: Vec<(Proposal, String, Unjudged)> = Vec::new();
    // Out of time on this entry's own git: once more as busy, then the gate's.
    let mut out_of_time = |u: Unjudged, judged: &mut Vec<Unjudged>| {
        match u.kind == "busy" {
            true => gave_up.push(u.clone()),
            false => retry.push(Unjudged { kind: "busy".into(), ..u.clone() }),
        }
        judged.push(u);
    };
    for u in due {
        if b.left().is_none() {
            break;
        }
        let at = Path::new(&u.dir);
        let local = Files::of(at).unwrap_or_else(|| files.clone());
        let p = match made::proposal(&local, &repo, u.branch.clone(), u.from.as_deref(), &u.to, b) {
            Ok(Some(p)) => p,
            Ok(None) | Err(NoAnswer::Unreadable) => {
                judged.push(u);
                continue;
            }
            Err(NoAnswer::OutOfTime) => {
                out_of_time(u, &mut judged);
                continue;
            }
            Err(NoAnswer::OldGit) => break,
        };
        let holder = match (&u.kind[..], &u.holder) {
            ("busy", Some(s)) => {
                let h = Holder { session: s.clone(), run: None };
                let live = l.read(|r, ctx| h.live(r, ctx.now))?;
                live.then_some(h)
            }
            _ => None,
        };
        let v = super::judge_made(l, &p, holder.as_ref(), Skip::default(), b)?;
        if v.unjudged.iter().any(|(_, why)| *why == NoAnswer::OutOfTime) {
            out_of_time(u, &mut judged);
            continue;
        }
        for (path, who, rival) in &v.conflicts {
            let blob =
                p.tree.changes.iter().find(|c| c.path == *path).and_then(|c| c.blob.as_ref()).map(|x| x.id.clone());
            reports.push(Report {
                repo: repo.clone(),
                path: path.clone(),
                blob,
                rival: rival.clone(),
                who: who.clone(),
                commit: u.to.clone(),
                branch: u.branch.clone(),
                kind: u.kind.clone(),
                pr: None,
                pr_label: None,
                author: None,
            });
        }
        if let Some(h) = holder {
            let bad: BTreeSet<&str> = v.conflicts.iter().map(|(p, _, _)| p.as_str()).collect();
            let mut clean = p.clone();
            clean.tree.changes.retain(|c| !bad.contains(c.path.as_str()));
            takes.push((clean, h.session, u.clone()));
        }
        judged.push(u);
    }
    l.write(|tx, ctx| {
        report_all(tx, ctx, &reports)?;
        for (p, holder, u) in &takes {
            let made = made::Made { holder, branch: u.branch.as_deref(), tip: &u.to, how: "late" };
            for c in &p.tree.changes {
                made::take(tx, ctx, p, &made, c, &u.gitdir, None)?;
            }
        }
        for u in &gave_up {
            let data = json!({"why": "busy", "gitdir": u.gitdir, "dir": u.dir, "branch": u.branch, "from": u.from,
                "to": u.to, "fix": "nothing now: the merge gate judges these commits before their PR merges"});
            let ev = ctx.event(ty::CLAIM_UNJUDGED).session(u.holder.as_deref()).run(None);
            let ev = ev.subject(format!("gitdir:{}", u.gitdir)).data(data);
            emit(tx, ctx, ev.dedupe(format!("claim-unjudged:late:{}:{}", u.gitdir, u.to)))?;
        }
        let mut list: Vec<Unjudged> = tx.meta(&key)?.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default();
        list.retain(|x| !judged.iter().any(|j| j.to == x.to && j.kind == x.kind && j.gitdir == x.gitdir));
        tx.set_meta(&key, &serde_json::to_string(&list)?)?;
        if !retry.is_empty() {
            made::add_unjudged(tx, &common, &retry)?;
        }
        Ok(())
    })
}

/// One late conflict: the commit, the path and the rival.
struct Report {
    repo: String,
    path: String,
    blob: Option<String>,
    rival: String,
    who: Who,
    commit: String,
    branch: Option<String>,
    kind: String,
    /// A merged PR's URL, and how people name it and who opened it.
    pr: Option<String>,
    pr_label: Option<String>,
    author: Option<String>,
}

/// Who a late notice goes to and about what: the rival's handle, the merged PR's URL (or the commit), and the rival's
/// branch.
type Told = (String, String, Option<String>);

/// `claim.late` per conflict, once per (path, version, rival) whatever reported it first (a conflict in the command's
/// own check shares the key), recorded and sent by loom itself, never by the session whose hook ran the sweep. Each
/// rival hears once per merged PR or commit and branch of theirs, every file it conflicts on in one message.
fn report_all(tx: &mut dyn Tx, ctx: &Ctx, reports: &[Report]) -> Result<()> {
    if reports.is_empty() {
        return Ok(());
    }
    let loom = crate::domain::ops::overlap::as_loom(tx, ctx)?;
    // Per rival handle, merged PR (or commit) and rival branch: the first report and every file it names.
    let mut tell: BTreeMap<Told, (&Report, Vec<&str>)> = BTreeMap::new();
    for r in reports {
        let key = format!("claim-report:{}:{}:{}:{}", r.repo, r.path, r.blob.as_deref().unwrap_or("-"), r.rival);
        if tx.has_dedupe(&key)? {
            continue;
        }
        let data = json!({"repo": r.repo, "path": r.path, "commit": r.commit, "branch": r.branch, "kind": r.kind,
            "theirs": made::who_value(&r.who), "pr": r.pr});
        let ev = loom.event(ty::CLAIM_LATE).subject(subject(&r.repo, &r.path)).data(data).dedupe(key);
        emit(tx, &loom, ev)?;
        if let Some(handle) = r.who.holder.clone().filter(|_| r.who.session.is_some()) {
            let what = r.pr.clone().unwrap_or_else(|| r.commit.clone());
            let (_, paths) = tell.entry((handle, what, r.who.branch.clone())).or_insert((r, Vec::new()));
            if !paths.contains(&r.path.as_str()) {
                paths.push(&r.path);
            }
        }
    }
    for ((handle, _, theirs), (r, paths)) in tell {
        let text = late_text(r, &paths, theirs.as_deref());
        if let Err(e) = msg::notice(tx, &loom, &handle, text, None, msg::Needs::Action) {
            crate::errln!("loom: late claim report to {handle}: {}", e.message);
        }
    }
    Ok(())
}

/// What a rival reads: which merge or commit, every file of theirs it conflicts on, and their branch.
fn late_text(r: &Report, paths: &[&str], theirs: Option<&str>) -> String {
    let what = match (&r.pr, &r.pr_label) {
        (Some(url), label) => {
            let mut pr = label.clone().unwrap_or_else(|| url.clone());
            if let Some(b) = &r.branch {
                pr.push_str(&format!(" ({b})"));
            }
            if let Some(a) = &r.author {
                pr.push_str(&format!(", opened by {a},"));
            }
            format!("{pr} merged with no gate pass and")
        }
        (None, _) => format!(
            "commit {} on {} (made outside any agent's command)",
            &r.commit[..r.commit.len().min(10)],
            r.branch.as_deref().unwrap_or("a detached HEAD")
        ),
    };
    let mine = theirs.map(|b| format!(" on {b}")).unwrap_or_default();
    format!(
        "loom: {what} changes {} in {}, which git can't merge with your reserved change{mine}. Check it before you \
         land yours.",
        paths.join(", "),
        r.repo
    )
}

/// PRs of this repo merged since claims began in this store (its first reservation, in any repo) with no gate pass
/// for their head, judged afterwards (R11): the head's change since the merge's first parent, against the live
/// rivals, each rival told once per PR (`report_all`); each recorded once (`claim.gate`, after_merge).
fn post_merge(l: &mut impl Ledger, files: &Files, b: &Budget) -> Result<()> {
    let Some(repo) = repo_of(l, files, b)? else { return Ok(()) };
    let prs: Vec<(Pr, String, Option<String>)> = l.read(|r, ctx| {
        // A merge from before claims began had no claims gate to pass, so it is not judged afterwards (the first
        // install reported every recent merge as unjudged). Claims begin at the store's first reservation, in any
        // repo: one store-wide start, which can only move earlier, so no merge after it goes unjudged.
        let first = EventQuery { kinds: vec![ty::CLAIM_TAKE.into()], limit: Some(1), ..Default::default() };
        let Some(since) = r.events(&first)?.first().map(|e| e.ts) else { return Ok(Vec::new()) };
        let q = PrQuery { states: vec![PrState::Merged], ..Default::default() };
        let mut out = Vec::new();
        for pr in r.prs(&q)? {
            let recent = pr.merged_at.is_some_and(|t| ctx.now.secs_since(t) <= MERGED_WITHIN && t >= since);
            let (Some(head), Some(_)) = (&pr.head_sha, &pr.merge_sha) else { continue };
            if recent && repo_of_slug(ctx, &pr.repo) == repo && !r.has_dedupe(&gate_key(&pr.url, head))? {
                let label = crate::domain::ops::proof::label(ctx.cfg, &pr);
                let author = crate::domain::ops::overlap::holder(r, None, Some(&pr))?;
                out.push((pr, label, author));
            }
        }
        Ok(out)
    })?;
    for (pr, label, author) in prs {
        if b.left().is_none() {
            break;
        }
        let (Some(head), Some(merge)) = (pr.head_sha.clone(), pr.merge_sha.clone()) else { continue };
        let owner = l.read(|r, ctx| pr_owner(r, ctx, &pr.url))?;
        let skip = Skip {
            branch: pr.branch.as_deref(),
            pr: Some(&pr.url),
            owner: owner.as_deref(),
            base: pr.base.as_deref(),
            onto: None,
        };
        let named =
            Proposal { repo: repo.clone(), tree: named_tree(files, &pr, &head), by: By::Commit, tool_use: None };
        if !super::has_rivals(l, &named, None, skip)? {
            l.write(|tx, ctx| record_gate(tx, ctx, &pr.url, &head, true, None))?;
            continue;
        }
        let present =
            git::has_commit(&files.top, &head, b) == Ok(true) && git::has_commit(&files.top, &merge, b) == Ok(true);
        let base = match present {
            true => git::parents(&files.top, std::slice::from_ref(&merge), b)
                .ok()
                .and_then(|p| p.get(&merge)?.first().cloned()),
            false => None,
        };
        let Some(base) = base else {
            l.write(|tx, ctx| record_gate(tx, ctx, &pr.url, &head, true, Some("not in this clone")))?;
            continue;
        };
        let p = match made::proposal(files, &repo, pr.branch.clone(), Some(&base), &head, b) {
            Ok(Some(p)) => p,
            Ok(None) | Err(NoAnswer::Unreadable) => continue,
            Err(_) => break,
        };
        let v = super::judge_made(l, &p, None, skip, b)?;
        if v.unjudged.iter().any(|(_, why)| *why == NoAnswer::OutOfTime) {
            break;
        }
        let reports: Vec<Report> = v
            .conflicts
            .iter()
            .map(|(path, who, rival)| Report {
                repo: repo.clone(),
                path: path.clone(),
                blob: p
                    .tree
                    .changes
                    .iter()
                    .find(|c| c.path == *path)
                    .and_then(|c| c.blob.as_ref())
                    .map(|x| x.id.clone()),
                rival: rival.clone(),
                who: who.clone(),
                commit: head.clone(),
                branch: pr.branch.clone(),
                kind: "merged".into(),
                pr: Some(pr.url.clone()),
                pr_label: Some(label.clone()),
                author: author.clone(),
            })
            .collect();
        l.write(|tx, ctx| {
            report_all(tx, ctx, &reports)?;
            record_gate(tx, ctx, &pr.url, &head, true, None)
        })?;
    }
    Ok(())
}

fn gate_key(url: &str, head: &str) -> String {
    format!("claim-gate:{url}@{head}")
}

fn record_gate(tx: &mut dyn Tx, ctx: &Ctx, url: &str, head: &str, after: bool, unjudged: Option<&str>) -> Result<()> {
    let data = json!({"pr": url, "head": head, "after_merge": after, "unjudged": unjudged});
    let ev = ctx.event(ty::CLAIM_GATE).run(None).subject(url.to_string()).data(data).dedupe(gate_key(url, head));
    emit(tx, ctx, ev).map(drop)
}

/// A conflict the gate refused.
struct Refused<'a> {
    p: &'a Proposal,
    url: &'a str,
    path: &'a str,
    theirs: &'a Who,
    /// The session holding the PR, which the refusal is recorded for when known.
    owner: Option<&'a str>,
    /// Its dedupe key: once per PR head and rival.
    once: &'a str,
}

/// Records a refusal of the gate so `loom coord ack` settles the pair it names, by the PR's owner or the rival's.
fn record_refusal(tx: &mut dyn Tx, ctx: &Ctx, f: &Refused) -> Result<()> {
    let p = f.p;
    let data = json!({"repo": p.repo, "branch": p.tree.branch, "path": f.path, "by": "gate", "reason": "conflict",
        "theirs": made::who_value(f.theirs), "pr": f.url});
    let session = f.owner.or(ctx.session_id.as_deref());
    let ev = ctx.event(ty::CLAIM_REFUSED).session(session).run(None).subject(subject(&p.repo, f.path)).data(data);
    emit(tx, ctx, ev.dedupe(f.once.to_string())).map(drop)
}

/// A proposal naming only a PR's synced files: enough to find its rivals without git.
fn named_tree(files: &Files, pr: &Pr, head: &str) -> git::Tree {
    let paths = pr.detail.files.iter().chain(&pr.detail.previous_files);
    git::Tree {
        dir: files.top.clone(),
        objects: files.common.join("objects"),
        branch: pr.branch.clone(),
        head: head.to_string(),
        tree: String::new(),
        changes: paths.map(|p| git::Change { path: p.clone(), was: None, blob: None }).collect(),
        staged: None,
    }
}

/// The session that owns PR `url` (its claim), whose other branches are never the PR's rivals.
fn pr_owner(r: &dyn Reader, ctx: &Ctx, url: &str) -> Result<Option<String>> {
    let owner = crate::domain::ops::claim::owner(r, ctx.now, ClaimKind::Pr, url)?;
    Ok(owner.map(|o| o.claim.session_id))
}

/// The claims part of `loom gate check --before merge` (§4): the PR's net change at the pinned head against every
/// other live reservation and open PR on its files, but those on its own head branch and the PR itself. No rival:
/// pass, with no git. A pass is recorded (`claim.gate`); a refusal says what clears it.
pub fn gate(
    l: &mut impl Ledger,
    url: &str,
    head: Option<&str>,
    base: Option<&str>,
    cwd: &Path,
    b: &Budget,
) -> Result<Option<ClaimsVerdict>> {
    let Some(pr) = l.read(|r, _| r.pr(url))? else { return Ok(None) };
    let Some(head) = head.map(str::to_string).or_else(|| pr.head_sha.clone()) else { return Ok(None) };
    let given = base.map(overlap::branch_name);
    // Where the PR lands, for passing over rivals that land elsewhere: unknown judges every rival.
    let lands = given.or(pr.base.as_deref());
    let base = given.map(str::to_string).or_else(|| pr.base.clone()).unwrap_or_else(|| "main".into());
    let repo = l.read(|_, ctx| Ok(repo_of_slug(ctx, &pr.repo)))?;
    let owner = l.read(|r, ctx| pr_owner(r, ctx, url))?;
    let skip = Skip { branch: pr.branch.as_deref(), pr: Some(url), owner: owner.as_deref(), base: lands, onto: None };
    let clone = clone_of(l, &repo, &pr.repo, cwd, b)?;
    let here = clone.clone().unwrap_or_else(|| Files {
        top: cwd.to_path_buf(),
        gitdir: cwd.join(".git"),
        common: cwd.join(".git"),
    });
    let named = Proposal { repo: repo.clone(), tree: named_tree(&here, &pr, &head), by: By::Commit, tool_use: None };
    if !super::has_rivals(l, &named, None, skip)? {
        l.write(|tx, ctx| record_gate(tx, ctx, url, &head, false, None))?;
        return Ok(None);
    }
    let unreadable = |text: String| Some(ClaimsVerdict { reason: "unreadable".into(), path: None, theirs: None, text });
    let Some(files) = clone else {
        return Ok(unreadable(format!(
            "loom: can't judge {url} against the reservations on its files: no clone of {repo} here. Run the gate in \
             a clone of it (`cd` there, then `git fetch origin refs/pull/{n}/head`).",
            n = pr.number
        )));
    };
    if git::has_commit(&files.top, &head, b) != Ok(true) {
        return Ok(unreadable(format!(
            "loom: can't judge {url}: this clone ({}) lacks its head {head}. Fetch it (`git fetch origin \
             refs/pull/{}/head`), then run the gate again.",
            files.top.display(),
            pr.number
        )));
    }
    // The PR's change is what its head adds to its base: never the whole history (K11). A base this clone lacks, or
    // one with no history in common with the head, is named with the fetch that brings it.
    let refs = match git::refs(&files.top, b) {
        Ok(refs) => refs,
        Err(e) => return Ok(Some(no_answer(url, e))),
    };
    let tip = ["refs/remotes/origin/", "refs/heads/"].iter().find_map(|p| refs.get(&format!("{p}{base}")).cloned());
    let fork = match &tip {
        Some(t) => match git::merge_base(&files.top, t, &head, b) {
            Ok(fork) => fork,
            Err(e) => return Ok(Some(no_answer(url, e))),
        },
        None => None,
    };
    let Some(fork) = fork else {
        let why = match tip {
            Some(_) => format!("its head {head} has no history in common with its base {base} here"),
            None => format!("this clone ({}) has no {base}, the PR's base", files.top.display()),
        };
        return Ok(unreadable(format!(
            "loom: can't judge {url}: {why}, so its change can't be told apart from the base's. Fetch it (`git \
             fetch origin {}`), then run the gate again.",
            crate::domain::ops::home::shell_quote(&base)
        )));
    };
    let p = match made::proposal(&files, &repo, pr.branch.clone(), Some(fork.as_str()), &head, b) {
        Ok(Some(p)) => p,
        Ok(None) => return Ok(None),
        Err(e) => return Ok(Some(no_answer(url, e))),
    };
    // A PR that can't merge with its own base is told so, never charged to a rival on the same files.
    if let Some(t) = &tip {
        match git::base_conflicts(&files.top, t, &head, b) {
            Ok(paths) => {
                if let Some(path) = paths.into_iter().next() {
                    return Ok(Some(ClaimsVerdict {
                        reason: "base_conflict".into(),
                        path: Some(path.clone()),
                        theirs: None,
                        text: format!(
                            "loom: {url} conflicts with its base {base} on {path}: update it with {base} (merge or \
                             rebase), then run the gate again."
                        ),
                    }));
                }
            }
            Err(e) => return Ok(Some(no_answer(url, e))),
        }
    }
    let skip = Skip { onto: tip.as_deref(), ..skip };
    let v = super::judge_made(l, &p, None, skip, b)?;
    if let Some((path, who, key)) = v.conflicts.first() {
        let mine = l.read(|r, ctx| Ok(p.work(r, ctx)))?;
        let text = format!(
            "loom: {url} changes {path}, which git can't merge with {}. Settle it first: {}. The gate stays shut \
             while both are live.",
            super::label(who),
            super::settle_ways(&p, who, mine.as_deref())
        );
        let once = format!("claim-gate-refused:{url}@{head}:{key}");
        let refused = Refused { p: &p, url, path, theirs: who, owner: owner.as_deref(), once: &once };
        l.write(|tx, ctx| record_refusal(tx, ctx, &refused))?;
        return Ok(Some(ClaimsVerdict {
            reason: "conflict".into(),
            path: Some(path.clone()),
            theirs: Some(made::who_value(who)),
            text,
        }));
    }
    if let Some((path, why)) = v.unjudged.first() {
        let mut out = no_answer(url, *why);
        out.path = Some(path.clone());
        return Ok(Some(out));
    }
    l.write(|tx, ctx| record_gate(tx, ctx, url, &head, false, None))?;
    Ok(None)
}

fn no_answer(url: &str, why: NoAnswer) -> ClaimsVerdict {
    let (reason, text) = match why {
        NoAnswer::OldGit => (
            "unjudgeable",
            format!("loom: can't judge {url}: this git can't merge it with a rival; git 2.40 or later is needed."),
        ),
        NoAnswer::Unreadable => {
            ("unreadable", format!("loom: can't judge {url}: git could not read a rival's version."))
        }
        NoAnswer::OutOfTime => ("busy", format!("loom: busy: judging {url} ran out of time; run the gate again.")),
    };
    ClaimsVerdict { reason: reason.into(), path: None, theirs: None, text }
}

/// A clone of the PR's repo: the caller's own when it is one, else the configured clone.
fn clone_of(l: &mut impl Ledger, repo: &str, slug: &str, cwd: &Path, b: &Budget) -> Result<Option<Files>> {
    if let Some(f) = Files::of(cwd)
        && repo_of(l, &f, b)?.as_deref() == Some(repo)
    {
        return Ok(Some(f));
    }
    let dir = l.read(|_, ctx| Ok(ctx.cfg.gh.clone_dir(slug).ok()))?;
    Ok(dir.and_then(|d| Files::of(&d)))
}
