//! A worktree's HEAD reflog, read as git's own record of what that worktree did (plan r7 §2): each line names the
//! value HEAD had and took and why. This module reads it without a process (positions that survive git rewriting
//! the file, the tail past a position, the last line), classifies each entry by git's own message grammar, checks
//! that a made entry's parents fit its shape, follows the branch each entry was written on, and decides who holds an
//! entry from the calls that were open when it was written. Whether a commit is new work is not decided here: that
//! is reachability (`made`), never a message.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The steps git writes in a reflog action's trailing ` (<step>)`.
const STEPS: &[&str] = &[
    "pick",
    "reword",
    "edit",
    "squash",
    "fixup",
    "continue",
    "merge",
    "start",
    "finish",
    "abort",
    "reset",
    "label",
    "skip",
    "amend",
    "initial",
    "cherry-pick",
];
/// Sequencer steps that make a commit (`rebase`, `rebase -i`, `pull --rebase`).
const MADE_STEPS: &[&str] = &["pick", "reword", "edit", "squash", "fixup", "continue"];
/// Steps that only move HEAD.
const MOVE_STEPS: &[&str] = &["start", "finish", "abort", "reset", "label", "skip"];
/// Actions that only move HEAD or a branch.
const MOVE_ACTIONS: &[&str] = &["checkout", "reset", "clone", "Branch", "branch", "rebase finished", "fetch"];
/// How far back the last line is first looked for; it doubles until the line's start is found.
const TAIL_CHUNK: u64 = 4096;

pub fn is_zero(sha: &str) -> bool {
    !sha.is_empty() && sha.bytes().all(|b| b == b'0')
}

fn is_sha(s: &str) -> bool {
    (s.len() == 40 || s.len() == 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// One line of a reflog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub old: String,
    pub new: String,
    /// Seconds since the epoch, as git stamped it (the committer date git used, so forgeable).
    pub ts: i64,
    pub msg: String,
    /// Where the line starts and where it ends (just past its `\n`), in bytes.
    pub start: u64,
    pub end: u64,
    /// The line hashed with the one before it: what a position anchors on.
    pub h: u64,
}

impl Entry {
    /// `(action, step, rest)`: the action is the text before the first `: ` with a known trailing ` (<step>)` taken
    /// off; the rest is everything after it. A message with no `: ` is all action.
    pub fn parts(&self) -> (&str, Option<&str>, &str) {
        let (head, rest) = self.msg.split_once(": ").unwrap_or((self.msg.as_str(), ""));
        let head = head.trim_end();
        if let Some(open) = head.rfind(" (")
            && head.ends_with(')')
        {
            let step = &head[open + 2..head.len() - 1];
            if STEPS.contains(&step) {
                return (&head[..open], Some(step), rest);
            }
        }
        (head, None, rest)
    }

    pub fn anchor(&self) -> Anchor {
        Anchor { old: self.old.clone(), new: self.new.clone(), ts: self.ts, h: self.h }
    }

    /// The branch a `checkout: moving from <a> to <b>` left (`Some(None)` when HEAD was detached: git writes the
    /// full hex sha then), or the old name of a `Branch: renamed`.
    fn left_branch(&self) -> Option<Option<String>> {
        let (action, _, rest) = self.parts();
        let from = match action {
            "checkout" => rest.strip_prefix("moving from ")?.split(" to ").next()?,
            "Branch" | "branch" => rest.strip_prefix("renamed refs/heads/")?.split(" to ").next()?,
            _ => return None,
        };
        Some((!is_sha(from)).then(|| from.to_string()))
    }

    /// The branch a checkout from a detached HEAD gave the commit HEAD was on (`checkout: moving from <sha> to <b>`
    /// with HEAD unmoved, as `git checkout -b <b>` writes it): `<b>` holds what was made detached just before.
    fn named_detached(&self) -> Option<String> {
        let (action, _, rest) = self.parts();
        let (from, to) = rest.strip_prefix("moving from ")?.split_once(" to ")?;
        (action == "checkout" && is_sha(from) && !is_sha(to) && self.old == self.new).then(|| to.to_string())
    }

    /// The branch a rebase finished on (`rebase (finish): returning to refs/heads/<b>`, and 2.34's apply backend's
    /// `rebase finished: …`).
    fn finished_on(&self) -> Option<String> {
        let (action, step, rest) = self.parts();
        let finished = step == Some("finish") || action == "rebase finished";
        finished.then(|| rest.strip_prefix("returning to refs/heads/").map(str::to_string)).flatten()
    }

    /// The entry starts a rebase: `rebase (start)`, `pull --rebase (start)`, or 2.34's apply `rebase: checkout <x>`.
    pub fn starts_rebase(&self) -> bool {
        let (action, step, rest) = self.parts();
        step == Some("start") || (action == "rebase" && step.is_none() && rest.starts_with("checkout "))
    }
}

/// What an entry did, by its message alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// old == new: nothing moved (still read for branch tracking).
    Noop,
    Made(Shape),
    Move,
    Unknown,
}

/// The parents a made entry's commit must have.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    /// `parent1(new) == old`: commit, cherry-pick, revert, am, 2.34's apply-backend picks and exec commits.
    Commit,
    /// `parent1(new) == parent1(old)`.
    Amend,
    /// `parent1(new) == old` and more than one parent.
    Merge,
    /// No parent.
    Initial,
    /// A sequencer step: `parent1(new) ∈ {old, parent1(old)}` and new ≠ old.
    Step,
}

pub fn classify(e: &Entry) -> Kind {
    if e.old == e.new {
        return Kind::Noop;
    }
    let (action, step, rest) = e.parts();
    if is_zero(&e.new) {
        return Kind::Move;
    }
    if is_zero(&e.old) {
        return match (action, step) {
            ("commit", Some("initial")) => Kind::Made(Shape::Initial),
            _ => Kind::Move,
        };
    }
    if rest.trim().eq_ignore_ascii_case("fast-forward") {
        return Kind::Move;
    }
    if rest.starts_with("Merge made by ") {
        return Kind::Made(Shape::Merge);
    }
    match (action, step) {
        ("commit", None | Some("cherry-pick")) => Kind::Made(Shape::Commit),
        ("commit", Some("amend")) => Kind::Made(Shape::Amend),
        ("commit", Some("merge")) => Kind::Made(Shape::Merge),
        ("commit", Some("initial")) => Kind::Made(Shape::Initial),
        (_, Some("merge")) => Kind::Made(Shape::Merge),
        (_, Some(s)) if MADE_STEPS.contains(&s) => Kind::Made(Shape::Step),
        (_, Some(s)) if MOVE_STEPS.contains(&s) => Kind::Move,
        ("cherry-pick" | "revert" | "am", None) => Kind::Made(Shape::Commit),
        ("rebase", None) if rest.starts_with("checkout ") => Kind::Move,
        ("rebase", None) => Kind::Made(Shape::Commit),
        (a, _) if MOVE_ACTIONS.contains(&a) => Kind::Move,
        _ => Kind::Unknown,
    }
}

/// Whether a made entry's commit has the parents its shape needs: `parents` are `new`'s, `old_parent1` is the first
/// parent of `old` (`None` when `old` is a root or unknown). An entry that fails is unknown, never made.
pub fn fits(shape: Shape, e: &Entry, parents: &[String], old_parent1: Option<&str>) -> bool {
    let p1 = parents.first().map(String::as_str);
    match shape {
        Shape::Commit => p1 == Some(e.old.as_str()),
        Shape::Amend => p1 == old_parent1,
        Shape::Merge => parents.len() > 1 && p1 == Some(e.old.as_str()),
        Shape::Initial => parents.is_empty(),
        Shape::Step => e.new != e.old && (p1 == Some(e.old.as_str()) || (p1.is_some() && p1 == old_parent1)),
    }
}

/// Whether a made entry's recovery must keep upstream's work out of the index (`reset --keep`), rather than put the
/// change back staged (`reset --soft`): every entry but a plain commit or amend.
pub fn keeps(e: &Entry) -> bool {
    !matches!(e.parts(), ("commit", None | Some("amend") | Some("initial"), _))
}

/// The branch each entry was written on (`None`: detached), walking back from HEAD's branch now (`head`, read before
/// the tail; a rebase still stopped names its branch in `head-name`): a `checkout: moving from <a>` means `<a>` was
/// HEAD's branch before it (a detached HEAD given a branch where it stood is on that branch), a rebase's picks belong
/// to the branch it returns to, and a rename was the old name.
pub fn branches(entries: &[Entry], head: Option<&str>) -> Vec<Option<String>> {
    let mut cur = head.map(str::to_string);
    let mut out = vec![None; entries.len()];
    for (i, e) in entries.iter().enumerate().rev() {
        if let Some(b) = e.finished_on() {
            cur = Some(b);
        }
        if let Some(left) = e.left_branch() {
            cur = left.or_else(|| e.named_detached());
        }
        out[i] = cur.clone();
    }
    out
}

/// Where a reader stopped: the file (its inode), the offset just past the last line read, and that line.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pos {
    pub ino: u64,
    pub offset: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<Anchor>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Anchor {
    pub old: String,
    pub new: String,
    pub ts: i64,
    pub h: u64,
}

/// FNV-1a: stable across processes, unlike the standard hasher.
fn fnv(parts: &[&[u8]]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for p in parts {
        for b in *p {
            h ^= *b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        h ^= 0xff;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// `<old> <new> <ident> <ts> <tz>\t<msg>`; a line with no tab has an empty message.
fn parse(line: &[u8]) -> Option<(String, String, i64, String)> {
    let line = String::from_utf8_lossy(line);
    let line = line.strip_suffix('\n').unwrap_or(&line);
    let (head, msg) = line.split_once('\t').unwrap_or((line, ""));
    let mut words = head.splitn(3, ' ');
    let (old, new, ident) = (words.next()?, words.next()?, words.next()?);
    if !is_sha(old) || !is_sha(new) {
        return None;
    }
    let after = &ident[ident.rfind('>')? + 1..];
    let ts = after.split_whitespace().next()?.parse().ok()?;
    Some((old.to_string(), new.to_string(), ts, msg.to_string()))
}

/// Every complete line of `bytes` (which starts at `base` in the file), each hashed with the one before it (`prev`
/// for the first).
pub fn entries(bytes: &[u8], base: u64, prev: &[u8]) -> Vec<Entry> {
    let mut out = Vec::new();
    let mut before: &[u8] = prev;
    let mut at = 0usize;
    while let Some(n) = bytes[at..].iter().position(|b| *b == b'\n') {
        let line = &bytes[at..at + n + 1];
        if let Some((old, new, ts, msg)) = parse(line) {
            out.push(Entry {
                old,
                new,
                ts,
                msg,
                start: base + at as u64,
                end: base + (at + n + 1) as u64,
                h: fnv(&[before, line]),
            });
        }
        before = line;
        at += n + 1;
    }
    out
}

/// A reflog file's identity and size; `None` when it is missing.
pub fn stat(path: &Path) -> Option<(u64, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((ino(&meta), meta.len()))
}

/// A git dir's identity: a worktree removed and added again at the same path gets a new one, so a watch or cursor
/// of the old one is never taken for the new (K1). The directory's inode with its birth time where the system keeps
/// one; on other systems the birth time alone (a directory's modified time changes with its entries). Where the
/// filesystem keeps no birth time (tmpfs, NFS, older overlayfs), which reuse inodes, it is `made_at`.
pub fn dir_id(gitdir: &Path) -> Option<u64> {
    let meta = std::fs::metadata(gitdir).ok()?;
    let born = nanos(meta.created().ok()).or_else(|| made_at(gitdir)).unwrap_or(0);
    Some(dir_key(&meta, born))
}

/// When git wrote the git dir's own files: `commondir` (a linked worktree's, written once by `worktree add`), else
/// `description` (the repo's, written once by `init` or `clone`). A worktree made again gets them written again. Not
/// HEAD, which every checkout rewrites, nor the device, which a worktree made again at the same path keeps.
pub fn made_at(gitdir: &Path) -> Option<u64> {
    ["commondir", "description"].iter().find_map(|f| nanos(std::fs::metadata(gitdir.join(f)).ok()?.modified().ok()))
}

fn nanos(t: Option<std::time::SystemTime>) -> Option<u64> {
    t?.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_nanos() as u64)
}

#[cfg(unix)]
fn dir_key(meta: &std::fs::Metadata, born: u64) -> u64 {
    ino(meta) ^ born.rotate_left(17)
}

#[cfg(not(unix))]
fn dir_key(_: &std::fs::Metadata, born: u64) -> u64 {
    born
}

#[cfg(unix)]
fn ino(meta: &std::fs::Metadata) -> u64 {
    std::os::unix::fs::MetadataExt::ino(meta)
}

#[cfg(not(unix))]
fn ino(meta: &std::fs::Metadata) -> u64 {
    meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos() as u64)
}

/// The last two complete lines before `end` (the second may be absent): read backwards from `end`, a chunk at a
/// time, doubling until the earlier line's start is found, so a long subject never cuts a line.
fn lines_before(f: &mut File, end: u64) -> std::io::Result<(Vec<u8>, Vec<u8>)> {
    let mut want = TAIL_CHUNK.min(end);
    loop {
        let from = end - want;
        f.seek(SeekFrom::Start(from))?;
        let mut buf = vec![0u8; want as usize];
        f.read_exact(&mut buf)?;
        let body = &buf[..];
        // The last line ends at `end` (with its `\n`); find the newlines before it.
        let inner = body.len().saturating_sub(1);
        let nl: Vec<usize> = body[..inner].iter().enumerate().filter(|(_, b)| **b == b'\n').map(|(i, _)| i).collect();
        let found = match nl.len() {
            0 if from == 0 => Some((Vec::new(), body.to_vec())),
            1 if from == 0 => Some((body[..=nl[0]].to_vec(), body[nl[0] + 1..].to_vec())),
            n if n >= 2 => Some((body[nl[n - 2] + 1..=nl[n - 1]].to_vec(), body[nl[n - 1] + 1..].to_vec())),
            _ => None,
        };
        if let Some(pair) = found {
            return Ok(pair);
        }
        want = (want * 2).min(end);
    }
}

/// The end of the last complete line of the file (0 when there is none).
fn complete_end(f: &mut File, len: u64) -> std::io::Result<u64> {
    let mut end = len;
    let mut buf = [0u8; 512];
    while end > 0 {
        let from = end.saturating_sub(buf.len() as u64);
        let n = (end - from) as usize;
        f.seek(SeekFrom::Start(from))?;
        f.read_exact(&mut buf[..n])?;
        if let Some(i) = buf[..n].iter().rposition(|b| *b == b'\n') {
            return Ok(from + i as u64 + 1);
        }
        end = from;
    }
    Ok(0)
}

/// The position at the end of the log now, and its last entry: what PreToolUse records, with no process. `None`
/// when the file is missing.
pub fn end(path: &Path) -> Option<(Pos, Option<Entry>)> {
    let mut f = File::open(path).ok()?;
    let meta = f.metadata().ok()?;
    let ino = ino(&meta);
    let offset = complete_end(&mut f, meta.len()).ok()?;
    if offset == 0 {
        return Some((Pos { ino, offset: 0, anchor: None }, None));
    }
    let (prev, last) = lines_before(&mut f, offset).ok()?;
    let e = entries(&last, offset - last.len() as u64, &prev).pop();
    Some((Pos { ino, offset, anchor: e.as_ref().map(Entry::anchor) }, e))
}

/// A position found in one opened log file: its offset is valid for that file (its inode) only, so a reader that
/// opens the log again (`reflog expire` may have renamed a new file into place) finds it again by its anchor.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Start {
    pub ino: u64,
    pub offset: u64,
    pub anchor: Option<Anchor>,
}

impl From<u64> for Start {
    /// An offset taken as it is, whatever file is there.
    fn from(offset: u64) -> Start {
        Start { ino: 0, offset, anchor: None }
    }
}

/// One open HEAD log: positions are found and the tail is read on the same file, so a rewrite between two opens
/// never shifts an offset (K9).
pub struct Log {
    f: File,
    ino: u64,
    len: u64,
    /// Every entry up to `len`, read once when a position must be found by its anchor.
    all: Option<Vec<Entry>>,
}

impl Log {
    pub fn open(path: &Path) -> Option<Log> {
        let f = File::open(path).ok()?;
        let meta = f.metadata().ok()?;
        Some(Log { ino: ino(&meta), len: meta.len(), f, all: None })
    }

    /// Where `pos` is in this file. The fast path: the same inode, and the line ending at its offset still hashes to
    /// its anchor. Otherwise the file was rewritten (every auto-gc does it): the oldest line with the anchor's values
    /// (preferring one whose hash matches), or, when the anchor's line expired, just past the newest surviving line
    /// stamped at or before it. A position with no anchor is the file's start.
    pub fn find(&mut self, pos: &Pos) -> Option<u64> {
        let Some(anchor) = &pos.anchor else { return Some(0) };
        if self.ino == pos.ino && pos.offset <= self.len && pos.offset > 0 {
            let (prev, last) = lines_before(&mut self.f, pos.offset).ok()?;
            if last.ends_with(b"\n") && fnv(&[&prev, &last]) == anchor.h {
                return Some(pos.offset);
            }
        }
        if self.all.is_none() {
            let mut bytes = Vec::new();
            self.f.seek(SeekFrom::Start(0)).ok()?;
            (&mut self.f).take(self.len).read_to_end(&mut bytes).ok()?;
            self.all = Some(entries(&bytes, 0, &[]));
        }
        Some(relocate(self.all.as_deref()?, anchor))
    }

    /// The entries from `offset` to the last complete line, each hashed with the line before it.
    pub fn tail(&mut self, offset: u64) -> Option<(Pos, Vec<Entry>)> {
        let offset = offset.min(self.len);
        let (before, prev) = match offset {
            0 => (Vec::new(), Vec::new()),
            _ => lines_before(&mut self.f, offset).ok()?,
        };
        self.f.seek(SeekFrom::Start(offset)).ok()?;
        let mut bytes = Vec::new();
        self.f.read_to_end(&mut bytes).ok()?;
        let list = entries(&bytes, offset, &prev);
        let end = list.last().map_or(offset, |e| e.end);
        let anchor = match list.last() {
            Some(e) => Some(e.anchor()),
            None if offset > 0 => entries(&prev, offset - prev.len() as u64, &before).pop().map(|e| e.anchor()),
            None => None,
        };
        Some((Pos { ino: self.ino, offset: end, anchor }, list))
    }
}

/// Where `pos` is in the file now (`Log::find`), valid for the file read.
pub fn locate(path: &Path, pos: &Pos) -> Option<Start> {
    let mut log = Log::open(path)?;
    let offset = log.find(pos)?;
    Some(Start { ino: log.ino, offset, anchor: pos.anchor.clone() })
}

/// `locate`'s slow path over every entry of the file.
pub fn relocate(all: &[Entry], anchor: &Anchor) -> u64 {
    let same = |e: &&Entry| e.old == anchor.old && e.new == anchor.new && e.ts == anchor.ts;
    if let Some(e) = all.iter().find(|e| same(e) && e.h == anchor.h).or_else(|| all.iter().find(same)) {
        return e.end;
    }
    all.iter().rev().find(|e| e.ts <= anchor.ts).map_or(0, |e| e.end)
}

/// The entries from `start` to the last complete line. A start found in another file than the one there now is
/// found again by its anchor in this one, so no entry past it is skipped.
pub fn tail(path: &Path, start: impl Into<Start>) -> Option<(Pos, Vec<Entry>)> {
    let start = start.into();
    let mut log = Log::open(path)?;
    let offset = match (&start.anchor, log.ino == start.ino) {
        (Some(anchor), false) => {
            log.find(&Pos { ino: start.ino, offset: start.offset, anchor: Some(anchor.clone()) })?
        }
        _ => start.offset,
    };
    log.tail(offset)
}

/// The whole entries in the last `max` bytes of a log: what another worktree did lately.
pub fn recent(path: &Path, max: u64) -> Vec<Entry> {
    let Ok(mut f) = File::open(path) else { return Vec::new() };
    let Ok(meta) = f.metadata() else { return Vec::new() };
    let from = meta.len().saturating_sub(max);
    let mut bytes = Vec::new();
    if f.seek(SeekFrom::Start(from)).is_err() || f.read_to_end(&mut bytes).is_err() {
        return Vec::new();
    }
    let skip = match from {
        0 => 0,
        _ => bytes.iter().position(|b| *b == b'\n').map_or(bytes.len(), |i| i + 1),
    };
    entries(&bytes[skip..], from + skip as u64, &[])
}

/// A worktree's files, found without a process: its git dir, common dir and HEAD log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Files {
    pub top: PathBuf,
    pub gitdir: PathBuf,
    pub common: PathBuf,
}

impl Files {
    /// The worktree `dir` is in: walk up to `.git` (a folder, or a file naming the git dir).
    pub fn of(dir: &Path) -> Option<Files> {
        let start = std::fs::canonicalize(dir).ok()?;
        for top in start.ancestors() {
            let dot = top.join(".git");
            let gitdir = match std::fs::symlink_metadata(&dot) {
                Ok(m) if m.is_dir() => dot,
                Ok(m) if m.is_file() => {
                    let text = std::fs::read_to_string(&dot).ok()?;
                    let named = text.trim().strip_prefix("gitdir: ")?;
                    let p = Path::new(named);
                    std::fs::canonicalize(if p.is_absolute() { p.to_path_buf() } else { top.join(p) }).ok()?
                }
                _ => continue,
            };
            let common = match std::fs::read_to_string(gitdir.join("commondir")) {
                Ok(c) => {
                    let p = Path::new(c.trim());
                    std::fs::canonicalize(if p.is_absolute() { p.to_path_buf() } else { gitdir.join(p) }).ok()?
                }
                Err(_) => gitdir.clone(),
            };
            return Some(Files { top: top.to_path_buf(), gitdir, common });
        }
        None
    }

    pub fn log(&self) -> PathBuf {
        self.gitdir.join("logs").join("HEAD")
    }

    /// The repo keeps its refs in reftable: files are not truth (§2.1).
    pub fn reftable(&self) -> bool {
        self.common.join("reftable").is_dir()
    }

    /// The reftable stack holding this worktree's HEAD log.
    pub fn stack(&self) -> PathBuf {
        let own = self.gitdir.join("reftable").join("tables.list");
        if own.exists() { own } else { self.common.join("reftable").join("tables.list") }
    }

    /// HEAD now: `(branch, sha)`; the sha is read through the loose ref or packed-refs. A rebase still stopped
    /// names the branch it is rebasing.
    pub fn head(&self) -> Head {
        let text = std::fs::read_to_string(self.gitdir.join("HEAD")).unwrap_or_default();
        let text = text.trim();
        let rebasing = ["rebase-merge", "rebase-apply"].iter().find_map(|d| {
            let name = std::fs::read_to_string(self.gitdir.join(d).join("head-name")).ok()?;
            name.trim().strip_prefix("refs/heads/").map(str::to_string)
        });
        match text.strip_prefix("ref: ") {
            Some(full) => {
                Head { branch: full.strip_prefix("refs/heads/").map(str::to_string), sha: self.resolve(full), rebasing }
            }
            None => Head { branch: rebasing.clone(), sha: is_sha(text).then(|| text.to_string()), rebasing },
        }
    }

    /// A ref's value from the files: its loose file, else packed-refs.
    pub fn resolve(&self, full: &str) -> Option<String> {
        if let Ok(v) = std::fs::read_to_string(self.common.join(full)) {
            let v = v.trim();
            return is_sha(v).then(|| v.to_string());
        }
        let packed = std::fs::read_to_string(self.common.join("packed-refs")).ok()?;
        packed.lines().find_map(|l| {
            let (sha, name) = l.split_once(' ')?;
            (name == full && is_sha(sha)).then(|| sha.to_string())
        })
    }

    /// Every other worktree's git dir in this repo.
    pub fn siblings(&self) -> Vec<PathBuf> {
        let mut out = vec![self.common.clone()];
        if let Ok(list) = std::fs::read_dir(self.common.join("worktrees")) {
            out.extend(list.flatten().map(|e| e.path()));
        }
        out.retain(|g| *g != self.gitdir);
        out
    }
}

/// HEAD as the files say: its branch (or the branch a stopped rebase returns to), and its value.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Head {
    pub branch: Option<String>,
    pub sha: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rebasing: Option<String>,
}

/// An open watch as the holder rule reads it: its call's member, where the log was when it opened, and whether its
/// command writes HEAD here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Open {
    pub key: String,
    pub session: String,
    pub agent: Option<String>,
    pub offset: u64,
    pub writes_git: bool,
    /// When it opened (ms): the oldest decides between two sessions.
    pub at: i64,
}

/// Who holds an entry and who hears about it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Holding {
    pub session: String,
    /// The members a report goes to: the single covering watch that runs git, else every covering member of the
    /// holding session.
    pub report: Vec<(String, Option<String>)>,
}

/// The holder rule (§2.2): an entry belongs to the calls open when it was written, those whose position is at or
/// before its start. With none it is outside. Covering calls of two sessions: the one whose command writes HEAD, and
/// if that doesn't decide, the oldest.
pub fn holder(start: u64, open: &[Open]) -> Option<Holding> {
    let covering: Vec<&Open> = open.iter().filter(|o| o.offset <= start).collect();
    let first = covering.first()?;
    let one_session = covering.iter().all(|o| o.session == first.session);
    let session = if one_session {
        first.session.clone()
    } else {
        let writers: Vec<&&Open> = covering.iter().filter(|o| o.writes_git).collect();
        match writers.first() {
            Some(w) if writers.iter().all(|x| x.session == w.session) => w.session.clone(),
            _ => covering.iter().min_by_key(|o| (o.at, o.key.clone()))?.session.clone(),
        }
    };
    let mine: Vec<&&Open> = covering.iter().filter(|o| o.session == session).collect();
    let writers: Vec<&&Open> = mine.iter().copied().filter(|o| o.writes_git).collect();
    let mut report: Vec<(String, Option<String>)> = match writers.as_slice() {
        [one] => vec![(one.session.clone(), one.agent.clone())],
        _ => mine.iter().map(|o| (o.session.clone(), o.agent.clone())).collect(),
    };
    report.sort();
    report.dedup();
    Some(Holding { session, report })
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "1111111111111111111111111111111111111111";
    const B: &str = "2222222222222222222222222222222222222222";
    const C: &str = "3333333333333333333333333333333333333333";
    const Z: &str = "0000000000000000000000000000000000000000";

    fn e(old: &str, new: &str, msg: &str) -> Entry {
        Entry { old: old.into(), new: new.into(), ts: 1, msg: msg.into(), start: 0, end: 0, h: 0 }
    }

    fn line(old: &str, new: &str, ts: i64, msg: &str) -> String {
        format!("{old} {new} t <t@example.com> {ts} +0000\t{msg}\n")
    }

    #[test]
    fn a_message_is_split_at_its_first_colon_and_space_and_a_known_step() {
        let cases = [
            ("commit (amend): fix: the thing", ("commit", Some("amend"), "fix: the thing")),
            (
                "pull -q --ff-only file:///tmp/fork main: Fast-forward",
                ("pull -q --ff-only file:///tmp/fork main", None, "Fast-forward"),
            ),
            (
                "merge feat(x): Merge made by the 'ort' strategy.",
                ("merge feat(x)", None, "Merge made by the 'ort' strategy."),
            ),
            ("rebase (continue) (pick): n5", ("rebase (continue)", Some("pick"), "n5")),
            ("pull -q --rebase (start): checkout abc", ("pull -q --rebase", Some("start"), "checkout abc")),
            ("", ("", None, "")),
            ("rebase finished: returning to refs/heads/ap", ("rebase finished", None, "returning to refs/heads/ap")),
        ];
        for (msg, want) in cases {
            assert_eq!(e(A, B, msg).parts(), want, "{msg}");
        }
    }

    #[test]
    fn zero_values_are_moves_or_an_initial_commit() {
        assert_eq!(classify(&e(A, Z, "Branch: renamed refs/heads/a to refs/heads/b")), Kind::Move);
        assert_eq!(classify(&e(Z, A, "Branch: renamed refs/heads/a to refs/heads/b")), Kind::Move);
        assert_eq!(classify(&e(Z, A, "")), Kind::Move, "a worktree's creation");
        assert_eq!(classify(&e(Z, A, "clone: from https://x")), Kind::Move);
        assert_eq!(classify(&e(Z, A, "commit (initial): init")), Kind::Made(Shape::Initial));
        assert_eq!(classify(&e(A, A, "reset: moving to HEAD")), Kind::Noop);
    }

    /// Every message the step-1 probes saw on git 2.54 and 2.34 (pr17-probes-git2.*.txt).
    #[test]
    fn the_grammar_classifies_what_both_gits_write() {
        use Kind::*;
        use Shape::*;
        let cases: &[(&str, Kind)] = &[
            ("commit: c2", Made(Commit)),
            ("commit (amend): c2a", Made(Amend)),
            ("commit (merge): Merge branch 'side'", Made(Merge)),
            ("commit (cherry-pick): s2", Made(Commit)),
            ("cherry-pick: sx", Made(Commit)),
            ("cherry-pick: fast-forward", Move),
            ("revert: Revert \"sy\"", Made(Commit)),
            ("am: sx", Made(Commit)),
            ("rebase (start): checkout up", Move),
            ("rebase (reword): n1", Made(Step)),
            ("rebase (squash): # This is a combination of 2 commits.", Made(Step)),
            ("rebase (fixup): reworded", Made(Step)),
            ("rebase (edit): n4", Made(Step)),
            ("rebase (continue) (pick): n5", Made(Step)),
            ("rebase (continue): qa", Made(Step)),
            ("rebase (continue) (finish): returning to refs/heads/main", Move),
            ("rebase (finish): returning to refs/heads/main", Move),
            ("rebase: fast-forward", Move),
            ("rebase: execc", Made(Commit)),
            ("commit: execc", Made(Commit)),
            ("rebase (pick): rx", Made(Step)),
            ("rebase (reset): 'branch-point'", Move),
            ("rebase (label): onto", Move),
            ("rebase (merge): Merge branch 'rmx' into rm", Made(Merge)),
            ("rebase: Merge branch 'rmx' into rm", Made(Commit)),
            ("rebase: checkout main", Move),
            ("rebase: a1", Made(Commit)),
            ("rebase finished: returning to refs/heads/ap", Move),
            ("pull -q --ff-only: Fast-forward", Move),
            ("pull -q --no-rebase --no-edit: Merge made by the 'ort' strategy.", Made(Merge)),
            ("pull -q --rebase (start): checkout add55abe104006b6be236ec259cb4c4bdefee59a", Move),
            ("pull -q --rebase (pick): l1", Made(Step)),
            ("pull -q --rebase: Fast-forward", Move),
            ("pull -q --ff-only file:///root/p234/t6up main: Fast-forward", Move),
            ("merge 91022d52b7d0d235d8667bf0817dfecef3ba3f7d: Fast-forward", Move),
            ("merge feat(x): Fast-forward", Move),
            ("foo: ra", Unknown),
            ("checkout: rb", Move),
            ("commit: Fast-forward", Move),
            ("checkout: moving from main to side", Move),
            ("reset: moving to HEAD~1", Move),
            ("", Unknown),
            ("update by script", Unknown),
        ];
        for (msg, want) in cases {
            assert_eq!(classify(&e(A, B, msg)), *want, "{msg}");
        }
    }

    #[test]
    fn a_made_entry_must_fit_its_parents() {
        let p = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let c = e(A, B, "commit: x");
        assert!(fits(Shape::Commit, &c, &p(&[A]), None));
        assert!(!fits(Shape::Commit, &c, &p(&[C]), None), "a commit that is not on old");
        assert!(fits(Shape::Amend, &e(A, B, "commit (amend): x"), &p(&[C]), Some(C)));
        assert!(!fits(Shape::Amend, &e(A, B, "commit (amend): x"), &p(&[A]), Some(C)));
        assert!(fits(Shape::Merge, &e(A, B, "merge x: Merge made by"), &p(&[A, C]), None));
        assert!(!fits(Shape::Merge, &e(A, B, "merge x: Merge made by"), &p(&[A]), None), "one parent is no merge");
        assert!(fits(Shape::Initial, &e(Z, B, "commit (initial): x"), &[], None));
        assert!(fits(Shape::Step, &e(A, B, "rebase (pick): x"), &p(&[A]), Some(C)));
        assert!(fits(Shape::Step, &e(A, B, "rebase (reword): x"), &p(&[C]), Some(C)), "amend-shaped reword");
        assert!(!fits(Shape::Step, &e(A, B, "rebase (pick): x"), &p(&[B]), Some(C)));
    }

    #[test]
    fn a_branch_is_followed_through_checkouts_rebases_and_renames() {
        let list = vec![
            e(A, B, "commit: on a"),
            e(B, C, "checkout: moving from a to feat"),
            e(C, A, "commit: on feat"),
            e(A, B, "checkout: moving from feat to 1111111111111111111111111111111111111111"),
            e(B, C, "commit: detached"),
        ];
        let got = branches(&list, None);
        let want = [Some("a"), Some("a"), Some("feat"), Some("feat"), None];
        assert_eq!(got, want.map(|w| w.map(str::to_string)).to_vec());
        let rebase = vec![
            e(A, B, "rebase (start): checkout up"),
            e(B, C, "rebase (pick): x"),
            e(C, C, "rebase (finish): returning to refs/heads/b"),
            e(C, A, "commit: after"),
        ];
        let got = branches(&rebase, Some("b"));
        assert!(got.iter().all(|b| b.as_deref() == Some("b")), "{got:?}");
        let renamed = vec![
            e(A, B, "commit: before"),
            e(B, Z, "Branch: renamed refs/heads/old to refs/heads/new"),
            e(Z, B, "Branch: renamed refs/heads/old to refs/heads/new"),
            e(B, C, "commit: after"),
        ];
        let got = branches(&renamed, Some("new"));
        assert_eq!(got[0].as_deref(), Some("old"));
        assert_eq!(got[3].as_deref(), Some("new"));
    }

    #[test]
    fn positions_survive_a_rewrite_a_duplicate_and_an_expired_anchor() {
        let l1 = line(A, B, 10, "commit: one");
        let l2 = line(B, C, 20, "commit: two");
        let l3 = line(C, A, 30, "checkout: moving from x to y");
        let file = format!("{l1}{l2}{l3}");
        let all = entries(file.as_bytes(), 0, &[]);
        assert_eq!(all.len(), 3);
        let at_two = all[1].anchor();
        assert_eq!(relocate(&all, &at_two), all[1].end);
        // Rewritten with the first line expired: the anchor's line is found by its values.
        let rewritten = format!("{l2}{l3}");
        let again = entries(rewritten.as_bytes(), 0, &[]);
        assert_eq!(relocate(&again, &at_two), again[0].end);
        // The anchor's line itself expired: just past the newest line stamped at or before it.
        let only_last = l3.clone();
        let left = entries(only_last.as_bytes(), 0, &[]);
        assert_eq!(relocate(&left, &at_two), 0);
        // Two identical lines in one second: the oldest, which gives the widest window.
        let dup = format!("{l1}{l2}{l2}");
        let d = entries(dup.as_bytes(), 0, &[]);
        let anchor = Anchor { h: 0, ..d[2].anchor() };
        assert_eq!(relocate(&d, &anchor), d[1].end);
        // A truncated file holds nothing: the start.
        assert_eq!(relocate(&[], &at_two), 0);
    }

    #[test]
    fn the_end_and_tail_read_only_complete_lines_and_long_ones_whole() {
        let dir = std::env::temp_dir().join(format!("loom-reflog-unit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("HEAD");
        let long = "x".repeat(10_000);
        let text = format!("{}{}", line(A, B, 10, "commit: one"), line(B, C, 20, &format!("commit: {long}")));
        std::fs::write(&path, format!("{text}{A} {B} partial")).unwrap();
        let (pos, last) = end(&path).unwrap();
        assert_eq!(pos.offset, text.len() as u64);
        assert_eq!(last.unwrap().new, C);
        assert_eq!(locate(&path, &pos).map(|s| s.offset), Some(pos.offset));
        let (to, list) = tail(&path, 0u64).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(to.offset, pos.offset);
        assert_eq!(to.anchor, pos.anchor, "the same line, hashed the same from either read");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn open(key: &str, session: &str, agent: Option<&str>, offset: u64, writes_git: bool, at: i64) -> Open {
        Open { key: key.into(), session: session.into(), agent: agent.map(str::to_string), offset, writes_git, at }
    }

    /// r6's window rule, for comparison only: a check by the call whose PreToolUse was at `pre` held the entries
    /// from `pre` on, and the entries between the cursor and `pre` were outside.
    fn r6_holder(start: u64, pre: u64, checker: &str) -> Option<String> {
        (start >= pre).then(|| checker.to_string())
    }

    /// R1's trace at the pure-function level (P9): call A (main agent) commits at byte 100 while its command runs;
    /// subagent call B opens at 200 and closes first. r6 judged the commit outside at B's check; coverage holds it
    /// for the session and reports it to A, the call that runs git.
    #[test]
    fn an_entry_belongs_to_the_calls_open_when_it_was_written() {
        let a = open("A", "s1", None, 100, true, 1);
        let b = open("B", "s1", Some("a1"), 200, false, 2);
        assert_eq!(r6_holder(100, 200, "s1"), None, "r6: outside");
        let held = holder(100, &[a.clone(), b.clone()]).unwrap();
        assert_eq!(held.session, "s1");
        assert_eq!(held.report, vec![("s1".to_string(), None)]);
        assert_eq!(holder(50, &[a.clone(), b.clone()]), None, "written before any call opened");
        // Two sessions in one worktree: the one whose command runs git.
        let other = open("C", "s2", None, 0, false, 0);
        assert_eq!(holder(100, &[a.clone(), other.clone()]).unwrap().session, "s1");
        // Neither runs git: the oldest.
        let a_ls = Open { writes_git: false, ..a.clone() };
        assert_eq!(holder(100, &[a_ls, other]).unwrap().session, "s2");
        // No single git writer: every covering member of the session hears (P7).
        let script = Open { writes_git: false, ..a };
        let b_early = Open { offset: 50, ..b };
        let held = holder(100, &[script, b_early]).unwrap();
        assert_eq!(held.report, vec![("s1".to_string(), None), ("s1".to_string(), Some("a1".to_string()))]);
    }
}
