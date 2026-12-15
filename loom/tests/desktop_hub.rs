mod common;

use std::sync::Arc;
use std::time::Duration;

use loom::cli::app::{App, Caller};
use loom::clock::{Clock, FixedClock, Ts};
use loom::config::Config;
use loom::contract::{Frame, SharedArchive, SharedDraft, SharedEdit, SharedJira, SharedOrder};
use loom::domain::model::{Horizon, Source};
use loom::domain::team::{Address, Envelope, TeamKind};
use loom::hub::{self, HubConfig, HubState, model::Person};
use loom::link::{self, HttpTransport, Linked};
use loom::store::hub::{HubStore, SqliteHub};
use loom::store::Db;

const TEST_CONFIG: &str = include_str!("../fixtures/test-loom.toml");

struct Frozen(Ts);

impl Clock for Frozen {
    fn now(&self) -> Ts { self.0 }
}

#[test]
fn two_laptops_receive_committed_board_changes_and_resume_after_reconnect() {
    let dir = common::temp_dir("desktop-ws");
    let db = Arc::new(SqliteHub::open(&dir.join("hub.db")).unwrap());
    let now = "2026-01-01T12:00:00Z".parse().unwrap();
    for id in ["alex", "sam"] {
        db.upsert_person(&Person {
            id: id.into(), name: None, email: None, issuer: None, subject: None, created_at: now,
        }).unwrap();
    }
    let (_, token_a) = hub::issue_token(&*db, "alex", "left", now).unwrap();
    let (_, token_b) = hub::issue_token(&*db, "sam", "right", now).unwrap();
    let state = Arc::new(HubState {
        db, cfg: HubConfig { prefix: "TEAM".into() }, clock: Box::new(Frozen(now)),
    });
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().worker_threads(2).build().unwrap();
    let socket = rt.block_on(async { tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap() });
    let address = format!("http://{}", socket.local_addr().unwrap());
    let server = rt.spawn(async move { axum::serve(socket, hub::router(state)).await.unwrap() });
    let a = HttpTransport::new(&address, &token_a);
    let b = HttpTransport::new(&address, &token_b);
    let mut live = rt.block_on(b.websocket(0)).unwrap();
    let card = a.create_shared(SharedDraft {
        title: "Release notes".into(), body: "Summarize changes.".into(),
        assignee: Some("sam".into()), parent: None, labels: vec![], horizon: None,
    }).unwrap();
    let received = rt.block_on(async { tokio::time::timeout(Duration::from_secs(2), live.next()).await }).unwrap().unwrap();
    let Frame::Change { seq, item } = received else { panic!("expected a shared item change") };
    assert_eq!(item.id, card.id);
    drop(live);

    let moved = a.order_shared(SharedOrder { id: card.id, before: None, horizon: Horizon::Next }).unwrap();
    let mut resumed = rt.block_on(b.websocket(seq)).unwrap();
    let received = rt.block_on(async { tokio::time::timeout(Duration::from_secs(2), resumed.next()).await }).unwrap().unwrap();
    let Frame::Change { seq: next, item } = received else { panic!("expected the missed shared item change") };
    assert_eq!(next, seq + 1);
    assert_eq!(item, moved);
    assert_eq!(item.stage, card.stage);
    let mut from_latest = rt.block_on(b.websocket(next)).unwrap();
    assert!(rt.block_on(async { tokio::time::timeout(Duration::from_millis(600), from_latest.next()).await }).is_err());
    server.abort();
    drop(rt);
    let _ = std::fs::remove_dir_all(dir);
}

fn person(db: &SqliteHub, id: &str, now: Ts) -> String {
    db.upsert_person(&Person { id: id.into(), name: None, email: None, issuer: None, subject: None, created_at: now }).unwrap();
    hub::issue_token(db, id, "laptop", now).unwrap().1
}

fn draft(title: &str) -> SharedDraft {
    SharedDraft { title: title.into(), body: String::new(), assignee: None, parent: None, labels: vec![], horizon: None }
}

/// S6: laptops on the previous loom read `/hub/v1/cards` in its old shape; the shared board is at `/hub/v1/items`.
#[test]
fn the_old_cards_endpoint_keeps_its_shape() {
    let dir = common::temp_dir("desktop-cards");
    let db = Arc::new(SqliteHub::open(&dir.join("hub.db")).unwrap());
    let now: Ts = "2026-01-01T12:00:00Z".parse().unwrap();
    let token = person(&db, "alex", now);
    db.shared_create("alex", draft("Release notes"), now).unwrap();
    let state = Arc::new(HubState { db, cfg: HubConfig { prefix: "TEAM".into() }, clock: Box::new(Frozen(now)) });
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || hub::serve_on(listener, state));
    std::thread::sleep(Duration::from_millis(200));
    let old = hub::http::call("GET", &format!("{url}/hub/v1/cards"), Some(&token), None, &[]).unwrap();
    assert_eq!(old.status, 200, "{}", old.body);
    let old: serde_json::Value = serde_json::from_str(&old.body).unwrap();
    assert!(old["cards"].is_array(), "the commitment board's shape: {old}");
    let items = HttpTransport::new(&url, &token).shared_items().unwrap();
    assert_eq!(items.iter().map(|item| item.title.as_str()).collect::<Vec<_>>(), ["Release notes"]);
    // CER-769 (UI round 1, finding 7): the new item dialog offers the hub's people as assignees.
    let people = HttpTransport::new(&url, &token).teammates().unwrap();
    assert_eq!(people.iter().map(|person| person.id.as_str()).collect::<Vec<_>>(), ["alex"]);
    let _ = std::fs::remove_dir_all(dir);
}

/// Review round 2, S3: a new shared item reaches the hub's Jira sync through its own authenticated entry point: the
/// ask for a story, then a story linked by key.
#[test]
fn a_shared_item_asks_for_and_links_its_jira_story() {
    let dir = common::temp_dir("desktop-jira-ask");
    let db = Arc::new(SqliteHub::open(&dir.join("hub.db")).unwrap());
    let now: Ts = "2026-01-01T12:00:00Z".parse().unwrap();
    let token = person(&db, "alex", now);
    db.set_meta(loom::hub::cards::META_JIRA_PROJECT, "ENG").unwrap();
    let state = Arc::new(HubState { db: db.clone(), cfg: HubConfig { prefix: "TEAM".into() }, clock: Box::new(Frozen(now)) });
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || hub::serve_on(listener, state));
    std::thread::sleep(Duration::from_millis(200));
    let laptop = HttpTransport::new(&url, &token);
    let item = laptop.create_shared(draft("Release notes")).unwrap();
    let outcome = db.shared_outcome(item.id).unwrap().unwrap();
    laptop.jira_shared(SharedJira { id: item.id, story: Some(true), ..Default::default() }).unwrap();
    assert!(db.card(&outcome).unwrap().unwrap().jira_want, "the Jira sync will make its story");
    laptop.jira_shared(SharedJira { id: item.id, key: Some(Some("ENG-9".into())), ..Default::default() }).unwrap();
    assert_eq!(db.outcome(&outcome).unwrap().unwrap().jira_key.as_deref(), Some("ENG-9"));
    let stranger = HttpTransport::new(&url, "not-a-token").jira_shared(SharedJira { id: item.id, story: Some(false), ..Default::default() });
    assert!(stranger.is_err(), "only a laptop token reaches it");
    let _ = std::fs::remove_dir_all(dir);
}

/// One Jira story belongs to one shared item: a second link is refused, by hand and by the sync's claim alike, and
/// a cancelled item takes no story; the answer to a link is the item it changed.
#[test]
fn one_jira_story_links_one_open_shared_item() {
    let dir = common::temp_dir("desktop-jira-one-story");
    let db = Arc::new(SqliteHub::open(&dir.join("hub.db")).unwrap());
    let now: Ts = "2026-01-01T12:00:00Z".parse().unwrap();
    let token = person(&db, "alex", now);
    db.set_meta(loom::hub::cards::META_JIRA_PROJECT, "ENG").unwrap();
    let state = Arc::new(HubState { db: db.clone(), cfg: HubConfig { prefix: "TEAM".into() }, clock: Box::new(Frozen(now)) });
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || hub::serve_on(listener, state));
    std::thread::sleep(Duration::from_millis(200));
    let laptop = HttpTransport::new(&url, &token);
    let first = laptop.create_shared(draft("Release notes")).unwrap();
    let second = laptop.create_shared(draft("Changelog")).unwrap();
    let link = |id, key: &str| laptop.jira_shared(SharedJira { id, key: Some(Some(key.into())), ..Default::default() });
    let linked = link(first.id, "ENG-9").unwrap();
    assert_eq!(linked.id, first.id, "the answer is the item that was linked");
    // The story's link opens the item in the desktop app through the hub.
    let browser = reqwest::blocking::Client::builder().redirect(reqwest::redirect::Policy::none()).build().unwrap();
    let opened = browser.get(format!("{url}/hub/open/{}", first.id)).send().unwrap();
    assert_eq!(opened.status().as_u16(), 307);
    assert_eq!(opened.headers()["location"].to_str().unwrap(), format!("loom://item/{}", first.id));
    let refused = link(second.id, "ENG-9").unwrap_err();
    assert!(refused.message.contains("one card per story"), "{}", refused.message);
    let second_outcome = db.shared_outcome(second.id).unwrap().unwrap();
    assert_eq!(db.outcome(&second_outcome).unwrap().unwrap().jira_key, None);
    assert!(!db.set_jira(&second_outcome, "ENG-9", "To Do").unwrap(), "the sync's claim is refused too");
    assert!(db.set_jira_key(&second_outcome, Some("ENG-9")).is_err(), "and a key set by hand");

    let cancelled = laptop.create_shared(draft("Dropped")).unwrap();
    let outcome = db.shared_outcome(cancelled.id).unwrap().unwrap();
    loom::hub::cards::end(&*db, "alex", &outcome, loom::hub::cards::CANCELLED, "not needed", now).unwrap();
    let refused = link(cancelled.id, "ENG-10").unwrap_err();
    assert!(refused.message.contains("cancelled"), "{}", refused.message);
    assert_eq!(db.outcome(&outcome).unwrap().unwrap().jira_key, None, "nothing was written before the refusal");
    assert!(db.set_jira_key(&outcome, Some("ENG-10")).is_err(), "the write itself refuses a cancelled card");
    let _ = std::fs::remove_dir_all(dir);
}

/// Cards that shared a story before the hub kept one card per story are left out of the Jira sync and named, so
/// neither takes the other's title as a Jira edit; the next start after one is unlinked keeps it that way.
#[test]
fn cards_sharing_a_story_are_named_and_left_alone() {
    struct Jira {
        renamed: Vec<String>,
    }
    impl loom::hub::jira::Cards for Jira {
        fn create(&mut self, _: &loom::jira::acli::Create) -> Result<String, String> {
            Err("no new stories here".into())
        }
        fn transition(&mut self, _: &str, _: &str) -> Result<(), String> {
            Ok(())
        }
        fn summary(&mut self, _: &str) -> Result<Option<String>, String> {
            Ok(Some("someone else's title".into()))
        }
        fn rename(&mut self, key: &str, _: &str) -> Result<(), String> {
            self.renamed.push(key.into());
            Ok(())
        }
    }
    let dir = common::temp_dir("desktop-jira-shared-story");
    let path = dir.join("hub.db");
    let now: Ts = "2026-01-01T12:00:00Z".parse().unwrap();
    let (first, second) = {
        let db = SqliteHub::open(&path).unwrap();
        person(&db, "alex", now);
        let first = db.shared_create("alex", draft("Release notes"), now).unwrap();
        let second = db.shared_create("alex", draft("Changelog"), now).unwrap();
        (db.shared_outcome(first.id).unwrap().unwrap(), db.shared_outcome(second.id).unwrap().unwrap())
    };
    {
        let raw = rusqlite::Connection::open(&path).unwrap();
        raw.execute_batch("DROP INDEX outcome_jira_key").unwrap();
        raw.execute("UPDATE outcome SET jira_key = 'ENG-7' WHERE id IN (?1, ?2)", [&first, &second]).unwrap();
    }
    let db = SqliteHub::open(&path).unwrap();
    let mut jira = Jira { renamed: vec![] };
    let out = loom::hub::jira::sync_with(&db, "ENG", "Story", now, &mut jira).unwrap();
    assert!(jira.renamed.is_empty(), "neither card writes its title to the shared story");
    assert_eq!(out.skipped.len(), 2, "{:?}", out.skipped);
    assert!(out.skipped[0].contains("ENG-7 is linked to"), "{:?}", out.skipped);
    assert_eq!(db.shared_items().unwrap().iter().map(|item| item.title.as_str()).collect::<Vec<_>>(), ["Release notes", "Changelog"]);
    db.set_jira_key(&second, None).unwrap();
    drop(db);
    SqliteHub::open(&path).unwrap();
    let raw = rusqlite::Connection::open(&path).unwrap();
    let indexed: bool =
        raw.query_row("SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE name = 'outcome_jira_key')", [], |r| r.get(0)).unwrap();
    assert!(indexed, "the index is back once the story has one card");
    let _ = std::fs::remove_dir_all(dir);
}

/// S10: on the first sync of a shared item with a story, the hub's title wins and Jira is renamed, never the reverse.
#[test]
fn the_first_jira_sync_keeps_the_hub_title() {
    struct Jira {
        renamed: Vec<(String, String)>,
        moved: Vec<(String, String)>,
        summary: String,
    }
    impl loom::hub::jira::Cards for Jira {
        fn create(&mut self, _: &loom::jira::acli::Create) -> Result<String, String> {
            Err("no new stories here".into())
        }
        fn transition(&mut self, key: &str, status: &str) -> Result<(), String> {
            self.moved.push((key.into(), status.into()));
            Ok(())
        }
        fn summary(&mut self, _: &str) -> Result<Option<String>, String> {
            Ok(Some(self.summary.clone()))
        }
        fn rename(&mut self, key: &str, title: &str) -> Result<(), String> {
            self.renamed.push((key.into(), title.into()));
            Ok(())
        }
        fn status(&mut self, _: &str) -> Result<Option<String>, String> {
            Ok(Some("In Progress".into()))
        }
    }
    let dir = common::temp_dir("desktop-jira");
    let db = SqliteHub::open(&dir.join("hub.db")).unwrap();
    let now: Ts = "2026-01-01T12:00:00Z".parse().unwrap();
    person(&db, "alex", now);
    let item = db.shared_create("alex", draft("Hub title"), now).unwrap();
    db.set_jira_key(&item.id.to_string(), Some("ENG-7")).unwrap();
    let mut jira = Jira { renamed: vec![], moved: vec![], summary: format!("{} Jira title", item.id) };
    loom::hub::jira::sync_with(&db, "ENG", "Story", now, &mut jira).unwrap();
    assert_eq!(jira.renamed, [("ENG-7".to_string(), format!("{} Hub title", item.id))]);
    assert_eq!(jira.moved, [("ENG-7".to_string(), "To Do".to_string())], "the hub's stage wins too");
    assert_eq!(db.shared_items().unwrap()[0].title, "Hub title");
    let _ = std::fs::remove_dir_all(dir);
}

/// Review round 2, S6: a story created as "To Do" whose Jira status differs before the first stage sync is no
/// two-sided edit: the hub's stage wins and no conflict is reported.
#[test]
fn the_first_status_sync_after_creation_is_no_conflict() {
    struct Jira {
        moved: Vec<(String, String)>,
    }
    impl loom::hub::jira::Cards for Jira {
        fn create(&mut self, _: &loom::jira::acli::Create) -> Result<String, String> {
            Err("no new stories here".into())
        }
        fn transition(&mut self, key: &str, status: &str) -> Result<(), String> {
            self.moved.push((key.into(), status.into()));
            Ok(())
        }
        fn status(&mut self, _: &str) -> Result<Option<String>, String> {
            Ok(Some("In Progress".into()))
        }
    }
    let dir = common::temp_dir("desktop-jira-first-status");
    let db = SqliteHub::open(&dir.join("hub.db")).unwrap();
    let now: Ts = "2026-01-01T12:00:00Z".parse().unwrap();
    person(&db, "alex", now);
    let item = db.shared_create("alex", draft("Hub title"), now).unwrap();
    assert!(db.set_jira(&item.id.to_string(), "ENG-7", "To Do").unwrap());
    let mut jira = Jira { moved: vec![] };
    let out = loom::hub::jira::sync_with(&db, "ENG", "Story", now, &mut jira).unwrap();
    assert!(out.failed.is_empty(), "{:?}", out.failed);
    assert_eq!(jira.moved, [("ENG-7".to_string(), "To Do".to_string())]);
    let _ = std::fs::remove_dir_all(dir);
}

/// S8: the live feed keeps the shared board (a snapshot replaces it, a cancelled item leaves it) and a room
/// message in it only wakes the room pass: the frame itself delivers nothing.
#[test]
fn the_live_feed_keeps_the_board_and_only_wakes_the_room() {
    let dir = common::temp_dir("desktop-apply");
    let mut app = App {
        db: Db::open(&dir.join("loom.db")).unwrap(),
        cfg: Config::parse(TEST_CONFIG, "test").unwrap(),
        clock: Box::new(FixedClock::new(common::T0.parse().unwrap())),
        caller: Caller::default(),
        json: false,
    };
    let hub = HttpTransport::new("http://127.0.0.1:9", "");
    let linked = Linked { url: hub.url.clone(), person: "alex".into(), prefix: "TEAM".into() };
    app.write(Source::Cli, |tx, _| link::set_linked(tx, &linked)).unwrap();
    let now: Ts = common::T0.parse().unwrap();
    let item = |title: &str| {
        let db = SqliteHub::open(&dir.join(format!("{title}.db"))).unwrap();
        person(&db, "alex", now);
        db.shared_create("alex", draft(title), now).unwrap()
    };
    let (kept, gone) = (item("Kept"), item("Gone"));
    let titles = |app: &mut App| {
        let mut titles: Vec<String> = app.read(|r, _| link::desktop::cached(r)).unwrap().into_iter().map(|i| i.title).collect();
        titles.sort();
        titles
    };
    link::desktop::apply(&mut app, &hub, vec![Frame::Change { seq: 1, item: gone.clone() }], Some(1)).unwrap();
    link::desktop::apply(&mut app, &hub, vec![Frame::Snapshot { seq: 2, items: vec![kept.clone()] }], Some(2)).unwrap();
    assert_eq!(titles(&mut app), ["Kept"]);
    let cancelled = loom::contract::SharedItem { ended: Some("cancelled".into()), ..kept.clone() };
    link::desktop::apply(&mut app, &hub, vec![Frame::Change { seq: 3, item: cancelled }], Some(3)).unwrap();
    assert!(titles(&mut app).is_empty());

    let before = app.read(|r, _| r.last_seq()).unwrap();
    let envelope = Envelope {
        id: "01ARZ3NDEKTSV4RRFFQ69G5FAW".into(),
        from: Address::parse("sam").unwrap(),
        to: Address::parse("alex").unwrap(),
        kind: TeamKind::Fyi,
        text: "Notes are ready.".into(),
        work: None,
        covered_by: None,
        reply_to: None,
        detail: None,
        shared_work: None,
        sent_at: now,
    };
    let wake = link::desktop::apply(&mut app, &hub, vec![Frame::Chat { seq: 4, envelope }], Some(4)).unwrap();
    assert!(wake, "a room message wakes the room pass");
    assert_eq!(app.read(|r, _| r.last_seq()).unwrap(), before, "the frame itself delivers nothing");
    let replay = link::desktop::apply(&mut app, &hub, vec![Frame::Change { seq: 2, item: kept }], Some(2)).unwrap();
    assert!(!replay);
    assert!(titles(&mut app).is_empty(), "an old frame never comes back");
    let _ = std::fs::remove_dir_all(dir);
}

/// CER-789: the desktop's item panel edits, comments on and archives a shared item through the laptop's token; a
/// stranger's request is refused.
#[test]
fn a_laptop_edits_comments_on_and_archives_a_shared_item() {
    let dir = common::temp_dir("desktop-edit");
    let db = Arc::new(SqliteHub::open(&dir.join("hub.db")).unwrap());
    let now: Ts = "2026-01-01T12:00:00Z".parse().unwrap();
    let token = person(&db, "alex", now);
    let state = Arc::new(HubState { db, cfg: HubConfig { prefix: "TEAM".into() }, clock: Box::new(Frozen(now)) });
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || hub::serve_on(listener, state));
    std::thread::sleep(Duration::from_millis(200));
    let laptop = HttpTransport::new(&url, &token);
    let item = laptop.create_shared(draft("Notes")).unwrap();
    let edit = SharedEdit { id: item.id, title: Some("Release notes".into()), labels: Some(vec!["docs".into()]), ..Default::default() };
    let edited = laptop.edit_shared(edit.clone()).unwrap();
    assert_eq!((edited.title.as_str(), edited.labels.clone()), ("Release notes", vec!["docs".to_string()]));
    let commented = laptop.comment_shared(item.id, "Include upgrade notes.").unwrap();
    assert_eq!(commented.comments.iter().map(|c| (c.author.as_str(), c.body.as_str())).collect::<Vec<_>>(), [("alex", "Include upgrade notes.")]);
    let archived = laptop.archive_shared(SharedArchive { id: item.id, archived: true }).unwrap();
    assert!(archived.archived_at.is_some());
    let restored = laptop.archive_shared(SharedArchive { id: item.id, archived: false }).unwrap();
    assert!(restored.archived_at.is_none());
    assert!(HttpTransport::new(&url, "not-a-token").edit_shared(edit).is_err(), "only a laptop token reaches it");
    let _ = std::fs::remove_dir_all(dir);
}

/// CER-773: the desktop's Insights page reads the hub's team insights and weekly charts, both from the hub's facts;
/// an empty hub says so with zeroes, never invented numbers.
#[test]
fn the_desktop_reads_the_hub_team_insights() {
    let dir = common::temp_dir("desktop-insights");
    let db = Arc::new(SqliteHub::open(&dir.join("hub.db")).unwrap());
    let now: Ts = "2026-01-01T12:00:00Z".parse().unwrap();
    let token = person(&db, "teammate-a", now);
    let state = Arc::new(HubState { db, cfg: HubConfig { prefix: "TEAM".into() }, clock: Box::new(Frozen(now)) });
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().worker_threads(2).build().unwrap();
    let socket = rt.block_on(async { tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap() });
    let address = format!("http://{}", socket.local_addr().unwrap());
    let server = rt.spawn(async move { axum::serve(socket, hub::router(state)).await.unwrap() });
    let hub = HttpTransport::new(&address, &token);
    let answer = hub.team_insights(7, 4).unwrap();
    assert_eq!((answer["days"].as_u64(), answer["weeks"].as_u64()), (Some(7), Some(4)));
    assert_eq!(answer["insights"]["team"]["merged"], 0, "an empty hub counts nothing: {answer}");
    assert!(answer["insights"]["people"].as_object().is_some_and(|p| p.is_empty()));
    assert!(answer["charts"].is_object(), "the weekly charts come with the insights: {answer}");
    server.abort();
    drop(rt);
    let _ = std::fs::remove_dir_all(dir);
}
