//! LOOM-158 search on a synthetic fixture: the index built from loom rows, transcripts and docs; the eval harness
//! and its targets; masking; transcripts read incrementally; forget; agents' defaults.

mod common;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use common::{Env, human};
use loom::clock::Ts;
use loom::config::Config;
use loom::domain::input::{DecisionAsk, WorkCreate};
use loom::domain::model::{DecisionKind, WorkState};
use loom::domain::ops;
use loom::search::engine::{self, Request};
use loom::search::eval;
use loom::search::index::Indexer;
use loom::store::search::SearchDb;

const SESSION: &str = "5e55a0b1-0000-4000-8000-000000000001";
const AGENT: &str = "a1b2c3d4e5f6a7b8c";

struct Fixture {
    env: Env,
    projects: PathBuf,
    main: PathBuf,
    docs: PathBuf,
}

fn line(v: serde_json::Value) -> String {
    format!("{v}\n")
}

fn prompt(text: &str, at: &str) -> String {
    line(serde_json::json!({
        "parentUuid": null, "isSidechain": false, "promptId": "p", "type": "user",
        "message": { "role": "user", "content": text }, "timestamp": at, "origin": { "kind": "human" },
        "sessionId": SESSION
    }))
}

fn answer(text: &str, at: &str) -> String {
    line(serde_json::json!({
        "parentUuid": "x", "isSidechain": false,
        "message": { "model": "m", "id": "msg", "type": "message", "role": "assistant",
                     "content": [{ "type": "text", "text": text }] },
        "type": "assistant", "timestamp": at
    }))
}

fn tool_call(at: &str) -> String {
    line(serde_json::json!({
        "parentUuid": "x", "isSidechain": false,
        "message": { "model": "m", "id": "msg", "type": "message", "role": "assistant",
                     "content": [{ "type": "tool_use", "id": "t", "name": "Bash", "input": { "command": "ls" } }] },
        "type": "assistant", "timestamp": at
    }))
}

fn tool_result(body: &str) -> String {
    line(serde_json::json!({
        "parentUuid": "x", "isSidechain": false, "type": "user",
        "message": { "role": "user", "content": [{ "type": "tool_result", "tool_use_id": "t", "content": body }] }
    }))
}

fn handback(text: &str, at: &str) -> String {
    line(serde_json::json!({
        "parentUuid": "x", "isSidechain": true,
        "message": { "model": "m", "id": "msg", "type": "message", "role": "assistant",
                     "content": [{ "type": "tool_use", "id": "h", "name": "SubagentHandback", "input": { "message": text } }] },
        "type": "assistant", "timestamp": at
    }))
}

fn append(path: &Path, text: &str) {
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(path).unwrap();
    f.write_all(text.as_bytes()).unwrap();
}

fn mtime(path: &Path) -> Ts {
    let ms = std::fs::metadata(path).unwrap().modified().unwrap().duration_since(UNIX_EPOCH).unwrap().as_millis();
    Ts::from_unix_ms(ms as i64)
}

fn fixture(name: &str) -> Fixture {
    let mut env = Env::new(name);
    let projects = env.dir.join("projects");
    let proj = projects.join("-w");
    std::fs::create_dir_all(proj.join(SESSION).join("subagents")).unwrap();
    let docs = env.dir.join("memory");
    std::fs::create_dir_all(&docs).unwrap();
    env.cfg.search.transcripts = vec![format!("{}/*", projects.display())];
    env.cfg.search.docs = vec![format!("{}/*.md", docs.display())];
    env.cfg.search.exclude = vec!["**/excluded-*".into()];
    Fixture { main: proj.join(format!("{SESSION}.jsonl")), env, projects, docs }
}

fn seed(fx: &mut Fixture) {
    let env = &mut fx.env;
    let registry = env.work_with(WorkCreate {
        title: "Orders for TLDs whose registry asks an extra question".into(),
        body_md: "Some registries need extra data at registration; the order holds until it is given.".into(),
        ..Default::default()
    });
    let notifier = env.work_with(WorkCreate {
        title: "The notifier waits out Azure email rate limits".into(),
        body_md: "Honours Retry-After on PerSubscriptionPerHourLimitExceeded instead of retrying ten times.".into(),
        ..Default::default()
    });
    let old = env.work_with(WorkCreate {
        title: "Email rate limits, the first try".into(),
        body_md: "Cancelled: superseded.".into(),
        ..Default::default()
    });
    env.as_(&human(), |tx, ctx| ops::work::cancel(tx, ctx, &old, "duplicate"));
    env.as_(&human(), |tx, ctx| ops::handoff::write(tx, ctx, &notifier, "Where: PR open, waits on QA proof.", false));
    env.as_(&human(), |tx, ctx| {
        ops::comment::add(tx, ctx, &registry, "The registry form asks for a local contact.", false)
    });
    let d = env.as_(&human(), |tx, ctx| {
        ops::decide::ask(
            tx,
            ctx,
            &DecisionAsk {
                kind: DecisionKind::Decision,
                what: "Hold new landing prod releases".into(),
                ask: "Hold or ship?".into(),
                unblocks: "landing tags".into(),
                options: vec!["Hold".into(), "Ship".into()],
                gate_for: None,
                work_id: None,
            },
        )
    });
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &d.id, "Hold until the owner lifts it"));
    env.as_(&human(), |tx, ctx| ops::msg::send(tx, ctx, "all", "the email rate limit hit again on QA"));
    let _ = (registry, notifier);

    std::fs::write(
        fx.docs.join("landing-prod-hold.md"),
        "# Landing prod hold\nNo landing prod releases until the owner lifts it.\n\n## Why\nThe hero is being reworked.\n",
    )
    .unwrap();
    std::fs::write(fx.docs.join("excluded-eval.md"), "# Eval\nhold landing prod releases\n").unwrap();

    let mut t = String::new();
    t += &prompt("seprate email secuity and phsing scan please", "2026-11-05T09:08:00.000Z");
    t += &tool_call("2026-11-05T09:08:01.000Z");
    t += &tool_result(&"x".repeat(3 * 1024 * 1024));
    t += &answer("Thinking out loud first.", "2026-11-05T09:08:02.000Z");
    t += &answer("Done: ITEM-2 now has the email security split and the phishing scan.", "2026-11-05T09:09:00.000Z");
    t += &prompt("the QA login\nqa-admin@example.test -> Fake9!pass", "2026-11-05T09:10:00.000Z");
    t += &prompt("laptop crashed go build or rust build", "2026-11-05T09:11:00.000Z");
    std::fs::write(&fx.main, t).unwrap();
    let sub = fx.main.with_extension("").join("subagents").join(format!("agent-{AGENT}.jsonl"));
    std::fs::write(
        &sub,
        handback("Final report: the trademark dump is slow on the QA db.", "2026-11-05T10:00:00.000Z"),
    )
    .unwrap();
}

fn index(fx: &Fixture, now: Ts) -> Indexer<'_> {
    let db = SearchDb::open(&fx.env.dir.join("loom.db"), false).unwrap();
    let mut ix = Indexer::new(db, &fx.env.cfg).unwrap();
    ix.once(now).unwrap();
    ix
}

fn reader(fx: &Fixture) -> SearchDb {
    SearchDb::open(&fx.env.dir.join("loom.db"), true).unwrap()
}

fn ask(fx: &Fixture, q: &str) -> engine::Results {
    let req = Request { q: q.into(), limit: 20, now: Some(fx.env.now()), ..Default::default() };
    engine::search(&reader(fx), &fx.env.cfg, &req).unwrap()
}

fn ids(r: &engine::Results) -> Vec<String> {
    r.results.iter().map(|x| x.id.clone()).collect()
}

const EVAL: &str = r#"
[[case]]
n = "registry"
q = "registry asks an extra question"
top = "ITEM-1"

[[case]]
n = "quoted"
q = "\"PerSubscriptionPerHourLimitExceeded\""
top = "ITEM-2"

[[case]]
n = "words"
q = "rate limit email"
top = "ITEM-2"
expect = [{ group = "items", keys = ["ITEM-2", "ITEM-3"], k = 2 }, { group = "messages", keys = ["M-any"], k = 3 }]

[[case]]
n = "typos as typed"
q = "seprate email secuity and phsing scan"
top = "session:5e55a0b1:L1"

[[case]]
n = "decision answered"
q = "hold landing prod releases"
top = "D-1"
expect = [{ group = "docs", keys = ["doc:memory/landing-prod-hold.md"], k = 3 }]

[[case]]
n = "report"
q = "trademark dump slow"
top = "report:a1b2c3d4e5f6a7b8c"

[[case]]
n = "jump"
q = "item 2"
top = "jump:ITEM-2"

[[nonsense]]
q = "purple elephant invoice"
"#;

#[test]
fn the_eval_harness_meets_its_targets_on_the_fixture() {
    let mut fx = fixture("search-eval");
    seed(&mut fx);
    let _ix = index(&fx, fx.env.now());
    let msg = ask(&fx, "email rate limit hit again");
    let m = msg.results.iter().find(|r| r.id.starts_with("msg:")).expect("the room message").id.clone();
    let file: eval::EvalFile = toml::from_str(&EVAL.replace("M-any", m.trim_start_matches("msg:"))).unwrap();
    let report = eval::run(&reader(&fx), &fx.env.cfg, &file, fx.env.now(), &[], None, None).unwrap();
    let text = eval::render(&report);
    let t = &report.targets;
    assert!(t.jumps_100 && t.tops_16_of_20 && t.listed_85 && t.mrr_08 && t.nonsense_0, "{text}");
    assert_eq!(report.tops, (6, 6), "{text}");

    let r = ask(&fx, "rate limit email");
    let pos = |id: &str| ids(&r).iter().position(|x| x == id).unwrap();
    assert!(pos("work:ITEM-2") < pos("work:ITEM-3"), "the cancelled first try ranks under the live item");
    let cancelled = r.results.iter().find(|x| x.id == "work:ITEM-3").unwrap();
    assert!(cancelled.state.as_deref().unwrap().starts_with("cancelled"));
    let agent = engine::search(
        &reader(&fx),
        &fx.env.cfg,
        &Request {
            q: "rate limit email".into(),
            limit: 20,
            explain: true,
            agent: true,
            now: Some(fx.env.now()),
            ..Default::default()
        },
    )
    .unwrap();
    let damped = |r: &engine::Results| {
        r.results
            .iter()
            .find(|x| x.id == "work:ITEM-3")
            .and_then(|x| x.explain.clone())
            .map(|e| e.boosts)
            .unwrap_or_default()
    };
    assert!(!damped(&agent).iter().any(|b| b.starts_with("finished")), "agents get no damping");
}

#[test]
fn rows_say_where_they_matched_and_answer_inline() {
    let mut fx = fixture("search-rows");
    seed(&mut fx);
    let _ix = index(&fx, fx.env.now());
    let r = ask(&fx, "hold landing prod releases");
    let d = r.top.clone().unwrap();
    assert_eq!((d.id.as_str(), d.place.as_str()), ("decision:D-1", "answer"));
    assert_eq!(d.state.as_deref(), Some("answered 3 Nov"));
    let r = ask(&fx, "registry local contact");
    let top = r.top.unwrap();
    assert_eq!(
        (top.id.as_str(), top.title.as_str()),
        ("work:ITEM-1", "ITEM-1 Orders for TLDs whose registry asks an extra question")
    );
    assert!(top.place.starts_with("comment by"), "{}", top.place);
    let marked: Vec<String> = top.marks.iter().map(|[f, l]| top.snippet.chars().skip(*f).take(*l).collect()).collect();
    assert_eq!(marked, ["registry", "local", "contact"]);
    let r = ask(&fx, "\"PerSubscriptionPerHourLimitExceeded\"");
    assert!(r.results.iter().all(|x| x.work_id.as_deref() == Some("ITEM-2")), "{:?}", ids(&r));
    let r = ask(&fx, "seprate email secuity");
    let p = r.results.iter().find(|x| x.kind.as_str() == "prompt").unwrap();
    assert_eq!(p.source, Some("owner_words"));
    assert!(p.place.starts_with("You said in"));
    let r = ask(&fx, "phishing scan");
    let a = r.results.iter().find(|x| x.kind.as_str() == "answer").expect("the turn's final answer");
    assert_eq!(a.source, Some("agent_words"));
    assert!(
        ask(&fx, "thinking out loud").results.iter().all(|x| x.kind.as_str() != "answer"),
        "intermediate text is not kept"
    );
    let r = ask(&fx, "seprate email secuity type:answer");
    assert!(r.results.is_empty(), "a prompt and its answer are separate docs: {:?}", ids(&r));
}

#[test]
fn credentials_never_reach_the_index() {
    let mut fx = fixture("search-mask");
    seed(&mut fx);
    fx.env.work_with(WorkCreate {
        title: "QA super admin".into(),
        body_md: "The login for QA:\n\nqa_owner\nFakestack@12345\n".into(),
        ..Default::default()
    });
    let _ix = index(&fx, fx.env.now());
    let db = reader(&fx);
    for word in ["fake9", "pass", "fake9!pass", "fakestack", "12345"] {
        assert!(db.vocab(word.chars().next().unwrap(), 1).unwrap().iter().all(|v| v != word), "{word} is in fts5vocab");
    }
    let r = ask(&fx, "QA login");
    let p = r.results.iter().find(|x| x.kind.as_str() == "prompt").unwrap();
    let preview = engine::preview(&db, &p.id).unwrap().unwrap();
    assert!(preview.text.contains("[withheld: looks like a login and password]"), "{}", preview.text);
    assert!(!preview.text.contains("Fake9"));
}

/// Whatever `[search] docs` names, the files beside the database (the board's token) and files
/// that aren't text are never indexed.
#[test]
fn search_never_reads_beside_the_database_and_only_text_docs() {
    let mut fx = fixture("search-guarded");
    seed(&mut fx);
    std::fs::write(fx.env.dir.join("serve.md"), "zzsecrettoken\n").unwrap();
    std::fs::write(fx.docs.join("notes.sh"), "zzshellword\n").unwrap();
    std::fs::write(fx.docs.join("notes.md"), "zzmarkdownword\n").unwrap();
    fx.env.cfg.search.docs = vec![format!("{}/*", fx.env.dir.display()), format!("{}/*", fx.docs.display())];
    let _ix = index(&fx, fx.env.now());
    assert!(ask(&fx, "zzsecrettoken").results.is_empty(), "beside the database");
    assert!(ask(&fx, "zzshellword").results.is_empty(), "not a text file");
    assert!(!ask(&fx, "zzmarkdownword").results.is_empty(), "a Markdown doc is indexed");
}

#[test]
fn transcripts_are_read_as_they_grow() {
    let mut fx = fixture("search-grow");
    seed(&mut fx);
    let start = mtime(&fx.main);
    let mut ix = index(&fx, start);
    let quiet = |p: &Path| mtime(p).plus(Duration::from_secs(11 * 60));

    append(&fx.main, &prompt("a brand new zebracrossing word", "2026-11-05T11:00:00.000Z"));
    append(&fx.main, &answer("Working on the zebracrossing thing.", "2026-11-05T11:00:05.000Z"));
    ix.files_pass(mtime(&fx.main)).unwrap();
    let r = ask(&fx, "zebracrossing");
    assert_eq!(r.results.iter().map(|x| x.kind.as_str()).collect::<Vec<_>>(), ["prompt"], "the open turn's text waits");

    ix.files_pass(quiet(&fx.main)).unwrap();
    let kinds: Vec<&str> = ask(&fx, "zebracrossing").results.iter().map(|x| x.kind.as_str()).collect();
    assert!(kinds.contains(&"answer"), "a quiet turn is closed: {kinds:?}");

    std::fs::remove_file(&fx.main).unwrap();
    ix.files_pass(quiet(&fx.docs)).unwrap();
    let r = ask(&fx, "seprate email secuity");
    let p = r.results.iter().find(|x| x.kind.as_str() == "prompt").expect("owner words outlive the transcript");
    let preview = engine::preview(&reader(&fx), &p.id).unwrap().unwrap();
    assert!(preview.transcript_gone);
    assert!(ask(&fx, "phishing scan").results.iter().any(|x| x.kind.as_str() == "answer"), "answers are kept too");

    let sub = fx.main.with_extension("").join("subagents").join(format!("agent-{AGENT}.jsonl"));
    std::fs::write(&sub, handback("Short: koala.", "2026-11-06T10:00:00.000Z")).unwrap();
    ix.files_pass(quiet(&sub)).unwrap();
    assert_eq!(ask(&fx, "koala").results.len(), 1, "a shrunk file is read again");
    assert!(ask(&fx, "trademark dump").results.is_empty(), "its report is the new one");

    std::fs::remove_file(fx.docs.join("landing-prod-hold.md")).unwrap();
    ix.files_pass(quiet(&fx.docs)).unwrap();
    assert!(ask(&fx, "hero reworked").results.is_empty(), "a deleted doc leaves the index");
    assert!(ask(&fx, "hold landing prod releases").results.iter().all(|x| !x.target.contains("excluded-")));
    let _ = &fx.projects;
}

#[test]
fn forget_keeps_a_doc_out_and_reindex_rebuilds() {
    let mut fx = fixture("search-forget");
    seed(&mut fx);
    let mut ix = index(&fx, fx.env.now());
    let r = ask(&fx, "laptop crashed");
    let id = r.results[0].id.clone();
    ix.db.remove(std::slice::from_ref(&id)).unwrap();
    ix.db.set_meta(loom::search::index::DENY, &serde_json::to_string(&[&id]).unwrap()).unwrap();
    ix.db.clear().unwrap();
    let mut again = Indexer::new(SearchDb::open(&fx.env.dir.join("loom.db"), false).unwrap(), &fx.env.cfg).unwrap();
    again.once(fx.env.now()).unwrap();
    assert!(ask(&fx, "laptop crashed").results.is_empty(), "a forgotten doc stays out after a reindex");
    assert!(!ask(&fx, "registry").results.is_empty(), "everything else is back");
}

#[test]
fn loom_rows_follow_the_event_log() {
    let mut fx = fixture("search-events");
    seed(&mut fx);
    let cfg = fx.env.cfg.clone();
    let mut ix = Indexer::new(SearchDb::open(&fx.env.dir.join("loom.db"), false).unwrap(), &cfg).unwrap();
    ix.once(fx.env.now()).unwrap();
    let id = fx.env.work("Quokka migration plan");
    assert!(ask(&fx, "quokka").results.is_empty());
    ix.loom_pass().unwrap();
    assert_eq!(ids(&ask(&fx, "quokka")), [format!("work:{id}")]);
    fx.env.as_(&human(), |tx, ctx| ops::comment::add(tx, ctx, &id, "Wombat notes for the plan.", false));
    ix.loom_pass().unwrap();
    let r = ask(&fx, "wombat");
    assert_eq!(ids(&r), [format!("work:{id}")], "a comment hit is its item's row");
    let state = fx.env.state(&id).state;
    assert_ne!(state, WorkState::Done);
    let _: &Config = &fx.env.cfg;
}

/// A stand-in for the model: words in one concept share a dimension, every other word hashes to its own, so "tld
/// scope" means the registry item without sharing a word with it, and the nonsense words mean nothing indexed.
struct Concepts;

const CONCEPTS: [&[&str]; 4] = [
    &["tld", "tlds", "registry", "registries", "registration"],
    &["scope", "extra", "question", "asks", "data"],
    &["email", "mail", "notifier"],
    &["purple", "elephant", "invoice"],
];

fn concept_vector(text: &str) -> Vec<f32> {
    let mut v = vec![0f32; loom::search::embed::DIMS];
    let text = text.strip_prefix("Represent this sentence for searching relevant passages: ").unwrap_or(text);
    for w in text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase) {
        let dim = match CONCEPTS.iter().position(|c| c.contains(&w.as_str())) {
            Some(i) => i,
            None => 8 + (w.bytes().fold(7u64, |h, b| h.wrapping_mul(31).wrapping_add(b as u64)) % 370) as usize,
        };
        v[dim] += 1.0;
    }
    loom::search::embed::normalise(&mut v);
    v
}

impl loom::search::embed::Passages for Concepts {
    fn passage(&self, text: &str) -> loom::error::Result<Vec<f32>> {
        Ok(concept_vector(text))
    }
}

fn embed_all(fx: &Fixture) {
    let mut db = SearchDb::open(&fx.env.dir.join("loom.db"), false).unwrap();
    while loom::search::index::embed_step(&mut db, &Concepts).unwrap() > 0 {}
}

/// `floor` is in standard deviations above the query's mean cosine, as the engine's.
fn ask_meaning(fx: &Fixture, q: &str, floor: f32) -> engine::Results {
    let embed = engine::Embed(std::sync::Arc::new(|q: &str| Ok(concept_vector(q))));
    let req = Request {
        q: q.into(),
        limit: 20,
        now: Some(fx.env.now()),
        embed: Some(embed),
        floor: Some(floor),
        explain: true,
        ..Default::default()
    };
    engine::search(&reader(fx), &fx.env.cfg, &req).unwrap()
}

#[test]
fn the_meaning_leg_finds_what_shares_no_word_and_nonsense_finds_nothing() {
    let mut fx = fixture("search-meaning");
    seed(&mut fx);
    let _ix = index(&fx, fx.env.now());
    assert!(ask(&fx, "tld scope").results.is_empty(), "no word of it is indexed");
    embed_all(&fx);
    let (embedded, waiting) = reader(&fx).embed_counts().unwrap();
    assert!(embedded > 0 && waiting == 0, "{embedded} embedded, {waiting} waiting");

    let r = ask_meaning(&fx, "tld scope", 2.0);
    let top = r.results.first().expect("a meaning hit");
    assert_eq!(top.id, "work:ITEM-1", "{:?}", ids(&r));
    assert_eq!(top.why, "similar");
    assert!(top.marks.is_empty(), "a meaning-only row has nothing in bold");
    assert_eq!(r.index.semantic, loom::search::embed::Semantic::On);

    let both = ask_meaning(&fx, "registry extra question", 2.0);
    let row = both.results.iter().find(|x| x.id == "work:ITEM-1").unwrap();
    assert_eq!(row.why, "both", "found by the words and the meaning");
    let e = row.explain.as_ref().unwrap();
    assert!(e.lexical_rank.is_some() && e.semantic_rank.is_some() && e.rrf.is_some());

    assert_eq!(ask_meaning(&fx, "purple elephant invoice", 2.0).total, 0, "the floor keeps nonsense out");
    let quoted = ask_meaning(&fx, "\"PerSubscriptionPerHourLimitExceeded\"", 0.0);
    assert!(quoted.results.iter().all(|x| x.why != "similar"), "a quoted phrase has no meaning leg");

    let off = engine::search(
        &reader(&fx),
        &fx.env.cfg,
        &Request {
            q: "tld scope".into(),
            now: Some(fx.env.now()),
            embed: Some(engine::Embed(std::sync::Arc::new(|_: &str| Err(loom::search::embed::Semantic::NoServe)))),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!((off.total, off.index.semantic), (0, loom::search::embed::Semantic::NoServe), "lexical, and says why");
}

#[test]
fn related_and_the_duplicate_check_read_the_stored_vectors() {
    use loom::search::related;
    let mut fx = fixture("search-related");
    seed(&mut fx);
    let again = fx.env.work_with(WorkCreate {
        title: "Registry asks an extra question on some TLD orders".into(),
        body_md: "The registration needs extra data from the registry.".into(),
        ..Default::default()
    });
    let _ix = index(&fx, fx.env.now());
    embed_all(&fx);
    let db = reader(&fx);
    let rows =
        related::related(&db, &fx.env.cfg, "work:ITEM-1", 5, Some(1.0), &engine::reader_scope(false, None)).unwrap();
    assert_eq!(rows.first().map(|r| r.id.as_str()), Some(format!("work:{again}").as_str()), "{rows:?}");
    assert!(rows.iter().all(|r| r.id != "work:ITEM-1"), "never the item itself");
    assert!(
        related::related(&db, &fx.env.cfg, "work:ITEM-1", 5, Some(50.0), &engine::reader_scope(false, None))
            .unwrap()
            .is_empty(),
        "hidden when weak"
    );

    let v = concept_vector(&related::item_text("ITEM-99", "TLD registry extra question", ""));
    let dups: Vec<String> =
        related::duplicates(&db, &v, "ITEM-99", Some(0.5)).unwrap().into_iter().map(|d| d.id).collect();
    assert!(dups.contains(&"ITEM-1".to_string()) && dups.contains(&again), "{dups:?}");
    assert!(
        related::duplicates(&db, &concept_vector("email notifier"), &again, Some(0.9))
            .unwrap()
            .iter()
            .all(|d| d.id != "ITEM-1")
    );
}

#[test]
fn board_searches_are_logged_for_insights_and_rephrasing_counts() {
    let mut fx = fixture("search-log");
    seed(&mut fx);
    let _ix = index(&fx, fx.env.now());
    let mut db = SearchDb::open(&fx.env.dir.join("loom.db"), false).unwrap();
    let at = |s: &str| format!("2026-11-07T10:00:{s}.000Z");
    let entry = |at: &str, q: &str, results, clicked_rank, ms_to_click| loom::store::search::LogEntry {
        at: at.to_string(),
        query: q.to_string(),
        results,
        clicked_rank,
        ms_to_click,
    };
    db.log_search(&entry(&at("00"), "tld scop", 0, None, None), &at("00"), "2026-10-01T00:00:00.000Z").unwrap();
    db.log_search(&entry(&at("10"), "tld scope", 4, Some(5), Some(900)), &at("00"), "2026-10-01T00:00:00.000Z")
        .unwrap();
    db.log_search(&entry(&at("20"), "registry", 3, Some(1), Some(400)), &at("19"), "2026-10-01T00:00:00.000Z").unwrap();
    let s = db.log_stats("2026-11-01T00:00:00.000Z").unwrap();
    assert_eq!(
        s,
        loom::store::search::LogStats { searches: 3, zero_results: 1, rephrased: 1, clicks: 2, clicks_below_3: 1 }
    );
    db.log_search(&entry(&at("30"), "x", 1, None, None), &at("29"), "2026-11-07T10:00:15.000Z").unwrap();
    assert_eq!(db.log_stats("2026-01-01T00:00:00.000Z").unwrap().searches, 2, "older than 30 days are dropped");
    assert_eq!(db.clear_log().unwrap(), 2);
}

// An agent's `loom search` never carries room messages (a desk thread is private, and the
// index can't tell whose it is); they are `loom room search`'s, which judges each one. The owner's search has them.
#[test]
fn an_agent_search_never_returns_room_messages() {
    let mut fx = fixture("search-desk");
    fx.env.start_session("s1");
    fx.env.as_(&common::session("s1"), |tx, ctx| ops::desk::say(tx, ctx, "the narwhal plan is private", None, vec![]));
    fx.env.as_(&human(), |tx, ctx| ops::msg::send(tx, ctx, "all", "narwhal notes for everyone"));
    let _ix = index(&fx, fx.env.now());
    let owner = ask(&fx, "narwhal");
    assert_eq!(owner.results.len(), 2, "{:?}", ids(&owner));
    let req = Request {
        q: "narwhal".into(),
        limit: 20,
        now: Some(fx.env.now()),
        agent: true,
        session: Some("s2".into()),
        ..Default::default()
    };
    let agent = engine::search(&reader(&fx), &fx.env.cfg, &req).unwrap();
    assert!(agent.results.is_empty(), "{:?}", ids(&agent));
    for key in ids(&owner) {
        let id = key.trim_start_matches("msg:").to_string();
        let jump = engine::search(&reader(&fx), &fx.env.cfg, &Request { q: id.clone(), ..req.clone() }).unwrap();
        assert!(jump.results.is_empty(), "an exact {id} doesn't open it either: {:?}", ids(&jump));
    }
}

// `loom search related` keeps an agent's reader scope: no room messages.
#[test]
fn related_rows_follow_the_readers_scope() {
    use loom::search::related;
    let mut fx = fixture("search-related-desk");
    seed(&mut fx);
    fx.env.start_session("s1");
    let text = "Privately: the registry asks extra questions for some TLD orders at registration time.";
    fx.env.as_(&common::session("s1"), |tx, ctx| ops::desk::say(tx, ctx, text, None, vec![]));
    let _ix = index(&fx, fx.env.now());
    embed_all(&fx);
    let db = reader(&fx);
    let kinds = |scope: &loom::store::search::Scope| {
        related::related(&db, &fx.env.cfg, "work:ITEM-1", 10, Some(-100.0), scope)
            .unwrap()
            .into_iter()
            .map(|r| r.kind)
            .collect::<Vec<_>>()
    };
    let owner = kinds(&engine::reader_scope(false, None));
    assert!(owner.contains(&loom::search::model::Kind::Message), "the owner's related has the message: {owner:?}");
    let agent = kinds(&engine::reader_scope(true, Some("s2".into())));
    assert!(!agent.contains(&loom::search::model::Kind::Message), "an agent's has none: {agent:?}");
}

/// An id however the owner types it (`d1`, `D1`, `D 1`, `d-1`, `1`) opens that decision first; a bare
/// number with no such decision opens the item.
#[test]
fn ids_are_found_however_they_are_typed() {
    let mut fx = fixture("search-id-forms");
    seed(&mut fx);
    let _ix = index(&fx, quiet_all(&fx));
    for q in ["D-1", "d1", "D1", "D 1", "d-1", "1"] {
        let r = ask(&fx, q);
        assert_eq!(r.top.as_ref().map(|t| t.id.as_str()), Some("decision:D-1"), "{q}");
    }
    let r = ask(&fx, "3");
    assert_eq!(r.top.as_ref().map(|t| t.id.as_str()), Some("work:ITEM-3"), "no D-3: the item");
    assert_eq!(ask(&fx, "item3").top.map(|t| t.id), Some("work:ITEM-3".to_string()));
}

/// A bare number is also a word. With no decision or item of that number, `404` finds the text holding it;
/// when one exists it opens first, and the text holding the number follows.
#[test]
fn a_bare_number_also_finds_the_text_holding_it() {
    let mut fx = fixture("search-number-words");
    seed(&mut fx);
    let renew = fx
        .env
        .work_with(WorkCreate { title: "Renewals fail with HTTP 404 from the registry".into(), ..Default::default() });
    let tries =
        fx.env.work_with(WorkCreate { title: "Retry budget is 3 tries per order".into(), ..Default::default() });
    // A mention of an id that doesn't exist here (another tracker's) doesn't jump ahead of the text.
    fx.env.work_with(WorkCreate {
        title: "Old tracker import".into(),
        body_md: "Came over from the old tracker as ITEM-404.".into(),
        ..Default::default()
    });
    let _ix = index(&fx, quiet_all(&fx));
    let r = ask(&fx, "404");
    assert_eq!(r.top.as_ref().map(|t| t.id.clone()), Some(format!("work:{renew}")), "{:?}", ids(&r));
    let r = ask(&fx, "3");
    assert_eq!(r.top.as_ref().map(|t| t.id.as_str()), Some("work:ITEM-3"), "{:?}", ids(&r));
    let at = ids(&r).iter().position(|k| *k == format!("work:{tries}"));
    assert!(at.is_some_and(|i| i > 0), "the text holding 3 follows the item: {:?}", ids(&r));
}

/// A transcript is found by its exact file name: case counts, `_` and `%` are no wildcards, and a shorter
/// id never answers for a longer one; a Windows path's backslash counts as the separator.
#[test]
fn a_transcript_is_found_by_its_exact_name() {
    let fx = fixture("search-source-exact");
    let mut db = SearchDb::open(&fx.env.dir.join("loom.db"), false).unwrap();
    let row = |p: &str| loom::search::model::SourceRow {
        path: p.into(),
        size: 0,
        mtime: String::new(),
        done_off: 0,
        done_line: 0,
    };
    let win = r"C:\h\.claude\x\win-3.jsonl";
    for p in ["/h/.claude/projects/x/abc-1.jsonl", "/h/.claude/projects/x/ABC-2.jsonl", "/p/other\\lone.jsonl", win] {
        db.set_source(&row(p)).unwrap();
    }
    assert_eq!(db.source_ending("abc-1.jsonl").unwrap().as_deref(), Some("/h/.claude/projects/x/abc-1.jsonl"));
    assert_eq!(db.source_ending("1.jsonl").unwrap(), None, "a shorter id");
    assert_eq!(db.source_ending("abc-2.jsonl").unwrap(), None, "case counts");
    assert_eq!(db.source_ending("abc_1.jsonl").unwrap(), None, "_ is no wildcard");
    assert_eq!(db.source_ending("%.jsonl").unwrap(), None, "% is no wildcard");
    // A backslash separates only on Windows; on Unix it is part of a file's name.
    let want = |p: &'static str| cfg!(windows).then_some(p.to_string());
    assert_eq!(db.source_ending("win-3.jsonl").unwrap(), want(win));
    assert_eq!(db.source_ending("lone.jsonl").unwrap(), want("/p/other\\lone.jsonl"));
}

/// Searching what the owner typed ("what is status") puts every message of theirs holding it first,
/// newest first, each with the agent's reply after it and a link to that moment of the conversation.
#[test]
fn the_owners_own_messages_come_first_newest_first_with_the_reply() {
    let mut fx = fixture("search-said");
    seed(&mut fx);
    let mut t = std::fs::read_to_string(&fx.main).unwrap();
    t += &prompt("what is status of the notifier", "2026-11-05T12:00:00.000Z");
    t += &answer("ITEM-2 is in review; QA proof is next.", "2026-11-05T12:00:30.000Z");
    t += &prompt("ok and what is status now", "2026-11-05T13:00:00.000Z");
    t += &answer("ITEM-2 passed QA.", "2026-11-05T13:00:20.000Z");
    t += &prompt("status page colours", "2026-11-05T14:00:00.000Z");
    t += &prompt("so what is the status now?", "2026-11-05T15:00:00.000Z");
    std::fs::write(&fx.main, t).unwrap();
    let _ix = index(&fx, quiet_all(&fx));
    let r = ask(&fx, "what is status");
    let said: Vec<&engine::Row> = r.results.iter().take_while(|x| x.why == "phrase").collect();
    assert_eq!(said.len(), 3, "{:?}", ids(&r));
    assert!(said[0].at > said[1].at && said[1].at > said[2].at, "newest first");
    assert!(said[0].title.contains("what is the status now"), "near-identical wording: {}", said[0].title);
    assert!(said[1].snippet.contains("what is status now"), "{}", said[1].snippet);
    assert_eq!(said[1].reply.as_deref(), Some("ITEM-2 passed QA."));
    assert!(said[1].target.starts_with("/sessions/") && said[1].target.contains("?at="), "{}", said[1].target);
    assert_eq!(r.top.as_ref().map(|t| t.id.clone()), Some(said[0].id.clone()));
    assert!(!said.iter().any(|x| x.snippet.contains("colours")), "only the words as typed");
}

/// A time past every fixture file's last change, so every turn reads as closed.
fn quiet_all(fx: &Fixture) -> Ts {
    let last = [mtime(&fx.main), mtime(&fx.docs)].into_iter().max().unwrap();
    last.plus(std::time::Duration::from_secs(11 * 60))
}

fn db_path(fx: &Fixture) -> PathBuf {
    fx.env.dir.join("loom.db")
}

/// A new item is found by the next search, with no server: the reader brings loom's rows up to the event log, and
/// until then the results say how far behind the index is.
#[test]
fn a_new_item_is_found_right_after_its_write() {
    let mut fx = fixture("search-fresh");
    seed(&mut fx);
    index(&fx, fx.env.now());
    fx.env.advance(5);
    let id = fx.env.work("Platypus import from the old tracker");
    fx.env.advance(3);
    let stale = ask(&fx, "platypus");
    assert!(stale.results.is_empty());
    assert!(stale.index.behind > 0, "the lag shows: {:?}", stale.index);
    assert_eq!(stale.index.lag_s, Some(180), "the oldest change waited 3 minutes");
    let done = loom::search::fresh::catch_up(&db_path(&fx), &fx.env.cfg, Duration::from_secs(60)).unwrap();
    assert!(!done.busy && done.docs > 0, "{done:?}");
    let fresh = ask(&fx, "platypus");
    assert_eq!(ids(&fresh), [format!("work:{id}")]);
    assert_eq!((fresh.index.behind, fresh.index.lag_s), (0, Some(0)), "caught up");
}

/// Readers and the keeper take turns writing the index: while another writer has the turn, a reader searches what
/// is there and says so, and catches up once the turn frees.
#[test]
fn a_reader_waits_its_turn_behind_another_writer() {
    let mut fx = fixture("search-turns");
    seed(&mut fx);
    index(&fx, fx.env.now());
    let id = fx.env.work("Wallaby export");
    let path = db_path(&fx);
    let turn = loom::search::fresh::Writer::take(&path, Duration::ZERO).unwrap().expect("the turn is free");
    let busy = loom::search::fresh::catch_up(&path, &fx.env.cfg, Duration::from_secs(60)).unwrap();
    assert!(busy.busy, "another writer has the turn");
    assert!(ask(&fx, "wallaby").results.is_empty(), "nothing written while it waited");
    drop(turn);
    loom::search::fresh::catch_up(&path, &fx.env.cfg, Duration::from_secs(60)).unwrap();
    assert_eq!(ids(&ask(&fx, "wallaby")), [format!("work:{id}")]);
}

/// With no keeper on the socket, the CLI's meaning leg is this process's own model: it says what the model needs,
/// never that a server is missing.
#[test]
fn the_meaning_leg_needs_no_server() {
    let fx = fixture("search-no-serve");
    let embed = loom::search::sock::embed_for(&db_path(&fx));
    let state = (embed.0)("tld scope").unwrap_err();
    assert!(
        matches!(state, loom::search::embed::Semantic::NoModel | loom::search::embed::Semantic::Unsupported),
        "{state:?}"
    );
}

/// The meaning leg in this process, a stand-in model in place of the pinned one: the engine fuses its vectors with
/// the words with no `loom serve` and no socket, and says meaning search is on.
#[test]
fn meaning_results_come_back_in_process() {
    let mut fx = fixture("search-in-process");
    seed(&mut fx);
    index(&fx, quiet_all(&fx));
    embed_all(&fx);
    let embed = engine::Embed(std::sync::Arc::new(|q: &str| Ok(concept_vector(q))));
    let req = Request {
        q: "tld scope".into(),
        limit: 20,
        now: Some(fx.env.now()),
        embed: Some(embed),
        floor: Some(1.0),
        ..Default::default()
    };
    let r = engine::search(&reader(&fx), &fx.env.cfg, &req).unwrap();
    assert_eq!(r.index.semantic, loom::search::embed::Semantic::On);
    assert!(r.results.iter().any(|x| x.why == "similar" || x.why == "both"), "{:?}", ids(&r));
}

/// An item whose title is the query goes over one that only mentions the words, however often.
#[test]
fn session_resume_puts_the_exact_title_first() {
    let mut fx = fixture("search-title");
    let busy = fx.env.work_with(WorkCreate {
        title: "Idle sessions wake for their messages".into(),
        body_md: "When a session stops, session resume restarts it. The session resume prompt names its \
                  subagents; session resume after usage limits waits for the reset."
            .into(),
        ..Default::default()
    });
    for note in ["session resume failed once", "session resume works after the fix", "session resume is logged"] {
        fx.env.as_(&human(), |tx, ctx| ops::comment::add(tx, ctx, &busy, note, false));
    }
    let exact = fx.env.work("Session resume from the app");
    index(&fx, fx.env.now());
    let r = ask(&fx, "session resume");
    assert_eq!(r.top.as_ref().map(|t| t.id.clone()), Some(format!("work:{exact}")), "{:?}", ids(&r));
}

/// "Did you mean" weighs how common words are: the owner's own rare typo is not taken as the word, the closest
/// common word wins over a rarer one as near, and it is offered even when the typo found something.
#[test]
fn did_you_mean_offers_the_common_word() {
    let mut fx = fixture("search-typo");
    for n in 0..32 {
        fx.env.work(&format!("Session notes {n}: resume where it stopped"));
    }
    fx.env.work("Rese of the old plan");
    fx.env.work("Rese again");
    let typo = fx.env.work("The sesion list, as typed");
    index(&fx, fx.env.now());
    let r = ask(&fx, "sesion resme");
    assert_eq!(r.suggestion.as_deref(), Some("session resume"), "{:?}", ids(&r));
    let found = ask(&fx, "sesion");
    assert_eq!(ids(&found), [format!("work:{typo}")]);
    assert_eq!(found.suggestion.as_deref(), Some("session"), "offered with results too");
    assert_eq!(ask(&fx, "session resume").suggestion, None, "common words are left alone");
}

/// The as-you-type pass is the words only: it never asks for a vector or runs the search for the owner's own
/// messages.
#[test]
fn the_quick_pass_is_words_only() {
    let mut fx = fixture("search-quick");
    seed(&mut fx);
    index(&fx, quiet_all(&fx));
    let asked = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = asked.clone();
    let embed = engine::Embed(std::sync::Arc::new(move |q: &str| {
        count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(concept_vector(q))
    }));
    let req = Request {
        q: "seprate email secuity".into(),
        limit: 20,
        now: Some(fx.env.now()),
        embed: Some(embed),
        quick: true,
        ..Default::default()
    };
    let r = engine::search(&reader(&fx), &fx.env.cfg, &req).unwrap();
    assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 0, "no vector asked");
    assert!(r.results.iter().all(|x| x.why != "phrase" && x.why != "similar"), "{:?}", ids(&r));
    let full = engine::search(&reader(&fx), &fx.env.cfg, &Request { quick: false, ..req }).unwrap();
    assert!(asked.load(std::sync::atomic::Ordering::SeqCst) > 0, "the full pass asks for one");
    assert!(full.results.iter().any(|x| x.why == "phrase"), "{:?}", ids(&full));
}

/// The kinds each name the app sends stands for, as the app's filters read them from the same file.
#[test]
fn the_apps_kind_names_expand_as_the_engine_does() {
    let names: std::collections::BTreeMap<String, Vec<String>> =
        serde_json::from_str(include_str!("../fixtures/contract/search-kinds.json")).unwrap();
    for (name, kinds) in names {
        let engine: Vec<String> =
            loom::search::query::kinds_for(&name).iter().map(|k| k.as_str().to_string()).collect();
        assert_eq!(engine, kinds, "{name}");
    }
}

/// Words that match nothing are searched as the spelling nearby, in the same call; the typed words stay named and
/// their filters kept; `exact` searches them as typed.
#[test]
fn a_typo_is_searched_as_the_spelling_nearby() {
    let mut fx = fixture("search-correct");
    for n in 0..32 {
        fx.env.work(&format!("Session notes {n}: resume where it stopped"));
    }
    index(&fx, fx.env.now());
    let run = |q: &str, correct: bool| {
        let req = Request { q: q.into(), limit: 20, now: Some(fx.env.now()), correct, ..Default::default() };
        engine::search(&reader(&fx), &fx.env.cfg, &req).unwrap()
    };
    let fixed = run("sesion resme", true);
    assert_eq!(fixed.corrected_from.as_deref(), Some("sesion resme"));
    assert_eq!(fixed.query, "session resume");
    assert!(fixed.total > 0 && fixed.suggestion.is_none(), "{:?}", ids(&fixed));
    let filtered = run("sesion type:pr", true);
    assert_eq!(filtered.total, 0, "the filter is kept, so nothing matches: {:?}", ids(&filtered));
    let typed = run("sesion resme", false);
    assert_eq!((typed.total, typed.corrected_from), (0, None));
    assert_eq!(typed.suggestion.as_deref(), Some("session resume"), "offered, not searched");
}

/// The quick pass ranks chunks holding every word (a comment's chunk carries its item's title); a row whose words
/// sit in two bodies comes with the full pass.
#[test]
fn the_quick_pass_ranks_chunks_holding_every_word() {
    let mut fx = fixture("search-quick-chunks");
    let whole = fx.env.work("Pelican harbour cranes");
    let titled = fx.env.work("Pelican nesting season");
    fx.env.as_(&human(), |tx, ctx| ops::comment::add(tx, ctx, &titled, "the harbour wall needs repair", false));
    let spread = fx.env.work_with(WorkCreate {
        title: "Spring counts".into(),
        body_md: "The pelican count is up this year.".into(),
        ..Default::default()
    });
    fx.env.as_(&human(), |tx, ctx| ops::comment::add(tx, ctx, &spread, "the harbour count waits for May", false));
    index(&fx, fx.env.now());
    let req =
        Request { q: "pelican harbour".into(), limit: 20, now: Some(fx.env.now()), quick: true, ..Default::default() };
    let quick = engine::search(&reader(&fx), &fx.env.cfg, &req).unwrap();
    let full = engine::search(&reader(&fx), &fx.env.cfg, &Request { quick: false, ..req }).unwrap();
    let has = |r: &engine::Results, id: &str| {
        let key = format!("work:{id}");
        r.top.as_ref().is_some_and(|t| t.id == key) || ids(r).contains(&key)
    };
    assert!(has(&quick, &whole) && has(&quick, &titled) && !has(&quick, &spread), "{:?}", ids(&quick));
    assert!(has(&full, &whole) && has(&full, &titled) && has(&full, &spread), "{:?}", ids(&full));
}

/// How long a search takes on a stand-in index of 50,000 items, printed, never asserted (tests never time the wall
/// clock): `cargo test --test search -- --ignored --nocapture fifty_thousand`. The dense corpus puts every query
/// word in about 40% of the items, a worst case; the sparse one spells words as variants, so its queries find
/// next to nothing and show the fixed cost.
#[test]
#[ignore = "a measurement: run by hand"]
fn fifty_thousand_items_measured() {
    for dense in [true, false] {
        measure_fifty_thousand(dense);
    }
}

fn measure_fifty_thousand(dense: bool) {
    use loom::search::model::{Kind, NewChunk, NewDoc};
    let fx = fixture(if dense { "search-50k-dense" } else { "search-50k-sparse" });
    index(&fx, fx.env.now());
    let mut db = SearchDb::open(&db_path(&fx), false).unwrap();
    const WORDS: [&str; 24] = [
        "session", "resume", "room", "map", "merge", "gate", "disk", "guard", "heavy", "search", "index", "app",
        "palette", "review", "release", "build", "proof", "handoff", "subagent", "owner", "thread", "reach", "sync",
        "page",
    ];
    let mut batch = Vec::new();
    for n in 0..50_000usize {
        let w = |k: usize| {
            let word = WORDS[(n.wrapping_mul(2654435761).wrapping_add(k * 7919)) % WORDS.len()];
            // The sparse corpus spells most words as one of a thousand variants no query word is a prefix of.
            if dense || (n / 24 + k) % 40 == 0 { word.to_string() } else { format!("v{}{word}", (n * 31 + k) % 1000) }
        };
        let title = format!("{} {} {} for item {n}", w(1), w(2), w(3));
        let body =
            format!("{} {} {} {} {} and the {} {} it needs, item {n}", w(4), w(5), w(6), w(7), w(8), w(9), w(10));
        batch.push(NewDoc {
            key: format!("work:BENCH-{n}"),
            kind: Kind::Item,
            target: format!("/work/BENCH-{n}"),
            title,
            work_id: Some(format!("BENCH-{n}")),
            session_id: None,
            repo: None,
            actor_id: None,
            at: "2026-12-01T00:00:00.000Z".into(),
            chunks: vec![NewChunk { body, keep: true, src_line: None, src_from: None, src_len: None }],
            refs: Vec::new(),
        });
        if batch.len() == 1000 {
            db.put(&batch).unwrap();
            batch.clear();
        }
    }
    let queries = [
        "session resume",
        "room map",
        "merge gate",
        "disk guard heavy",
        "search index",
        "app palette",
        "review proof",
        "handoff subagent",
        "thread reach",
        "sesion resme",
    ];
    let embed = engine::Embed(std::sync::Arc::new(|q: &str| Ok(concept_vector(q))));
    for quick in [true, false] {
        let mut took = Vec::new();
        for q in queries {
            let req = Request {
                q: q.into(),
                limit: 20,
                now: Some(fx.env.now()),
                quick,
                embed: (!quick).then(|| embed.clone()),
                ..Default::default()
            };
            let reader = reader(&fx);
            let start = std::time::Instant::now();
            let r = engine::search(&reader, &fx.env.cfg, &req).unwrap();
            took.push((start.elapsed().as_secs_f64() * 1000.0, q, r.total, r.suggestion));
        }
        for (ms, q, total, suggestion) in &took {
            eprintln!(
                "MEASURE dense={dense} quick={quick} {ms:7.1} ms  {q:<18} total {total:<5} suggestion {suggestion:?}"
            );
        }
    }
}
