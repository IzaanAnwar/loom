//! Zero tokens: the town reads a recorded day after every event and spends no model call, writes no event and
//! changes no inbox; and no town code can reach a model, a process or the host.

use loom::domain::event::NewEvent;
use loom::domain::model::{Event, Source};
use loom::domain::town::Town;
use loom::store::{EventQuery, Store};

use super::common::{Env, human};
use super::log::fixture;

fn day() -> Vec<Event> {
    let text = std::fs::read_to_string(fixture("synthetic.jsonl")).unwrap();
    text.lines().map(|l| serde_json::from_str(l).unwrap()).collect()
}

fn put(env: &mut Env, n: usize, e: &Event) {
    env.db
        .write(|tx| {
            let mut ev = NewEvent::new(&e.kind, &e.actor_id, e.source).data(e.data.clone());
            ev.session_id = e.session_id.clone();
            ev.run_id = e.run_id.clone();
            ev.decision_id = e.decision_id.clone();
            ev.subject = e.subject.clone();
            ev.notify = e.notify;
            ev.to_session = e.to_session.clone();
            let written = tx.insert_event(&ev, &format!("01JTOWN{n:019}"), e.ts)?.expect("each event once");
            if let (Some(at), Some(s)) = (e.delivered_at, &e.to_session) {
                tx.set_delivered(&[written.seq], s, at)?;
            }
            Ok(())
        })
        .unwrap();
}

/// Every event and its inbox state: what a model call, a wake or an inbox item would change.
fn record(env: &mut Env) -> Vec<String> {
    let all = env.db.read(|r| r.events(&EventQuery::default())).unwrap();
    all.iter()
        .map(|e| {
            format!(
                "{} {} {:?} {:?} {} {:?} {:?}",
                e.seq, e.kind, e.subject, e.to_session, e.notify, e.delivered_at, e.data
            )
        })
        .collect()
}

#[test]
fn a_recorded_day_read_by_the_town_spends_nothing() {
    let calls = loom::model_call::calls();
    let events = day();
    let (mut quiet, mut watched) = (Env::new("replay-town-quiet"), Env::new("replay-town-watched"));
    let started = watched.now();
    let mut town = watched.db.read(|r| Town::new(r, started)).unwrap();
    let mut cursor = None;
    for (n, e) in events.iter().enumerate() {
        put(&mut quiet, n, e);
        put(&mut watched, n, e);
        let cfg = watched.cfg.clone();
        let delta = watched
            .db
            .read(|r| {
                let ctx = human().resolve(r, &cfg, e.ts, Source::Ui)?;
                match &cursor {
                    None => town.snapshot(r, &ctx, None).map(|s| s.cursor),
                    Some(c) => town.next(r, &ctx, c, None).map(|d| d.cursor),
                }
            })
            .unwrap();
        cursor = Some(delta);
    }
    assert_eq!(record(&mut watched), record(&mut quiet), "the town changed no event and no inbox");
    assert_eq!(loom::model_call::calls(), calls, "no model call");
    println!("replayed {} events with a town pull after each", events.len());
}

/// The town's code can't reach a model, a process or the host: its facts come in from the app's core.
#[test]
fn town_code_reaches_no_model_and_no_process() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files: Vec<std::path::PathBuf> =
        std::fs::read_dir(root.join("src/domain/town")).unwrap().map(|e| e.unwrap().path()).collect();
    for f in [
        "src/domain/ops/law.rs",
        "src/domain/ops/yard.rs",
        "src/domain/ops/resident.rs",
        "src/domain/ops/resident/pool.rs",
    ] {
        files.push(root.join(f));
    }
    // The desktop's town ops read the host's facts and hand them in; nothing else of the host.
    files.push(root.join("loom-ffi/src/town.rs"));
    for f in files {
        let text = std::fs::read_to_string(&f).unwrap().replace("host::facts", "");
        for banned in ["model_call", "ModelPermit", "Command::new", "describe::refresh", "host::", "std::process"] {
            assert!(!text.contains(banned), "{} uses {banned}", f.display());
        }
    }
}
