//! The CLI's transaction wrapper.

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use common::{T0, temp_dir};
use loom::cli::app::{App, Caller};
use loom::clock::{Clock, Ts};
use loom::config::Config;
/// Every value set, for a made-up company (the built-in defaults are neutral).
const TEST_CONFIG: &str = include_str!("../fixtures/test-loom.toml");

use loom::domain::model::Source;
use loom::store::{Db, Store};

/// Reads T0 while another writer holds the lock and T1 after it let go.
struct Probe(Arc<AtomicBool>);

const T1: &str = "2026-11-03T11:00:00Z";

impl Clock for Probe {
    fn now(&self) -> Ts {
        if self.0.load(Ordering::SeqCst) { T1.parse().unwrap() } else { T0.parse().unwrap() }
    }
}

#[test]
fn the_clock_is_read_after_the_write_lock_is_held() {
    let dir = temp_dir("app-clock");
    let path = dir.join("loom.db");
    let released = Arc::new(AtomicBool::new(false));
    let mut app = App {
        db: Db::open(&path).unwrap(),
        cfg: Config::parse(TEST_CONFIG, "test").unwrap(),
        clock: Box::new(Probe(released.clone())),
        caller: Caller::default(),
        json: true,
    };
    let (locked, wait_locked) = mpsc::channel();
    let blocker = {
        let (path, released) = (path.clone(), released.clone());
        std::thread::spawn(move || {
            let mut db = Db::open(&path).unwrap();
            db.write(|_| {
                locked.send(()).unwrap();
                std::thread::sleep(Duration::from_millis(300));
                released.store(true, Ordering::SeqCst);
                Ok(())
            })
            .unwrap();
        })
    };
    wait_locked.recv().unwrap();
    let now = app.write(Source::Cli, |_, ctx| Ok(ctx.now)).unwrap();
    blocker.join().unwrap();
    assert_eq!(now, T1.parse::<Ts>().unwrap(), "ctx.now must come from inside the transaction");
    let _ = std::fs::remove_dir_all(dir);
}
