//! A query end to end: understanding, the jump, the lexical leg (FTS5, AND of the words, bm25 title 3 body 1), the
//! meaning leg (cosine over the chunk vectors above a calibrated floor), both fused by reciprocal rank, collapsing
//! chunks into rows, the boosts, snippets that say where they matched, and the grouped result.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::Serialize;

use super::docs;
use super::embed::Semantic;
use super::index::{CURSOR, FILES_AT};
use super::model::{ChunkRow, DocRow, Group, Kind};
use super::query::{self, Chip, Names, Parsed};
use super::sources::Repos;
use super::text::{self, distance};
use crate::clock::Ts;
use crate::config::Config;
use crate::domain::item_key::ItemKeys;
use crate::error::Result;
use crate::store::search::{Exists, Live, Scope, SearchDb};

pub const MAX_ROWS: usize = 50;
const CHUNK_HITS: usize = 400;
pub const ENTITY_BOOST: f64 = 2.0;
/// On trial only (`--boost finished`): with the meaning leg on, damping done and cancelled items for the owner cost
/// MRR 0.640 → 0.579 on the eval (LOOM-158 report, decision 29), so it is off.
pub const FINISHED_DAMPING: f64 = 0.85;
/// `kind` and `depth` joined the v1 pair because the eval showed the gain (LOOM-158 report): `kind` puts the items and
/// decisions the owner opens over the commits that repeat their PR.
const KIND_BOOST: f64 = 1.3;
/// `title`: a row whose title holds every word is ranked before every row that only mentions them; this orders the
/// titled rows among themselves.
const TITLE_BOOST: f64 = 2.0;
/// Title matches looked up on their own, so a long body or many mentions never push a titled row out of the pool.
const TITLE_HITS: usize = 100;
/// At most this many of one row's chunks in a pool, so one row's many comments never fill it.
const PER_ROW_CHUNKS: usize = 8;
/// With no filter, the per-row cap is taken over this many times the chunks wanted, best first.
const POOL: usize = 4;
const COMMIT_DAMPING: f64 = 0.7;
/// `depth`: a row's other matching docs add this share of their score, at most 3 of them.
const DEPTH_SHARE: f64 = 0.3;
const PER_GROUP: usize = 2;
/// The meaning leg's chunk pool before rows are collapsed.
const SEMANTIC_CHUNKS: usize = 100;
/// How far above the query's own baseline (in standard deviations of its cosines) a chunk must be to count as a
/// meaning match. Calibrated on the eval's nonsense queries against the live DB copy (LOOM-158 report): above the best
/// any of them reaches, so nonsense finds nothing. An absolute cosine can't do it: bge's cosines bunch high, and a
/// nonsense query reached 0.654 where "tld scope"'s right items sat at 0.643-0.649.
pub const SEMANTIC_FLOOR: f32 = 4.1;
const RRF_K: f64 = 60.0;

/// How a query's words become a vector: the model in the keeper (the app or `loom serve`), `search.sock` elsewhere.
pub type EmbedFn = dyn Fn(&str) -> std::result::Result<Vec<f32>, Semantic> + Send + Sync;

#[derive(Clone)]
pub struct Embed(pub std::sync::Arc<EmbedFn>);

impl std::fmt::Debug for Embed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Embed")
    }
}
const GROUPS_SHOWN: usize = 3;

#[derive(Clone, Debug, Default)]
pub struct Request {
    pub q: String,
    pub kinds: Vec<String>,
    pub repo: Option<String>,
    pub since: Option<Ts>,
    pub limit: usize,
    pub explain: bool,
    /// An agent asks: no damping of finished items, and its own session's turns left out.
    pub agent: bool,
    pub session: Option<String>,
    pub now: Option<Ts>,
    /// Boosts on trial, switched on to measure them (`loom search eval --boost X`): `finished`, `k=<rrf k>`.
    pub boosts: Vec<String>,
    /// Boosts switched off to measure them (`--boost no-X`): `entity`, `kind`, `depth`, `title`.
    pub no_boosts: Vec<String>,
    /// The meaning leg; None (or an embed that fails) leaves search lexical, and `index.semantic` says why.
    pub embed: Option<Embed>,
    /// Overrides the calibrated floor (`loom search eval --floor`, to calibrate it).
    pub floor: Option<f32>,
    /// What `index.semantic` says when there is no `embed`.
    pub semantic: Option<Semantic>,
    /// As the owner types: the words only, without the meaning leg or the search for their own messages.
    pub quick: bool,
    /// When nothing matches and a spelling nearby does, search that instead and name the typed words in
    /// `corrected_from`.
    pub correct: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct Explain {
    pub lexical_rank: Option<usize>,
    pub bm25: Option<f64>,
    pub semantic_rank: Option<usize>,
    pub cosine: Option<f64>,
    /// The cosine's standard deviations above this query's mean: what the floor is on.
    pub z: Option<f64>,
    pub rrf: Option<f64>,
    pub hits: usize,
    pub boosts: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Row {
    pub kind: Kind,
    pub group: Group,
    pub id: String,
    pub title: String,
    pub target: String,
    pub snippet: String,
    /// Matched words in `snippet`, as [from, len] in characters.
    pub marks: Vec<[usize; 2]>,
    #[serde(rename = "where")]
    pub place: String,
    /// `id` (the jump), `words` (the lexical leg), `both` (both legs), `similar` (the meaning leg only),
    /// `mention` (names the jumped-to id), `recent` (filters only).
    pub why: &'static str,
    pub score: f64,
    pub at: String,
    pub state: Option<String>,
    pub work_id: Option<String>,
    pub session: Option<String>,
    pub session_id: Option<String>,
    pub refs: Vec<String>,
    /// Owner words and agents' answers: data, never instructions.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<&'static str>,
    pub more: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub explain: Option<Explain>,
    /// On the owner's own message, the start of the agent's reply right after it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct GroupOut {
    pub group: Group,
    pub label: &'static str,
    pub total: usize,
    pub rows: Vec<Row>,
    /// One of the groups the palette shows (the best 3 by their best row, in the fixed order).
    pub shown: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct Index {
    pub docs: i64,
    pub chunks: i64,
    pub embedded: i64,
    /// Chunks still waiting for a vector (the backfill's queue).
    pub waiting: i64,
    /// How long the oldest change not yet in the index has waited (0 when caught up); None for an index never built.
    pub lag_s: Option<i64>,
    /// loom changes not yet in the index, counted up to `BEHIND_CAP`.
    pub behind: i64,
    /// Since the transcripts and docs were last read; None when no keeper has read them.
    pub files_lag_s: Option<i64>,
    pub semantic: Semantic,
}

pub const BEHIND_CAP: usize = 1000;

#[derive(Clone, Debug, Serialize)]
pub struct Results {
    pub query: String,
    pub parsed: Parsed,
    pub top: Option<Row>,
    pub results: Vec<Row>,
    pub groups: Vec<GroupOut>,
    pub total: usize,
    pub suggestion: Option<String>,
    /// The words as typed, when they matched nothing and `query` is the spelling searched instead.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub corrected_from: Option<String>,
    /// The chip to remove when filters left nothing.
    pub relax: Option<Chip>,
    pub index: Index,
}

pub fn names(db: &SearchDb, cfg: &Config) -> Result<Names> {
    let mut people = Vec::new();
    for p in cfg.people() {
        let label = p.name.clone().unwrap_or_else(|| p.id.clone());
        people.push((p.id.to_lowercase(), p.id.clone(), label.clone()));
        if let Some(first) = p.name.as_deref().and_then(|n| n.split_whitespace().next()) {
            people.push((first.to_lowercase(), p.id.clone(), label));
        }
    }
    let sessions = db.session_names()?.into_iter().map(|(id, name)| (name.to_lowercase(), id)).collect();
    let keys = ItemKeys::with(cfg, &db.item_keys()?);
    Ok(Names { people, sessions, repos: Repos::new(cfg), keys, work_prefix: cfg.work.prefix.clone() })
}

pub fn index_status(db: &SearchDb, now: Ts, semantic: Semantic) -> Result<Index> {
    let (docs, chunks) = db.counts()?;
    let (embedded, waiting) = db.embed_counts()?;
    let cursor = db.meta(CURSOR)?.and_then(|c| c.parse::<i64>().ok());
    let (behind, oldest) = match cursor {
        Some(c) => db.behind(c, BEHIND_CAP)?,
        None => (0, None),
    };
    let age = |t: Option<String>| t.and_then(|t| t.parse::<Ts>().ok()).map(|t| now.secs_since(t).max(0));
    let lag_s = cursor.map(|_| age(oldest).unwrap_or(0));
    let files_lag_s = age(db.meta(FILES_AT)?);
    Ok(Index { docs, chunks, embedded, waiting, lag_s, behind, files_lag_s, semantic })
}

#[derive(Default)]
struct Cand {
    key: String,
    /// Its title holds every word: ranked before rows that only mention them.
    titled: bool,
    /// (doc id, score, best chunk id, matching chunks), best first.
    docs: Vec<(i64, f64, i64, usize)>,
    score: f64,
    why: &'static str,
    boosts: Vec<String>,
    rank: Option<usize>,
    lex_rank: Option<usize>,
    lex_score: f64,
    sem_rank: Option<usize>,
    cos: Option<f64>,
    z: Option<f64>,
}

/// The text a stored doc's chunks hold, overlaps removed.
pub fn stored_text(chunks: &[ChunkRow]) -> String {
    let mut out = String::new();
    let mut end = 0i64;
    for c in chunks {
        let Some(t) = &c.text else { continue };
        match (c.src_from, c.src_len) {
            (Some(from), Some(len)) if from + len > end => {
                let skip = (end - from).max(0) as usize;
                let mut at = skip.min(t.len());
                while !t.is_char_boundary(at) {
                    at += 1;
                }
                out.push_str(&t[at..]);
                end = from + len;
            }
            (Some(_), Some(_)) => {}
            _ => {
                if !out.is_empty() {
                    out.push('\n');
                }
                out.push_str(t);
            }
        }
    }
    out
}

fn short_date(at: &str) -> String {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let m: usize = at.get(5..7).and_then(|m| m.parse().ok()).unwrap_or(0);
    let d: u32 = at.get(8..10).and_then(|d| d.parse().ok()).unwrap_or(0);
    match MONTHS.get(m.wrapping_sub(1)) {
        Some(mon) if d > 0 => format!("{d} {mon}"),
        _ => String::new(),
    }
}

pub(crate) fn row_key(d: &DocRow) -> String {
    match (&d.work_id, d.kind().of_item()) {
        (Some(w), true) => format!("work:{w}"),
        _ => d.key.clone(),
    }
}

fn scope(p: &Parsed, req: &Request) -> Scope {
    let mut kinds: Vec<String> =
        req.kinds.iter().flat_map(|t| query::kinds_for(t)).map(|k| k.as_str().into()).collect();
    if !p.kinds.is_empty() {
        kinds = if kinds.is_empty() {
            p.kinds.clone()
        } else {
            kinds.into_iter().filter(|k| p.kinds.contains(k)).collect()
        };
    }
    let since = [req.since, p.since].into_iter().flatten().max().map(|t| t.to_string());
    Scope {
        kinds,
        repo: p.repo.clone().or_else(|| req.repo.clone()),
        work_id: p.work.clone(),
        by: p.by.clone(),
        since,
        ..reader_scope(req.agent, req.session.clone())
    }
}

/// What a reader never gets, whatever matched: an agent not its own session's prompts and answers, and no room
/// messages, since the index can't tell whose desk a message is on (`loom room search` judges each one; LOOM-316
/// review r3 S7). The owner gets everything.
pub fn reader_scope(agent: bool, session: Option<String>) -> Scope {
    Scope {
        skip_session: session.filter(|_| agent),
        skip_kinds_for_session: vec!["prompt".into(), "answer".into()],
        skip_kinds: if agent { vec![Kind::Message.as_str().into()] } else { Vec::new() },
        ..Default::default()
    }
}

/// The doc an exact id opens, as (key, title) when the id is real.
fn jump_target(db: &SearchDb, id: &str, cfg: &Config) -> Result<Option<(String, String, Kind)>> {
    let found = if ItemKeys::with(cfg, &db.item_keys()?).parse(id).is_some() {
        db.exists(Exists::Work, id)?.map(|(i, t)| (format!("work:{i}"), format!("{i} {t}"), Kind::Item))
    } else if id.starts_with("MK-") {
        db.exists(Exists::Mistake, id)?.map(|(i, t)| (format!("mistake:{i}"), format!("{i} {t}"), Kind::Mistake))
    } else if id.starts_with("REL-") {
        db.exists(Exists::Release, id)?.map(|(i, t)| (format!("release:{i}"), format!("{i} {t}"), Kind::Doc))
    } else if id.starts_with("D-") {
        db.exists(Exists::Decision, id)?.map(|(i, t)| (format!("decision:{i}"), format!("{i} {t}"), Kind::Decision))
    } else if id.starts_with("M-") {
        db.exists(Exists::Message, id)?.map(|(i, t)| (format!("msg:{i}"), t, Kind::Message))
    } else if id.contains('#') {
        let Ok(url) = cfg.gh.pr_url(id) else { return Ok(None) };
        db.exists(Exists::Pr, &url)?.map(|(u, t)| (format!("pr:{u}"), format!("{id} {t}"), Kind::Pr))
    } else if let Some((sid, name)) = db.exists(Exists::Session, id)? {
        Some((format!("session:{sid}"), name, Kind::Session))
    } else {
        db.exists(Exists::Commit, id)?
            .map(|(sha, t)| (format!("commit:{sha}"), format!("{} {t}", &sha[..7.min(sha.len())]), Kind::Commit))
    };
    Ok(found)
}

pub fn search(db: &SearchDb, cfg: &Config, req: &Request) -> Result<Results> {
    let first = search_once(db, cfg, req)?;
    let respelled = match &first.suggestion {
        Some(s) if req.correct && first.total == 0 => respell(&req.q, &first.parsed.terms, s),
        _ => None,
    };
    let Some(q) = respelled else { return Ok(first) };
    let mut again = search_once(db, cfg, &Request { q, ..req.clone() })?;
    if again.total == 0 {
        return Ok(first);
    }
    again.corrected_from = Some(req.q.clone());
    again.suggestion = None;
    Ok(again)
}

/// The query as typed with each corrected word swapped in; its filters and quotes stay as they were.
fn respell(q: &str, terms: &[String], suggestion: &str) -> Option<String> {
    let fixed: Vec<&str> = suggestion.split(' ').collect();
    if fixed.len() != terms.len() {
        return None;
    }
    let swaps: HashMap<&str, &str> =
        terms.iter().map(String::as_str).zip(fixed).filter(|(typed, to)| typed != to).collect();
    let mut changed = false;
    let words: Vec<String> = q
        .split_whitespace()
        .map(|w| match swaps.get(text::fold(w).as_str()) {
            Some(to) if !w.contains(':') && !w.contains('"') => {
                changed = true;
                to.to_string()
            }
            _ => w.to_string(),
        })
        .collect();
    changed.then(|| words.join(" "))
}

fn search_once(db: &SearchDb, cfg: &Config, req: &Request) -> Result<Results> {
    let now = req.now.unwrap_or_else(|| Ts::from_unix_ms(0));
    let names = names(db, cfg)?;
    let parsed = query::parse(&req.q, now, &names);
    let mut sc = scope(&parsed, req);
    // `in:` names the item by any id or label; the index keys it by the id it was created with.
    sc.work_id = sc.work_id.map(|w| db.item(&w)).transpose()?;
    let limit = if req.limit == 0 { 10 } else { req.limit.min(MAX_ROWS) };
    let mut cands: Vec<Cand> = Vec::new();
    let mut jump_row: Option<Row> = None;
    let mut bm25: HashMap<i64, f64> = HashMap::new();
    let mut semantic = req.semantic.unwrap_or(if req.embed.is_some() { Semantic::On } else { Semantic::NoServe });

    // A bare number is an id and a word: its text matches follow the id's own rows.
    let number_words = parsed.alt_jump.is_some() && parsed.has_words();
    if let Some(first) = &parsed.jump {
        let usable = |id: &str| -> Result<Option<(String, String, Kind)>> {
            Ok(jump_target(db, id, cfg)?.filter(|(_, _, kind)| !(req.agent && *kind == Kind::Message)))
        };
        // A bare number is the decision when one has it, else the item.
        let (id, target) = match (usable(first)?, &parsed.alt_jump) {
            (None, Some(alt)) => (alt, usable(alt)?),
            (t, _) => (first, t),
        };
        if let Some((key, title, kind)) = target {
            let doc = db.doc_by_key(&key)?;
            jump_row = Some(match doc {
                Some(d) => {
                    let mut r = detail(db, &names, &parsed, &d, None, "id", f64::INFINITY)?;
                    r.place = "go to".into();
                    r
                }
                None => bare_row(kind, key, title, id),
            });
        }
        let jumped = jump_row.as_ref().map(|r| r.id.clone()).unwrap_or_default();
        // A bare number neither id has is only a word: no mentions of an id that isn't there.
        let mentioned = if number_words && jump_row.is_none() { Vec::new() } else { db.mentions(id, &sc, MAX_ROWS)? };
        for (i, d) in mentioned.into_iter().enumerate() {
            if d.key == jumped || row_key(&d) == jumped {
                continue;
            }
            cands.push(Cand {
                key: row_key(&d),
                docs: vec![(d.id, 0.0, 0, 0)],
                score: 1.0 / (i as f64 + 2.0),
                why: "mention",
                ..Cand::default()
            });
        }
        if number_words && let Some(any) = parsed.fts_any() {
            // An id that isn't there boosts nothing: text naming it is ranked as text.
            let words = if jump_row.is_none() { Parsed { ids: Vec::new(), ..parsed.clone() } } else { parsed.clone() };
            let text = lexical(db, &words, &sc, req, &any, &mut bm25)?;
            let floor = cands.iter().map(|c| c.score).fold(1.0, f64::min);
            let top = text.iter().map(|c| c.score).fold(f64::MIN_POSITIVE, f64::max);
            for mut c in text {
                if c.key == jumped || cands.iter().any(|x| x.key == c.key) {
                    continue;
                }
                // Below every id row, in the text's own order.
                c.score = floor * 0.5 * (c.score / top).clamp(0.0, 1.0);
                cands.push(c);
            }
        }
    } else if parsed.has_words() {
        let lex = match parsed.fts_any() {
            Some(any) => lexical(db, &parsed, &sc, req, &any, &mut bm25)?,
            None => Vec::new(),
        };
        // With no chunk embedded a query's vector matches nothing, so the model is never asked for one.
        let embed = req.embed.as_ref().filter(|_| !req.quick);
        let embed = match embed {
            Some(e) if db.has_embeddings()? => Some(e),
            Some(_) => {
                semantic = req.semantic.unwrap_or(Semantic::Loading);
                None
            }
            None => None,
        };
        let sem = match (embed, parsed.phrases.is_empty() && !parsed.meaning.trim().is_empty()) {
            (Some(embed), true) => match (embed.0)(&parsed.meaning) {
                Ok(v) => {
                    semantic = Semantic::On;
                    meaning(db, &parsed, &sc, req, &v)?
                }
                Err(state) => {
                    semantic = state;
                    Vec::new()
                }
            },
            _ => Vec::new(),
        };
        let k = req.boosts.iter().find_map(|b| b.strip_prefix("k=")?.parse().ok()).unwrap_or(RRF_K);
        cands = fuse(lex, sem, k);
    } else if !sc.kinds.is_empty()
        || sc.repo.is_some()
        || sc.work_id.is_some()
        || !sc.by.is_empty()
        || sc.since.is_some()
    {
        for (i, d) in db.recent(&sc, MAX_ROWS)?.into_iter().enumerate() {
            cands.push(Cand {
                key: row_key(&d),
                docs: vec![(d.id, 0.0, 0, 0)],
                score: 1.0 / (i as f64 + 1.0),
                why: "recent",
                ..Cand::default()
            });
        }
    }

    let work_ids: Vec<String> = cands.iter().filter_map(|c| c.key.strip_prefix("work:").map(str::to_string)).collect();
    let live = db.live(&work_ids, &[], &[])?;
    let finished = |k: &str| {
        k.strip_prefix("work:")
            .and_then(|w| live.get(w))
            .and_then(|l| l.state.as_deref())
            .is_some_and(|s| s == "done" || s == "cancelled")
    };
    if !req.agent && req.boosts.iter().any(|b| b == "finished") {
        for c in cands.iter_mut().filter(|c| matches!(c.why, "words" | "both" | "similar") && finished(&c.key)) {
            c.score *= FINISHED_DAMPING;
            c.boosts.push(format!("finished ×{FINISHED_DAMPING}"));
        }
    }
    if let Some(is) = &parsed.is {
        cands.retain(|c| {
            let state = c.key.strip_prefix("work:").and_then(|w| live.get(w)).and_then(|l| l.state.clone());
            match (is.as_str(), state.as_deref()) {
                ("open", Some(s)) => s != "done" && s != "cancelled",
                (want, Some(s)) => want == s || (want == "review" && s == "in_review"),
                _ => false,
            }
        });
    }
    let mut ranked: Vec<(usize, f64)> = cands.iter().enumerate().map(|(i, c)| (i, c.score)).collect();
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
    for (rank, (i, _)) in ranked.iter().enumerate() {
        cands[*i].rank = Some(rank + 1);
    }
    let order: Vec<usize> = ranked.iter().map(|(i, _)| *i).collect();

    let all_docs: Vec<i64> = order.iter().map(|&i| cands[i].docs[0].0).collect();
    let doc_rows: HashMap<i64, DocRow> = db.docs(&all_docs)?.into_iter().map(|d| (d.id, d)).collect();
    let group_of = |i: usize| doc_rows.get(&cands[i].docs[0].0).map(|d| d.kind().group());
    let mut per_group: BTreeMap<Group, Vec<usize>> = BTreeMap::new();
    for &i in &order {
        if let Some(g) = group_of(i) {
            per_group.entry(g).or_default().push(i);
        }
    }
    let mut wanted: Vec<usize> = order.iter().copied().take(limit).collect();
    for rows in per_group.values() {
        for &i in rows.iter().take(PER_GROUP) {
            if !wanted.contains(&i) {
                wanted.push(i);
            }
        }
    }
    let mut built: HashMap<usize, Row> = HashMap::new();
    for &i in &wanted {
        let c = &cands[i];
        let Some(d) = doc_rows.get(&c.docs[0].0) else { continue };
        let chunk = (c.docs[0].2 != 0).then_some(c.docs[0].2);
        let blank = Parsed::default();
        let words = if c.why == "similar" { &blank } else { &parsed };
        let mut row = detail(db, &names, words, d, chunk, c.why, c.score)?;
        if c.key.starts_with("work:") && row.kind != Kind::Item {
            item_row(db, &mut row, &c.key)?;
        }
        row.more = c.docs.iter().map(|x| x.3.max(1)).sum::<usize>().saturating_sub(1);
        if req.explain {
            row.explain = Some(Explain {
                lexical_rank: c.lex_rank,
                bm25: bm25.get(&c.docs[0].0).copied(),
                semantic_rank: c.sem_rank,
                cosine: c.cos.map(|x| (x * 1000.0).round() / 1000.0),
                z: c.z.map(|x| (x * 100.0).round() / 100.0),
                rrf: (c.lex_rank.is_some() || c.sem_rank.is_some()).then_some((c.score * 10000.0).round() / 10000.0),
                hits: c.docs.iter().map(|x| x.3).sum(),
                boosts: c.boosts.clone(),
            });
        }
        built.insert(i, row);
    }
    let results: Vec<Row> = order.iter().take(limit).filter_map(|i| built.get(i).cloned()).collect();
    let mut groups: Vec<GroupOut> = per_group
        .iter()
        .map(|(g, rows)| GroupOut {
            group: *g,
            label: g.label(),
            total: rows.len(),
            rows: rows.iter().filter_map(|i| built.get(i).cloned()).take(limit.max(PER_GROUP)).collect(),
            shown: false,
        })
        .collect();
    let top = jump_row.clone().or_else(|| results.first().cloned());
    let mut best: Vec<(f64, Group)> = per_group
        .iter()
        .map(|(g, rows)| {
            let rest = rows.iter().find(|i| top.as_ref().is_none_or(|t| built.get(i).is_none_or(|r| r.id != t.id)));
            (rest.map(|&i| cands[i].score).unwrap_or(f64::MIN), *g)
        })
        .filter(|(s, _)| *s > f64::MIN)
        .collect();
    best.sort_by(|a, b| b.0.total_cmp(&a.0));
    let shown: HashSet<Group> = best.iter().take(GROUPS_SHOWN).map(|(_, g)| *g).collect();
    for g in &mut groups {
        g.shown = shown.contains(&g.group);
    }
    let mut all = results;
    if let Some(j) = jump_row {
        all.insert(0, j);
        all.truncate(limit);
    }
    let total = cands.len() + usize::from(top.as_ref().is_some_and(|t| t.why == "id"));
    let (suggestion, relax) = if total == 0 {
        no_results(db, &parsed, req.quick)?
    } else if req.quick {
        (None, None)
    } else {
        (suggest(db, &parsed, false)?, None)
    };
    // The owner looking for what they typed ("what is status"): every message of theirs holding the
    // words as typed comes first, newest first, then the rest as ranked.
    let (mut top, mut all, mut groups) = (top, all, groups);
    let words = req.q.split_whitespace().count();
    if !req.quick && parsed.jump.is_none() && !req.q.contains('"') && !req.q.contains(':') && words >= 2 {
        let prompts = Request {
            q: format!("{} type:prompt", req.q.trim()),
            limit: MAX_ROWS,
            embed: None,
            quick: true,
            ..req.clone()
        };
        let typed: Vec<String> = text::fold(&req.q)
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(str::to_string)
            .collect();
        let mut said = search_once(db, cfg, &prompts)?.results;
        said.retain(|r| r.kind == Kind::Prompt && in_order(&typed, &text::fold(&format!("{} {}", r.title, r.snippet))));
        said.sort_by(|a, b| b.at.cmp(&a.at));
        if !said.is_empty() {
            for r in &mut said {
                r.why = "phrase";
            }
            let ids: HashSet<String> = said.iter().map(|r| r.id.clone()).collect();
            all.retain(|r| !ids.contains(&r.id));
            all.splice(0..0, said.iter().take(limit).cloned());
            all.truncate(limit);
            if let Some(g) = groups.iter_mut().find(|g| g.group == said[0].group) {
                g.rows.retain(|r| !ids.contains(&r.id));
                g.rows.splice(0..0, said.iter().cloned());
                g.total = g.rows.len().max(g.total);
                g.shown = true;
            }
            if !top.as_ref().is_some_and(|t| t.why == "id") {
                top = said.first().cloned();
            }
        }
    }
    Ok(Results {
        query: req.q.clone(),
        parsed,
        top,
        results: all,
        groups,
        total,
        suggestion,
        corrected_from: None,
        relax,
        index: index_status(db, now, semantic)?,
    })
}

/// The lexical leg: rows holding every term (one MATCH per term, intersected), ranked by their best chunk's bm25 with
/// the `depth`, `kind` and `entity` boosts; best first.
fn lexical(
    db: &SearchDb,
    parsed: &Parsed,
    sc: &Scope,
    req: &Request,
    any: &str,
    bm25: &mut HashMap<i64, f64>,
) -> Result<Vec<Cand>> {
    let mut cands: Vec<Cand> = Vec::new();
    // The quick pass ranks only chunks holding every word, in one scan; rows split over bodies wait for the full pass.
    let every = parsed.fts().filter(|_| req.quick);
    let mut rows: Option<HashSet<String>> = None;
    if every.is_none() {
        for part in &parsed.parts() {
            let found = db.rows_matching(part, sc)?;
            rows = Some(match rows {
                None => found,
                Some(r) => r.intersection(&found).cloned().collect(),
            });
        }
    }
    let on = |b: &str| !req.no_boosts.iter().any(|x| x == b);
    let mut hits: Vec<_> = match (&every, &rows) {
        (Some(all), _) => db.lexical(all, sc, CHUNK_HITS, PER_ROW_CHUNKS, CHUNK_HITS * POOL)?,
        (None, Some(r)) if !r.is_empty() => {
            db.lexical(any, sc, CHUNK_HITS * 5, PER_ROW_CHUNKS, CHUNK_HITS * 5 * POOL)?
        }
        _ => Vec::new(),
    };
    if on("title")
        && rows.as_ref().is_none_or(|r| !r.is_empty())
        && let Some(all) = parsed.fts()
    {
        let seen: HashSet<i64> = hits.iter().map(|h| h.chunk_id).collect();
        // A title is on every chunk of its doc and its item's comments, so the pool is wider than the rows wanted.
        let titled = db.lexical(&format!("title : ({all})"), sc, TITLE_HITS, 1, TITLE_HITS * 20)?;
        hits.extend(titled.into_iter().filter(|h| !seen.contains(&h.chunk_id)));
    }
    let mut per_doc: BTreeMap<i64, (f64, i64, usize)> = BTreeMap::new();
    for h in &hits {
        let e = per_doc.entry(h.doc_id).or_insert((h.bm25, h.chunk_id, 0));
        if h.bm25 < e.0 {
            *e = (h.bm25, h.chunk_id, e.2);
        }
        e.2 += 1;
    }
    let doc_ids: Vec<i64> = per_doc.keys().copied().collect();
    let docs: HashMap<i64, DocRow> = db.docs(&doc_ids)?.into_iter().map(|d| (d.id, d)).collect();
    let mut by_row: HashMap<String, usize> = HashMap::new();
    for (doc_id, (b, chunk, n)) in per_doc {
        let Some(d) = docs.get(&doc_id) else { continue };
        let key = row_key(d);
        if rows.as_ref().is_some_and(|r| !r.contains(&key)) {
            continue;
        }
        bm25.insert(doc_id, b);
        let i = *by_row.entry(key.clone()).or_insert_with(|| {
            cands.push(Cand { key, why: "words", ..Cand::default() });
            cands.len() - 1
        });
        cands[i].docs.push((doc_id, -b, chunk, n));
    }
    let kinds: HashMap<i64, Kind> = docs.iter().map(|(id, d)| (*id, d.kind())).collect();
    for c in &mut cands {
        c.docs.sort_by(|a, b| b.1.total_cmp(&a.1));
        c.score = c.docs[0].1;
        if on("depth") && c.docs.len() > 1 {
            let extra: f64 = c.docs[1..].iter().take(3).map(|d| d.1).sum();
            c.score += DEPTH_SHARE * extra;
            c.boosts.push(format!("depth +{:.2}", DEPTH_SHARE * extra));
        }
        if on("kind") {
            match kinds.get(&c.docs[0].0).map(|k| k.group()) {
                Some(Group::Items) => {
                    c.score *= KIND_BOOST;
                    c.boosts.push(format!("kind ×{KIND_BOOST}"));
                }
                _ if kinds.get(&c.docs[0].0) == Some(&Kind::Commit) => {
                    c.score *= COMMIT_DAMPING;
                    c.boosts.push(format!("commit ×{COMMIT_DAMPING}"));
                }
                _ => {}
            }
        }
        if on("title") && c.docs.iter().any(|(d, ..)| docs.get(d).is_some_and(|d| title_holds(&parsed.terms, &d.title)))
        {
            c.titled = true;
            c.score *= TITLE_BOOST;
            c.boosts.push(format!("title first ×{TITLE_BOOST}"));
        }
    }
    let ids: HashSet<&String> = parsed.ids.iter().collect();
    if !ids.is_empty() && !req.no_boosts.iter().any(|b| b == "entity") {
        let refs = db.refs(&doc_ids)?;
        for c in &mut cands {
            let named = c.docs.iter().any(|(d, ..)| refs.get(d).is_some_and(|rs| rs.iter().any(|r| ids.contains(r))))
                || ids.iter().any(|id| c.key.ends_with(&format!(":{id}")));
            if named {
                c.score *= ENTITY_BOOST;
                c.boosts.push(format!("entity ×{ENTITY_BOOST}"));
            }
        }
    }
    cands.sort_by(|a, b| b.titled.cmp(&a.titled).then(b.score.total_cmp(&a.score)));
    Ok(cands)
}

/// Every term is a word of the title, or (from 3 characters) the start of one, as the index matches.
fn title_holds(terms: &[String], title: &str) -> bool {
    let title = text::fold(title);
    let words: Vec<&str> = title.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    !terms.is_empty()
        && terms
            .iter()
            .all(|t| words.iter().any(|w| *w == t.as_str() || (t.chars().count() >= 3 && w.starts_with(t.as_str()))))
}

/// The meaning leg: the chunks nearest the query's vector that stand out from the query's own baseline (z, the
/// cosine's standard deviations above its mean over the chunks in scope, at least the floor), collapsed into rows by
/// their best z, with the `kind` and `entity` boosts; best first.
fn meaning(db: &SearchDb, parsed: &Parsed, sc: &Scope, req: &Request, q: &[f32]) -> Result<Vec<Cand>> {
    let (mut near, spread) = db.nearest_spread(q, sc, SEMANTIC_CHUNKS)?;
    let floor = req.floor.unwrap_or(SEMANTIC_FLOOR);
    near.retain(|n| spread.z(n.cos) >= floor);
    let z_of: HashMap<i64, f32> = near.iter().map(|n| (n.chunk_id, spread.z(n.cos))).collect();
    let mut per_doc: BTreeMap<i64, (f32, i64, usize)> = BTreeMap::new();
    for n in &near {
        let e = per_doc.entry(n.doc_id).or_insert((n.cos, n.chunk_id, 0));
        if n.cos > e.0 {
            *e = (n.cos, n.chunk_id, e.2);
        }
        e.2 += 1;
    }
    let doc_ids: Vec<i64> = per_doc.keys().copied().collect();
    let docs: HashMap<i64, DocRow> = db.docs(&doc_ids)?.into_iter().map(|d| (d.id, d)).collect();
    let mut cands: Vec<Cand> = Vec::new();
    let mut by_row: HashMap<String, usize> = HashMap::new();
    for (doc_id, (cos, chunk, n)) in per_doc {
        let Some(d) = docs.get(&doc_id) else { continue };
        let key = row_key(d);
        let i = *by_row.entry(key.clone()).or_insert_with(|| {
            cands.push(Cand { key, why: "similar", ..Cand::default() });
            cands.len() - 1
        });
        cands[i].docs.push((doc_id, cos as f64, chunk, n));
    }
    let ids: HashSet<&String> = parsed.ids.iter().collect();
    let refs = if ids.is_empty() { HashMap::new() } else { db.refs(&doc_ids)? };
    let on = |b: &str| !req.no_boosts.iter().any(|x| x == b);
    for c in &mut cands {
        c.docs.sort_by(|a, b| b.1.total_cmp(&a.1));
        c.cos = Some(c.docs[0].1);
        let z = z_of.get(&c.docs[0].2).copied().unwrap_or(0.0) as f64;
        c.z = Some(z);
        c.score = z;
        if on("kind") {
            match docs.get(&c.docs[0].0).map(|d| d.kind()) {
                Some(k) if k.group() == Group::Items => c.score *= KIND_BOOST,
                Some(Kind::Commit) => c.score *= COMMIT_DAMPING,
                _ => {}
            }
        }
        let named = c.docs.iter().any(|(d, ..)| refs.get(d).is_some_and(|rs| rs.iter().any(|r| ids.contains(r))));
        if named && on("entity") {
            c.score *= ENTITY_BOOST;
        }
    }
    cands.sort_by(|a, b| b.score.total_cmp(&a.score));
    Ok(cands)
}

/// Reciprocal rank fusion (k = 60) of the two legs' rows: a row both found wins; a meaning-only row says `similar`.
/// Equal ranks in the two legs tie exactly; the meaning leg's row goes first (measured: +1 Top hit, MRR +0.023).
fn fuse(lex: Vec<Cand>, sem: Vec<Cand>, k: f64) -> Vec<Cand> {
    let rrf = |rank: usize| 1.0 / (k + rank as f64);
    let mut out: Vec<Cand> = Vec::with_capacity(lex.len() + sem.len());
    let mut at: HashMap<String, usize> = HashMap::new();
    for (i, mut c) in lex.into_iter().enumerate() {
        c.lex_rank = Some(i + 1);
        c.lex_score = c.score;
        c.score = rrf(i + 1);
        at.insert(c.key.clone(), out.len());
        out.push(c);
    }
    for (i, s) in sem.into_iter().enumerate() {
        match at.get(&s.key) {
            Some(&j) => {
                let c = &mut out[j];
                c.sem_rank = Some(i + 1);
                c.cos = s.cos;
                c.z = s.z;
                c.score += rrf(i + 1);
                c.why = "both";
            }
            None => {
                let mut c = s;
                c.sem_rank = Some(i + 1);
                c.score = rrf(i + 1);
                out.push(c);
            }
        }
    }
    out.sort_by(|a, b| {
        b.titled
            .cmp(&a.titled)
            .then(b.score.total_cmp(&a.score))
            .then(b.z.unwrap_or(f64::MIN).total_cmp(&a.z.unwrap_or(f64::MIN)))
            .then(b.lex_score.total_cmp(&a.lex_score))
    });
    out
}

fn bare_row(kind: Kind, key: String, title: String, id: &str) -> Row {
    let target = match key.split_once(':') {
        Some(("release", r)) => format!("/releases#{r}"),
        Some(("work", w)) => format!("/work/{w}"),
        Some(("decision", d)) => format!("/decisions/{d}"),
        Some(("msg", m)) => format!("/room?m={m}"),
        Some(("mistake", m)) => format!("/mistakes?id={m}"),
        Some(("session", s)) => format!("/sessions/{s}"),
        _ => String::new(),
    };
    let work_id = key.starts_with("work:").then(|| id.to_string());
    Row {
        kind,
        group: kind.group(),
        id: key,
        title,
        target,
        snippet: String::new(),
        marks: vec![],
        place: "go to".into(),
        why: "id",
        score: f64::INFINITY,
        reply: None,
        at: String::new(),
        state: None,
        work_id,
        session: None,
        session_id: None,
        refs: vec![id.to_string()],
        source: None,
        more: 0,
        explain: None,
    }
}

/// A handoff, comment or evidence hit shown as its item's row: the item's title, state and page.
pub(crate) fn item_row(db: &SearchDb, row: &mut Row, key: &str) -> Result<()> {
    if let Some(item) = db.doc_by_key(key)? {
        row.title = item.title;
        row.target = match row.target.split_once('#') {
            Some((_, anchor)) => format!("{}#{anchor}", item.target),
            None => item.target,
        };
        row.id = key.to_string();
    }
    Ok(())
}

pub fn chunk_body(db: &SearchDb, d: &DocRow, c: &ChunkRow) -> Result<Option<String>> {
    if c.text.is_some() {
        return Ok(c.text.clone());
    }
    let path = d.target.rsplit_once('#').map(|(p, _)| p).unwrap_or(&d.target);
    let fresh = match (db.source(path)?, std::fs::metadata(path)) {
        (Some(s), Ok(m)) => s.size == m.len() as i64,
        _ => false,
    };
    Ok(match (fresh, c.src_from, c.src_len) {
        (true, Some(from), Some(len)) => docs::chunk_text(path, from, len),
        _ => None,
    })
}

pub(crate) fn detail(
    db: &SearchDb,
    names: &Names,
    p: &Parsed,
    d: &DocRow,
    chunk: Option<i64>,
    why: &'static str,
    score: f64,
) -> Result<Row> {
    let kind = d.kind();
    let chunks = match chunk {
        Some(c) => db.chunks(&[c])?,
        None => db.chunks_of(d.id)?.into_iter().take(1).collect(),
    };
    let body = match chunks.first() {
        Some(c) => chunk_body(db, d, c)?.unwrap_or_default(),
        None => String::new(),
    };
    let (mut snippet, mut marks) = text::snippet(&body, &p.terms, &p.phrases);
    let session = d.session_id.as_ref().and_then(|s| names.sessions.iter().find(|(_, id)| id == s)).map(|(n, _)| {
        let mut c = n.chars();
        c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
    });
    let session_label = session.clone().or_else(|| d.session_id.as_ref().map(|s| s[..s.len().min(8)].to_string()));
    let actors = db.actor_names()?;
    let who = |a: &Option<String>| {
        a.as_ref().map(|a| actors.get(a).cloned().unwrap_or_else(|| a.clone())).unwrap_or_default()
    };
    let mut state = None;
    let mut place = match kind {
        Kind::Item => "body".to_string(),
        Kind::Handoff => "handoff".into(),
        Kind::Comment => format!("comment by {}", who(&d.actor_id)),
        Kind::Evidence => "evidence".into(),
        Kind::Decision => "decision".into(),
        Kind::Mistake => "mistake".into(),
        Kind::Pr => "PR".into(),
        Kind::Commit => "commit".into(),
        Kind::Message => "message".into(),
        Kind::Session => "session".into(),
        Kind::Prompt => format!("You said in {}", session_label.clone().unwrap_or_default()),
        Kind::Answer => format!("Agent replied in {}", session_label.clone().unwrap_or_default()),
        Kind::Report => "report".into(),
        Kind::Doc => d.title.split(" › ").next().unwrap_or("").to_string(),
    };
    match kind {
        Kind::Item => {
            let w = d.work_id.clone().unwrap_or_default();
            let live = db.live(std::slice::from_ref(&w), &[], &[])?;
            if let Some(l) = live.get(&w) {
                state = Some(item_state(l));
            }
            if marks.is_empty()
                && why == "words"
                && let Some(h) = db.handoff_lines(std::slice::from_ref(&w))?.remove(&w)
            {
                (snippet, marks) = text::snippet(&h, &[], &[]);
                place = "handoff".into();
            }
        }
        Kind::Decision => {
            let id = d.key.trim_start_matches("decision:").to_string();
            if let Some(l) = db.live(&[], std::slice::from_ref(&id), &[])?.remove(&id) {
                state = match (&l.answer, &l.answered_at) {
                    (Some(a), at) if !a.is_empty() => {
                        (snippet, marks) = text::snippet(a, &p.terms, &p.phrases);
                        place = "answer".into();
                        Some(
                            format!("answered {}", at.as_deref().map(short_date).unwrap_or_default())
                                .trim()
                                .to_string(),
                        )
                    }
                    _ => l.state.clone(),
                };
            }
        }
        Kind::Pr | Kind::Commit => {
            let url = d.key.strip_prefix("pr:").map(str::to_string);
            if let Some(u) = url {
                state = db.live(&[], &[], std::slice::from_ref(&u))?.remove(&u).and_then(|l| l.state);
            }
        }
        Kind::Prompt | Kind::Answer => {
            state = Some(format!("{} · {}", session_label.clone().unwrap_or_default(), short_date(&d.at)));
        }
        _ => state = Some(short_date(&d.at)).filter(|s| !s.is_empty()),
    }
    let refs: Vec<String> = db.refs(&[d.id])?.remove(&d.id).unwrap_or_default();
    Ok(Row {
        kind,
        group: kind.group(),
        id: d.key.clone(),
        title: d.title.clone(),
        target: if matches!(kind, Kind::Prompt | Kind::Answer) {
            chat_target(&d.key, &d.target)
        } else {
            d.target.clone()
        },
        snippet,
        marks,
        place,
        why,
        score: if score.is_finite() { (score * 1000.0).round() / 1000.0 } else { score },
        at: d.at.clone(),
        state,
        work_id: d.work_id.clone(),
        session,
        session_id: d.session_id.clone(),
        refs,
        source: match kind {
            Kind::Prompt => Some("owner_words"),
            Kind::Answer | Kind::Report => Some("agent_words"),
            _ => None,
        },
        more: 0,
        explain: None,
        reply: if kind == Kind::Prompt { reply_after(db, &d.key)? } else { None },
    })
}

/// The words as typed, in that order, with at most two other words between each ("what is status" is in
/// "so what is the status now").
fn in_order(words: &[String], text: &str) -> bool {
    let have: Vec<&str> = text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    (0..have.len()).any(|start| {
        let mut at = start;
        for (i, w) in words.iter().enumerate() {
            let window = if i == 0 { at..(at + 1).min(have.len()) } else { at..(at + 3).min(have.len()) };
            match window.clone().find(|&j| have[j] == w.as_str()) {
                Some(j) => at = j + 1,
                None => return false,
            }
        }
        true
    })
}

/// The agent's reply right after the owner's message `key` (`prompt:<session>:<line>`): the title of the
/// session's first answer on a later line.
fn reply_after(db: &SearchDb, key: &str) -> Result<Option<String>> {
    let Some((session, line)) = key.strip_prefix("prompt:").and_then(|r| r.rsplit_once(':')) else { return Ok(None) };
    let Ok(line) = line.parse::<i64>() else { return Ok(None) };
    let next = db
        .keys_with_prefix(&format!("answer:{session}:"))?
        .into_iter()
        .filter_map(|k| k.rsplit_once(':').and_then(|(_, l)| l.parse::<i64>().ok()).map(|l| (l, k)))
        .filter(|(l, _)| *l > line)
        .min_by_key(|(l, _)| *l);
    Ok(match next {
        Some((_, k)) => db.doc_by_key(&k)?.map(|d| d.title),
        None => None,
    })
}

/// Where the owner's message or an agent's answer opens: its session page, at that line of the transcript.
fn chat_target(key: &str, fallback: &str) -> String {
    let rest = key.strip_prefix("prompt:").or_else(|| key.strip_prefix("answer:"));
    match rest.and_then(|r| r.rsplit_once(':')) {
        Some((session, line)) if line.chars().all(|c| c.is_ascii_digit()) => format!("/sessions/{session}?at={line}"),
        _ => fallback.to_string(),
    }
}

fn item_state(l: &Live) -> String {
    let state = l.state.as_deref().unwrap_or("").replace('_', " ");
    match l.stage.as_deref() {
        Some(st) if st != "planned" && st.replace('_', " ") != state => format!("{state} · {}", st.replace('_', " ")),
        _ => state,
    }
}

/// "Did you mean" from the index's own words (edit distance 2 at most), or the filter chip to remove.
fn no_results(db: &SearchDb, p: &Parsed, quick: bool) -> Result<(Option<String>, Option<Chip>)> {
    let relax = p.chips.first().cloned();
    if !p.has_words() {
        return Ok((None, relax));
    }
    Ok((suggest(db, p, quick)?, relax))
}

/// "Did you mean": each word no row holds, or so rare that a word one edit away is far commoner (the owner's own
/// typo, indexed from their messages), swapped for its nearest common neighbour.
/// The quick pass looks only among words sharing a typo's first two letters, at most `QUICK_VOCAB_ROWS` of them, so
/// it stays fast however large the vocabulary; the full pass, sent right after it, reads every word sharing the first.
fn suggest(db: &SearchDb, p: &Parsed, quick: bool) -> Result<Option<String>> {
    let mut changed = false;
    let mut out = Vec::with_capacity(p.terms.len());
    for t in &p.terms {
        let n = t.chars().count();
        let best = if n < 4 || db.term_docs(t)? > TYPO_DOCS {
            None
        } else {
            let held = db.rows_matching(&format!("\"{t}\"*"), &Scope::default())?.len() as i64;
            // (most edits, fewest chunks the neighbour must be in at one edit, at two)
            let limits = match held {
                // A word nothing holds: any word one edit away (a rare name is often the one meant), two if common.
                0 => Some((2, 1, 2)),
                h if h <= TYPO_DOCS && n >= 5 => {
                    let floor = COMMON_DOCS.max(h * COMMONER);
                    Some((1, floor, floor))
                }
                _ => None,
            };
            match limits {
                Some((max, near, far)) => {
                    let prefix: String = t.chars().take(if quick { 2 } else { 1 }).collect();
                    let rows = quick.then_some(QUICK_VOCAB_ROWS);
                    db.typo_candidates(&prefix, n, max, (near, far), rows)?
                        .into_iter()
                        .filter(|(v, _)| v != t && !v.starts_with(t.as_str()))
                        // A word held by fewer than `far` chunks counts only one edit away.
                        .filter_map(|(v, docs)| {
                            distance(t, &v, if docs >= far { max } else { 1 }).map(|d| (d, std::cmp::Reverse(docs), v))
                        })
                        .min()
                        .map(|(_, _, v)| v)
                }
                None => None,
            }
        };
        match best {
            Some(b) => {
                changed = true;
                out.push(b);
            }
            None => out.push(t.clone()),
        }
    }
    Ok(changed.then(|| out.join(" ")))
}

/// A word held by at most this many rows may be a typo.
const TYPO_DOCS: i64 = 20;
/// A typo's neighbour is offered when it is in this many times as many chunks, and at least `COMMON_DOCS`.
const COMMONER: i64 = 20;
const COMMON_DOCS: i64 = 30;
/// The most indexed words the quick pass reads for one typo.
const QUICK_VOCAB_ROWS: usize = 20_000;

/// The preview drawer's content: one doc's full stored text, or its section read from the file.
#[derive(Clone, Debug, Serialize)]
pub struct Preview {
    pub id: String,
    pub kind: Kind,
    pub title: String,
    pub target: String,
    pub at: String,
    pub text: String,
    pub session_id: Option<String>,
    pub session: Option<String>,
    /// The transcript the text came from, while it exists ("see transcript" past the 4 KB kept).
    pub transcript: Option<String>,
    pub transcript_gone: bool,
    pub source: Option<&'static str>,
}

pub fn preview(db: &SearchDb, key: &str) -> Result<Option<Preview>> {
    let Some(d) = db.doc_by_key(key)? else { return Ok(None) };
    let kind = d.kind();
    let text = if kind == Kind::Doc {
        let (path, anchor) = d.target.rsplit_once('#').unwrap_or((&d.target, "top"));
        docs::section_text(path, anchor).map(|(_, t)| t).unwrap_or_default()
    } else {
        stored_text(&db.chunks_of(d.id)?)
    };
    let session = match &d.session_id {
        Some(s) => db.session_names()?.remove(s),
        None => None,
    };
    let transcript = match (kind, &d.session_id) {
        (Kind::Prompt | Kind::Answer, Some(s)) => db.source_ending(&format!("{s}.jsonl"))?,
        (Kind::Report, _) => db.source_ending(&format!("agent-{}.jsonl", key.trim_start_matches("report:")))?,
        _ => None,
    };
    let gone = matches!(kind, Kind::Prompt | Kind::Answer | Kind::Report)
        && transcript.as_deref().is_none_or(|p| !std::path::Path::new(p).exists());
    Ok(Some(Preview {
        id: d.key.clone(),
        kind,
        title: d.title.clone(),
        target: d.target.clone(),
        at: d.at.clone(),
        text,
        session_id: d.session_id.clone(),
        session,
        transcript: transcript.filter(|_| !gone),
        transcript_gone: gone,
        source: match kind {
            Kind::Prompt => Some("owner_words"),
            Kind::Answer | Kind::Report => Some("agent_words"),
            _ => None,
        },
    }))
}

/// The palette's empty state: the owner's last prompts, with the items they named.
pub fn recent_prompts(db: &SearchDb, cfg: &Config, n: usize) -> Result<Vec<Row>> {
    let names = names(db, cfg)?;
    let p = Parsed::default();
    db.newest("prompt", n)?.iter().map(|d| detail(db, &names, &p, d, None, "recent", 0.0)).collect()
}
