//! What a worktree made, judged after each agent command (plan r7 §2, with its review's P1–P11). Each Bash call
//! opens a watch on the worktrees it may write (PreToolUse, no process); a check reads the HEAD reflog past the
//! worktree's cursor, takes as new work only the commits nothing loom knew before this window reaches (one
//! `git log --stdin`, fed this window's values and `^` the worktree's own snapshot of what it knew), gives each entry
//! to the calls that were open when it was written, and judges each holder's chain against the live rivals: clean
//! paths are reserved for the session, conflicting ones reported to the member most likely to have written them and
//! to the rival, with the exact recovery. What no open call covers is listed for the late judgement (`late`).
//!
//! The cursor moves by compare-and-set, so an entry is judged once whichever check reads it first; a watch is closed
//! only in the transaction that moved the cursor past everything it read, so no entry it covered is ever read without
//! it (P3).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::git::{self, Budget, Change, Commit, NoAnswer, Tree};
use super::held::{self, Holder, Reservation, Settle, State};
use super::reflog::{self, Entry, Files, Head, Kind, Open, Pos, Shape};
use super::{By, Ledger, Proposal, Who, repo_of_checkout, subject};
use crate::clock::{Clock, SystemClock, Ts};
use crate::domain::event::ty;
use crate::domain::ops::msg::{self, Member};
use crate::domain::ops::{Ctx, emit};
use crate::error::Result;
use crate::store::{Reader, Tx};

pub const WATCH: &str = "claims.watch.";
/// A watch on a worktree the command is about to create: keyed by its path until it exists.
const PLANNED: &str = "claims.watch.@";
pub const CURSOR: &str = "claims.cursor.";
const TIPS: &str = "claims.tips.";
pub const UNJUDGED: &str = "claims.unjudged.";
pub const FALLBACK: &str = "claims.fallback";
pub const NOTICE: &str = "claims.notice.";
/// Per repo, the files that hold commit reservations: what the late sweep checks against its refs (P6).
pub const COMMITS: &str = "claims.commits.";
pub const UNJUDGED_MAX: usize = 64;
/// Tip snapshots kept besides those a cursor names: a first sight picks the newest one taken before its watch.
const TIPS_KEEP: u64 = 16;
/// A foreground call's longest life when its runtime names no timeout: the Bash tool's 10-minute cap.
const CALL_DEFAULT: i64 = 10 * 60_000;
/// Added to a call's timeout before a check closes its watch by age (P3a).
const CALL_MARGIN: i64 = 5 * 60_000;
pub const JOB_TTL: i64 = 24 * 3600_000;
/// How much of another worktree's HEAD log explains a move here: its recent entries.
const SIBLING_TAIL: u64 = 64 * 1024;

pub fn wall_ms() -> i64 {
    SystemClock.now().unix_ms()
}

pub fn watch_prefix(gitdir: &str) -> String {
    format!("{WATCH}{gitdir}|")
}

fn cursor_key(gitdir: &str) -> String {
    format!("{CURSOR}{gitdir}")
}

fn tips_key(common: &str) -> String {
    format!("{TIPS}{common}")
}

fn tips_at(common: &str, n: u64) -> String {
    format!("{TIPS}{common}|{n}")
}

pub fn unjudged_key(common: &str) -> String {
    format!("{UNJUDGED}{common}")
}

pub fn notice_prefix(m: &Member) -> String {
    format!("{NOTICE}{}/{}|", m.session, m.agent.as_deref().unwrap_or("-"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WatchKind {
    Call,
    Job,
}

/// One call's (or background job's) watch on one worktree.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Watch {
    pub session: String,
    #[serde(default)]
    pub agent: Option<String>,
    pub kind: WatchKind,
    /// The tool_use_id, or the job's id.
    pub id: String,
    /// Where the log ended when the call opened; `None`: the worktree did not exist yet, or keeps no log file.
    #[serde(default)]
    pub pos: Option<Pos>,
    #[serde(default)]
    pub head: Head,
    /// Wall clock (ms) when it opened, and when a check may close it by age.
    pub at: i64,
    pub until: i64,
    pub writes_git: bool,
    /// The git dir's identity when it opened (`reflog::dir_id`): a worktree added again at the same path is another.
    #[serde(default)]
    pub dir: Option<u64>,
}

/// Where a worktree's judging stopped, and what loom knew then (P1: the snapshot of tips it judged against).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Cursor {
    pub pos: Pos,
    #[serde(default)]
    pub last_new: Option<String>,
    /// The version of `claims.tips.<common>` taken just before the tail this cursor ends was read.
    #[serde(default)]
    pub tips: u64,
    /// The branch value before a rebase still stopped when the cursor moved.
    #[serde(default)]
    pub rebase_pre: Option<String>,
    #[serde(default)]
    pub at: i64,
    /// The git dir's identity (`reflog::dir_id`) the cursor was read in.
    #[serde(default)]
    pub dir: Option<u64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Tips {
    pub at: i64,
    pub refs: BTreeMap<String, String>,
}

/// Commits loom has yet to judge in a repo, judged late (§3).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unjudged {
    /// `outside` (no open call covered it), `gap` (a branch moved with no entry here), `unknown` (new commits no
    /// entry explains), `busy` (out of the hook's time).
    pub kind: String,
    pub gitdir: String,
    pub dir: String,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub from: Option<String>,
    pub to: String,
    #[serde(default)]
    pub holder: Option<String>,
    /// When loom first saw it (its own clock).
    pub seen: String,
}

/// A call about to run, as its watches record it.
pub struct Call<'a> {
    pub session: &'a str,
    pub agent: Option<&'a str>,
    pub id: &'a str,
    pub writes_git: bool,
    /// The runtime's timeout for it, when it names one.
    pub timeout_ms: Option<i64>,
}

/// The watches a call opens: one per worktree among `dirs` (by git dir), and one per path in `planned` that is not
/// a worktree yet (`git worktree add`). File reads only.
pub fn open(call: &Call, dirs: &[String], planned: &[String]) -> Vec<(String, Watch)> {
    let at = wall_ms();
    let until = at + call.timeout_ms.unwrap_or(CALL_DEFAULT).max(CALL_DEFAULT) + CALL_MARGIN;
    let watch = |pos, head, dir| Watch {
        session: call.session.to_string(),
        agent: call.agent.map(str::to_string),
        kind: WatchKind::Call,
        id: call.id.to_string(),
        pos,
        head,
        at,
        until,
        writes_git: call.writes_git,
        dir,
    };
    let mut out: Vec<(String, Watch)> = Vec::new();
    for dir in dirs.iter().chain(planned) {
        match Files::of(Path::new(dir)) {
            Some(f) => {
                let key = format!("{}{}", watch_prefix(&f.gitdir.display().to_string()), call.id);
                if out.iter().any(|(k, _)| *k == key) {
                    continue;
                }
                let pos = match f.reftable() {
                    true => None,
                    false => reflog::end(&f.log()).map(|(p, _)| p),
                };
                out.push((key, watch(pos, f.head(), reflog::dir_id(&f.gitdir))));
            }
            None if planned.contains(dir) => {
                let key = format!("{PLANNED}{dir}|{}", call.id);
                if !out.iter().any(|(k, _)| *k == key) {
                    out.push((key, watch(None, Head::default(), None)));
                }
            }
            None => {}
        }
    }
    out
}

/// A call that started a background job: its watches become the job's, closed at the job's end.
pub fn to_job(tx: &mut dyn Tx, call: &str, job: &str) -> Result<()> {
    for (key, value) in tx.meta_prefix(WATCH)? {
        let Some(rest) = key.strip_suffix(call).filter(|r| r.ends_with('|')) else { continue };
        let Ok(mut w) = serde_json::from_str::<Watch>(&value) else { continue };
        w.kind = WatchKind::Job;
        w.id = job.to_string();
        w.until = w.at + JOB_TTL;
        tx.delete_meta(&key)?;
        tx.set_meta(&format!("{rest}job:{job}"), &serde_json::to_string(&w)?)?;
    }
    Ok(())
}

/// Which watches a check closes, besides foreground calls past their time and jobs past theirs.
#[derive(Clone, Debug)]
pub enum How {
    /// A call ended (PostToolUse or PostToolUseFailure): its own watches.
    Call(String),
    /// A member's turn ended (Stop for the main agent, SubagentStop for a subagent): its foreground calls. A
    /// subagent's background jobs stay open until they end.
    Turn(Member),
    /// A background job ended.
    Job { session: String, job: String },
    /// The session ended: all its watches.
    Session(String),
    /// Judge only (a prompt mid-turn, the sweep): nothing is closed but by age.
    Look,
}

fn closes(how: &How, w: &Watch, now: i64) -> bool {
    let aged = now > w.until;
    aged || match how {
        How::Call(id) => w.kind == WatchKind::Call && w.id == *id,
        How::Turn(m) => w.kind == WatchKind::Call && w.session == m.session && w.agent == m.agent,
        How::Job { session, job } => w.kind == WatchKind::Job && w.session == *session && w.id == *job,
        How::Session(s) => w.session == *s,
        How::Look => false,
    }
}

/// The worktrees a check of `how` reads: those with a watch it could close or that belongs to the member's session,
/// planned ones resolved once they exist. Also the watches that can never cover anything (K1, K6): on a git dir that
/// is gone or was made again since the watch opened, or planned on a path that never became a worktree by the time
/// its call ended.
pub fn worktrees(r: &dyn Reader, how: &How, session: Option<&str>) -> Result<(Vec<Files>, Vec<String>)> {
    let mut out: Vec<Files> = Vec::new();
    let mut orphans: Vec<String> = Vec::new();
    let now = wall_ms();
    for (key, value) in r.meta_prefix(WATCH)? {
        let Ok(w) = serde_json::from_str::<Watch>(&value) else { continue };
        let mine = session.is_some_and(|s| w.session == s);
        if !mine && !closes(how, &w, now) {
            continue;
        }
        let body = &key[WATCH.len()..];
        let Some((place, _)) = body.rsplit_once('|') else { continue };
        let files = match place.strip_prefix('@') {
            Some(path) => match Files::of(Path::new(path)) {
                None if closes(how, &w, now) => {
                    orphans.push(key.clone());
                    continue;
                }
                f => f,
            },
            None => match gitdir_files(Path::new(place)) {
                Some(f) if w.dir.is_none() || w.dir == reflog::dir_id(&f.gitdir) => Some(f),
                _ => {
                    orphans.push(key.clone());
                    continue;
                }
            },
        };
        if let Some(f) = files
            && !out.iter().any(|x| x.gitdir == f.gitdir)
        {
            out.push(f);
        }
    }
    Ok((out, orphans))
}

/// A worktree's files from its git dir (`<common>/worktrees/<id>` or a `.git` folder).
pub fn gitdir_files(gitdir: &Path) -> Option<Files> {
    let gitdir = std::fs::canonicalize(gitdir).ok()?;
    if let Ok(top) = std::fs::read_to_string(gitdir.join("gitdir")) {
        let dot = PathBuf::from(top.trim());
        return Files::of(dot.parent()?);
    }
    Files::of(gitdir.parent()?)
}

/// What a check found for the member that ran it, and the commits it judged with a holder (`(dir, sha, branch)`,
/// for the weakened-test scan).
#[derive(Debug, Default)]
pub struct Outcome {
    pub text: Vec<String>,
    pub commits: Vec<(String, String, Option<String>)>,
    /// What is left to write in the hook's own transaction.
    pub after: After,
}

/// The writes a check leaves for the transaction its hook makes anyway (K10): the watches closed on a worktree
/// where nothing moved (when its cursor is still what the check read), the watches that can never cover anything,
/// and the notices waiting for the checker. A failed write loses nothing: the next check finds them again.
#[derive(Debug, Default)]
pub struct After {
    closes: Vec<(String, Option<String>, Vec<String>)>,
    orphans: Vec<String>,
    notices: Vec<String>,
}

impl After {
    pub fn is_empty(&self) -> bool {
        self.closes.is_empty() && self.orphans.is_empty() && self.notices.is_empty()
    }

    pub fn extend(&mut self, other: After) {
        self.closes.extend(other.closes);
        self.orphans.extend(other.orphans);
        self.notices.extend(other.notices);
    }

    /// Orphan watches `worktrees` found.
    pub fn orphans(&mut self, keys: Vec<String>) {
        self.orphans.extend(keys);
    }

    /// The notices waiting for `m` now: delivered by `apply`, each once.
    pub fn notices_for(&mut self, r: &dyn Reader, m: &Member) -> Result<()> {
        self.notices.extend(r.meta_prefix(&notice_prefix(m))?.into_iter().map(|(k, _)| k));
        Ok(())
    }

    /// Writes them; the notices' texts, for the checker's context.
    pub fn apply(&self, tx: &mut dyn Tx) -> Result<Vec<String>> {
        for (cursor, raw, keys) in &self.closes {
            if tx.meta(cursor)? == *raw {
                for k in keys {
                    tx.delete_meta(k)?;
                }
            }
        }
        for k in &self.orphans {
            tx.delete_meta(k)?;
        }
        let mut out = Vec::new();
        for k in &self.notices {
            if let Some(text) = tx.meta(k)? {
                tx.delete_meta(k)?;
                out.push(text);
            }
        }
        Ok(out)
    }
}

/// Who runs the check: the member whose context gets the reports addressed to it (`None` at Stop and in the sweep:
/// every report waits in a notice), and a subagent that is stopping (its reports go to its session's main member).
#[derive(Clone, Debug, Default)]
pub struct Checker {
    pub me: Option<Member>,
    pub gone: Option<Member>,
}

/// Judges what `files`' worktree made since its cursor and closes the watches `how` names. A race with another
/// check restarts once from the new cursor; after that the rest waits for the next check, its watches kept.
pub fn check(l: &mut impl Ledger, files: &Files, how: &How, who: &Checker, b: &Budget) -> Result<Outcome> {
    let mut out = Outcome::default();
    for _ in 0..2 {
        if pass(l, files, how, who, b, &mut out)? {
            break;
        }
    }
    Ok(out)
}

struct Seen {
    cursor_raw: Option<String>,
    cursor: Option<Cursor>,
    watches: Vec<(String, Watch)>,
    /// The worktree's own snapshot of what loom knew (P1): its cursor's, or at first sight the newest taken before its
    /// oldest watch opened.
    known: Option<Tips>,
    latest: u64,
    latest_refs: Option<BTreeMap<String, String>>,
    /// The repo, when the config file names it on this GitHub; else git reads it when a chain is judged (K2).
    repo: Option<String>,
    /// The git dir's identity now, and the watches of an earlier git dir at its path (K1): closed with the window.
    dir: Option<u64>,
    orphans: Vec<String>,
}

fn read_tips(r: &dyn Reader, common: &str, n: u64) -> Result<Option<Tips>> {
    Ok(r.meta(&tips_at(common, n))?.and_then(|v| serde_json::from_str(&v).ok()))
}

fn read_seen(r: &dyn Reader, ctx: &Ctx, files: &Files) -> Result<Seen> {
    let gitdir = files.gitdir.display().to_string();
    let common = files.common.display().to_string();
    let dir = reflog::dir_id(&files.gitdir);
    let cursor_raw = r.meta(&cursor_key(&gitdir))?;
    // A cursor of an earlier git dir at this path (K1) says nothing about this one: it reads as no cursor, and the
    // write replaces it (the compare-and-set still checks the raw value).
    let cursor = cursor_raw
        .as_deref()
        .and_then(|v| serde_json::from_str::<Cursor>(v).ok())
        .filter(|c| c.dir.is_none() || c.dir == dir);
    let mut watches: Vec<(String, Watch)> = Vec::new();
    let mut orphans: Vec<String> = Vec::new();
    for (k, v) in r.meta_prefix(&watch_prefix(&gitdir))? {
        match serde_json::from_str::<Watch>(&v) {
            Ok(w) if w.dir.is_some() && w.dir != dir => orphans.push(k),
            Ok(w) => watches.push((k, w)),
            Err(_) => {}
        }
    }
    for (k, v) in r.meta_prefix(PLANNED)? {
        let Some((path, _)) = k[PLANNED.len()..].rsplit_once('|') else { continue };
        if Files::of(Path::new(path)).is_some_and(|f| f.gitdir == files.gitdir)
            && let Ok(w) = serde_json::from_str::<Watch>(&v)
        {
            watches.push((k, Watch { pos: Some(Pos::default()), ..w }));
        }
    }
    let latest: u64 = r.meta(&tips_key(&common))?.and_then(|v| v.parse().ok()).unwrap_or(0);
    let latest_refs = match latest {
        0 => None,
        n => read_tips(r, &common, n)?.map(|t| t.refs),
    };
    let known = match &cursor {
        Some(c) if c.tips > 0 => read_tips(r, &common, c.tips)?,
        Some(_) => None,
        None => {
            let oldest = watches.iter().map(|(_, w)| w.at).min().unwrap_or(i64::MAX);
            let mut found = None;
            let mut n = latest;
            while n > 0 && n + TIPS_KEEP * 4 > latest {
                if let Some(t) = read_tips(r, &common, n)?.filter(|t| t.at <= oldest) {
                    found = Some(t);
                    break;
                }
                n -= 1;
            }
            found
        }
    };
    let repo = origin_of(&files.common)
        .and_then(|url| super::slug_of_url(&url, &host_of(ctx)))
        .map(|slug| super::repo_of_slug(ctx, &slug));
    Ok(Seen { cursor_raw, cursor, watches, known, latest, latest_refs, repo, dir, orphans })
}

fn host_of(ctx: &Ctx) -> String {
    let web = ctx.cfg.gh.web();
    web.trim_start_matches("https://").trim_start_matches("http://").to_string()
}

/// The repo a worktree is a clone of, as claims name it (K2: one rule for commits, the sweep and the gate, as edits
/// read it): `origin` from the config file when it names a repo on this GitHub, with no process; else `origin` as git
/// reads it (`url.*.insteadOf`, includes, quoting), else the configured checkout the worktree is.
pub fn repo_of_files(l: &mut impl Ledger, files: &Files, b: &Budget) -> Result<Option<String>> {
    let raw = origin_of(&files.common);
    let fast = l.read(|_, ctx| {
        let host = host_of(ctx);
        Ok(raw.as_deref().and_then(|u| super::slug_of_url(u, &host)).map(|s| super::repo_of_slug(ctx, &s)))
    })?;
    if fast.is_some() {
        return Ok(fast);
    }
    let url = git::origin_url(&files.top, b).ok().flatten().or(raw);
    l.read(|_, ctx| Ok(repo_of_checkout(ctx, &files.top, url.as_deref())))
}

/// The `origin` remote's URL from the repo's config file.
pub fn origin_of(common: &Path) -> Option<String> {
    let text = std::fs::read_to_string(common.join("config")).ok()?;
    let mut inside = false;
    for line in text.lines() {
        let l = line.trim();
        if l.starts_with('[') {
            inside = l.replace(' ', "") == "[remote\"origin\"]";
            continue;
        }
        if inside
            && let Some((k, v)) = l.split_once('=')
            && k.trim() == "url"
        {
            return Some(v.trim().to_string());
        }
    }
    None
}

/// What the window holds, decided before the write.
#[derive(Default)]
struct Window {
    end: Pos,
    last_new: Option<String>,
    rebase_pre: Option<String>,
    refs: Option<BTreeMap<String, String>>,
    chains: Vec<Judged>,
    unjudged: Vec<Unjudged>,
    fallbacks: u64,
    /// `claim.unjudged` notes (why, session), once per session and worktree.
    notes: Vec<(&'static str, String)>,
    /// Texts for members besides the reports of judged chains: who must hear that their commits went unjudged.
    told: Vec<(Vec<Member>, String)>,
    supersede: Vec<Reservation>,
}

/// A holder's chain of commits, judged.
struct Judged {
    holder: String,
    report: Vec<Member>,
    branch: Option<String>,
    tip: String,
    commits: Vec<String>,
    how: &'static str,
    p: Option<Proposal>,
    clean: Vec<Change>,
    conflicts: Vec<(Change, Who, String)>,
    text: Option<String>,
}

fn pass(l: &mut impl Ledger, files: &Files, how: &How, who: &Checker, b: &Budget, out: &mut Outcome) -> Result<bool> {
    let seen = l.read(|r, ctx| read_seen(r, ctx, files))?;
    let now = wall_ms();
    let mut closing: Vec<String> =
        seen.watches.iter().filter(|(_, w)| closes(how, w, now)).map(|(k, _)| k.clone()).collect();
    closing.extend(seen.orphans.iter().cloned());
    let log = files.log();
    let stat = match files.reftable() {
        true => reflog::stat(&files.stack()),
        false => reflog::stat(&log),
    };
    let reftable = files.reftable();
    let idle = |c: &Cursor| match reftable {
        true => stat.is_some_and(|(ino, size)| c.pos.ino == (ino ^ size.rotate_left(32))),
        false => stat.is_some_and(|(ino, size)| c.pos.ino == ino && c.pos.offset == size),
    };
    // With no HEAD log (R14), nothing moved only if HEAD is where the cursor left it and every branch an open call
    // started on is still at its snapshot value (`commit && checkout <other>` brings HEAD back to a known value).
    let off_idle = |c: &Cursor| {
        files.head().sha == c.last_new
            && seen.watches.iter().filter_map(|(_, w)| w.head.branch.as_ref().map(|br| (br, w))).all(|(br, w)| {
                let full = format!("refs/heads/{br}");
                let was = seen.known.as_ref().and_then(|t| t.refs.get(&full).cloned()).or_else(|| w.head.sha.clone());
                files.resolve(&full) == was
            })
    };
    if let Some(c) = &seen.cursor
        && (idle(c) || (stat.is_none() && !reftable && off_idle(c)))
    {
        if !closing.is_empty() {
            let key = cursor_key(&files.gitdir.display().to_string());
            out.after.closes.push((key, seen.cursor_raw.clone(), closing));
        }
        return Ok(true);
    }
    if seen.cursor.is_none() && seen.watches.is_empty() {
        return baseline(l, files, &seen, b);
    }
    let w = match (files.reftable(), stat) {
        (true, _) => window_reftable(l, files, &seen, b)?,
        (false, None) => window_off(l, files, &seen, b)?,
        (false, Some(_)) => window(l, files, &seen, b)?,
    };
    let Some(w) = w else { return Ok(true) };
    write(l, files, &seen, &closing, w, who, out)
}

/// A worktree loom never watched: what is in it now is the baseline.
fn baseline(l: &mut impl Ledger, files: &Files, seen: &Seen, b: &Budget) -> Result<bool> {
    // HEAD first, then the refs, then the log's end (K14, as `window` reads them): a commit between the reads is past
    // the end, so the next window judges it.
    let head = files.head().sha;
    let refs = git::refs(&files.top, b).ok();
    let pos = match files.reftable() {
        true => Pos::default(),
        false => reflog::end(&files.log()).map(|(p, _)| p).unwrap_or_default(),
    };
    let w = Window { end: pos, last_new: head, refs, ..Default::default() };
    let mut out = Outcome::default();
    write(l, files, seen, &seen.orphans, w, &Checker::default(), &mut out)
}

/// The commits a check reaches and nothing in `known` does, with parents and paths; `None` when git gave no answer
/// in the hook's time.
fn newness(files: &Files, news: &[String], known: &BTreeSet<String>, b: &Budget) -> Option<BTreeMap<String, Commit>> {
    let known: Vec<String> = known.iter().cloned().collect();
    let list = git::new_commits(&files.top, news, &known, b).ok()?;
    Some(list.into_iter().map(|c| (c.sha.clone(), c)).collect())
}

/// The window past the cursor of a worktree with a HEAD log file.
fn window(l: &mut impl Ledger, files: &Files, seen: &Seen, b: &Budget) -> Result<Option<Window>> {
    let log = files.log();
    // HEAD and the refs first (P1b, P2): nothing written after the tail is read can be in either.
    let head = files.head();
    let Ok(refs) = git::refs(&files.top, b) else { return Ok(None) };
    // The cursor, every watch's position and the tail, all in the one file opened here (K9).
    let Some(mut opened) = reflog::Log::open(&log) else { return Ok(None) };
    let offsets: Vec<u64> =
        seen.watches.iter().map(|(_, w)| w.pos.as_ref().map_or(0, |p| opened.find(p).unwrap_or(0))).collect();
    let start = match &seen.cursor {
        Some(c) => opened.find(&c.pos).unwrap_or(0),
        None => offsets.iter().copied().min().unwrap_or(0),
    };
    let Some((end, entries)) = opened.tail(start) else { return Ok(None) };
    let open: Vec<Open> = seen
        .watches
        .iter()
        .zip(&offsets)
        .map(|((k, w), offset)| Open {
            key: k.clone(),
            session: w.session.clone(),
            agent: w.agent.clone(),
            offset: *offset,
            writes_git: w.writes_git,
            at: w.at,
        })
        .collect();
    let first_old = || seen.watches.iter().min_by_key(|(_, w)| w.at).and_then(|(_, w)| w.head.sha.clone());
    let prev = seen.cursor.as_ref().and_then(|c| c.last_new.clone()).or_else(first_old);
    let rebase_in = seen.cursor.as_ref().and_then(|c| c.rebase_pre.clone());
    judge_entries(l, files, seen, &head, refs, entries, &open, prev, rebase_in, end, b)
}

/// A worktree whose HEAD log is missing (`core.logAllRefUpdates=false`, R14): what HEAD and the branch each open
/// call started on now reach that the worktree's own snapshot doesn't, held by the open calls.
fn window_off(l: &mut impl Ledger, files: &Files, seen: &Seen, b: &Budget) -> Result<Option<Window>> {
    let head = files.head();
    let Ok(refs) = git::refs(&files.top, b) else { return Ok(None) };
    let mut known: BTreeSet<String> = seen.known.iter().flat_map(|t| t.refs.values().cloned()).collect();
    known.extend(seen.cursor.as_ref().and_then(|c| c.last_new.clone()));
    known.extend(seen.watches.iter().filter_map(|(_, w)| w.head.sha.clone()));
    let mut starts: Vec<(Option<String>, Option<String>)> = Vec::new();
    for (_, w) in &seen.watches {
        if let Some(br) = &w.head.branch
            && !starts.iter().any(|(b, _)| b.as_ref() == Some(br))
        {
            starts.push((Some(br.clone()), w.head.sha.clone()));
        }
    }
    let mut news: Vec<String> = head.sha.iter().cloned().collect();
    for (br, _) in &starts {
        if let Some(tip) = br.as_ref().and_then(|br| refs.get(&format!("refs/heads/{br}"))) {
            news.push(tip.clone());
        }
    }
    news.retain(|n| !known.contains(n));
    news.sort();
    news.dedup();
    let mut w = Window { last_new: head.sha.clone(), refs: Some(refs.clone()), ..Default::default() };
    let sessions: BTreeSet<&str> = seen.watches.iter().map(|(_, w)| w.session.as_str()).collect();
    w.notes.extend(sessions.iter().map(|s| ("no_reflog", s.to_string())));
    if news.is_empty() {
        return Ok(Some(w));
    }
    let commits = newness(files, &news, &known, b);
    let open: Vec<Open> = seen
        .watches
        .iter()
        .map(|(k, w)| Open {
            key: k.clone(),
            session: w.session.clone(),
            agent: w.agent.clone(),
            offset: 0,
            writes_git: w.writes_git,
            at: w.at,
        })
        .collect();
    let holding = reflog::holder(0, &open);
    let mut taken: BTreeSet<String> = BTreeSet::new();
    let mut tips: Vec<(String, Option<String>, Option<String>)> = Vec::new();
    for (br, pre) in &starts {
        if let Some(tip) = br.as_ref().and_then(|br| refs.get(&format!("refs/heads/{br}"))) {
            tips.push((tip.clone(), br.clone(), pre.clone()));
        }
    }
    if let Some(sha) = &head.sha {
        tips.push((sha.clone(), head.branch.clone(), None));
    }
    let Some(commits) = commits else {
        // No answer within the hook's budget (K7): each new tip goes to the late list as busy, and the snapshot moves on;
        // a tip another worktree or a fetch accounts for is no one's new work here.
        let now = l.read(|_, ctx| Ok(ctx.now.to_string()))?;
        let spans: BTreeSet<String> = starts.iter().filter_map(|(b, _)| b.clone()).chain(head.branch.clone()).collect();
        let x = explainers(files, &refs, &spans);
        for (tip, branch, pre) in tips.into_iter().filter(|(t, _, _)| !known.contains(t) && !x.contains(t)) {
            let u = Unjudged {
                kind: "busy".into(),
                gitdir: files.gitdir.display().to_string(),
                dir: files.top.display().to_string(),
                branch,
                from: pre,
                to: tip,
                holder: holding.as_ref().map(|h| h.session.clone()),
                seen: now.clone(),
            };
            if let Some(h) = &holding {
                let report = h.report.iter().map(|(s, a)| Member { session: s.clone(), agent: a.clone() }).collect();
                w.notes.push(("busy", h.session.clone()));
                w.told.push((report, busy_text(&u)));
            }
            if !w.unjudged.iter().any(|x| x.to == u.to) {
                w.unjudged.push(u);
            }
        }
        return Ok(Some(w));
    };
    let mut chains = Vec::new();
    for (tip, branch, pre) in tips {
        let mut list = Vec::new();
        let mut c = tip.clone();
        while let Some(commit) = commits.get(&c).filter(|_| !taken.contains(&c)) {
            taken.insert(c.clone());
            list.push(c.clone());
            match commit.parents.first() {
                Some(p) => c = p.clone(),
                None => break,
            }
        }
        if list.is_empty() {
            continue;
        }
        list.reverse();
        let pre = pre.or_else(|| commits.get(&list[0]).and_then(|c| c.parents.first().cloned())).unwrap_or_default();
        chains.push(Chain { holding: holding.clone(), branch, pre, tip, commits: list, keeps: false, how: "made" });
    }
    finish_window(l, files, seen, &head, &commits, chains, w, b).map(Some)
}

/// A reftable repo (R13): HEAD's entries from one `git reflog show`, oldest first, each one's old value the entry
/// before it; calls cover what was stamped from the second they opened. Gaps can't be seen here (§10).
fn window_reftable(l: &mut impl Ledger, files: &Files, seen: &Seen, b: &Budget) -> Result<Option<Window>> {
    let head = files.head();
    let Ok(refs) = git::refs(&files.top, b) else { return Ok(None) };
    let Ok(shown) = git::reflog_show(&files.top, b) else { return Ok(None) };
    let zero = "0".repeat(40);
    let mut all: Vec<Entry> = Vec::new();
    for (i, (new, ts, msg)) in shown.into_iter().enumerate() {
        let old = all.last().map_or(zero.clone(), |e: &Entry| e.new.clone());
        all.push(Entry { old, new, ts, msg, start: i as u64, end: i as u64 + 1, h: 0 });
    }
    let count = all.len() as u64;
    let start = match &seen.cursor {
        Some(c) => c.pos.anchor.as_ref().map_or(0, |a| {
            all.iter().rposition(|e| e.new == a.new && e.ts == a.ts).map_or(c.pos.offset.min(count), |i| i as u64 + 1)
        }),
        None => {
            let oldest = seen.watches.iter().map(|(_, w)| w.at / 1000).min().unwrap_or(i64::MAX);
            all.iter().position(|e| e.ts >= oldest).map_or(count, |i| i as u64)
        }
    };
    let open: Vec<Open> = seen
        .watches
        .iter()
        .map(|(k, w)| Open {
            key: k.clone(),
            session: w.session.clone(),
            agent: w.agent.clone(),
            offset: all.iter().position(|e| e.ts >= w.at / 1000).map_or(count, |i| i as u64),
            writes_git: w.writes_git,
            at: w.at,
        })
        .collect();
    let sig = reflog::stat(&files.stack()).map_or(0, |(ino, size)| ino ^ size.rotate_left(32));
    let entries: Vec<Entry> = all[start as usize..].to_vec();
    let end = Pos { ino: sig, offset: count, anchor: all.last().map(Entry::anchor) };
    let prev = seen.cursor.as_ref().and_then(|c| c.last_new.clone()).or_else(|| entries.first().map(|e| e.old.clone()));
    let rebase_in = seen.cursor.as_ref().and_then(|c| c.rebase_pre.clone());
    judge_entries(l, files, seen, &head, refs, entries, &open, prev, rebase_in, end, b)
}

/// Commits a made entry or a fallback brought.
#[derive(Clone)]
struct Chain {
    holding: Option<reflog::Holding>,
    branch: Option<String>,
    pre: String,
    tip: String,
    commits: Vec<String>,
    keeps: bool,
    how: &'static str,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fate {
    Skip,
    Made,
    Fallback,
}

#[allow(clippy::too_many_arguments)]
fn judge_entries(
    l: &mut impl Ledger,
    files: &Files,
    seen: &Seen,
    head: &Head,
    refs: BTreeMap<String, String>,
    entries: Vec<Entry>,
    open: &[Open],
    prev: Option<String>,
    rebase_in: Option<String>,
    end: Pos,
    b: &Budget,
) -> Result<Option<Window>> {
    let now = l.read(|_, ctx| Ok(ctx.now.to_string()))?;
    let gitdir = files.gitdir.display().to_string();
    let dir = files.top.display().to_string();
    let mut w = Window {
        end,
        last_new: entries.last().map(|e| e.new.clone()).or(prev.clone()),
        refs: Some(refs.clone()),
        ..Default::default()
    };
    let unjudged =
        |kind: &str, branch: Option<String>, from: Option<String>, to: String, holder: Option<String>| Unjudged {
            kind: kind.into(),
            gitdir: gitdir.clone(),
            dir: dir.clone(),
            branch,
            from,
            to,
            holder,
            seen: now.clone(),
        };
    let labels = reflog::branches(&entries, head.branch.as_deref());
    // What loom knew before this window (P1): the worktree's own snapshot, its last value, and what every gap and
    // every zero-old entry says HEAD already was.
    let mut known: BTreeSet<String> = seen.known.iter().flat_map(|t| t.refs.values().cloned()).collect();
    known.extend(prev.clone());
    let mut last = prev.clone();
    for (i, e) in entries.iter().enumerate() {
        if let Some(p) = &last
            && !reflog::is_zero(p)
            && !reflog::is_zero(&e.old)
            && e.old != *p
        {
            w.unjudged.push(unjudged("gap", labels[i].clone(), Some(p.clone()), e.old.clone(), None));
            known.insert(e.old.clone());
        }
        if reflog::is_zero(&e.old) && classify_is_move(e) {
            known.insert(e.new.clone());
        }
        last = Some(e.new.clone());
    }
    if let Some(first) = entries.first() {
        known.insert(first.old.clone());
    }
    known.retain(|k| !reflog::is_zero(k));
    let kinds: Vec<Kind> = entries.iter().map(reflog::classify).collect();
    let mut news: Vec<String> = entries
        .iter()
        .zip(&kinds)
        .filter(|(e, k)| **k != Kind::Noop && !reflog::is_zero(&e.new))
        .map(|(e, _)| e.new.clone())
        .collect();
    news.sort();
    news.dedup();
    let any_made = kinds.iter().any(|k| matches!(k, Kind::Made(_)));
    let commits = match any_made || news.iter().any(|n| !known.contains(n)) {
        true => match newness(files, &news, &known, b) {
            Some(c) => c,
            None => {
                // git gave no answer within the hook's budget (K7, §2.4 "busy"): what the window brought goes to the late
                // list, held by the calls that covered it, and the cursor moves on, so no later call runs the same git.
                // A move to what another worktree or a fetch accounts for (a rebase's start onto a fetched tip) is no
                // one's new work here, as on the normal path, so it is not listed: judged late, it would report
                // upstream's change as this branch's.
                let moved = kinds.contains(&Kind::Move);
                let spans_of: BTreeSet<String> = labels.iter().flatten().cloned().chain(head.branch.clone()).collect();
                let x = if moved { explainers(files, &refs, &spans_of) } else { BTreeSet::new() };
                let mut spans: Vec<(Unjudged, Vec<Member>)> = Vec::new();
                for (i, (e, k)) in entries.iter().zip(&kinds).enumerate() {
                    if *k == Kind::Noop || reflog::is_zero(&e.new) || known.contains(&e.new) {
                        continue;
                    }
                    if *k == Kind::Move && x.contains(&e.new) {
                        continue;
                    }
                    let holding = matches!(k, Kind::Made(_)).then(|| reflog::holder(e.start, open)).flatten();
                    let holder = holding.as_ref().map(|h| h.session.clone());
                    match spans.last_mut() {
                        Some((s, _)) if s.to == e.old && s.branch == labels[i] && s.holder == holder => {
                            s.to = e.new.clone()
                        }
                        _ => {
                            let from = Some(e.old.clone()).filter(|o| !reflog::is_zero(o));
                            let report = holding.iter().flat_map(|h| &h.report);
                            let report = report.map(|(s, a)| Member { session: s.clone(), agent: a.clone() }).collect();
                            spans.push((unjudged("busy", labels[i].clone(), from, e.new.clone(), holder), report));
                        }
                    }
                }
                let mut rebase = rebase_in;
                for e in &entries {
                    if e.starts_rebase() {
                        rebase = Some(e.old.clone());
                    }
                    if e.parts().0 == "rebase finished" || matches!(e.parts().1, Some("finish" | "abort")) {
                        rebase = None;
                    }
                }
                w.rebase_pre = head.rebasing.as_ref().and(rebase);
                for (u, report) in spans {
                    if let Some(session) = &u.holder {
                        w.notes.push(("busy", session.clone()));
                        w.told.push((report, busy_text(&u)));
                    }
                    w.unjudged.push(u);
                }
                return Ok(Some(w));
            }
        },
        false => BTreeMap::new(),
    };
    // Parents of the old values an amend or a sequencer step is checked against, when they aren't new.
    let mut want: Vec<String> = Vec::new();
    for (e, k) in entries.iter().zip(&kinds) {
        if matches!(k, Kind::Made(Shape::Amend | Shape::Step))
            && commits.contains_key(&e.new)
            && !commits.contains_key(&e.old)
        {
            want.push(e.old.clone());
        }
    }
    want.sort();
    want.dedup();
    let old_parents = match want.is_empty() {
        true => BTreeMap::new(),
        false => git::parents(&files.top, &want, b).unwrap_or_default(),
    };
    let parent1 = |sha: &str| -> Option<String> {
        commits
            .get(sha)
            .map(|c| c.parents.first().cloned())
            .unwrap_or_else(|| old_parents.get(sha).and_then(|p| p.first().cloned()))
    };
    let mut fates = vec![Fate::Skip; entries.len()];
    let mut made: BTreeSet<String> = BTreeSet::new();
    for (i, (e, k)) in entries.iter().zip(&kinds).enumerate() {
        let Some(c) = commits.get(&e.new) else { continue };
        fates[i] = match k {
            Kind::Noop => Fate::Skip,
            Kind::Made(shape) if reflog::fits(*shape, e, &c.parents, parent1(&e.old).as_deref()) => Fate::Made,
            _ => Fate::Fallback,
        };
        if fates[i] == Fate::Made {
            made.insert(e.new.clone());
        }
    }
    // What explains new commits a move reached (P1c: only ever moves): other worktrees' HEADs, what was fetched, and
    // remote-tracking refs at their newest value no push wrote.
    let spans: BTreeSet<String> = labels.iter().flatten().cloned().chain(head.branch.clone()).collect();
    let needs_x = fates.contains(&Fate::Fallback) || commits.keys().any(|c| !made.contains(c));
    let x = match needs_x {
        true => explainers(files, &refs, &spans),
        false => BTreeSet::new(),
    };
    let mut explained: BTreeSet<String> = BTreeSet::new();
    let mut stack: Vec<String> = x.iter().filter(|s| commits.contains_key(*s) && !made.contains(*s)).cloned().collect();
    while let Some(c) = stack.pop() {
        if !explained.insert(c.clone()) {
            continue;
        }
        for p in &commits[&c].parents {
            if commits.contains_key(p) && !made.contains(p) {
                stack.push(p.clone());
            }
        }
    }
    let mut assigned: BTreeSet<String> = made.clone();
    let mut chains: Vec<Chain> = Vec::new();
    let mut rebase_open: Option<String> = rebase_in;
    let mut extendable = false;
    for (i, e) in entries.iter().enumerate() {
        if e.starts_rebase() {
            rebase_open = Some(e.old.clone());
        }
        let holding = reflog::holder(e.start, open);
        match fates[i] {
            Fate::Made => {
                let same = |c: &Chain| {
                    c.tip == e.old
                        && c.branch == labels[i]
                        && c.how == "made"
                        && c.holding.as_ref().map(|h| &h.session) == holding.as_ref().map(|h| &h.session)
                };
                match chains.last_mut().filter(|c| extendable && same(c)) {
                    Some(c) => {
                        c.tip = e.new.clone();
                        c.commits.push(e.new.clone());
                        c.keeps |= reflog::keeps(e);
                    }
                    None => chains.push(Chain {
                        holding,
                        branch: labels[i].clone(),
                        pre: rebase_open.clone().unwrap_or_else(|| e.old.clone()),
                        tip: e.new.clone(),
                        commits: vec![e.new.clone()],
                        keeps: reflog::keeps(e) || rebase_open.is_some(),
                        how: "made",
                    }),
                }
                extendable = true;
            }
            Fate::Fallback if !explained.contains(&e.new) => {
                let mut list = Vec::new();
                let mut c = e.new.clone();
                while commits.contains_key(&c) && !assigned.contains(&c) && !explained.contains(&c) {
                    assigned.insert(c.clone());
                    list.push(c.clone());
                    match commits[&c].parents.first() {
                        Some(p) => c = p.clone(),
                        None => break,
                    }
                }
                extendable = false;
                if list.is_empty() {
                    continue;
                }
                list.reverse();
                w.fallbacks += 1;
                chains.push(Chain {
                    holding,
                    branch: labels[i].clone(),
                    pre: e.old.clone(),
                    tip: e.new.clone(),
                    commits: list,
                    keeps: true,
                    how: "fallback",
                });
            }
            _ => extendable = false,
        }
        let (_, step, _) = e.parts();
        if e.parts().0 == "rebase finished" || matches!(step, Some("finish" | "abort")) {
            rebase_open = None;
        }
    }
    w.rebase_pre = head.rebasing.as_ref().and(rebase_open);
    // Commits a merge brought from its other parents that nothing explains: new history nobody here made.
    for (sha, c) in &commits {
        if !assigned.contains(sha) && !explained.contains(sha) {
            w.unjudged.push(unjudged("unknown", None, c.parents.first().cloned(), sha.clone(), None));
        }
    }
    // Chains of one holder, branch and starting value are one change (a rebase's picks around its fast-forwards).
    let mut merged: Vec<Chain> = Vec::new();
    for c in chains {
        let same = |m: &&mut Chain| {
            m.how == c.how
                && m.branch == c.branch
                && m.pre == c.pre
                && m.holding.as_ref().map(|h| &h.session) == c.holding.as_ref().map(|h| &h.session)
        };
        match merged.iter_mut().find(|m| same(m) && c.how == "made") {
            Some(m) => {
                m.tip = c.tip.clone();
                m.commits.extend(c.commits.iter().cloned());
                m.keeps |= c.keeps;
            }
            None => merged.push(c),
        }
    }
    finish_window(l, files, seen, head, &commits, merged, w, b).map(Some)
}

/// What the member whose commits went unjudged reads (K7): which, why, and who judges them now.
fn busy_text(u: &Unjudged) -> String {
    let short = |s: &str| s[..s.len().min(10)].to_string();
    let range = match &u.from {
        Some(f) => format!("{}..{}", short(f), short(&u.to)),
        None => short(&u.to),
    };
    let on = u.branch.as_deref().map_or("a detached HEAD".to_string(), |b| format!("branch {b}"));
    format!(
        "loom: the commits {range} on {on} in {} were too large for git to list within this hook's budget, so they \
         were not judged against other sessions' changes and are not reserved. The merge gate judges them before a \
         PR with them merges.",
        u.dir
    )
}

fn classify_is_move(e: &Entry) -> bool {
    reflog::classify(e) == Kind::Move
}

/// New commits other worktrees or a fetch account for (P1c): only ever used to explain a move, never to demote a
/// made entry.
fn explainers(files: &Files, refs: &BTreeMap<String, String>, spans: &BTreeSet<String>) -> BTreeSet<String> {
    let mut x = BTreeSet::new();
    for g in files.siblings() {
        let other = Files { top: PathBuf::new(), gitdir: g, common: files.common.clone() };
        x.extend(other.head().sha);
        // What the other worktree's own log says it moved to lately: its commits are its own to judge.
        x.extend(reflog::recent(&other.log(), SIBLING_TAIL).into_iter().map(|e| e.new));
    }
    x.extend(fetched(files, refs));
    for (name, sha) in refs {
        if let Some(branch) = name.strip_prefix("refs/heads/") {
            if spans.contains(branch) {
                continue;
            }
            let log = files.common.join("logs").join(name);
            let fetched = reflog::end(&log)
                .and_then(|(_, e)| e)
                .is_some_and(|e| e.msg.starts_with("fetch") || e.msg.starts_with("pull"));
            if fetched {
                x.insert(sha.clone());
            }
        }
    }
    x
}

/// What came from elsewhere: FETCH_HEAD (this worktree's and the repo's), and each remote-tracking ref at its newest
/// value no push of ours wrote.
pub fn fetched(files: &Files, refs: &BTreeMap<String, String>) -> BTreeSet<String> {
    let mut x = BTreeSet::new();
    for dir in [&files.gitdir, &files.common] {
        if let Ok(text) = std::fs::read_to_string(dir.join("FETCH_HEAD")) {
            x.extend(text.lines().filter_map(|l| l.split_whitespace().next()).map(str::to_string));
        }
    }
    for (name, sha) in refs.iter().filter(|(n, _)| n.starts_with("refs/remotes/")) {
        match std::fs::read(files.common.join("logs").join(name)) {
            Ok(bytes) => {
                let list = reflog::entries(&bytes, 0, &[]);
                x.extend(list.iter().rev().find(|e| !e.msg.starts_with("update by push")).map(|e| e.new.clone()));
            }
            Err(_) => {
                x.insert(sha.clone());
            }
        }
    }
    x
}

/// Builds each held chain's proposal and judges it against the live rivals; outside chains go to the late list.
#[allow(clippy::too_many_arguments)]
fn finish_window(
    l: &mut impl Ledger,
    files: &Files,
    seen: &Seen,
    head: &Head,
    commits: &BTreeMap<String, Commit>,
    chains: Vec<Chain>,
    mut w: Window,
    b: &Budget,
) -> Result<Window> {
    let now = l.read(|_, ctx| Ok(ctx.now.to_string()))?;
    let gitdir = files.gitdir.display().to_string();
    let dir = files.top.display().to_string();
    let repo = match &seen.repo {
        Some(r) => Some(r.clone()),
        None if chains.iter().any(|c| c.holding.is_some()) => repo_of_files(l, files, b)?,
        None => None,
    };
    for chain in chains {
        let Some(holding) = chain.holding.clone() else {
            w.unjudged.push(Unjudged {
                kind: "outside".into(),
                gitdir: gitdir.clone(),
                dir: dir.clone(),
                branch: chain.branch.clone(),
                from: Some(chain.pre.clone()),
                to: chain.tip.clone(),
                holder: None,
                seen: now.clone(),
            });
            continue;
        };
        let mut changes: BTreeMap<String, Change> = BTreeMap::new();
        for c in &chain.commits {
            for ch in commits.get(c).map(|c| c.changes.as_slice()).unwrap_or_default() {
                changes.insert(ch.path.clone(), ch.clone());
            }
        }
        let report: Vec<Member> =
            holding.report.iter().map(|(s, a)| Member { session: s.clone(), agent: a.clone() }).collect();
        let mut judged = Judged {
            holder: holding.session.clone(),
            report,
            branch: chain.branch.clone(),
            tip: chain.tip.clone(),
            commits: chain.commits.clone(),
            how: chain.how,
            p: None,
            clean: Vec::new(),
            conflicts: Vec::new(),
            text: None,
        };
        let (Some(repo), Some(tip)) = (repo.clone(), commits.get(&chain.tip)) else {
            w.chains.push(judged);
            continue;
        };
        let objects =
            std::fs::canonicalize(files.common.join("objects")).unwrap_or_else(|_| files.common.join("objects"));
        let tree = Tree {
            dir: files.top.clone(),
            objects,
            branch: chain.branch.clone(),
            head: chain.tip.clone(),
            tree: tip.tree.clone(),
            changes: changes.into_values().collect(),
            staged: None,
        };
        let p = Proposal { repo, tree, by: By::Commit, tool_use: None };
        let holder = Holder { session: holding.session.clone(), run: None };
        let v = super::judge_made(l, &p, Some(&holder), super::Skip::default(), b)?;
        for (path, why) in &v.unjudged {
            match why {
                NoAnswer::OldGit => w.notes.push(("old_git", holding.session.clone())),
                NoAnswer::OutOfTime => w.unjudged.push(Unjudged {
                    kind: "busy".into(),
                    gitdir: gitdir.clone(),
                    dir: dir.clone(),
                    branch: chain.branch.clone(),
                    from: Some(chain.pre.clone()),
                    to: chain.tip.clone(),
                    holder: Some(holding.session.clone()),
                    seen: now.clone(),
                }),
                NoAnswer::Unreadable => {}
            }
            let _ = path;
        }
        let conflicted: BTreeSet<&str> = v.conflicts.iter().map(|(p, _, _)| p.as_str()).collect();
        judged.clean = p.tree.changes.iter().filter(|c| !conflicted.contains(c.path.as_str())).cloned().collect();
        judged.conflicts = v
            .conflicts
            .iter()
            .filter_map(|(path, who, key)| {
                Some((p.tree.changes.iter().find(|c| c.path == *path)?.clone(), who.clone(), key.clone()))
            })
            .collect();
        if !judged.conflicts.is_empty() {
            let mine = match chain.branch.as_deref() {
                Some(br) => l.read(|r, ctx| Ok(super::work_of(r, ctx, br)))?,
                None => None,
            };
            judged.text = Some(report_text(files, head, &chain, &judged, mine, b));
        }
        // P7: a committed path supersedes the worktree's edit reservations only when the file is what was committed.
        if chain.branch.is_some() && chain.branch == head.branch {
            let mine = l.read(|r, _| {
                let mut out = Vec::new();
                for c in &judged.clean {
                    for res in held::on(r, &p.repo, &c.path)? {
                        if res.by != "commit" && res.dir == dir && res.holder.session == holding.session {
                            out.push(res);
                        }
                    }
                }
                Ok(out)
            })?;
            for res in mine {
                let committed = judged
                    .clean
                    .iter()
                    .find(|c| c.path == res.path)
                    .and_then(|c| c.blob.as_ref().map(|x| x.id.clone()));
                if git::blob_now(&files.top, &res.path, b).ok().flatten() == committed {
                    w.supersede.push(res);
                }
            }
        }
        judged.p = Some(p);
        w.chains.push(judged);
    }
    Ok(w)
}

/// What the member that made a conflicting chain reads: which path conflicts with whom, how to keep the work and
/// undo it exactly, and how to settle it.
fn report_text(files: &Files, head: &Head, chain: &Chain, j: &Judged, mine: Option<String>, b: &Budget) -> String {
    let q = crate::domain::ops::home::shell_quote;
    let short = &chain.tip[..chain.tip.len().min(10)];
    let on = chain.branch.as_deref().map_or("a detached HEAD".to_string(), |b| format!("branch {b}"));
    let what: Vec<String> =
        j.conflicts.iter().map(|(c, who, _)| format!("{} with {}", c.path, super::label(who))).collect();
    let mut t = vec![format!(
        "loom: commit {short} on {on} conflicts: {} (git can't merge the two). Keep the work first: `git branch \
         loom-keep/{short} {}`.",
        what.join("; "),
        chain.tip
    )];
    let stopped = [
        ("MERGE_HEAD", "git merge --abort"),
        ("CHERRY_PICK_HEAD", "git cherry-pick --abort"),
        ("REVERT_HEAD", "git revert --abort"),
        ("rebase-merge", "git rebase --abort"),
        ("rebase-apply", "git rebase --abort"),
    ];
    let undo = match stopped.iter().find(|(f, _)| files.gitdir.join(f).exists()) {
        Some((_, cmd)) => format!("Undo it: `{cmd}` (it returns to {}).", chain.pre),
        None => match &chain.branch {
            None => format!("It is on no branch: don't push it; `git checkout {}`.", chain.pre),
            Some(br) if Some(br) != head.branch.as_ref() => {
                format!("Undo it: `git branch -f {} {}`.", q(br), chain.pre)
            }
            Some(_) if chain.keeps => format!("Undo it: `git reset --keep {}`.", chain.pre),
            Some(_) => format!("Undo it: `git reset --soft {}` (the change stays staged).", chain.pre),
        },
    };
    t.push(undo);
    if let (Some(br), Ok(Some((remote, pushed)))) = (&chain.branch, git::published(&files.top, &chain.tip, b)) {
        let r = remote.strip_prefix("refs/remotes/").and_then(|x| x.split('/').next()).unwrap_or("origin");
        t.push(format!(
            "It is published: put the branch back with `git push --force-with-lease={br}:{pushed} {r} {}:{br}`; \
             don't `git pull` to fix a rejected push (it merges the conflict back).",
            chain.pre
        ));
    }
    let mut ways = Vec::new();
    if let Some((_, who, _)) = j.conflicts.first() {
        if let Some(b) = &who.branch {
            ways.push(format!("`git rebase {}` once theirs lands", q(b)));
        }
        if let (Some(m), Some(t)) = (mine, who.work.as_deref()) {
            ways.push(format!("`loom work order {} --after {}`", q(&m), q(t)));
        }
        ways.push(format!("agree who lands first ({})", super::talk(who)));
    }
    t.push(format!("Settle it: {}. Until then `loom pr merge` refuses this branch.", ways.join(", or ")));
    t.join(" ")
}

/// The rival's side of a conflict.
fn rival_text(holder: &str, j: &Judged, c: &Change, repo: &str) -> String {
    let on = j.branch.as_deref().map_or("a detached HEAD".to_string(), |b| format!("branch {b}"));
    format!(
        "loom: {holder}'s commit {} on {on} changes {} in {repo}, which git can't merge with your reserved change. \
         Agree who lands first (`loom room ask --to {holder} \"...\"`).",
        &j.tip[..j.tip.len().min(10)],
        c.path
    )
}

/// The write: only if the cursor is still the one read (compare-and-set), the takes, reports, late entries, tips
/// snapshot and cursor, and the watches this check closes.
fn write(
    l: &mut impl Ledger,
    files: &Files,
    seen: &Seen,
    closing: &[String],
    w: Window,
    who: &Checker,
    out: &mut Outcome,
) -> Result<bool> {
    let gitdir = files.gitdir.display().to_string();
    let common = files.common.display().to_string();
    let dir = files.top.display().to_string();
    let mut texts: Vec<String> = Vec::new();
    let wrote = l.write(|tx, ctx| {
        if tx.meta(&cursor_key(&gitdir))? != seen.cursor_raw {
            return Ok(false);
        }
        texts.clear();
        let mut subjects: BTreeSet<String> = BTreeSet::new();
        for j in &w.chains {
            let Some(p) = &j.p else { continue };
            let work = j.branch.as_deref().and_then(|b| super::work_of(&*tx, ctx, b));
            let made = Made { holder: &j.holder, branch: j.branch.as_deref(), tip: &j.tip, how: j.how };
            for c in &j.clean {
                take(tx, ctx, p, &made, c, &gitdir, work.as_deref())?;
                subjects.insert(subject(&p.repo, &c.path));
            }
            for (c, theirs, rival_key) in &j.conflicts {
                let blob = c.blob.as_ref().map_or("-", |x| x.id.as_str());
                let key = format!("claim-report:{}:{}:{blob}:{rival_key}", p.repo, c.path);
                if tx.has_dedupe(&key)? {
                    continue;
                }
                let data = json!({"repo": p.repo, "path": c.path, "commit": j.tip, "branch": j.branch, "gitdir": gitdir,
                    "holder": j.holder, "theirs": theirs, "how": j.how});
                let ev = ctx.event(ty::CLAIM_CONFLICT).session(Some(&j.holder)).run(None);
                emit(tx, ctx, ev.subject(subject(&p.repo, &c.path)).data(data).dedupe(key))?;
                if let Some(handle) = theirs.holder.as_deref().filter(|_| theirs.session.is_some()) {
                    let text = rival_text(&j.holder, j, c, &p.repo);
                    if let Err(e) = msg::notice(tx, ctx, handle, text, None, msg::Needs::Action) {
                        crate::errln!("loom: claim report to {handle}: {}", e.message);
                    }
                }
            }
            if let Some(text) = &j.text {
                tell(tx, who, &j.report, text, &j.tip, &mut texts)?;
            }
        }
        for (report, text) in &w.told {
            tell(tx, who, report, text, w.last_new.as_deref().unwrap_or("-"), &mut texts)?;
        }
        for res in &w.supersede {
            held::settle(tx, ctx, res, &Settle::Clear("its commit holds the same version"))?;
        }
        if !subjects.is_empty() {
            let key = format!("{COMMITS}{common}");
            let mut list: BTreeSet<String> =
                tx.meta(&key)?.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default();
            list.extend(subjects);
            tx.set_meta(&key, &serde_json::to_string(&list)?)?;
        }
        if !w.unjudged.is_empty() {
            add_unjudged(tx, &common, &w.unjudged)?;
        }
        if w.fallbacks > 0 {
            let n: u64 = tx.meta(FALLBACK)?.and_then(|v| v.parse().ok()).unwrap_or(0);
            tx.set_meta(FALLBACK, &(n + w.fallbacks).to_string())?;
        }
        for (why, session) in &w.notes {
            let data = json!({"why": why, "gitdir": gitdir, "dir": dir, "fix": match *why {
                "no_reflog" => "git config core.logAllRefUpdates true",
                "busy" => "nothing now: the merge gate judges these commits before their PR merges",
                _ => "git 2.40 or later is needed to judge commits against rivals",
            }});
            let ev = ctx.event(ty::CLAIM_UNJUDGED).session(Some(session)).run(None).subject(format!("gitdir:{gitdir}"));
            emit(tx, ctx, ev.data(data).dedupe(format!("claim-unjudged:{why}:{session}:{gitdir}")))?;
        }
        let tips = match &w.refs {
            Some(refs) if Some(refs) == seen.latest_refs.as_ref() => seen.latest,
            Some(refs) => write_tips(tx, &common, refs)?,
            None => seen.cursor.as_ref().map_or(0, |c| c.tips),
        };
        let cursor = Cursor {
            pos: w.end.clone(),
            last_new: w.last_new.clone(),
            tips,
            rebase_pre: w.rebase_pre.clone(),
            at: wall_ms(),
            dir: seen.dir,
        };
        tx.set_meta(&cursor_key(&gitdir), &serde_json::to_string(&cursor)?)?;
        for k in closing {
            tx.delete_meta(k)?;
        }
        Ok(true)
    })?;
    if wrote {
        out.text.extend(texts);
        for j in &w.chains {
            for c in &j.commits {
                out.commits.push((dir.clone(), c.clone(), j.branch.clone()));
            }
        }
    }
    Ok(wrote)
}

/// Puts `text` in the checker's own context when it is one of `report`, else in a notice each member reads at its
/// next call (a stopping subagent's go to its session's main member).
fn tell(
    tx: &mut dyn Tx,
    who: &Checker,
    report: &[Member],
    text: &str,
    tip: &str,
    texts: &mut Vec<String>,
) -> Result<()> {
    for m in report {
        let m = match &who.gone {
            Some(g) if g == m => Member::main(&m.session),
            _ => m.clone(),
        };
        if who.me.as_ref() == Some(&m) {
            texts.push(text.to_string());
        } else {
            let n = tx.meta_prefix(&notice_prefix(&m))?.len();
            tx.set_meta(&format!("{}{:06}{}", notice_prefix(&m), n, tip), text)?;
        }
    }
    Ok(())
}

/// The repo's newest snapshot of its tips, if any.
pub fn latest_tips(r: &dyn Reader, common: &str) -> Result<Option<BTreeMap<String, String>>> {
    let latest: u64 = r.meta(&tips_key(common))?.and_then(|v| v.parse().ok()).unwrap_or(0);
    Ok(match latest {
        0 => None,
        n => read_tips(r, common, n)?.map(|t| t.refs),
    })
}

/// A new snapshot of the repo's tips (P1: versioned, so each cursor keeps the one it judged against); its version.
pub fn write_tips(tx: &mut dyn Tx, common: &str, refs: &BTreeMap<String, String>) -> Result<u64> {
    let n = tx.meta(&tips_key(common))?.and_then(|v| v.parse::<u64>().ok()).unwrap_or(0) + 1;
    let t = Tips { at: wall_ms(), refs: refs.clone() };
    tx.set_meta(&tips_at(common, n), &serde_json::to_string(&t)?)?;
    tx.set_meta(&tips_key(common), &n.to_string())?;
    prune_tips(tx, common, n)?;
    Ok(n)
}

/// Snapshots no cursor names and older than the last `TIPS_KEEP` go.
fn prune_tips(tx: &mut dyn Tx, common: &str, latest: u64) -> Result<()> {
    if latest <= TIPS_KEEP * 4 || latest % TIPS_KEEP != 0 {
        return Ok(());
    }
    let mut named: BTreeSet<u64> = BTreeSet::new();
    for (_, v) in tx.meta_prefix(CURSOR)? {
        if let Ok(c) = serde_json::from_str::<Cursor>(&v) {
            named.insert(c.tips);
        }
    }
    for (k, _) in tx.meta_prefix(&format!("{TIPS}{common}|"))? {
        let n: u64 = k.rsplit('|').next().and_then(|n| n.parse().ok()).unwrap_or(0);
        if n + TIPS_KEEP < latest && !named.contains(&n) {
            tx.delete_meta(&k)?;
        }
    }
    Ok(())
}

/// Adds to the repo's late list, at most `UNJUDGED_MAX` entries: on overflow the oldest of one branch merge.
pub fn add_unjudged(tx: &mut dyn Tx, common: &str, add: &[Unjudged]) -> Result<()> {
    let key = unjudged_key(common);
    let mut list: Vec<Unjudged> = tx.meta(&key)?.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default();
    for u in add {
        if !list.iter().any(|x| x.to == u.to && x.kind == u.kind && x.gitdir == u.gitdir) {
            list.push(u.clone());
        }
    }
    while list.len() > UNJUDGED_MAX {
        let first = list.remove(0);
        if let Some(same) = list.iter_mut().find(|x| x.branch == first.branch && x.gitdir == first.gitdir) {
            same.from = first.from.or(same.from.take());
        }
    }
    tx.set_meta(&key, &serde_json::to_string(&list)?)
}

/// One reservation per (worktree, branch or tip, path) per check, already landed: its commit names it (P5, Q13).
pub(super) struct Made<'a> {
    pub holder: &'a str,
    pub branch: Option<&'a str>,
    pub tip: &'a str,
    pub how: &'a str,
}

pub(super) fn take(
    tx: &mut dyn Tx,
    ctx: &Ctx,
    p: &Proposal,
    j: &Made,
    c: &Change,
    gitdir: &str,
    work: Option<&str>,
) -> Result<()> {
    let at = j.branch.map(str::to_string).unwrap_or_else(|| format!("@{}", j.tip));
    let mut files: Vec<(&str, Option<&git::Blob>, Option<&str>)> = vec![(&c.path, c.blob.as_ref(), None)];
    if let Some(was) = &c.was {
        files.push((was, None, Some(&c.path)));
    }
    for (path, blob, renamed_to) in files {
        let data = json!({
            "repo": p.repo, "path": path, "renamed_to": renamed_to, "by": "commit", "branch": j.branch,
            "dir": p.tree.dir.display().to_string(), "gitdir": gitdir, "objects": p.tree.objects.display().to_string(),
            "head": j.tip, "tree": p.tree.tree, "blob": blob.map(|b| &b.id), "mode": blob.map(|b| &b.mode),
            "work": work, "commit": j.tip, "how": j.how,
        });
        let key = format!("commit-take:{gitdir}:{at}:{path}:{}", j.tip);
        let ev = ctx.event(ty::CLAIM_TAKE).session(Some(&j.holder)).run(None).subject(subject(&p.repo, path));
        emit(tx, ctx, ev.data(data).dedupe(key))?;
    }
    Ok(())
}

/// The commit reservations of a repo whose commit no ref holds any more end (P6, Q11): a rename, a deleted stacked
/// base or a branch recreated from its remote never ends one; a commit gone from every ref does.
pub fn drop_unheld(l: &mut impl Ledger, files: &Files, b: &Budget) -> Result<()> {
    let common = files.common.display().to_string();
    let key = format!("{COMMITS}{common}");
    let (subjects, live): (Vec<String>, Vec<Reservation>) = l.read(|r, ctx| {
        let list: Vec<String> = r.meta(&key)?.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default();
        let mut live = Vec::new();
        for s in &list {
            let Some(rest) = s.strip_prefix("file:") else { continue };
            let Some((repo, path)) = rest.split_once(':') else { continue };
            for res in held::on(r, repo, path)? {
                if res.by == "commit" && res.state == State::Held && res.commit.is_some() && held::active(r, ctx, &res)?
                {
                    live.push(res);
                }
            }
        }
        Ok((list, live))
    })?;
    let mine: Vec<Reservation> = live
        .into_iter()
        .filter(|res| Files::of(Path::new(&res.dir)).is_some_and(|f| f.common == files.common))
        .collect();
    let shas: Vec<String> = mine.iter().filter_map(|r| r.commit.clone()).collect::<BTreeSet<_>>().into_iter().collect();
    if shas.is_empty() {
        if !subjects.is_empty() {
            l.write(|tx, _| tx.delete_meta(&key))?;
        }
        return Ok(());
    }
    let Ok(gone) = git::unheld(&files.top, &shas, b) else { return Ok(()) };
    let ending: Vec<Reservation> =
        mine.into_iter().filter(|r| r.commit.as_ref().is_some_and(|c| gone.contains(c))).collect();
    if ending.is_empty() {
        return Ok(());
    }
    l.write(|tx, ctx| {
        for res in &ending {
            held::settle(tx, ctx, res, &Settle::Clear("its commit is in no ref"))?;
        }
        Ok(())
    })
}

/// A value for `claim.late` and the sweep: the chain of commits from `from` to `to` as one proposal.
pub fn proposal(
    files: &Files,
    repo: &str,
    branch: Option<String>,
    from: Option<&str>,
    to: &str,
    b: &Budget,
) -> std::result::Result<Option<Proposal>, NoAnswer> {
    let known: Vec<String> = from.iter().map(|s| s.to_string()).collect();
    let list = git::new_commits(&files.top, &[to.to_string()], &known, b)?;
    let Some(tip) = list.iter().find(|c| c.sha == to) else { return Ok(None) };
    let mut changes: BTreeMap<String, Change> = BTreeMap::new();
    for c in list.iter().rev() {
        for ch in &c.changes {
            changes.insert(ch.path.clone(), ch.clone());
        }
    }
    let objects = std::fs::canonicalize(files.common.join("objects")).unwrap_or_else(|_| files.common.join("objects"));
    let tree = Tree {
        dir: files.top.clone(),
        objects,
        branch,
        head: to.to_string(),
        tree: tip.tree.clone(),
        changes: changes.into_values().collect(),
        staged: None,
    };
    Ok(Some(Proposal { repo: repo.to_string(), tree, by: By::Commit, tool_use: None }))
}

/// The repos with commits loom has yet to judge (`room.now`'s `late`): made outside any agent's command, a branch
/// moved with no entry, new history no entry explains, or a check out of time.
pub fn late_repos(r: &dyn Reader, ctx: &Ctx) -> Result<Vec<String>> {
    let mut out: BTreeSet<String> = BTreeSet::new();
    for (key, value) in r.meta_prefix(UNJUDGED)? {
        let list: Vec<Unjudged> = serde_json::from_str(&value).unwrap_or_default();
        if list.is_empty() {
            continue;
        }
        let common = PathBuf::from(&key[UNJUDGED.len()..]);
        let top = common.parent().map(Path::to_path_buf).unwrap_or_default();
        let repo = repo_of_checkout(ctx, &top, origin_of(&common).as_deref());
        out.insert(repo.unwrap_or_else(|| top.display().to_string()));
    }
    Ok(out.into_iter().collect())
}

/// `Value` of a `Who` for an event.
pub fn who_value(w: &Who) -> Value {
    serde_json::to_value(w).unwrap_or(Value::Null)
}

/// When `seen` (loom's clock) is at least `secs` before `now`.
pub fn older_than(seen: &str, now: Ts, secs: i64) -> bool {
    seen.parse::<Ts>().is_ok_and(|t| now.secs_since(t) >= secs)
}
