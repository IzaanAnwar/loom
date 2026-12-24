//! The town's core for the page's end-to-end check: a JSON-lines driver over `DesktopCore`. It makes a stand-in loom
//! home in the folder it is given (a config and a database, never the user's), seeds 200 residents across several
//! repos, opens the core on that home and prints `{"ready":true}`. Then one request per stdin line, one answer per
//! stdout line with the request's id:
//!
//! - `{"id":n,"call":"<op>","args":{...}}` answers `core.call(op, args)` as the FFI does;
//! - `{"id":n,"changes":after_seq}` answers `core.changes_poll(after_seq, 50)`;
//! - `{"id":n,"poke":"status"|"helper_end"|"repo_leave"|"ship"}` writes one real change through loom's ops and
//!   answers what it changed.
//!
//! With `--quiet` nobody asks the owner and no one is at a limit, so nothing in the town changes with the minute but
//! the clock. It exits on EOF.

use std::collections::VecDeque;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

use loom::cli::app::Caller;
use loom::clock::{Clock, SystemClock};
use loom::config::Config;
use loom::domain::event::{NewEvent, ty};
use loom::domain::input::{DecisionAsk, RunStart, WorkCreate};
use loom::domain::model::*;
use loom::domain::ops::{self, Ctx, resident};
use loom::error::{Error, Result};
use loom::store::{Db, Store, Tx};
use loom_ffi::DesktopCore;
use serde_json::{Value, json};

/// Repos by config key and name: each is a district.
const REPOS: [(&str, &str); 6] = [
    ("app", "acme-app"),
    ("api", "acme-api"),
    ("web", "acme-web"),
    ("docs", "acme-docs"),
    ("infra", "acme-infra"),
    ("data", "acme-data"),
];
const NAMES: [&str; 20] = [
    "ann", "ben", "cal", "dee", "eli", "fay", "gus", "hal", "ida", "jo", "kai", "lu", "max", "ned", "ola", "pip",
    "quin", "rae", "sol", "tam",
];
/// Every resident: 20 homes in the repos, one home elsewhere, and their helpers.
const RESIDENTS: usize = 200;
/// The one session whose folder is no repo loom knows: its district leaves with it.
const AWAY: &str = "s-away";
const ROLES: [RunKind; 4] = [RunKind::Builder, RunKind::Reviewer, RunKind::Research, RunKind::Qa];

fn main() {
    if let Err(e) = run() {
        eprintln!("town_core: {}", e.message);
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let quiet = args.iter().any(|a| a == "--quiet");
    let dir = args.iter().find(|a| !a.starts_with("--")).map(PathBuf::from);
    let dir = dir.ok_or_else(|| Error::usage("usage: town_core <dir> [--quiet]"))?;
    let mut home = Home::make(&dir)?;
    let mut world = home.seed(quiet)?;
    let options = loom_ffi::desktop_paths(Some(home.config_file()), Some(home.db_file()));
    let options = ok_value(&options)?;
    let core = DesktopCore::open(options.to_string()).map_err(|e| Error::internal(e.to_string()))?;
    say(&json!({"ready": true, "residents": RESIDENTS}));
    for line in std::io::stdin().lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        say(&answer(&core, &mut home, &mut world, &line));
    }
    Ok(())
}

fn say(v: &Value) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{v}");
    let _ = out.flush();
}

/// The `ok` of an FFI answer, or its error.
fn ok_value(text: &str) -> Result<Value> {
    let v: Value = serde_json::from_str(text)?;
    match v.get("ok") {
        Some(ok) => Ok(ok.clone()),
        None => Err(Error::internal(format!("the core refused: {v}"))),
    }
}

fn answer(core: &DesktopCore, home: &mut Home, world: &mut World, line: &str) -> Value {
    let req: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(e) => return json!({"id": null, "error": {"message": format!("bad request: {e}")}}),
    };
    let id = req.get("id").cloned().unwrap_or(Value::Null);
    let mut out = if let Some(op) = req.get("call").and_then(Value::as_str) {
        let args = req.get("args").cloned().unwrap_or_else(|| json!({}));
        serde_json::from_str(&core.call(op.into(), args.to_string())).unwrap_or_else(|e| refused(&e.to_string()))
    } else if let Some(after) = req.get("changes").and_then(Value::as_i64) {
        serde_json::from_str(&core.changes_poll(after, 50)).unwrap_or_else(|e| refused(&e.to_string()))
    } else if let Some(kind) = req.get("poke").and_then(Value::as_str) {
        match world.poke(home, kind) {
            Ok(v) => json!({"ok": v}),
            Err(e) => refused(&e.message),
        }
    } else {
        refused("a request has call, changes or poke")
    };
    out["id"] = id;
    out
}

fn refused(message: &str) -> Value {
    json!({"error": {"message": message}})
}

/// The stand-in loom home: its config, database and the clones folder its sessions work in.
struct Home {
    dir: PathBuf,
    db: Db,
    cfg: Config,
}

impl Home {
    fn make(dir: &Path) -> Result<Home> {
        std::fs::create_dir_all(dir)?;
        let dir = dir.canonicalize()?;
        let db_file = dir.join("loom.db");
        if db_file.exists() {
            return Err(Error::usage("the folder already holds a loom database: give an empty one"));
        }
        let text = config_text(&dir.join("clones"));
        std::fs::write(dir.join("loom.toml"), &text)?;
        let cfg = Config::layered(&text, &dir.join("loom.toml").display().to_string())?;
        let db = Db::open(&db_file)?;
        Ok(Home { dir, db, cfg })
    }

    fn config_file(&self) -> String {
        self.dir.join("loom.toml").display().to_string()
    }

    fn db_file(&self) -> String {
        self.dir.join("loom.db").display().to_string()
    }

    fn clone_of(&self, repo: &str) -> String {
        self.dir.join("clones").join(repo).join("src").display().to_string()
    }

    fn write<T>(&mut self, who: &Caller, source: Source, f: impl FnOnce(&mut dyn Tx, &Ctx) -> Result<T>) -> Result<T> {
        let now = SystemClock.now();
        let cfg = &self.cfg;
        self.db.write(|tx| {
            let ctx = who.resolve(&*tx, cfg, now, source)?;
            f(tx, &ctx)
        })
    }

    fn as_session<T>(&mut self, sid: &str, f: impl FnOnce(&mut dyn Tx, &Ctx) -> Result<T>) -> Result<T> {
        self.write(&session(sid), Source::Hook, f)
    }

    fn work(&mut self, title: &str, repo: &str) -> Result<String> {
        let input = WorkCreate {
            title: title.into(),
            kind: Some(WorkType::Feature),
            repo: Some(repo.into()),
            horizon: Some(Horizon::Now),
            ..Default::default()
        };
        let setup = Caller { actor_id: Some("agent:main".into()), ..Default::default() };
        Ok(self.write(&setup, Source::Cli, |tx, ctx| ops::work::create(tx, ctx, &input))?.work.id)
    }

    /// A session as SessionStart makes it, named, in a turn or between turns.
    fn session(&mut self, sid: &str, name: &str, cwd: &str, busy: bool) -> Result<Run> {
        let cwd = cwd.to_string();
        let (sid, name) = (sid.to_string(), name.to_string());
        self.as_session(&sid.clone(), |tx, ctx| {
            let (_, run) = ops::session::start(tx, ctx, &sid, Some(&cwd), "startup", None)?;
            ops::claim::name_session(tx, ctx, None, &name)?;
            ops::room::set_presence(tx, &sid, if busy { "busy" } else { "idle" }, ctx.now)?;
            Ok(run)
        })
    }

    /// A named helper as SubagentStart records it.
    fn helper(&mut self, sid: &str, agent: &str, repo: &str, kind: RunKind) -> Result<Run> {
        let work = self.work(&format!("work of {agent}"), repo)?;
        let input = RunStart {
            kind,
            work_id: Some(work.clone()),
            domains: vec![],
            queue: false,
            enforce: false,
            session_id: None,
            agent_id: Some(agent.into()),
            parent_run_id: None,
            model: None,
            cc_version: None,
            cwd: Some(self.clone_of(repo)),
            branch: Some(format!("{}-x", work.to_lowercase())),
            transcript_path: None,
            promote: None,
        };
        let who = Caller { actor_id: Some("agent:builder".into()), ..session(sid) };
        self.write(&who, Source::Hook, |tx, ctx| {
            let run = ops::run::start(tx, ctx, &input)??;
            resident::mint(tx, ctx, &run)?;
            Ok(run)
        })
    }

    fn ask_owner(&mut self, who: &Caller, what: &str) -> Result<Decision> {
        let ask = DecisionAsk {
            kind: DecisionKind::Decision,
            what: what.into(),
            ask: "yes or no".into(),
            unblocks: "the change".into(),
            options: vec![],
            gate_for: None,
            work_id: None,
        };
        self.write(who, Source::Cli, |tx, ctx| ops::decide::ask(tx, ctx, &ask))
    }

    fn run_error(&mut self, sid: &str, run: &str, kind: &str, message: &str) -> Result<()> {
        let (run, kind, message) = (run.to_string(), kind.to_string(), message.to_string());
        self.as_session(sid, |tx, ctx| ops::run::error(tx, ctx, &run, &kind, &message, None).map(|_| ()))
    }

    /// 21 homes (20 in the repos, one elsewhere) and 179 helpers: some busy, some idle, some dark and, unless
    /// `quiet`, one asking the owner, one helper asking through its lead, one at its usage limit.
    fn seed(&mut self, quiet: bool) -> Result<World> {
        let mut world = World::default();
        let helpers = RESIDENTS - NAMES.len() - 1;
        for (i, name) in NAMES.iter().enumerate() {
            let sid = format!("s{i:02}");
            let repo = REPOS[i % REPOS.len()].1;
            let cwd = self.clone_of(repo);
            let session_run = self.session(&sid, name, &cwd, i % 2 == 0)?;
            world.sessions.push((sid.clone(), i % 2 == 0));
            let mine = helpers / NAMES.len() + usize::from(i < helpers % NAMES.len());
            for a in 0..mine {
                let agent = format!("ag-{i:02}-{a}");
                let run = self.helper(&sid, &agent, repo, ROLES[a % ROLES.len()])?;
                if a == mine - 1 && i % 4 == 1 {
                    self.run_error(&sid, &run.id, "tool", "the tool failed")?;
                } else {
                    world.live.push_back((sid.clone(), agent));
                }
            }
            match i {
                _ if quiet => {}
                3 => {
                    self.ask_owner(&session(&sid), "Ship the sync change?")?;
                }
                5 => self.run_error(&sid, &session_run.id, "usage_limit", "usage limit reached")?,
                _ => {}
            }
        }
        if !quiet {
            let (sid, agent) = world.live.back().cloned().expect("helpers were made");
            self.ask_owner(&agent_of(&sid, &agent), "Move the cache?")?;
        }
        self.session(AWAY, "wren", "/var/empty/elsewhere", true)?;
        Ok(world)
    }
}

/// What the pokes change next.
#[derive(Default)]
struct World {
    /// Each home in the repos and whether it is in a turn.
    sessions: Vec<(String, bool)>,
    /// Live helpers, oldest first.
    live: VecDeque<(String, String)>,
    flips: usize,
    ships: usize,
}

impl World {
    fn poke(&mut self, home: &mut Home, kind: &str) -> Result<Value> {
        match kind {
            "status" => self.flip(home),
            "helper_end" => self.end_helper(home),
            "repo_leave" => {
                home.as_session(AWAY, |tx, ctx| ops::session::end(tx, ctx, AWAY, "exit", None))?;
                Ok(json!({"district": loom::domain::town::build::ELSEWHERE, "resident": resident::session_id(AWAY)}))
            }
            "ship" => self.ship(home),
            _ => Err(Error::usage(format!("unknown poke {kind}"))),
        }
    }

    /// A home's turn starts or stops, as its hooks say.
    fn flip(&mut self, home: &mut Home) -> Result<Value> {
        // the homes with nothing else on them: no ask, no block
        let pick = [0usize, 2, 4, 6][self.flips % 4];
        self.flips += 1;
        let (sid, busy) = &mut self.sessions[pick];
        *busy = !*busy;
        let (sid, state) = (sid.clone(), if *busy { "busy" } else { "idle" });
        home.as_session(&sid.clone(), |tx, ctx| ops::room::set_presence(tx, &sid, state, ctx.now))?;
        Ok(json!({"resident": resident::session_id(&sid), "status": state}))
    }

    /// A helper's run completes: it parks on its bench.
    fn end_helper(&mut self, home: &mut Home) -> Result<Value> {
        let (sid, agent) = self.live.pop_front().ok_or_else(|| Error::usage("no live helper is left"))?;
        let who = agent.clone();
        home.as_session(&sid, |tx, ctx| {
            let run = tx.run_by_agent(&who)?.ok_or_else(|| Error::not_found("run", &who))?;
            ops::run::stop(tx, ctx, &run.id, RunOutcome::Completed, None)
        })?;
        Ok(json!({"resident": resident::helper_id(&agent)}))
    }

    /// A PR opens for an item of a repo: its district has one more in review.
    fn ship(&mut self, home: &mut Home) -> Result<Value> {
        let repo = REPOS[self.ships % REPOS.len()].1;
        self.ships += 1;
        let work = home.work(&format!("shipped change {}", self.ships), repo)?;
        let at = SystemClock.now();
        let url = format!("https://github.com/acme/{repo}/pull/{}", 1000 + self.ships);
        let row = Pr {
            url: url.clone(),
            repo: format!("acme/{repo}"),
            number: 1000 + self.ships as i64,
            author_id: Some("owner".into()),
            branch: Some(format!("{}-b", work.to_lowercase())),
            base: Some("main".into()),
            work_id: Some(work.clone()),
            also_work: vec![],
            title: Some(format!("shipped change {}", self.ships)),
            state: PrState::Open,
            review: PrReview::None,
            awaiting: PrAwaiting::None,
            review_rounds: 0,
            ci: CiState::Success,
            checks: json!([]),
            head_sha: Some("aaaaaaa0001".into()),
            merge_sha: None,
            opened_at: Some(at),
            merged_at: None,
            synced_at: at,
            detail: PrDetail::default(),
        };
        let gh = Caller { actor_id: Some("service:gh".into()), ..Default::default() };
        home.write(&gh, Source::Sync, |tx, ctx| {
            tx.upsert_pr(&row)?;
            let ev = NewEvent::new(ty::PR_OPENED, "service:gh", Source::Sync).work(Some(&work)).subject(url.as_str());
            ops::emit(tx, ctx, ev.dedupe(format!("o:{url}:{work}")))?;
            Ok(())
        })?;
        Ok(json!({"district": repo, "work": work}))
    }
}

fn session(sid: &str) -> Caller {
    Caller { session_id: Some(sid.into()), ..Default::default() }
}

fn agent_of(sid: &str, agent: &str) -> Caller {
    Caller { session_id: Some(sid.into()), agent_id: Some(agent.into()), ..Default::default() }
}

/// The stand-in's config: its repos, cloned under `clones`, and a disk floor low enough that the host's own free
/// space never storms the town.
fn config_text(clones: &Path) -> String {
    let mut text = format!("[guard]\nmin_disk_gb = 0.5\n\n[gh]\nowner = \"acme\"\nclones = \"{}\"\n\n[gh.repos]\n", clones.display());
    for (key, name) in REPOS {
        text.push_str(&format!("{key} = \"{name}\"\n"));
    }
    text
}
