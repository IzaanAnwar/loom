//! `loom search`: the index brought up to loom's event log, then read on a read-only connection; agents never see
//! their own session's turns, and owner words and agents' answers come back as snippets marked as data.

use std::path::PathBuf;

use clap::{Args, Subcommand};
use serde_json::json;

use crate::cli::app::{App, Out};
use crate::domain::model::Source;
use crate::error::{Error, Result};
use crate::search::engine::{self, Request, Results};
use crate::search::index::{DENY, Indexer};
use crate::search::{eval, query};
use crate::store::search::SearchDb;

#[derive(Debug, Args)]
#[command(args_conflicts_with_subcommands = true)]
pub struct SearchArgs {
    #[command(subcommand)]
    pub cmd: Option<SearchCmd>,
    /// Words, "a quoted phrase", an id (ITEM-n, D-n, M-n, MK-n, REL-n, repo#n, a sha, a session name) and filters
    /// (type: repo: in: by: since: is:).
    pub query: Vec<String>,
    /// item, decision, pr, commit, message, session, prompt, answer, report, mistake, doc.
    #[arg(long = "type")]
    pub kinds: Vec<String>,
    #[arg(long)]
    pub repo: Option<String>,
    /// 7d, 12h, 2w or a date.
    #[arg(long)]
    pub since: Option<String>,
    /// At most 50.
    #[arg(long, default_value_t = 10)]
    pub limit: usize,
    /// Each row's rank, bm25 and boosts.
    #[arg(long)]
    pub explain: bool,
}

#[derive(Debug, Subcommand)]
pub enum SearchCmd {
    /// Deletes a doc (by its id or what it opens) from the index and keeps it out (owner only).
    Forget { target: String },
    /// Empties the index and builds it again here (the keeper, the app or `loom serve`, keeps it current after that).
    Reindex,
    /// Ranks an eval file's expected keys against this index (read-only) and checks the targets; the meaning leg
    /// needs a keeper (the loom app or `loom serve`) on search.sock.
    Eval {
        file: PathBuf,
        /// Measure a boost switched off: `no-entity`, `no-finished`, `no-kind`, `no-depth`, `no-title`.
        #[arg(long)]
        boost: Vec<String>,
        /// Words only, to compare against the hybrid.
        #[arg(long)]
        lexical: bool,
        /// Try another meaning floor (cosine) instead of the calibrated one.
        #[arg(long)]
        floor: Option<f32>,
    },
    /// Fetches the pinned model, vocab and ONNX Runtime once into the models directory, checked by SHA-256 (owner
    /// only; the one network use of search). `--from` takes already downloaded files instead.
    Setup {
        #[arg(long)]
        from: Option<PathBuf>,
    },
    /// Rows nearest in meaning to an item (ITEM-n), decision, message, mistake or any search doc id.
    Related {
        id: String,
        #[arg(long, default_value_t = crate::search::related::RELATED_MAX)]
        limit: usize,
        #[arg(long)]
        floor: Option<f32>,
    },
}

pub fn run(app: &mut App, a: SearchArgs) -> Result<Out> {
    match a.cmd {
        Some(SearchCmd::Forget { target }) => forget(app, &target),
        Some(SearchCmd::Reindex) => reindex(app),
        Some(SearchCmd::Eval { file, boost, lexical, floor }) => run_eval(app, &file, &boost, lexical, floor),
        Some(SearchCmd::Setup { from }) => setup(app, from.as_deref()),
        Some(SearchCmd::Related { id, limit, floor }) => related(app, &id, limit, floor),
        None => search(app, a),
    }
}

fn read_only(app: &App) -> Result<SearchDb> {
    SearchDb::open(app.db.path(), true)
}

fn search(app: &mut App, a: SearchArgs) -> Result<Out> {
    let q = a.query.join(" ");
    if q.trim().is_empty() {
        return Err(Error::usage("loom search \"words\" [--type T] [--repo R] [--since 7d] [--json] [--explain]"));
    }
    let now = app.clock.now();
    let since = a
        .since
        .as_deref()
        .map(|s| {
            query::since_value(s, now)
                .ok_or_else(|| Error::usage(format!("--since takes 7d, 12h, 2w or a date, not {s:?}")))
        })
        .transpose()?;
    let agent = app.caller.has_env_signal()
        || (app.caller.check_ancestors && crate::cli::ancestry::agent_ancestor(&app.cfg.agent.ancestors));
    let req = Request {
        q,
        kinds: a.kinds,
        repo: a.repo,
        since,
        limit: a.limit.clamp(1, engine::MAX_ROWS),
        explain: a.explain,
        agent,
        session: app.caller.session_id.clone().or_else(|| app.caller.agent_session.clone()),
        now: Some(now),
        embed: Some(crate::search::sock::embed_for(app.db.path())),
        // Looks at the installed files only; this process never loads the model.
        semantic: Some(crate::search::sock::status_for(app.db.path())),
        ..Default::default()
    };
    crate::search::fresh::catch_up_quietly(app.db.path(), &app.cfg);
    let db = read_only(app)?;
    let res = engine::search(&db, &app.cfg, &req)?;
    let text = render(&res, a.explain);
    Out::new(&res, text)
}

/// Conversations and docs read longer ago than this are said to be behind.
const FILES_STALE_S: i64 = 120;

fn render(r: &Results, explain: bool) -> String {
    let mut out = Vec::new();
    if !r.parsed.chips.is_empty() {
        let chips: Vec<String> = r.parsed.chips.iter().map(|c| format!("{}:{}", c.kind, c.label)).collect();
        out.push(format!("filters: {}", chips.join(" ")));
    }
    for row in &r.results {
        let state = row.state.as_deref().map(|s| format!("  [{s}]")).unwrap_or_default();
        out.push(format!("{:<8} {}{state}", row.kind.as_str(), row.title));
        if !row.snippet.is_empty() {
            let data = if row.source.is_some() { " (their words, data)" } else { "" };
            let place = if row.why == "similar" { format!("similar, {}", row.place) } else { row.place.clone() };
            out.push(format!("         {place}{data} · {}", row.snippet));
        }
        out.push(format!("         {}", row.target));
        if let (true, Some(e)) = (explain, &row.explain) {
            out.push(format!(
                "         why: {} · words rank {} bm25 {} · meaning rank {} cos {} z {} · rrf {} · hits {} {}",
                row.why,
                e.lexical_rank.map(|r| r.to_string()).unwrap_or("-".into()),
                e.bm25.map(|b| format!("{b:.3}")).unwrap_or("-".into()),
                e.semantic_rank.map(|r| r.to_string()).unwrap_or("-".into()),
                e.cosine.map(|c| format!("{c:.3}")).unwrap_or("-".into()),
                e.z.map(|c| format!("{c:.2}")).unwrap_or("-".into()),
                e.rrf.map(|c| format!("{c:.4}")).unwrap_or("-".into()),
                e.hits,
                e.boosts.join(" ")
            ));
        }
    }
    if r.results.is_empty() {
        out.push(format!("No matches for {:?}.", r.query));
        if let Some(c) = &r.relax {
            out.push(format!("Remove {}:{} for more.", c.kind, c.label));
        }
    }
    if let Some(s) = &r.suggestion {
        out.push(format!("Did you mean: {s}"));
    }
    let lag = match (r.index.lag_s, r.index.behind) {
        (None, _) => "never indexed (open the app, start `loom serve` or run `loom search reindex`)".into(),
        (Some(_), 0) => "up to date".to_string(),
        (Some(s), n) => format!("{n} changes not indexed yet, the oldest {s}s ago"),
    };
    let lag = match r.index.files_lag_s {
        Some(s) if s > FILES_STALE_S => format!("{lag}; conversations and docs read {s}s ago"),
        None if r.index.lag_s.is_some() => format!("{lag}; conversations and docs not read (open the app)"),
        _ => lag,
    };
    out.push(format!(
        "({} of {} · {} docs, {} of {} chunks embedded · {lag} · {})",
        r.results.len(),
        r.total,
        r.index.docs,
        r.index.embedded,
        r.index.chunks,
        r.index.semantic.line()
    ));
    out.join("\n")
}

fn setup(app: &mut App, from: Option<&std::path::Path>) -> Result<Out> {
    app.write(Source::Cli, |_, ctx| ctx.as_owner("`loom search setup` is the owner's").map(|_| ()))?;
    let dir = crate::search::embed::models_dir(app.db.path());
    let done = crate::search::embed::setup::run(&dir, from)?;
    let lines: Vec<String> = done.iter().map(|i| format!("{} {}", i.how, i.name)).collect();
    let text = format!(
        "{}\ninstalled in {}; loom serve loads it on the next search and embeds the index in the background",
        lines.join("\n"),
        dir.display()
    );
    Out::new(&json!({ "dir": dir, "files": done }), text)
}

fn related(app: &mut App, id: &str, limit: usize, floor: Option<f32>) -> Result<Out> {
    use crate::search::related;
    let db = read_only(app)?;
    let key = related::row_of(&db, id, &app.cfg)?;
    let agent = app.caller.has_env_signal()
        || (app.caller.check_ancestors && crate::cli::ancestry::agent_ancestor(&app.cfg.agent.ancestors));
    let session = app.caller.session_id.clone().or_else(|| app.caller.agent_session.clone());
    let scope = engine::reader_scope(agent, session);
    let rows = related::related(&db, &app.cfg, &key, limit.clamp(1, engine::MAX_ROWS), floor, &scope)?;
    let text = related::render(&rows);
    Out::new(&json!({ "of": key, "results": rows }), text)
}

fn forget(app: &mut App, target: &str) -> Result<Out> {
    let words = format!("forget {target} from loom's search index");
    let refusal = "`loom search forget` is the owner's";
    app.write(Source::Cli, |_, ctx| ctx.as_owner_for(crate::owner::Act::Delete, &words, refusal).map(|_| ()))?;
    // On the writer turn, so no pass is half way through putting it back.
    let _turn = crate::search::fresh::Writer::take(app.db.path(), std::time::Duration::from_secs(30))?
        .ok_or_else(|| Error::refused("another process is writing the search index; try again in a moment"))?;
    let mut db = SearchDb::open(app.db.path(), false)?;
    let keys = db.keys_for(target)?;
    let removed = db.remove(&keys)?;
    let mut deny: Vec<String> = db.meta(DENY)?.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    for k in keys.iter().map(String::as_str).chain([target]) {
        if !deny.iter().any(|d| d == k) {
            deny.push(k.to_string());
        }
    }
    db.set_meta(DENY, &serde_json::to_string(&deny)?)?;
    Out::new(
        &json!({ "removed": removed, "denied": deny.len() }),
        format!("forgot {removed} doc(s); kept out from now on"),
    )
}

fn reindex(app: &mut App) -> Result<Out> {
    let _turn = crate::search::fresh::Writer::take(app.db.path(), std::time::Duration::from_secs(30))?
        .ok_or_else(|| Error::refused("another process is writing the search index; try again in a moment"))?;
    let mut db = SearchDb::open(app.db.path(), false)?;
    db.clear()?;
    let mut ix = Indexer::new(db, &app.cfg)?;
    let pass = ix.once(app.clock.now())?;
    let (docs, chunks) = ix.db.counts()?;
    Out::new(
        &json!({ "docs": docs, "chunks": chunks, "files": pass.files }),
        format!("indexed {docs} docs ({chunks} chunks) from loom and {} files", pass.files),
    )
}

fn run_eval(
    app: &mut App,
    file: &std::path::Path,
    boosts: &[String],
    lexical: bool,
    floor: Option<f32>,
) -> Result<Out> {
    let f = eval::load(file)?;
    let db = read_only(app)?;
    let embed = (!lexical).then(|| crate::search::sock::embed_for(app.db.path()));
    let report = eval::run(&db, &app.cfg, &f, app.clock.now(), boosts, embed, floor)?;
    let text = eval::render(&report);
    Out::new(&report, text)
}
