mod common;

use std::sync::Arc;
use std::time::Duration;

use loom::clock::{Clock, Ts};
use loom::contract::{Frame, SharedDraft, SharedOrder};
use loom::domain::model::Horizon;
use loom::hub::{self, HubConfig, HubState, model::Person};
use loom::link::HttpTransport;
use loom::store::hub::{HubStore, SqliteHub};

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
        db, cfg: HubConfig { prefix: "TEAM".into(), oidc: None }, clock: Box::new(Frozen(now)),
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
        assignee: Some("sam".into()), parent: None, labels: vec![],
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
