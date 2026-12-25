//! The indexer: loom rows follow the event log (`search.cursor`) and `gh_thread`, transcripts and docs their size
//! and mtime; writes go in short transactions so hooks never wait long.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, UNIX_EPOCH};

use super::docs;
use super::embed::{Embedder, IDLE_UNLOAD, MODEL_ID, Passages, background_thread, to_blob};
use super::engine;
use super::fresh::KeeperState;
use super::model::{ChunkRow, DocRow, NewDoc, SourceRow};
use super::sources::{self, Ctx};
use super::transcript::{self, Log};
use crate::clock::{Clock, Ts};
use crate::config::Config;
use crate::error::Result;
use crate::gh::glob::glob_match;
use crate::store::search::{AllIds, SCRUB_PENDING, Scrub, SearchDb};

pub const CURSOR: &str = "search.cursor";
pub const GH_THREAD_AT: &str = "search.gh_thread_at";
pub const INDEXED_AT: &str = "search.indexed_at";
/// When the transcripts and docs were last read.
pub const FILES_AT: &str = "search.files_at";
pub const DENY: &str = "search.deny";
const TITLE_PREFIX: &str = "search.ai_title:";
/// A turn with no new line for this long is closed: its last text is its answer.
pub const QUIET: Duration = Duration::from_secs(600);
const BATCH_CHUNKS: usize = 32;
/// Events rebuilt per page: small enough that one page fits a reader's budget.
pub const EVENT_PAGE: usize = 150;
const DOC_FILE_CAP: u64 = 2 * 1024 * 1024;
const MAX_FILES: usize = 20_000;

pub struct Indexer<'a> {
    pub db: SearchDb,
    ctx: Ctx<'a>,
    deny: HashSet<String>,
    /// A reader's deadline: past it no new batch is written, and the page it cut keeps the cursor where it was.
    until: Option<Instant>,
    wrote: bool,
    cut: bool,
    /// The docs a cut write left, in order.
    left: Vec<NewDoc>,
    /// A first build cut by its deadline: the cursor it will store, and the docs still to write, so the next slice
    /// goes on without reading every row again.
    build: Option<(i64, Vec<NewDoc>)>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Pass {
    pub docs: usize,
    pub removed: usize,
    pub files: usize,
}

impl std::ops::AddAssign for Pass {
    fn add_assign(&mut self, o: Pass) {
        self.docs += o.docs;
        self.removed += o.removed;
        self.files += o.files;
    }
}

pub fn expand_home(p: &str) -> PathBuf {
    match p.strip_prefix("~/") {
        // Windows names the home folder USERPROFILE.
        Some(rest) => {
            PathBuf::from(std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).unwrap_or_default())
                .join(rest)
        }
        None => PathBuf::from(p),
    }
}

/// A path with `/` between its parts, as the globs here are written (Windows writes `\`).
fn slashed(p: &Path) -> String {
    let s = p.display().to_string();
    if cfg!(windows) { s.replace('\\', "/") } else { s }
}

/// The account folders `pattern` names (`~/.claude*`): folders in its parent (dot folders included, which
/// `expand_glob` skips) whose name matches and that hold a `projects` folder.
pub fn account_dirs(pattern: &str) -> Vec<PathBuf> {
    let full = expand_home(pattern);
    let (Some(parent), Some(name)) = (full.parent(), full.file_name().map(|n| n.to_string_lossy().to_string())) else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(parent) else { return Vec::new() };
    let mut out: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name().is_some_and(|n| glob_match(&name, &n.to_string_lossy())) && p.join("projects").is_dir()
        })
        .collect();
    out.sort();
    out
}

/// The transcript roots and doc globs to read: the configured ones and, per account folder, its projects and
/// memories.
fn sources_of(cfg: &crate::config::SearchConfig) -> (Vec<String>, Vec<String>) {
    let norm = |g: &String| if cfg!(windows) { g.replace('\\', "/") } else { g.clone() };
    let mut transcripts: Vec<String> = cfg.transcripts.iter().map(norm).collect();
    let mut docs: Vec<String> = cfg.docs.iter().map(norm).collect();
    for dir in cfg.accounts.as_deref().filter(|a| !a.is_empty()).map(account_dirs).unwrap_or_default() {
        for (list, glob) in [(&mut transcripts, "projects/*"), (&mut docs, "projects/*/memory/*.md")] {
            let g = format!("{}/{glob}", slashed(&dir));
            if !list.contains(&g) {
                list.push(g);
            }
        }
    }
    (transcripts, docs)
}

/// The paths a glob (`*` within a segment, `**` across) names, walking from its literal prefix.
pub fn expand_glob(pattern: &str) -> Vec<PathBuf> {
    let full = slashed(&expand_home(pattern));
    let segs: Vec<&str> = full.split('/').collect();
    let lit = segs.iter().take_while(|s| !s.contains('*')).count();
    let base = segs[..lit].join("/");
    let base = if base.is_empty() { "/".to_string() } else { base };
    if lit == segs.len() {
        return if Path::new(&base).exists() { vec![PathBuf::from(base)] } else { Vec::new() };
    }
    let deep = segs[lit..].contains(&"**");
    let mut out = Vec::new();
    let mut stack = vec![(PathBuf::from(&base), 0usize)];
    let max_depth = if deep { 12 } else { segs.len() - lit };
    while let Some((dir, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for e in entries.flatten() {
            let path = e.path();
            let name = e.file_name();
            if name.to_string_lossy().starts_with('.') {
                continue;
            }
            let s = slashed(&path);
            if glob_match(&full, &s) {
                out.push(path.clone());
                if out.len() >= MAX_FILES {
                    return out;
                }
            }
            if depth + 1 < max_depth && e.file_type().is_ok_and(|t| t.is_dir()) {
                stack.push((path, depth + 1));
            }
        }
    }
    out.sort();
    out
}

fn mtime(meta: &std::fs::Metadata) -> String {
    let ms = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64);
    Ts::from_unix_ms(ms.unwrap_or(0)).to_string()
}

impl<'a> Indexer<'a> {
    pub fn new(db: SearchDb, cfg: &'a Config) -> Result<Indexer<'a>> {
        let deny = deny_list(&db)?;
        let keys = crate::domain::item_key::ItemKeys::with(cfg, &db.item_keys()?);
        Ok(Indexer {
            db,
            ctx: Ctx::new(cfg, keys),
            deny,
            until: None,
            wrote: false,
            cut: false,
            left: Vec::new(),
            build: None,
        })
    }

    /// Left out by `[search] exclude`, and always the files beside loom's database (the board's token) and the
    /// user config directory, whatever the globs name.
    fn excluded(&self, path: &str) -> bool {
        let p = Path::new(path);
        let real = |d: &Path| std::fs::canonicalize(d).unwrap_or_else(|_| d.to_path_buf());
        let beside = |db: Option<PathBuf>| db.and_then(|d| d.parent().map(real));
        let data = [beside(self.db.file()), beside(self.ctx.cfg.store.db_path().ok())];
        let dir = p.parent().map(real);
        if data.iter().flatten().any(|d| dir.as_deref() == Some(d.as_path())) {
            return true;
        }
        if crate::config::Config::user_dir().is_some_and(|d| real(p).starts_with(real(&d))) {
            return true;
        }
        let path = if cfg!(windows) { path.replace('\\', "/") } else { path.to_string() };
        self.ctx.cfg.search.exclude.iter().any(|g| glob_match(&slashed(&expand_home(g)), &path))
    }

    /// Writes the changed docs in transactions of at most `BATCH_CHUNKS` chunks; denied keys and targets are left
    /// out. Past a reader's deadline the rest is left, and the page is marked cut (the pass's first batch always runs).
    fn put(&mut self, docs: Vec<NewDoc>) -> Result<usize> {
        let docs: Vec<NewDoc> =
            docs.into_iter().filter(|d| !self.deny.contains(&d.key) && !self.deny.contains(&d.target)).collect();
        let mut rest = self.db.changed(docs)?.into_iter();
        let mut changed = 0;
        loop {
            let (mut batch, mut chunks) = (Vec::new(), 0);
            while chunks < BATCH_CHUNKS
                && let Some(d) = rest.next()
            {
                chunks += d.chunks.len();
                batch.push(d);
            }
            if batch.is_empty() {
                break;
            }
            if self.wrote && self.until.is_some_and(|t| Instant::now() >= t) {
                self.cut = true;
                self.left = batch.into_iter().chain(rest).collect();
                break;
            }
            changed += self.db.put(&batch)?;
            self.wrote = true;
        }
        Ok(changed)
    }

    /// loom's rows: everything on the first pass, then what the events since the cursor dirtied.
    pub fn loom_pass(&mut self) -> Result<Pass> {
        self.loom_pass_until(None)
    }

    /// As `loom_pass`, a page of events at a time, each page's cursor moved after its rows; with `until`, a page
    /// the last one says would end past it is left for later (the first always runs).
    pub fn loom_pass_until(&mut self, until: Option<Instant>) -> Result<Pass> {
        // A forget since the last pass keeps its doc out of this one.
        self.deny = deny_list(&self.db)?;
        (self.until, self.wrote, self.cut) = (until, false, false);
        self.left.clear();
        let pass = self.loom_pages();
        self.until = None;
        pass
    }

    fn loom_pages(&mut self) -> Result<Pass> {
        let until = self.until;
        let stored: Option<i64> = self.db.meta(CURSOR)?.and_then(|c| c.parse().ok());
        let mut pass = Pass::default();
        if let Some(cursor) = stored {
            // Built meanwhile (a reindex elsewhere): a first build this indexer had under way is moot.
            self.build = None;
            let mut next = cursor;
            let mut took: Option<Duration> = None;
            loop {
                if let (Some(t), Some(d)) = (until, took)
                    && Instant::now() + d > t
                {
                    break;
                }
                let start = Instant::now();
                let page = self.db.events_after(next, EVENT_PAGE)?;
                let Some(last) = page.last().map(|e| e.seq) else { break };
                let mut dirty = Dirty::default();
                for e in &page {
                    dirty.add(e);
                }
                pass += self.rebuild(dirty)?;
                if self.cut {
                    return Ok(pass);
                }
                next = last;
                self.db.set_meta(CURSOR, &next.to_string())?;
                took = Some(start.elapsed());
                if page.len() < EVENT_PAGE {
                    break;
                }
            }
        } else {
            // Built once from every row; the cursor is stored even at an empty log, so readers know it was built.
            // Rows changed after `next` are rebuilt by the pages that follow, so docs read before a cut stay good.
            let (next, docs) = match self.build.take() {
                Some(b) => b,
                None => {
                    let next = self.db.last_seq()?;
                    let mut dirty = Dirty::default();
                    dirty.work.extend(self.db.all_ids(AllIds::Work)?);
                    dirty.decisions.extend(self.db.all_ids(AllIds::Decision)?);
                    dirty.mistakes.extend(self.db.all_ids(AllIds::Mistake)?);
                    dirty.prs.extend(self.db.all_ids(AllIds::Pr)?);
                    dirty.sessions.extend(self.db.all_ids(AllIds::Session)?);
                    dirty
                        .messages
                        .extend(self.db.all_ids(AllIds::Message)?.iter().filter_map(|s| s.parse::<i64>().ok()));
                    // An index never built holds none of the gone keys.
                    (next, self.gather(&dirty)?.0)
                }
            };
            pass.docs += self.put(docs)?;
            if self.cut {
                self.build = Some((next, std::mem::take(&mut self.left)));
                return Ok(pass);
            }
            self.db.set_meta(CURSOR, &next.to_string())?;
        }
        let since = self.db.meta(GH_THREAD_AT)?;
        let (prs, commits, newest) = self.db.threads_since(since.as_deref())?;
        let mut docs = Vec::new();
        for url in prs {
            docs.extend(sources::pr(&self.db, &self.ctx, &url)?);
        }
        docs.extend(commits.iter().map(|c| sources::commit(&self.ctx, c)));
        pass.docs += self.put(docs)?;
        if let Some(n) = newest.filter(|_| !self.cut) {
            self.db.set_meta(GH_THREAD_AT, &n)?;
        }
        Ok(pass)
    }

    fn rebuild(&mut self, d: Dirty) -> Result<Pass> {
        let mut pass = Pass::default();
        let (docs, gone) = self.gather(&d)?;
        pass.docs += self.put(docs)?;
        if !self.cut {
            pass.removed += self.db.remove(&gone)?;
        }
        Ok(pass)
    }

    /// The docs of every dirty row, and the keys of those that went.
    fn gather(&self, d: &Dirty) -> Result<(Vec<NewDoc>, Vec<String>)> {
        let mut docs = Vec::new();
        let mut gone = Vec::new();
        for id in &d.work {
            let (ds, g) = sources::work(&self.db, &self.ctx, id)?;
            docs.extend(ds);
            gone.extend(g);
        }
        for id in &d.decisions {
            docs.extend(sources::decision(&self.db, &self.ctx, id)?);
        }
        for id in &d.mistakes {
            docs.extend(sources::mistake(&self.db, &self.ctx, id)?);
        }
        for url in &d.prs {
            docs.extend(sources::pr(&self.db, &self.ctx, url)?);
        }
        for seq in &d.messages {
            docs.extend(sources::message(&self.db, &self.ctx, *seq)?);
        }
        for id in &d.sessions {
            let titles: Vec<String> = self.db.meta(&format!("{TITLE_PREFIX}{id}"))?.into_iter().collect();
            docs.extend(sources::session(&self.db, &self.ctx, id, &titles)?);
        }
        Ok((docs, gone))
    }

    /// Transcripts and docs whose size or mtime moved; `now` decides which open turns are closed. The caller holds
    /// the writer turn.
    pub fn files_pass(&mut self, now: Ts) -> Result<Pass> {
        self.deny = deny_list(&self.db)?;
        let mut pass = Pass::default();
        let mut seen: BTreeSet<String> = BTreeSet::new();
        let (transcripts, docs) = sources_of(&self.ctx.cfg.search);
        let mut roots: Vec<PathBuf> = transcripts.iter().flat_map(|g| expand_glob(g)).filter(|p| p.is_dir()).collect();
        // The same folder named twice (a configured glob and its account) is read once.
        roots.sort();
        roots.dedup();
        for root in roots {
            let mains = expand_glob(&format!("{}/*.jsonl", root.display()));
            let subs = expand_glob(&format!("{}/*/subagents/agent-*.jsonl", root.display()));
            for (path, log) in
                mains.into_iter().map(|p| (p, Log::Main)).chain(subs.into_iter().map(|p| (p, Log::Subagent)))
            {
                let s = path.display().to_string();
                if self.excluded(&s) {
                    continue;
                }
                seen.insert(s);
                pass += self.transcript(&path, log, now)?;
            }
        }
        let mut docs: Vec<PathBuf> = docs.iter().flat_map(|g| expand_glob(g)).collect();
        docs.sort();
        docs.dedup();
        for path in docs {
            let s = path.display().to_string();
            let text =
                path.extension().and_then(|e| e.to_str()).is_some_and(|e| matches!(e, "md" | "markdown" | "txt"));
            if self.excluded(&s) || !path.is_file() || !text {
                continue;
            }
            seen.insert(s);
            pass += self.markdown(&path)?;
        }
        for src in self.db.sources()? {
            if !seen.contains(&src.path) && !Path::new(&src.path).exists() {
                if src.path.ends_with(".md") {
                    let keys = self.db.keys_with_prefix(&format!("doc:{}#", src.path))?;
                    pass.removed += self.db.remove(&keys)?;
                }
                self.db.drop_source(&src.path)?;
            }
        }
        self.db.set_meta(FILES_AT, &now.to_string())?;
        Ok(pass)
    }

    fn transcript(&mut self, path: &Path, log: Log, now: Ts) -> Result<Pass> {
        let Ok(meta) = std::fs::metadata(path) else { return Ok(Pass::default()) };
        let s = path.display().to_string();
        let (size, mt) = (meta.len() as i64, mtime(&meta));
        let old = self.db.source(&s)?;
        let quiet = mt.parse::<Ts>().is_ok_and(|m| now.secs_since(m) >= QUIET.as_secs() as i64);
        let (from_off, from_line) = match &old {
            Some(o) if o.size == size && o.mtime == mt && (o.done_off >= size || !quiet) => return Ok(Pass::default()),
            Some(o) if size >= o.done_off => (o.done_off, o.done_line),
            _ => (0, 0),
        };
        let (session_id, agent_id) = match log {
            Log::Main => (path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(), None),
            Log::Subagent => {
                let session = path.parent().and_then(Path::parent).and_then(Path::file_name);
                let agent = path.file_stem().map(|s| s.to_string_lossy().trim_start_matches("agent-").to_string());
                (session.map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(), agent)
            }
        };
        let run = match &agent_id {
            Some(a) => self.db.run_by_agent(a)?,
            None => None,
        };
        let src = transcript::Source {
            path,
            log,
            session_id: &session_id,
            agent_id: agent_id.as_deref(),
            run: run.as_ref(),
            from_off,
            from_line,
            quiet,
        };
        let scan = match transcript::scan(&self.ctx, &src) {
            Ok(s) => s,
            Err(e) => {
                crate::errln!("loom search: {s}: {e}");
                return Ok(Pass::default());
            }
        };
        let mut pass = Pass { files: 1, ..Default::default() };
        pass.docs += self.put(scan.docs)?;
        if let Some(t) = scan.titles.last() {
            self.db.set_meta(&format!("{TITLE_PREFIX}{session_id}"), t)?;
            let titles = vec![t.clone()];
            let doc = sources::session(&self.db, &self.ctx, &session_id, &titles)?;
            pass.docs += self.put(doc.into_iter().collect())?;
        }
        self.db.set_source(&SourceRow {
            path: s,
            size,
            mtime: mt,
            done_off: scan.done_off,
            done_line: scan.done_line,
        })?;
        Ok(pass)
    }

    fn markdown(&mut self, path: &Path) -> Result<Pass> {
        let Ok(meta) = std::fs::metadata(path) else { return Ok(Pass::default()) };
        let s = path.display().to_string();
        let (size, mt) = (meta.len() as i64, mtime(&meta));
        if self.db.source(&s)?.is_some_and(|o| o.size == size && o.mtime == mt) {
            return Ok(Pass::default());
        }
        let mut pass = Pass { files: 1, ..Default::default() };
        let content =
            if meta.len() <= DOC_FILE_CAP { std::fs::read_to_string(path).unwrap_or_default() } else { String::new() };
        let new = docs::docs(&self.ctx, path, &content, &mt);
        let keep: HashSet<String> = new.iter().map(|d| d.key.clone()).collect();
        let stale: Vec<String> =
            self.db.keys_with_prefix(&format!("doc:{s}#"))?.into_iter().filter(|k| !keep.contains(k)).collect();
        pass.removed += self.db.remove(&stale)?;
        pass.docs += self.put(new)?;
        self.db.set_source(&SourceRow { path: s, size, mtime: mt, done_off: size, done_line: 0 })?;
        Ok(pass)
    }

    pub fn mark(&mut self, now: Ts) -> Result<()> {
        self.db.set_meta(INDEXED_AT, &now.to_string())
    }

    /// One loom pass and one file pass, then the `indexed_at` mark.
    pub fn once(&mut self, now: Ts) -> Result<Pass> {
        let mut pass = self.loom_pass()?;
        pass += self.files_pass(now)?;
        self.db.set_meta(INDEXED_AT, &now.to_string())?;
        Ok(pass)
    }
}

/// What `forget` did: the docs removed, how many keys and targets are kept out now, and whether their text is
/// already gone from the files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Forgot {
    pub removed: usize,
    pub denied: usize,
    pub scrub: Scrub,
}

/// Takes `target` and every doc a click on it opens out of the index at `path`, its text with them, and keeps them
/// out from now on; on the writer turn, so no pass is half way through putting it back.
pub fn forget(path: &Path, target: &str) -> Result<Forgot> {
    let _turn = super::fresh::Writer::take(path, Duration::from_secs(30))?.ok_or_else(|| {
        crate::error::Error::refused("another process is writing the search index; try again in a moment")
    })?;
    let mut db = SearchDb::open(path, false)?;
    let keys = db.keys_for(target)?;
    let mut deny: Vec<String> = db.meta(DENY)?.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    for k in keys.iter().map(String::as_str).chain([target]) {
        if !deny.iter().any(|d| d == k) {
            deny.push(k.to_string());
        }
    }
    let (removed, scrub) = db.forget(&keys, DENY, &serde_json::to_string(&deny)?)?;
    Ok(Forgot { removed, denied: deny.len(), scrub })
}

/// Set once this version of loom has scrubbed the files of what was forgotten before it scrubbed on forget.
const DENY_SCRUBBED: &str = "search.deny_scrubbed";

/// What earlier versions of loom left in the files, cleared once: logged queries that may hold a secret, and the
/// words of docs they forgot, which linger in old FTS segments (the keeper's next pass merges them out). The text
/// those versions freed stays in free pages until SQLite reuses them.
pub fn upgrade(db: &mut SearchDb) -> Result<()> {
    db.scrub_log()?;
    if db.meta(DENY_SCRUBBED)?.is_none() {
        if !deny_list(db)?.is_empty() && db.meta(SCRUB_PENDING)?.is_none() {
            db.set_meta(SCRUB_PENDING, "merge")?;
        }
        db.set_meta(DENY_SCRUBBED, "1")?;
    }
    Ok(())
}

/// The keys and targets `loom search forget` keeps out.
fn deny_list(db: &SearchDb) -> Result<HashSet<String>> {
    Ok(db
        .meta(DENY)?
        .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
        .unwrap_or_default()
        .into_iter()
        .collect())
}

#[derive(Default)]
struct Dirty {
    work: BTreeSet<String>,
    decisions: BTreeSet<String>,
    mistakes: BTreeSet<String>,
    prs: BTreeSet<String>,
    messages: BTreeSet<i64>,
    sessions: BTreeSet<String>,
}

impl Dirty {
    fn add(&mut self, e: &crate::store::search::EventRef) {
        if let Some(w) = &e.work_id {
            self.work.insert(w.clone());
        }
        if let Some(d) = &e.decision_id {
            self.decisions.insert(d.clone());
        }
        let subject = e.subject.clone().unwrap_or_default();
        match e.kind.split('.').next().unwrap_or("") {
            "decision" if subject.starts_with("D-") => {
                self.decisions.insert(subject);
            }
            // A moved item's docs title it by its label: rebuilding them shows the label now.
            "work" if e.kind == crate::domain::event::ty::WORK_REKEYED => {
                self.work.insert(subject);
            }
            "mistake" if subject.starts_with("MK-") => {
                self.mistakes.insert(subject);
            }
            "pr" if subject.contains("/pull/") => {
                self.prs.insert(subject);
            }
            "msg" if e.kind == "msg.sent" => {
                self.messages.insert(e.seq);
            }
            "session" => {
                if let Some(s) = &e.session_id {
                    self.sessions.insert(s.clone());
                }
            }
            _ => {}
        }
    }
}

/// Chunks shorter than this are found by their words only.
const EMBED_MIN_CHARS: usize = 40;
pub const MODEL_KEY: &str = "search.model";
const EMBED_BATCH: usize = 8;
/// Between backfill batches, so the backfill stays near one core at a low priority.
const EMBED_PAUSE: Duration = Duration::from_millis(30);
const INDEX_EVERY: Duration = Duration::from_secs(5);
/// How often the keeper counts the vectors again, for a loom from before the counts were kept.
const RECOUNT_EVERY: Duration = Duration::from_secs(3600);
/// The keeper's slice while it builds an index never built: longer than a reader's, as nobody can search it yet.
pub const BUILD_SLICE: Duration = Duration::from_secs(1);

/// A doc's first chunk counts its title too, so an item with no body still has a meaning.
fn worth_embedding(title: &str, body: &str, n: i64) -> bool {
    let title = if n == 0 { title.trim().chars().count() } else { 0 };
    body.trim().chars().count() + title >= EMBED_MIN_CHARS
}

/// The text a chunk is embedded as: its doc's title and kind as a header (not stored), then the chunk.
pub fn embed_text(d: &DocRow, body: &str) -> String {
    format!("{} · {}:\n{body}", d.title, d.kind)
}

/// Embeds up to one batch of waiting chunks, stepping aside while a query waits, and stores them on the writer turn
/// of `turn`'s index when given; returns how many it stored.
pub fn embed_step(db: &mut SearchDb, e: &dyn Passages, turn: Option<&Path>) -> Result<usize> {
    if db.meta(MODEL_KEY)?.as_deref() != Some(MODEL_ID) {
        db.reset_embeddings()?;
        db.set_meta(MODEL_KEY, MODEL_ID)?;
    }
    let pending = db.pending_embed(EMBED_BATCH)?;
    if pending.is_empty() {
        return Ok(0);
    }
    let docs: HashMap<i64, DocRow> =
        db.docs(&pending.iter().map(|p| p.doc_id).collect::<Vec<_>>())?.into_iter().map(|d| (d.id, d)).collect();
    let chunks: HashMap<i64, ChunkRow> =
        db.chunks(&pending.iter().map(|p| p.chunk_id).collect::<Vec<_>>())?.into_iter().map(|c| (c.id, c)).collect();
    let mut out = Vec::with_capacity(pending.len());
    for p in &pending {
        while e.queries_waiting() {
            std::thread::sleep(Duration::from_millis(2));
        }
        let body = match (docs.get(&p.doc_id), chunks.get(&p.chunk_id)) {
            (Some(d), Some(c)) => engine::chunk_body(db, d, c)?.map(|b| (d, b)),
            _ => None,
        };
        let n = chunks.get(&p.chunk_id).map(|c| c.n).unwrap_or(0);
        let blob = match body {
            Some((d, b)) if worth_embedding(&d.title, &b, n) => to_blob(&e.passage(&embed_text(d, &b))?),
            _ => Vec::new(),
        };
        out.push((p.chunk_id, blob));
    }
    let _turn = match turn {
        Some(path) => match super::fresh::Writer::take(path, super::fresh::WAIT)? {
            Some(t) => Some(t),
            None => return Ok(0),
        },
        None => None,
    };
    // A reindex while these were embedding gave their chunk ids to other text.
    let still: HashSet<i64> = db
        .chunks(&out.iter().map(|(id, _)| *id).collect::<Vec<_>>())?
        .into_iter()
        .filter(|c| chunks.get(&c.id).is_some_and(|was| was.text == c.text && was.doc_id == c.doc_id))
        .map(|c| c.id)
        .collect();
    out.retain(|(id, _)| still.contains(id));
    db.set_embeddings(&out)?;
    Ok(out.len())
}

/// One keeper pass: loom's rows a slice at a time until caught up, then the files on the turn when due, then a
/// scrub a forget left pending, then the `indexed_at` mark.
fn keeper_pass(ix: &mut Indexer<'_>, path: &Path, files: bool, now: Ts, state: &KeeperState) -> Result<()> {
    ix.rows_in_slices(path, BUILD_SLICE, &|| state.stopping())?;
    if files && let Some(_turn) = super::fresh::Writer::take(path, super::fresh::WAIT)? {
        ix.files_pass(now)?;
    }
    if ix.db.meta(SCRUB_PENDING)?.is_some()
        && let Some(_turn) = super::fresh::Writer::take(path, super::fresh::WAIT)?
    {
        let pending = ix.db.scrub(false)? == Scrub::Pending;
        if state.note_scrub(pending) {
            crate::errln!("loom: search forget: open readers still hold the WAL; the scrub is tried again each pass");
        }
    }
    ix.mark(now)
}

impl Indexer<'_> {
    /// loom's rows on the writer turn, a slice at a time until caught up; returns how many slices it took.
    /// An index never built goes on in `build`-long slices back to back with no pause, as no reader catches up an
    /// index never built; a built one in `KEEPER_SLICE` turns with a pause after each, so a waiting reader gets in.
    /// Either way the commits leave the write lock free for hooks once they have held it `HOLD_BUDGET`.
    pub fn rows_in_slices(&mut self, path: &Path, build: Duration, stop: &dyn Fn() -> bool) -> Result<usize> {
        let mut slices = 0;
        loop {
            let built = {
                let Some(_turn) = super::fresh::Writer::take(path, super::fresh::WAIT)? else { break };
                let built = self.db.meta(CURSOR)?.is_some();
                let slice = if built { super::fresh::KEEPER_SLICE } else { build };
                self.loom_pass_until(Some(Instant::now() + slice))?;
                slices += 1;
                built
            };
            let done = match self.db.meta(CURSOR)?.and_then(|c| c.parse::<i64>().ok()) {
                Some(c) => self.db.behind(c, 1)?.0 == 0,
                None => false,
            };
            if done || stop() {
                break;
            }
            if built {
                std::thread::sleep(super::fresh::KEEPER_YIELD);
            }
        }
        Ok(slices)
    }
}

/// The keeper's indexer thread at a low priority until `state` stops it: loom rows every 5 s, files (unless `files`
/// is false) every 10 s, and the embedding backfill between passes.
pub fn run(
    path: PathBuf,
    cfg: Config,
    files: bool,
    clock: Box<dyn Clock>,
    embedder: Option<Arc<Embedder>>,
    state: &KeeperState,
) {
    background_thread();
    let db = match SearchDb::open(&path, false) {
        Ok(db) => db,
        Err(e) => {
            crate::errln!("loom: search index: {}", e.message);
            return;
        }
    };
    let mut ix = match Indexer::new(db, &cfg) {
        Ok(ix) => ix,
        Err(e) => {
            crate::errln!("loom: search index: {}", e.message);
            return;
        }
    };
    if let Err(e) = upgrade(&mut ix.db) {
        crate::errln!("loom: search index: {}", e.message);
    }
    let mut tick: u64 = 0;
    let mut last: Option<Instant> = None;
    let mut embed_error: Option<String> = None;
    let mut counted: Option<Instant> = None;
    while !state.stopping() {
        if last.is_none_or(|t| t.elapsed() >= INDEX_EVERY) {
            last = Some(Instant::now());
            let now = clock.now();
            let r = keeper_pass(&mut ix, &path, files && tick.is_multiple_of(2), now, state);
            if let Err(e) = r {
                crate::errln!("loom: search index: {}", e.message);
            }
            tick += 1;
        }
        let mut embedded = 0;
        if let Some(e) = embedder.as_deref().filter(|e| e.available()) {
            match embed_step(&mut ix.db, e, Some(&path)) {
                Ok(n) => {
                    embedded = n;
                    embed_error = None;
                }
                Err(err) if embed_error.as_deref() != Some(err.message.as_str()) => {
                    crate::errln!("loom: meaning search: {}", err.message);
                    embed_error = Some(err.message);
                }
                Err(_) => {}
            }
        }
        // Every answer's footer reads these: counted once a write dropped them, and again hourly, as a loom from
        // before they were kept writes vectors without moving them.
        let recount = counted.is_none_or(|t| t.elapsed() >= RECOUNT_EVERY);
        match ix.db.keep_embed_counts(recount) {
            Ok(()) if recount => counted = Some(Instant::now()),
            Ok(()) => {}
            Err(e) => crate::errln!("loom: search index: {}", e.message),
        }
        if embedded > 0 {
            std::thread::sleep(EMBED_PAUSE);
        } else {
            if let Some(e) = &embedder {
                e.unload_if_idle(IDLE_UNLOAD);
            }
            let wait = last.map(|t| INDEX_EVERY.saturating_sub(t.elapsed())).unwrap_or_default();
            super::fresh::nap(wait.max(Duration::from_millis(200)), state);
        }
    }
}

#[cfg(test)]
mod account_tests {
    use super::*;

    /// Every Claude account folder's transcripts and memories are read, whichever the config names.
    #[test]
    fn every_account_folder_is_searched() {
        let home = std::env::temp_dir().join(format!("loom-accounts-{}", std::process::id()));
        for d in [".claude/projects/-w", ".claude-work/projects/-w", ".claude-old", ".config/projects/-w"] {
            std::fs::create_dir_all(home.join(d)).unwrap();
        }
        let found = account_dirs(&format!("{}/.claude*", home.display()));
        assert_eq!(found, vec![home.join(".claude"), home.join(".claude-work")], "only folders with projects");
        let cfg = crate::config::SearchConfig {
            transcripts: vec![format!("{}/.claude-work/projects/*", home.display())],
            accounts: Some(format!("{}/.claude*", home.display())),
            ..Default::default()
        };
        let (transcripts, docs) = sources_of(&cfg);
        assert_eq!(transcripts.len(), 2, "the configured one is not read twice: {transcripts:?}");
        assert!(transcripts.iter().any(|t| t.contains("/.claude/projects/*")));
        assert!(docs.iter().any(|d| d.ends_with(".claude-work/projects/*/memory/*.md")));
        let none = crate::config::SearchConfig::default();
        assert_eq!(sources_of(&none).0, Vec::<String>::new(), "unset, only what is configured");
        let _ = std::fs::remove_dir_all(&home);
    }
}
