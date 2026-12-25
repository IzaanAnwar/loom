#![allow(dead_code)]

pub mod skill_world;
pub mod stand_in;
pub mod started;

use std::path::PathBuf;
use std::time::Duration;

use loom::cli::app::Caller;
use loom::clock::{Clock, FixedClock, Ts};
use loom::config::Config;
/// Every value set, for a made-up company (the built-in defaults are neutral).
const TEST_CONFIG: &str = include_str!("../../fixtures/test-loom.toml");

use loom::domain::event::NewEvent;
use loom::domain::input::{RunStart, WorkCreate};
use loom::domain::model::*;
use loom::domain::ops::{self, Ctx};
use loom::error::Result;
use loom::store::{Db, Store, Tx};

pub const T0: &str = "2026-11-03T10:00:00Z";

/// A temporary database, the built-in config and a clock the test moves.
pub struct Env {
    pub db: Db,
    pub cfg: Config,
    pub clock: FixedClock,
    pub dir: PathBuf,
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A path as a TOML basic string holds it: Windows' backslashes would read as escapes.
#[allow(dead_code)]
pub fn toml_path(p: &std::path::Path) -> String {
    p.display().to_string().replace('\\', "/")
}

pub fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("loom-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

pub fn human() -> Caller {
    Caller::default()
}

pub fn session(id: &str) -> Caller {
    Caller { session_id: Some(id.to_string()), ..Default::default() }
}

pub fn agent(session_id: &str, agent_id: &str) -> Caller {
    Caller { session_id: Some(session_id.to_string()), agent_id: Some(agent_id.to_string()), ..Default::default() }
}

impl Env {
    pub fn new(name: &str) -> Env {
        let dir = temp_dir(name);
        let db = Db::open(&dir.join("loom.db")).unwrap();
        let mut cfg = Config::parse(TEST_CONFIG, "test").unwrap();
        cfg.gh.clones = Some(dir.join("clones").to_string_lossy().into_owned());
        // The tests count against a limit of 3 whatever loom.toml ships.
        cfg.capacity.builders = Some(3);
        Env { db, cfg, clock: FixedClock::new(T0.parse().unwrap()), dir }
    }

    pub fn now(&self) -> Ts {
        self.clock.now()
    }

    pub fn advance(&self, mins: u64) {
        self.clock.advance(Duration::from_secs(mins * 60));
    }

    pub fn try_as<T>(
        &mut self,
        who: &Caller,
        source: Source,
        f: impl FnOnce(&mut dyn Tx, &Ctx) -> Result<T>,
    ) -> Result<T> {
        let now = self.clock.now();
        let cfg = &self.cfg;
        self.db.write(|tx| {
            let ctx = who.resolve(&*tx, cfg, now, source)?;
            f(tx, &ctx)
        })
    }

    /// A read as `who`, as the CLI's reads run: outside the write lock, so it may ask GitHub's commits.
    pub fn read_as<T>(&mut self, who: &Caller, f: impl FnOnce(&dyn loom::store::Reader, &Ctx) -> Result<T>) -> Result<T> {
        let now = self.clock.now();
        let cfg = &self.cfg;
        self.db.read(|r| {
            let ctx = who.resolve(r, cfg, now, Source::Cli)?;
            f(r, &ctx)
        })
    }

    pub fn as_<T>(&mut self, who: &Caller, f: impl FnOnce(&mut dyn Tx, &Ctx) -> Result<T>) -> T {
        self.try_as(who, Source::Cli, f).unwrap()
    }

    /// Links this laptop to a team hub at `url` (only its record: nothing is reached), as shared items need.
    #[allow(dead_code)]
    pub fn link_hub(&mut self, url: &str) {
        let hub = loom::link::Linked { url: url.into(), person: self.cfg.me.id.clone(), prefix: "TEAM".into() };
        self.as_(&Caller::default(), |tx, _| loom::link::set_linked(tx, &hub));
    }

    pub fn work(&mut self, title: &str) -> String {
        self.work_with(WorkCreate { title: title.into(), ..Default::default() })
    }

    pub fn work_with(&mut self, mut input: WorkCreate) -> String {
        input.kind = input.kind.or(Some(WorkType::Feature));
        input.repo = input.repo.or(Some("acme-app".into()));
        input.horizon = input.horizon.or(Some(Horizon::Now));
        let setup = Caller { actor_id: Some("agent:main".into()), ..Default::default() };
        self.as_(&setup, |tx, ctx| ops::work::create(tx, ctx, &input)).work.id
    }

    pub fn state(&mut self, id: &str) -> Work {
        self.db.read(|r| ops::need_work(r, id)).unwrap()
    }

    pub fn run(&mut self, id: &str) -> Run {
        self.db.read(|r| ops::need_run(r, id)).unwrap()
    }

    pub fn start_session(&mut self, sid: &str) -> Run {
        self.as_(&session(sid), |tx, ctx| ops::session::start(tx, ctx, sid, Some("/tmp"), "startup", None)).1
    }

    pub fn builder(&mut self, sid: &str, work: &str) -> Result<Run> {
        let input = start(work);
        self.try_as(&session(sid), Source::Cli, |tx, ctx| ops::run::start(tx, ctx, &input))?
    }

    /// A subagent run as the SubagentStart hook records it.
    pub fn subagent(&mut self, sid: &str, agent_id: &str, work: &str) -> Run {
        let mut input = start(work);
        input.agent_id = Some(agent_id.to_string());
        input.enforce = false;
        let who = Caller { actor_id: Some("agent:builder".into()), ..session(sid) };
        self.as_(&who, |tx, ctx| ops::run::start(tx, ctx, &input)).unwrap()
    }

    pub fn db_decision(&mut self, id: &str) -> Decision {
        self.db.read(|r| ops::need_decision(r, id)).unwrap()
    }

    pub fn db_read<T>(&mut self, f: impl FnOnce(&dyn loom::store::Reader) -> Result<T>) -> T {
        self.db.read(f).unwrap()
    }

    pub fn emit(&mut self, who: &Caller, source: Source, ev: impl FnOnce(&Ctx) -> NewEvent) -> Option<Event> {
        self.try_as(who, source, |tx, ctx| {
            let e = ev(ctx);
            ops::emit(tx, ctx, e)
        })
        .unwrap()
    }
}

pub fn start(work: &str) -> RunStart {
    RunStart {
        kind: RunKind::Builder,
        work_id: Some(work.to_string()),
        domains: vec![],
        queue: false,
        enforce: true,
        session_id: None,
        agent_id: None,
        parent_run_id: None,
        model: None,
        cc_version: None,
        cwd: Some(format!("/w/{work}")),
        branch: Some(format!("{}-x", work.to_lowercase())),
        transcript_path: None,
        promote: None,
    }
}

pub fn qa_body(sha: &str) -> String {
    format!(
        "Revision: {sha}\nEnvironment: QA\nChecks: ran the alert job against QA\nResult: one email arrived\n\
         Evidence: https://example.test/run/1\nAccepted by: owner\n"
    )
}
