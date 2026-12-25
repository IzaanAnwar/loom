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
    while loom::search::index::embed_step(&mut db, &Concepts, None).unwrap() > 0 {}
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

/// With no keeper on the socket, a search is words only and says the app turns meaning on: even with the model's
/// files installed, a process that is not the keeper never loads it.
#[test]
fn a_search_with_no_keeper_never_loads_a_model() {
    use loom::search::embed::{MODEL, Semantic, VOCAB, models_dir, runtime};
    let fx = fixture("search-no-keeper");
    let Some(rt) = runtime() else { return };
    let dir = models_dir(&db_path(&fx));
    std::fs::create_dir_all(&dir).unwrap();
    for name in [MODEL.name, VOCAB.name, rt.name] {
        std::fs::write(dir.join(name), b"stand-in").unwrap();
    }
    let embed = loom::search::sock::embed_for(&db_path(&fx));
    assert_eq!((embed.0)("tld scope").unwrap_err(), Semantic::NoServe);
    assert_eq!(loom::search::fresh::embedder(&db_path(&fx)).failure(), None, "no load was tried");
    assert_eq!(loom::search::sock::status_for(&db_path(&fx)), Semantic::NoServe, "the model's files are not a keeper");
    assert!(Semantic::NoServe.line().contains("loom app is open"), "{}", Semantic::NoServe.line());
}

/// With no model installed the state says so, keeper or not: opening the app would not turn meaning search on.
#[test]
fn no_model_installed_says_to_set_it_up() {
    use loom::search::embed::{Semantic, runtime};
    let fx = fixture("search-no-model");
    if runtime().is_none() {
        return;
    }
    assert_eq!(loom::search::sock::status_for(&db_path(&fx)), Semantic::NoModel);
    assert!(Semantic::NoModel.line().contains("loom search setup"), "{}", Semantic::NoModel.line());
}

/// With no chunk embedded yet a query's vector would match nothing, so the model is not asked for one.
#[test]
fn nothing_embedded_asks_the_model_for_nothing() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let mut fx = fixture("search-none-embedded");
    seed(&mut fx);
    index(&fx, quiet_all(&fx));
    let asked = std::sync::Arc::new(AtomicUsize::new(0));
    let count = asked.clone();
    let embed = engine::Embed(std::sync::Arc::new(move |q: &str| {
        count.fetch_add(1, Ordering::SeqCst);
        Ok(concept_vector(q))
    }));
    let req = |embed: &engine::Embed| Request {
        q: "tld scope".into(),
        limit: 20,
        now: Some(fx.env.now()),
        embed: Some(embed.clone()),
        floor: Some(1.0),
        ..Default::default()
    };
    let r = engine::search(&reader(&fx), &fx.env.cfg, &req(&embed)).unwrap();
    assert_eq!(asked.load(Ordering::SeqCst), 0);
    assert_eq!(r.index.semantic, loom::search::embed::Semantic::Loading);
    embed_all(&fx);
    engine::search(&reader(&fx), &fx.env.cfg, &req(&embed)).unwrap();
    assert_eq!(asked.load(Ordering::SeqCst), 1, "asked once there is something to match");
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
    embed_all(&fx);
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
        let mut ms: Vec<f64> = took.iter().map(|t| t.0).collect();
        ms.sort_by(f64::total_cmp);
        eprintln!(
            "MEASURE dense={dense} quick={quick} p50 {:.1} ms p95 {:.1} ms",
            percentile(&ms, 0.5),
            percentile(&ms, 0.95)
        );
    }
}

fn doc(
    key: &str,
    kind: loom::search::model::Kind,
    title: &str,
    work: Option<&str>,
    body: &str,
) -> loom::search::model::NewDoc {
    use loom::search::model::{NewChunk, NewDoc};
    NewDoc {
        key: key.into(),
        kind,
        target: format!("/{key}"),
        title: title.into(),
        work_id: work.map(str::to_string),
        session_id: None,
        repo: None,
        actor_id: None,
        at: "2026-12-01T00:00:00.000Z".into(),
        chunks: vec![NewChunk { body: body.into(), keep: true, src_line: None, src_from: None, src_len: None }],
        refs: Vec::new(),
    }
}

/// A title holding the words goes first however long its body: over 450 short messages that say them twice, and over
/// an item with 450 comments that say them, whose comments also never crowd another row out of the as-you-type pass.
#[test]
fn a_title_beats_long_bodies_and_many_mentions() {
    use loom::search::model::Kind;
    let body: String = (0..30).map(|n| format!("Sentence {n} about the desktop shell and its windows. ")).collect();
    for crowd in ["messages", "comments"] {
        let fx = fixture(&format!("search-title-{crowd}"));
        index(&fx, fx.env.now());
        let mut db = SearchDb::open(&db_path(&fx), false).unwrap();
        let mut docs = vec![doc("work:ACME-1", Kind::Item, "Session resume from the app", Some("ACME-1"), &body)];
        if crowd == "messages" {
            docs.extend((0..450).map(|n| {
                doc(&format!("msg:M-{n}"), Kind::Message, "room", None, &format!("session resume {n} session resume"))
            }));
        } else {
            docs.extend((0..450).map(|n| {
                doc(
                    &format!("comment:c{n}"),
                    Kind::Comment,
                    "Notes",
                    Some("ACME-2"),
                    &format!("session resume note {n}"),
                )
            }));
            docs.push(doc("work:ACME-2", Kind::Item, "Notes", Some("ACME-2"), "A running list."));
            docs.push(doc(
                "work:ACME-3",
                Kind::Item,
                "Other",
                Some("ACME-3"),
                &format!("{body} A session resume was slow."),
            ));
        }
        for part in docs.chunks(200) {
            db.put(part).unwrap();
        }
        for quick in [false, true] {
            let req =
                Request { q: "session resume".into(), limit: 20, now: Some(fx.env.now()), quick, ..Default::default() };
            let r = engine::search(&reader(&fx), &fx.env.cfg, &req).unwrap();
            assert_eq!(
                r.top.as_ref().map(|t| t.id.as_str()),
                Some("work:ACME-1"),
                "{crowd}, quick {quick}: {:?}",
                ids(&r)
            );
            if crowd == "comments" {
                assert!(
                    ids(&r).contains(&"work:ACME-3".to_string()),
                    "quick {quick}: room for another row: {:?}",
                    ids(&r)
                );
            }
        }
    }
}

/// Index commits leave loom.db's write lock free once they have held it a few ms, so a hook's write gets in, and
/// never pause after every commit, so a long run of small ones is not bound by the pauses.
#[test]
fn index_commits_leave_the_write_lock_free_once_they_held_it_a_while() {
    use loom::store::search::WRITE_GAP;
    let fx = fixture("search-gap");
    index(&fx, fx.env.now());
    let mut db = SearchDb::open(&db_path(&fx), false).unwrap();
    let mut paused = 0;
    for n in 0..1000 {
        let start = std::time::Instant::now();
        db.set_meta("gap.probe", &n.to_string()).unwrap();
        paused += usize::from(start.elapsed() >= WRITE_GAP / 2);
    }
    assert!(paused >= 1, "1000 commits never left the lock free");
    assert!(paused < 500, "{paused} of 1000 commits paused: a pause after every commit");
}

/// A hold longer than a waiting writer's shortest first pause may have made it miss that retry, so the gap after it
/// outlasts the writer's second pause; a short hold gets the usual gap.
#[test]
fn a_long_hold_leaves_room_for_a_writers_second_retry() {
    use loom::store::search::{HOLD_BUDGET, WRITE_GAP, gap_after};
    assert_eq!(gap_after(HOLD_BUDGET), WRITE_GAP);
    assert!(gap_after(Duration::from_millis(8)) >= Duration::from_millis(20));
}

/// A pass that changes nothing never takes the database's write lock, so it never makes a hook wait.
#[test]
fn a_pass_that_changes_nothing_takes_no_write_lock() {
    use loom::search::model::Kind;
    let fx = fixture("search-no-op");
    index(&fx, fx.env.now());
    let mut db = SearchDb::open(&db_path(&fx), false).unwrap();
    let docs = vec![doc("work:ACME-1", Kind::Item, "Quokka count", Some("ACME-1"), "A body.")];
    assert_eq!(db.put(&docs).unwrap(), 1);
    let hook = rusqlite::Connection::open(db_path(&fx)).unwrap();
    hook.execute_batch("BEGIN IMMEDIATE").unwrap();
    let start = std::time::Instant::now();
    assert_eq!(db.put(&docs).unwrap(), 0);
    assert!(start.elapsed() < Duration::from_millis(500), "it did not wait for the lock: {:?}", start.elapsed());
    hook.execute_batch("ROLLBACK").unwrap();
}

/// A reader with its budget spent writes one batch, or moves past one small page, so a long backlog never holds one
/// search for seconds; the cursor passes a page only once all its docs are written.
#[test]
fn a_reader_catches_up_a_small_page_at_a_time() {
    let mut fx = fixture("search-pages");
    seed(&mut fx);
    index(&fx, fx.env.now());
    let id = fx.env.work("Kestrel backlog");
    for n in 0..400 {
        fx.env.as_(&human(), |tx, ctx| ops::comment::add(tx, ctx, &id, &format!("Kestrel note {n}"), false));
    }
    let behind = |fx: &Fixture| ask(fx, "kestrel").index.behind;
    let before = behind(&fx);
    assert!(before > loom::search::index::EVENT_PAGE as i64, "{before}");
    let (mut last, mut rounds, mut drops) = (before, 0, Vec::new());
    while last > 0 {
        loom::search::fresh::catch_up(&db_path(&fx), &fx.env.cfg, Duration::ZERO).unwrap();
        rounds += 1;
        assert!(rounds < 200, "stuck at {last}");
        let now = behind(&fx);
        if now < last {
            drops.push(last - now);
        }
        last = now;
    }
    // The first page dirties the item's 400 comment docs: one batch a round, the cursor held until the last.
    assert!(rounds - drops.len() >= 10, "{rounds} rounds, drops {drops:?}");
    let page = loom::search::index::EVENT_PAGE as i64;
    assert!(drops.len() >= 2 && drops[..drops.len() - 1].iter().all(|d| *d == page), "{drops:?}");
    assert_eq!(ids(&ask(&fx, "kestrel")), [format!("work:{id}")]);
}

/// A doc forgotten while a keeper runs stays out: every pass reads the forget list again.
#[test]
fn a_forgotten_doc_stays_out_while_a_keeper_runs() {
    let mut fx = fixture("search-forget-keeper");
    seed(&mut fx);
    let id = fx.env.work_with(WorkCreate {
        title: "Secret rotation".into(),
        body_md: "The zebra passphrase is kept here.".into(),
        ..Default::default()
    });
    let cfg = fx.env.cfg.clone();
    let mut keeper = Indexer::new(SearchDb::open(&db_path(&fx), false).unwrap(), &cfg).unwrap();
    keeper.once(fx.env.now()).unwrap();
    assert_eq!(ids(&ask(&fx, "zebra")), [format!("work:{id}")]);
    let mut other = SearchDb::open(&db_path(&fx), false).unwrap();
    let key = format!("work:{id}");
    other.remove(std::slice::from_ref(&key)).unwrap();
    other.set_meta(loom::search::index::DENY, &serde_json::to_string(&[&key]).unwrap()).unwrap();
    fx.env.as_(&human(), |tx, ctx| ops::comment::add(tx, ctx, &id, "Rotated today.", false));
    keeper.loom_pass().unwrap();
    assert!(ask(&fx, "zebra").results.is_empty(), "the keeper's pass after the forget kept it out");
}

/// One keeper per process however often it is started; its model answers its own searches, and dropping its last
/// handle stops it and frees the keeper lock.
#[test]
fn one_keeper_per_process_stops_with_its_last_handle() {
    use loom::search::fresh;
    let fx = fixture("search-one-keeper");
    index(&fx, fx.env.now());
    let path = db_path(&fx);
    let first = fresh::start_keeper(path.clone(), fx.env.cfg.clone(), false, fresh::embedder(&path)).unwrap();
    let second = fresh::start_keeper(path.clone(), fx.env.cfg.clone(), false, fresh::embedder(&path)).unwrap();
    assert!(std::sync::Arc::ptr_eq(&first, &second), "one keeper thread");
    let until = std::time::Instant::now() + Duration::from_secs(10);
    while !fresh::keeps(&path) && std::time::Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(fresh::keeps(&path));
    let state = (loom::search::sock::embed_for(&path).0)("tld").unwrap_err();
    assert_ne!(state, loom::search::embed::Semantic::NoServe, "the keeper's own model answers it: {state:?}");
    drop((first, second));
    let lock = std::fs::OpenOptions::new().read(true).write(true).open(fresh::beside(&path, fresh::KEEPER)).unwrap();
    let until = std::time::Instant::now() + Duration::from_secs(10);
    while lock.try_lock().is_err() && std::time::Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!fresh::keeps(&path), "stopped");
    assert!(lock.try_lock().is_ok(), "the keeper lock is free");
    assert!(!loom::search::sock::path(&path).exists(), "its socket is gone");
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    let at = ((sorted.len() as f64 - 1.0) * p).round() as usize;
    sorted[at.min(sorted.len() - 1)]
}

/// The catch-up a stale index costs: 600 items with 8 comments each, then 3,000 comment events while nothing kept the
/// index; each search catches up within its budget while a hook writes every 2 ms on its own connection.
#[test]
#[ignore = "a measurement: run by hand"]
fn catching_up_a_backlog_measured() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let mut fx = fixture("search-backlog");
    let ids: Vec<String> = (0..600).map(|n| fx.env.work(&format!("Backlog item {n} for the release train"))).collect();
    for id in &ids {
        for c in 0..8 {
            fx.env.as_(&human(), |tx, ctx| {
                ops::comment::add(tx, ctx, id, &format!("Seed note {c} on the build gate"), false)
            });
        }
    }
    index(&fx, fx.env.now());
    for n in 0..3000 {
        let id = &ids[n % ids.len()];
        fx.env.as_(&human(), |tx, ctx| {
            ops::comment::add(tx, ctx, id, &format!("Backlog note {n} about the merge gate"), false)
        });
    }
    let path = db_path(&fx);
    // The hook's writes alone, for the baseline its own commit costs on this machine now.
    let alone = {
        let c = rusqlite::Connection::open(&path).unwrap();
        let mut w: Vec<f64> = (0..500)
            .map(|_| {
                let start = std::time::Instant::now();
                hook_write(&c);
                std::thread::sleep(Duration::from_millis(2));
                start.elapsed().as_secs_f64() * 1000.0 - 2.0
            })
            .collect();
        w.sort_by(f64::total_cmp);
        w
    };
    let stop = std::sync::Arc::new(AtomicBool::new(false));
    let epoch = std::time::Instant::now();
    let hook = {
        let (path, stop) = (path.clone(), stop.clone());
        std::thread::spawn(move || {
            let c = rusqlite::Connection::open(&path).unwrap();
            let mut waits = Vec::new();
            while !stop.load(Ordering::Relaxed) {
                let start = std::time::Instant::now();
                hook_write(&c);
                let w = start.elapsed().as_secs_f64() * 1000.0;
                if w > 5.0 {
                    eprintln!("MEASURE slow hook write {w:.2} ms at {:.0} ms", (start - epoch).as_secs_f64() * 1000.0);
                }
                waits.push(w);
                std::thread::sleep(Duration::from_millis(2));
            }
            waits
        })
    };
    let mut searches = Vec::new();
    loop {
        let start = std::time::Instant::now();
        loom::search::fresh::catch_up_quietly(&path, &fx.env.cfg);
        let r = ask(&fx, "merge gate");
        searches.push(start.elapsed().as_secs_f64() * 1000.0);
        eprintln!(
            "MEASURE search {:6.1} ms behind {} (from {:.0} ms)",
            searches.last().unwrap(),
            r.index.behind,
            (start - epoch).as_secs_f64() * 1000.0
        );
        if r.index.behind == 0 {
            break;
        }
    }
    stop.store(true, Ordering::Relaxed);
    let mut waits = hook.join().unwrap();
    waits.sort_by(f64::total_cmp);
    let mut sorted = searches.clone();
    sorted.sort_by(f64::total_cmp);
    eprintln!(
        "MEASURE {} searches to catch up: worst {:.1} ms p50 {:.1} ms; hook waits over {} writes: p50 {:.2} ms p95 {:.2} ms worst {:.2} ms",
        searches.len(),
        sorted.last().unwrap(),
        percentile(&sorted, 0.5),
        waits.len(),
        percentile(&waits, 0.5),
        percentile(&waits, 0.95),
        waits.last().unwrap()
    );
    eprintln!(
        "MEASURE the hook alone over {} writes: p50 {:.2} ms p95 {:.2} ms worst {:.2} ms",
        alone.len(),
        percentile(&alone, 0.5),
        percentile(&alone, 0.95),
        alone.last().unwrap()
    );
    // How long one index commit of 32 one-chunk docs holds loom.db's write lock (a fresh connection: no gap).
    let mut holds: Vec<f64> = (0..50)
        .map(|i| {
            let docs: Vec<_> = (0..32)
                .map(|j| {
                    let key = format!("msg:H-{i}-{j}");
                    doc(&key, loom::search::model::Kind::Message, "room", None, "A hold probe about the merge gate.")
                })
                .collect();
            let mut db = SearchDb::open(&path, false).unwrap();
            let start = std::time::Instant::now();
            db.put(&docs).unwrap();
            start.elapsed().as_secs_f64() * 1000.0
        })
        .collect();
    holds.sort_by(f64::total_cmp);
    eprintln!(
        "MEASURE one commit of 32 docs: p50 {:.2} ms p95 {:.2} ms worst {:.2} ms",
        percentile(&holds, 0.5),
        percentile(&holds, 0.95),
        holds.last().unwrap()
    );
}

/// A forgotten doc's text leaves loom.db's files, not only its search: the freed pages are zeroed, the FTS index is
/// merged and the WAL emptied.
#[test]
fn a_forgotten_doc_leaves_the_files() {
    use loom::search::model::Kind;
    let fx = fixture("search-forget-bytes");
    index(&fx, fx.env.now());
    let mut db = SearchDb::open(&db_path(&fx), false).unwrap();
    let filler: Vec<_> = (0..2000)
        .map(|n| {
            let body = format!("Ordinary notes number {n} about the release train.");
            doc(&format!("doc:/notes/{n}.md#a"), Kind::Doc, &format!("Notes {n}"), None, &body)
        })
        .collect();
    for part in filler.chunks(200) {
        db.put(part).unwrap();
    }
    let key = "doc:/notes/pasted.md#a";
    db.put(&[doc(key, Kind::Doc, "Pasted", None, "The vault code is quokkasecretxyz for now.")]).unwrap();
    drop(db);
    let token = b"quokkasecretxyz";
    let held = |fx: &Fixture| {
        ["loom.db", "loom.db-wal"]
            .iter()
            .any(|f| std::fs::read(fx.env.dir.join(f)).is_ok_and(|b| b.windows(token.len()).any(|w| w == token)))
    };
    assert!(held(&fx), "the token is in the files before the forget");
    let f = loom::search::index::forget(&db_path(&fx), key).unwrap();
    assert_eq!(f.removed, 1);
    assert!(ask(&fx, "quokkasecretxyz").results.is_empty());
    assert!(!held(&fx), "the token's bytes are gone from loom.db and its WAL");
}

/// The search log never stores a query that may hold a secret: one the masker would change (a token, a key, an
/// assignment), one holding a generated-looking word, or one whose key the length limit would cut; and the first log
/// of this version drops such rows an earlier one kept.
#[test]
fn the_search_log_never_keeps_a_secret() {
    let fx = fixture("search-log-secret");
    index(&fx, fx.env.now());
    let mut db = SearchDb::open(&db_path(&fx), false).unwrap();
    let now = fx.env.now();
    // What an earlier version of loom logged: the first log of this one drops the row that may hold a secret.
    let window = now.minus(Duration::from_secs(60)).to_string();
    let cutoff = now.minus(Duration::from_secs(86_400)).to_string();
    for query in ["sk-AbCdEf1234567890GhIjKl1234567890MnOpQr12345678", "registry form"] {
        let e = loom::store::search::LogEntry { at: now.to_string(), query: query.into(), ..Default::default() };
        db.log_search(&e, &window, &cutoff).unwrap();
    }
    for q in [
        "ghp_aB3dE5fG7hJ9kL1mN3pQ5rS7tU9vW1xY3z5A",
        "where did sk-proj-4fG7hJ9kL1mN3pQ5rS7tU9vW1xY3z go",
        "AWS_SECRET_ACCESS_KEY=wJalrXUtnFEMI7K7MDENG",
        "sk-AbCdEf1234567890GhIjKl1234567890MnOpQr12345678",
        "sk-svcacct-AbCdEf1234567890GhIjKl1234567890MnOp",
        "sk-admin-AbCdEf1234567890GhIjKl1234567890MnOp",
        "npm_AbCdEf1234567890GhIjKl1234567890MnOp",
        "hf_AbCdEf1234567890GhIjKl1234567890MnOp",
        "AIzaSyAbCdEf1234567890GhIjKl1234567890Mn",
        "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
        "where is x7Kq9Lm2Pz4Rt8Vw3Ny6Bc used",
        "OPENAI_API_KEY=sk-AbCdEf1234567890GhIjKl",
        "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U",
        "psql postgres://app:pa55word@db/app",
    ] {
        assert!(!db.log_palette(now, q, 0, None, None).unwrap(), "{q}");
    }
    // Cut at 200 characters, this would keep only the key's head, which looks like no key.
    let long = format!("{}sk-AbCdEf1234567890GhIjKl1234567890MnOp", "release notes ".repeat(13));
    assert!(!db.log_palette(now, &long, 0, None, None).unwrap(), "a key past the limit");
    for q in ["session resume", "sk-learn pipeline", "hf_hub download"] {
        assert!(db.log_palette(now, q, 3, Some(1), Some(900)).unwrap(), "{q}");
    }
    let c = rusqlite::Connection::open(db_path(&fx)).unwrap();
    let mut st = c.prepare("SELECT query FROM search_log ORDER BY rowid").unwrap();
    let rows: Vec<String> = st.query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect();
    assert_eq!(rows, ["registry form", "session resume", "sk-learn pipeline", "hf_hub download"]);
}

/// A typo of a word only one chunk holds is corrected too, and two swapped letters count as one edit.
#[test]
fn a_typo_of_a_rare_word_finds_it() {
    let mut fx = fixture("search-rare-typo");
    seed(&mut fx);
    let id = fx.env.work("Cache behaviour under load");
    fx.env
        .as_(&human(), |tx, ctx| ops::comment::add(tx, ctx, &id, "Kestrel eviction drops the hot keys first.", false));
    fx.env.as_(&human(), |tx, ctx| ops::msg::send(tx, ctx, "all", "Deploy freeze until the release train lands"));
    index(&fx, fx.env.now());
    for quick in [false, true] {
        let run = |q: &str| {
            let req =
                Request { q: q.into(), limit: 20, now: Some(fx.env.now()), correct: true, quick, ..Default::default() };
            engine::search(&reader(&fx), &fx.env.cfg, &req).unwrap()
        };
        let k = run("kestral eviction");
        assert_eq!((k.corrected_from.as_deref(), k.query.as_str()), (Some("kestral eviction"), "kestrel eviction"));
        assert_eq!(ids(&k).first(), Some(&format!("work:{id}")), "quick {quick}");
        let d = run("deplyo freeze");
        assert_eq!(d.query, "deploy freeze", "quick {quick}");
        assert!(ids(&d).first().is_some_and(|x| x.starts_with("msg:")), "quick {quick}: {:?}", ids(&d));
        // The quick pass reads only words sharing the first two letters; the full pass, right after it, the rest.
        let second = run("kastrel eviction");
        let fixed = if quick { "kastrel eviction" } else { "kestrel eviction" };
        assert_eq!(second.query, fixed, "quick {quick}");
    }
}

/// The footer's embedding counts are kept, so an answer needs no scan: every chunk write moves them in its own
/// transaction, and counts another version of loom kept are counted again.
#[test]
fn the_embedding_counts_move_with_every_chunk_write() {
    use loom::search::embed::{BLOB_LEN, to_blob};
    use loom::search::model::Kind;
    let fx = fixture("search-counts");
    index(&fx, fx.env.now());
    let path = db_path(&fx);
    let mut db = SearchDb::open(&path, false).unwrap();
    let counted = || {
        rusqlite::Connection::open(&path)
            .unwrap()
            .query_row(
                "SELECT count(*) FILTER (WHERE length(emb) = ?), count(*) FILTER (WHERE emb IS NULL) FROM search_chunk",
                [BLOB_LEN as i64],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
            )
            .unwrap()
    };
    let kept = |db: &SearchDb| {
        let v = db.meta("search.embed_counts").unwrap().expect("the counts are kept");
        let (_, counts) = v.split_once('|').unwrap();
        let (e, w) = counts.split_once(' ').unwrap();
        (e.parse::<i64>().unwrap(), w.parse::<i64>().unwrap())
    };
    db.keep_embed_counts(false).unwrap();
    assert_eq!(kept(&db), counted());
    db.put(&[doc("doc:/a.md#a", Kind::Doc, "A", None, "A section long enough to be embedded later on, surely.")])
        .unwrap();
    assert_eq!(kept(&db), counted(), "a new doc's chunks wait");
    let chunk: i64 = rusqlite::Connection::open(&path)
        .unwrap()
        .query_row("SELECT id FROM search_chunk WHERE emb IS NULL LIMIT 1", [], |r| r.get(0))
        .unwrap();
    db.set_embeddings(&[(chunk, to_blob(&concept_vector("a section")))]).unwrap();
    assert_eq!(kept(&db), counted(), "a vector moves its chunk from waiting to embedded");
    assert!(db.has_embeddings().unwrap());
    db.put(&[doc("doc:/a.md#a", Kind::Doc, "A", None, "The same section, rewritten from the top down.")]).unwrap();
    assert_eq!(kept(&db), counted(), "a rewritten doc's old chunks go");
    db.remove(&["doc:/a.md#a".to_string()]).unwrap();
    assert_eq!(kept(&db), counted(), "a removed doc's chunks go");
    assert_eq!(db.embed_counts().unwrap(), counted());
    // A chunk too short to embed gets an empty blob: it stops waiting but is no vector.
    db.put(&[doc("doc:/b.md#a", Kind::Doc, "B", None, "Short.")]).unwrap();
    let short: i64 = rusqlite::Connection::open(&path)
        .unwrap()
        .query_row("SELECT id FROM search_chunk WHERE emb IS NULL LIMIT 1", [], |r| r.get(0))
        .unwrap();
    db.set_embeddings(&[(short, Vec::new())]).unwrap();
    assert_eq!(kept(&db), counted(), "an empty blob is no vector");
    assert!(!db.has_embeddings().unwrap(), "only empty blobs: nothing to search by meaning");
    db.remove(&["doc:/b.md#a".to_string()]).unwrap();
    assert_eq!(kept(&db), counted(), "a removed empty blob was no vector");
    // A loom from before the counts were kept writes vectors without moving them; the keeper's recount heals it.
    db.put(&[doc("doc:/c.md#a", Kind::Doc, "C", None, "A section long enough to be embedded later on, surely.")])
        .unwrap();
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute("UPDATE search_chunk SET emb = ? WHERE emb IS NULL", [to_blob(&concept_vector("c"))])
        .unwrap();
    assert_ne!(kept(&db), counted());
    db.keep_embed_counts(true).unwrap();
    assert_eq!(kept(&db), counted(), "a recount puts them right");
    db.set_meta("search.embed_counts", "1 0.0.0|999 999").unwrap();
    assert_eq!(db.embed_counts().unwrap(), counted(), "another version's counts are not trusted");
    db.keep_embed_counts(false).unwrap();
    assert_eq!(kept(&db), counted(), "they are counted again");
}

/// An index never built is built in one keeper pass, its slices back to back, each its own writer turn: counted in
/// slices and commits, never in time.
#[test]
fn a_new_index_is_built_in_slices_back_to_back() {
    let mut fx = fixture("search-first-build");
    for n in 0..60 {
        let id = fx.env.work(&format!("Harbour item {n} for the build"));
        for c in 0..4 {
            fx.env.as_(&human(), |tx, ctx| ops::comment::add(tx, ctx, &id, &format!("Pier note {c} of {n}"), false));
        }
    }
    let path = db_path(&fx);
    let mut ix = Indexer::new(SearchDb::open(&path, false).unwrap(), &fx.env.cfg).unwrap();
    // A slice of no time writes one batch, so the build takes many.
    let slices = ix.rows_in_slices(&path, Duration::ZERO, &|| false).unwrap();
    assert!(ix.db.meta(loom::search::index::CURSOR).unwrap().is_some(), "built by the one pass");
    assert!(slices > 3, "{slices} slices");
    assert!(ix.db.commits() >= slices as u64, "{} commits", ix.db.commits());
    assert!(ids(&ask(&fx, "Harbour item 59")).contains(&"work:ITEM-60".to_string()), "the last item is in");
}

/// Whether `token`'s bytes are anywhere in the fixture's loom.db or its WAL.
fn in_files(fx: &Fixture, token: &[u8]) -> bool {
    ["loom.db", "loom.db-wal"]
        .iter()
        .any(|f| std::fs::read(fx.env.dir.join(f)).is_ok_and(|b| b.windows(token.len()).any(|w| w == token)))
}

/// A pending scrub run on a fresh connection, as the keeper runs one, takes a removed word out of the full-text index
/// and zeroes the pages it frees. The index keeps words lower-cased and may share a word's head with the word before
/// it, so the lower-cased tail is the index's copy.
#[test]
fn a_pending_scrub_takes_removed_words_out_of_the_index() {
    use loom::search::model::Kind;
    use loom::store::search::{SCRUB_PENDING, Scrub};
    let fx = fixture("search-scrub-fresh");
    index(&fx, fx.env.now());
    let path = db_path(&fx);
    let key = "doc:/notes/pasted.md#a";
    let mut db = SearchDb::open(&path, false).unwrap();
    let filler: Vec<_> = (0..500)
        .map(|n| doc(&format!("doc:/notes/{n}.md#a"), Kind::Doc, "Notes", None, &format!("Ordinary note {n}.")))
        .collect();
    db.put(&filler).unwrap();
    db.put(&[doc(key, Kind::Doc, "Pasted", None, "The vault code is NumbatSecretXyz for now.")]).unwrap();
    db.remove(&[key.to_string()]).unwrap();
    db.set_meta(SCRUB_PENDING, "merge").unwrap();
    drop(db);
    assert!(in_files(&fx, b"secretxyz"), "the index still holds the removed word");
    let mut keeper = SearchDb::open(&path, false).unwrap();
    assert_eq!(keeper.scrub(false).unwrap(), Scrub::Done);
    drop(keeper);
    assert!(!in_files(&fx, b"secretxyz"), "the scrub took the word out of the index and zeroed its pages");
    assert_eq!(reader_meta(&path, SCRUB_PENDING), None);
}

/// A forget whose scrub takes many slices still takes the text out of the files: each slice rewrites a few pages.
#[test]
fn a_forget_over_many_scrub_slices_leaves_no_text() {
    use loom::search::model::Kind;
    use loom::store::search::TEST_SCRUB_PAGES;
    let fx = fixture("search-forget-slices");
    index(&fx, fx.env.now());
    let path = db_path(&fx);
    let mut db = SearchDb::open(&path, false).unwrap();
    let filler: Vec<_> = (0..2000)
        .map(|n| doc(&format!("doc:/notes/{n}.md#a"), Kind::Doc, "Notes", None, &format!("Release note {n}.")))
        .collect();
    for part in filler.chunks(200) {
        db.put(part).unwrap();
    }
    let key = "doc:/notes/pasted.md#a";
    db.put(&[doc(key, Kind::Doc, "Pasted", None, "The vault code is zebrasecretxyz for now.")]).unwrap();
    drop(db);
    assert!(in_files(&fx, b"secretxyz"));
    TEST_SCRUB_PAGES.store(2, std::sync::atomic::Ordering::Relaxed);
    let f = loom::search::index::forget(&path, key);
    TEST_SCRUB_PAGES.store(0, std::sync::atomic::Ordering::Relaxed);
    assert_eq!(f.unwrap().scrub, loom::store::search::Scrub::Done);
    assert!(!in_files(&fx, b"secretxyz"), "every slice ran: the word is gone from loom.db and its WAL");
}

/// The first keeper of this version marks a scrub pending for what earlier versions forgot, once.
#[test]
fn an_upgrade_scrubs_what_earlier_versions_forgot_once() {
    use loom::search::model::Kind;
    use loom::store::search::{SCRUB_PENDING, Scrub};
    let fx = fixture("search-upgrade-scrub");
    index(&fx, fx.env.now());
    let path = db_path(&fx);
    let key = "doc:/notes/pasted.md#a";
    let mut db = SearchDb::open(&path, false).unwrap();
    db.put(&[doc(key, Kind::Doc, "Pasted", None, "Something to forget.")]).unwrap();
    drop(db);
    loom::search::index::forget(&path, key).unwrap();
    let mut db = SearchDb::open(&path, false).unwrap();
    assert_eq!(db.meta(SCRUB_PENDING).unwrap(), None);
    loom::search::index::upgrade(&mut db).unwrap();
    assert_eq!(db.meta(SCRUB_PENDING).unwrap().as_deref(), Some("merge"), "an old deny list is scrubbed");
    assert_eq!(db.scrub(false).unwrap(), Scrub::Done);
    loom::search::index::upgrade(&mut db).unwrap();
    assert_eq!(db.meta(SCRUB_PENDING).unwrap(), None, "only once");
}

/// A scrub held up by open readers never holds the write lock waiting for them, so hooks keep their usual waits:
/// a reader pinning frames from before the forget, then one reading the latest frames.
#[test]
fn a_scrub_waiting_on_readers_never_stalls_hooks() {
    use loom::search::model::Kind;
    use loom::store::search::Scrub;
    let fx = fixture("search-scrub-hooks");
    index(&fx, fx.env.now());
    let path = db_path(&fx);
    let key = "doc:/notes/pasted.md#a";
    let mut db = SearchDb::open(&path, false).unwrap();
    db.put(&[doc(key, Kind::Doc, "Pasted", None, "The vault code is okapisecretxyz for now.")]).unwrap();
    drop(db);
    let (stop, hook) = hook_beside(&path);
    let old = rusqlite::Connection::open(&path).unwrap();
    old.execute_batch("BEGIN; SELECT count(*) FROM search_doc;").unwrap();
    assert_eq!(loom::search::index::forget(&path, key).unwrap().scrub, Scrub::Pending);
    old.execute_batch("COMMIT").unwrap();
    let new = rusqlite::Connection::open(&path).unwrap();
    new.execute_batch("BEGIN; SELECT count(*) FROM search_doc;").unwrap();
    let mut keeper = SearchDb::open(&path, false).unwrap();
    for _ in 0..3 {
        assert_eq!(keeper.scrub(false).unwrap(), Scrub::Pending, "a reader is still on the WAL");
    }
    new.execute_batch("COMMIT").unwrap();
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    let waits = hook.join().unwrap();
    assert_eq!(keeper.scrub(false).unwrap(), Scrub::Done);
    let worst = waits.last().copied().unwrap_or(0.0);
    // A checkpoint that waited for readers with the lock held kept hooks out 50 to 450 ms a try.
    assert!(worst < 200.0, "{}", hook_line(&waits));
}

/// A forget while another connection holds a read transaction removes the doc at once and says its bytes wait;
/// the keeper scrubs them once the reader closes, and never claims a scrub that did not happen.
#[test]
fn a_forget_beside_an_open_reader_leaves_the_scrub_to_the_keeper() {
    use loom::search::fresh;
    use loom::search::model::Kind;
    use loom::store::search::{SCRUB_PENDING, Scrub};
    let fx = fixture("search-forget-reader");
    index(&fx, fx.env.now());
    let path = db_path(&fx);
    let key = "doc:/notes/pasted.md#a";
    let mut db = SearchDb::open(&path, false).unwrap();
    db.put(&[doc(key, Kind::Doc, "Pasted", None, "The vault code is wombatsecretxyz for now.")]).unwrap();
    drop(db);
    let reader = rusqlite::Connection::open(&path).unwrap();
    reader.execute_batch("BEGIN; SELECT count(*) FROM search_doc;").unwrap();
    let f = loom::search::index::forget(&path, key).unwrap();
    assert_eq!((f.removed, f.scrub), (1, Scrub::Pending), "an open reader holds the WAL");
    assert!(ask(&fx, "wombatsecretxyz").results.is_empty(), "gone from search at once");
    assert_eq!(reader_meta(&path, SCRUB_PENDING).as_deref(), Some("checkpoint"));
    reader.execute_batch("COMMIT").unwrap();
    drop(reader);
    let keeper = fresh::start_keeper(path.clone(), fx.env.cfg.clone(), false, fresh::embedder(&path)).unwrap();
    let until = std::time::Instant::now() + Duration::from_secs(30);
    while reader_meta(&path, SCRUB_PENDING).is_some() {
        assert!(std::time::Instant::now() < until, "the keeper never finished the scrub");
        std::thread::sleep(Duration::from_millis(50));
    }
    drop(keeper);
    assert!(!in_files(&fx, b"wombatsecretxyz"), "the keeper's scrub took the bytes out of loom.db and its WAL");
}

fn reader_meta(path: &Path, key: &str) -> Option<String> {
    SearchDb::open(path, true).unwrap().meta(key).unwrap()
}

/// A hook's writes on their own connection every 2 ms until stopped: how long each waited, in ms.
fn hook_beside(path: &Path) -> (std::sync::Arc<std::sync::atomic::AtomicBool>, std::thread::JoinHandle<Vec<f64>>) {
    use std::sync::atomic::{AtomicBool, Ordering};
    let stop = std::sync::Arc::new(AtomicBool::new(false));
    let (path, flag) = (path.to_path_buf(), stop.clone());
    let hook = std::thread::spawn(move || {
        let c = rusqlite::Connection::open(&path).unwrap();
        let mut waits = Vec::new();
        while !flag.load(Ordering::Relaxed) {
            let start = std::time::Instant::now();
            hook_write(&c);
            waits.push(start.elapsed().as_secs_f64() * 1000.0);
            std::thread::sleep(Duration::from_millis(2));
        }
        waits.sort_by(f64::total_cmp);
        waits
    });
    (stop, hook)
}

/// One write the way loom's store takes the lock: no SQLite busy wait, its own jittered retries.
fn hook_write(c: &rusqlite::Connection) {
    c.busy_timeout(Duration::ZERO).unwrap();
    let end = std::time::Instant::now() + Duration::from_secs(5);
    loom::store::busy::retry(end, || c.execute_batch("BEGIN IMMEDIATE")).unwrap().expect("the lock within 5 s");
    c.execute_batch("COMMIT").unwrap();
}

fn hook_line(waits: &[f64]) -> String {
    format!(
        "hook waits over {} writes: p50 {:.2} ms p95 {:.2} ms worst {:.2} ms",
        waits.len(),
        percentile(waits, 0.5),
        percentile(waits, 0.95),
        waits.last().copied().unwrap_or(0.0)
    )
}

/// This process's CPU seconds and peak memory in MB.
#[cfg(unix)]
fn usage() -> (f64, f64) {
    let mut u: libc::rusage = unsafe { std::mem::zeroed() };
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut u) };
    let t = |v: libc::timeval| v.tv_sec as f64 + v.tv_usec as f64 / 1e6;
    // macOS reports the peak in bytes, Linux in KB.
    let peak = if cfg!(target_os = "macos") { u.ru_maxrss as f64 / 1e6 } else { u.ru_maxrss as f64 / 1e3 };
    (t(u.ru_utime) + t(u.ru_stime), peak)
}

/// A keeper's first build of 600 items with 8 comments each, while a hook writes every 2 ms: wall time, this
/// process's CPU and peak memory, and the hook's waits (run by hand).
#[cfg(unix)]
#[test]
#[ignore]
fn a_first_build_measured() {
    use loom::search::fresh;
    use std::sync::atomic::Ordering;
    let mut fx = fixture("search-first-build-measured");
    for n in 0..600 {
        let id = fx.env.work(&format!("Backlog item {n} for the release train"));
        for c in 0..8 {
            fx.env.as_(&human(), |tx, ctx| {
                ops::comment::add(tx, ctx, &id, &format!("Seed note {c} on the build gate"), false)
            });
        }
    }
    let path = db_path(&fx);
    let (stop, hook) = hook_beside(&path);
    let (start, (cpu0, _)) = (std::time::Instant::now(), usage());
    let keeper = fresh::start_keeper(path.clone(), fx.env.cfg.clone(), false, fresh::embedder(&path)).unwrap();
    while reader_meta(&path, loom::search::index::CURSOR).is_none() {
        std::thread::sleep(Duration::from_millis(20));
    }
    let wall = start.elapsed().as_secs_f64();
    let (cpu1, peak) = usage();
    drop(keeper);
    stop.store(true, Ordering::Relaxed);
    let waits = hook.join().unwrap();
    let (docs, chunks) = SearchDb::open(&path, true).unwrap().counts().unwrap();
    eprintln!(
        "MEASURE first build of {docs} docs ({chunks} chunks): {wall:.2} s wall, {:.2} s CPU ({:.0}% of one core), \
         peak {peak:.0} MB; {}",
        cpu1 - cpu0,
        100.0 * (cpu1 - cpu0) / wall,
        hook_line(&waits)
    );
}

/// Forgetting one doc among 50,000 while a hook writes every 2 ms: the forget's time and the hook's waits, with the
/// scrub's FTS rewrite in slices (run by hand).
#[test]
#[ignore]
fn forgetting_among_fifty_thousand_measured() {
    use loom::search::model::Kind;
    use std::sync::atomic::Ordering;
    let fx = fixture("search-forget-50k");
    index(&fx, fx.env.now());
    let path = db_path(&fx);
    let mut db = SearchDb::open(&path, false).unwrap();
    for part in 0..50 {
        let docs: Vec<_> = (0..1000)
            .map(|n| {
                let k = part * 1000 + n;
                doc(
                    &format!("doc:/bench/{k}.md#a"),
                    Kind::Doc,
                    &format!("Note {k}"),
                    None,
                    &format!("Bench note {k} on the train"),
                )
            })
            .collect();
        db.put(&docs).unwrap();
    }
    db.put(&[doc("doc:/bench/pasted.md#a", Kind::Doc, "Pasted", None, "The vault code is quollsecretxyz.")]).unwrap();
    drop(db);
    let (stop, hook) = hook_beside(&path);
    let start = std::time::Instant::now();
    let f = loom::search::index::forget(&path, "doc:/bench/pasted.md#a").unwrap();
    let took = start.elapsed().as_secs_f64() * 1000.0;
    stop.store(true, Ordering::Relaxed);
    let waits = hook.join().unwrap();
    eprintln!(
        "MEASURE forget among 50,000 docs: {took:.0} ms, scrub {:?}, bytes left {}; {}",
        f.scrub,
        in_files(&fx, b"quollsecretxyz"),
        hook_line(&waits)
    );
}

/// "Did you mean" when 198,000 words held once each start with the typo's letter: the quick and full passes' time
/// (run by hand).
#[test]
#[ignore]
fn a_typo_among_many_rare_words_measured() {
    use loom::search::model::Kind;
    let fx = fixture("search-rare-words");
    index(&fx, fx.env.now());
    let mut db = SearchDb::open(&db_path(&fx), false).unwrap();
    db.put(&[doc("work:ITEM-9", Kind::Item, "Session resume after a reboot", Some("ITEM-9"), "Resume any session.")])
        .unwrap();
    // Unique words of 6 to 12 characters, as a real vocabulary's lengths spread.
    let word = |k: usize| {
        let mut w = String::from("s");
        let mut rest = k;
        for _ in 0..5 {
            w.push((b'a' + (rest % 26) as u8) as char);
            rest /= 26;
        }
        w.push_str(&"7".repeat(k % 7));
        w
    };
    let mut k = 0;
    for part in 0..200 {
        let docs: Vec<_> = (0..10)
            .map(|n| {
                let body: Vec<String> = (0..99)
                    .map(|_| {
                        k += 1;
                        word(k)
                    })
                    .collect();
                doc(&format!("doc:/rare/{part}-{n}.md#a"), Kind::Doc, "Rare", None, &body.join(" "))
            })
            .collect();
        db.put(&docs).unwrap();
    }
    drop(db);
    let held: i64 = rusqlite::Connection::open(db_path(&fx))
        .unwrap()
        .query_row("SELECT count(*) FROM search_vocab WHERE term >= 's' AND term < 't' AND doc = 1", [], |r| r.get(0))
        .unwrap();
    for quick in [true, false] {
        let mut times = Vec::new();
        let mut last = None;
        for _ in 0..9 {
            let start = std::time::Instant::now();
            let req = Request {
                q: "sesion resme".into(),
                limit: 20,
                now: Some(fx.env.now()),
                correct: true,
                quick,
                ..Default::default()
            };
            let r = engine::search(&reader(&fx), &fx.env.cfg, &req).unwrap();
            times.push(start.elapsed().as_secs_f64() * 1000.0);
            last = Some(r.query);
        }
        times.sort_by(f64::total_cmp);
        eprintln!(
            "MEASURE typo among {held} rare s-words quick={quick}: p50 {:.1} ms p95 {:.1} ms, searched {:?}",
            percentile(&times, 0.5),
            percentile(&times, 0.95),
            last.unwrap()
        );
    }
}
