use std::io::Read;
use std::path::Path;

use serde::Serialize;
use serde_json::Value;

use crate::cli::ancestry;
use crate::clock::{self, Clock, Ts};
use crate::config::Config;
use crate::domain::model::{ActorKind, ExecState, RunKind, Source};
use crate::domain::ops::{self, Ctx};
use crate::domain::runtime;
use crate::error::{Error, Result};
use crate::store::{Db, Reader, RunQuery, Store, Tx};

/// Who runs a `loom` command, from its environment (and, in a Bash tool call, the call in flight).
#[derive(Clone, Debug, Default)]
pub struct Caller {
    /// `LOOM_SESSION`: the agent session's id.
    pub session_id: Option<String>,
    /// `LOOM_AGENT`: the subagent's agent id; its run is the caller's run.
    pub agent_id: Option<String>,
    /// `LOOM_RUN`: an explicit run id, ahead of `LOOM_AGENT`.
    pub run_id: Option<String>,
    /// `LOOM_ACTOR`: an explicit actor id, ahead of everything else; never a human inside an agent session.
    pub actor_id: Option<String>,
    /// The session id an agent runtime sets for every shell its agent runs (`runtime::Runtime::session_var`), so
    /// the caller is an agent whatever the LOOM_* variables say.
    pub agent_session: Option<String>,
    /// A runtime's session id or marker (`CLAUDECODE`) is set: an agent signal even without a session id.
    pub in_agent: bool,
    /// Look for an `[agent] ancestors` process above this one. The CLI does; the server and library
    /// callers build their own context.
    pub check_ancestors: bool,
}

impl Caller {
    pub fn from_env() -> Caller {
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        Caller {
            session_id: var("LOOM_SESSION"),
            agent_id: var("LOOM_AGENT"),
            run_id: var("LOOM_RUN"),
            actor_id: var("LOOM_ACTOR"),
            agent_session: runtime::env_session(var, || {
                let names: Vec<&str> = runtime::ALL.iter().map(|r| r.process).collect();
                ancestry::nearest(&names).and_then(|n| runtime::Runtime::by_process(&n))
            }),
            in_agent: runtime::session_markers().any(|m| var(m).is_some()),
            check_ancestors: true,
        }
    }

    /// LOOM_SESSION, LOOM_AGENT or a runtime's session variable or marker: an agent without the process tree.
    pub fn has_env_signal(&self) -> bool {
        self.session_id.is_some() || self.agent_session.is_some() || self.agent_id.is_some() || self.in_agent
    }

    /// The caller's actor, session and run, as recorded in the database right now. Inside an agent
    /// session the actor is never a human: the web UI is the owner's channel there.
    pub fn resolve<'a>(&self, r: &dyn Reader, cfg: &'a Config, now: Ts, source: Source) -> Result<Ctx<'a>> {
        let session_id = self.session_id.clone().or_else(|| self.agent_session.clone());
        let in_agent = session_id.is_some()
            || self.agent_id.is_some()
            || self.in_agent
            || (self.check_ancestors && ancestry::agent_ancestor(&cfg.agent.ancestors));
        let run = if let Some(id) = &self.run_id {
            Some(ops::need_run(r, id)?)
        } else if let Some(a) = &self.agent_id {
            r.run_by_agent(a)?
        } else if let Some(s) = &session_id {
            let live: Vec<ExecState> = ops::live_states();
            r.runs(&RunQuery {
                session_id: Some(s.clone()),
                kind: Some(RunKind::Session),
                states: live,
                ..Default::default()
            })?
            .pop()
        } else {
            None
        };
        let mut actor = match (&self.actor_id, &run, &session_id) {
            (Some(a), _, _) => ops::actor_for(r, a)?,
            (None, Some(run), _) => ops::actor_for(r, &run.actor_id)?,
            (None, None, Some(_)) => ops::actor_for(r, "agent:main")?,
            (None, None, None) => r.actor(&cfg.me.id)?.unwrap_or_else(|| ops::self_actor(cfg)),
        };
        // The owner types at a terminal. A process with none (an agent's shell, however far it forked away
        // from its session) is not taken for the owner just because no agent marker survived.
        let unattended = self.check_ancestors
            && matches!(source, Source::Cli | Source::Import)
            && crate::owner::mode() == crate::owner::Mode::Required
            && !crate::owner::at_terminal();
        // In an agent session LOOM_ACTOR names an agent or nothing (a human is refused below); a service's name would
        // pass for loom's own acts.
        if let Some(a) = &self.actor_id
            && in_agent
            && actor.kind == ActorKind::Service
        {
            return Err(Error::refused(format!(
                "LOOM_ACTOR={a} names a service, but this runs in an agent session: only an agent actor here"
            )));
        }
        if (in_agent || unattended) && actor.kind == ActorKind::Human {
            if let Some(a) = &self.actor_id {
                return Err(Error::refused(format!("LOOM_ACTOR={a} names a human, but this runs in an agent session")));
            }
            actor = ops::actor_for(r, "agent:main")?;
        }
        let grant = if actor.kind == ActorKind::Agent { ops::grant::active(r, now)?.map(|g| g.id) } else { None };
        Ok(Ctx {
            cfg,
            now,
            actor,
            session_id: session_id.or_else(|| run.as_ref().and_then(|r| r.session_id.clone())),
            run_id: run.map(|r| r.id),
            source,
            grant,
            on_behalf_of: None,
        })
    }
}

pub struct App {
    pub db: Db,
    pub cfg: Config,
    pub clock: Box<dyn Clock>,
    pub caller: Caller,
    pub json: bool,
}

impl App {
    /// Where this database keeps its hub token and team key: the system's store, unless it is a test database
    /// (`Db::proves_owner`). Decided by the database, never by the process, so the CLI and the desktop agree.
    pub fn secret_store(&self) -> Result<Option<&'static dyn crate::system_store::Store>> {
        Ok(crate::system_store::for_db(self.db.proves_owner()?))
    }

    /// A key rename that stopped half way is put right on load (`release::reconcile_keys`).
    fn reconcile_release_keys(&mut self) -> Result<()> {
        if self.read(|r, _| r.meta(crate::gh::release::KEYS_MOVING))?.is_some() {
            self.write(Source::Sync, |tx, ctx| crate::gh::release::reconcile_keys(tx, ctx))?;
        }
        Ok(())
    }

    /// The clones loom found earlier (`gh::clones`), into the config: a read error only leaves them out.
    pub fn load_found_clones(&mut self) {
        if let Ok(found) = self.db.read(crate::gh::clones::remembered) {
            self.cfg.gh.found_clones = found;
        }
    }

    /// Looks for the configured repos' missing clones in the folders loom's runs and sessions worked in, and
    /// remembers what it finds. Run before a GitHub sync, outside its write; git runs outside any transaction.
    pub fn find_clones(&mut self) -> Result<()> {
        // Windows names the home folder USERPROFILE.
        let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) else { return Ok(()) };
        let home = std::path::PathBuf::from(home);
        let now = self.clock.now();
        let gh = self.cfg.gh.clone();
        let Some(plan) = self.db.read(|r| crate::gh::clones::plan(r, &gh, now, &home))? else { return Ok(()) };
        let look = crate::gh::clones::look(&gh, plan);
        if crate::gh::clones::worth_keeping(&look) {
            self.db.write(|tx| crate::gh::clones::keep(tx, &look))?;
        }
        self.load_found_clones();
        Ok(())
    }

    /// Whether the database the config names exists; a config that doesn't load counts as no.
    pub fn db_exists() -> bool {
        Config::load().and_then(|c| c.store.db_path()).is_ok_and(|p| p.is_file())
    }

    pub fn open(json: bool) -> Result<App> {
        let cfg = Config::load()?;
        let db = Db::open(&cfg.store.db_path()?)?;
        let mut caller = Caller::from_env();
        if caller.check_ancestors && !caller.has_env_signal() {
            ancestry::agent_ancestor(&cfg.agent.ancestors);
        }
        let mut db = db;
        attribute_agent(&mut db, &mut caller)?;
        let mut app = App { db, cfg, clock: clock::from_env()?, caller, json };
        app.load_found_clones();
        app.ensure_self()?;
        app.replay_if_pending()?;
        app.reconcile_release_keys()?;
        let off = !app.db.proves_owner()?;
        crate::owner::set_mode(if off { crate::owner::Mode::Off } else { crate::owner::Mode::Required });
        if !off {
            // The unlock window this database's owner proofs share (`owner::window`).
            let unlock_for = app.read(|r, ctx| ops::settings::duration(r, ctx.cfg, crate::owner::UNLOCK_FOR))?;
            let account = crate::system_store::item_account(app.db.path(), crate::owner::window::ITEM);
            crate::owner::window::configure(account, unlock_for);
        }
        crate::gh::host::configure(&app.cfg.gh, !off);
        app.read_as_caller();
        Ok(app)
    }

    pub fn open_embedded(cfg: Config, database: &Path, caller: Caller, clock: Box<dyn Clock>) -> Result<App> {
        let mut app = App { db: Db::open(database)?, cfg, clock, caller, json: true };
        app.load_found_clones();
        app.ensure_self()?;
        app.replay_if_pending()?;
        app.reconcile_release_keys()?;
        let proves = app.db.proves_owner()?;
        // An embedded instance (the desktop) binds GitHub on its own thread only.
        crate::gh::host::configure_thread(&app.cfg.gh, proves);
        app.read_as_caller();
        Ok(app)
    }

    pub fn embedded_reader(&self, database: &Path) -> Result<Db> {
        let mut db = Db::open_reader(database)?;
        if self.caller.has_env_signal() {
            db.set_viewer(Some(crate::store::Viewer {
                owner: self.cfg.me.id.clone(),
                session: self.caller.session_id.clone().or_else(|| self.caller.agent_session.clone()),
            }));
        }
        Ok(db)
    }

    /// An agent's process reads the store as its session (`store::Viewer`): another session's desk messages are
    /// left out of every event and feed read. The owner's process reads everything.
    pub fn read_as_caller(&mut self) {
        let agent = self.caller.has_env_signal()
            || (self.caller.check_ancestors && ancestry::agent_ancestor(&self.cfg.agent.ancestors));
        let viewer = agent.then(|| crate::store::Viewer {
            owner: self.cfg.me.id.clone(),
            session: self.caller.session_id.clone().or_else(|| self.caller.agent_session.clone()),
        });
        self.db.set_viewer(viewer);
    }

    /// A migration that derives new columns from the whole log (v10's stages) asks for one replay; the first
    /// process to open the database runs it, then retires the claims that finished work left behind.
    fn replay_if_pending(&mut self) -> Result<()> {
        let pending = |r: &dyn Reader| Ok(r.meta(crate::store::REPLAY_KEY)?.is_some_and(|v| !v.is_empty()));
        if !self.db.read(pending)? {
            return Ok(());
        }
        let App { db, cfg, clock, .. } = self;
        db.write(|tx| {
            if !pending(&*tx)? {
                return Ok(());
            }
            let ctx = ops::Ctx {
                cfg,
                now: clock.now(),
                actor: ops::self_actor(cfg),
                session_id: None,
                run_id: None,
                source: Source::Cli,
                grant: None,
                on_behalf_of: None,
            };
            ops::rebuild::rebuild(tx, &ctx)?;
            ops::claim::retire_finished(tx, &ctx)?;
            Ok(())
        })
    }

    fn ensure_self(&mut self) -> Result<()> {
        let id = self.cfg.me.id.clone();
        if self.db.read(|r| r.actor(&id))?.is_none() {
            let me = ops::self_actor(&self.cfg);
            self.db.write(|tx| tx.upsert_actor(&me))?;
        }
        Ok(())
    }

    /// One write transaction with the caller resolved inside it.
    #[track_caller]
    pub fn write<T>(&mut self, source: Source, f: impl FnOnce(&mut dyn Tx, &Ctx) -> Result<T>) -> Result<T> {
        let App { db, cfg, caller, clock, .. } = self;
        db.write(|tx| {
            let ctx = caller.resolve(&*tx, cfg, clock.now(), source)?;
            f(tx, &ctx)
        })
    }

    /// The keys ids are read with: the configured ones and those the store's items and aliases carry.
    pub fn item_keys(&mut self) -> Result<crate::domain::item_key::ItemKeys> {
        let cfg = &self.cfg;
        self.db.read(|r| crate::domain::item_key::ItemKeys::load(cfg, r))
    }

    pub fn read<T>(&mut self, f: impl FnOnce(&dyn Reader, &Ctx) -> Result<T>) -> Result<T> {
        let App { db, cfg, caller, clock, .. } = self;
        db.read(|r| {
            let ctx = caller.resolve(r, cfg, clock.now(), Source::Cli)?;
            f(r, &ctx)
        })
    }

    /// The session a command acts for: `--session`, else `LOOM_SESSION` or the Bash tool's session.
    pub fn session(&self, flag: Option<String>) -> Result<String> {
        flag.or_else(|| self.caller.session_id.clone())
            .ok_or_else(|| Error::usage("no session: pass --session or set LOOM_SESSION"))
    }
}

/// Inside a Bash tool call Claude Code names the session (`CLAUDE_CODE_SESSION_ID`) but not the subagent: the call
/// in flight whose command this process or an ancestor shell runs does (`ops::call`). The command is never rewritten to say so.
fn attribute_agent(db: &mut Db, caller: &mut Caller) -> Result<()> {
    if caller.session_id.is_some() || caller.agent_id.is_some() || caller.run_id.is_some() {
        return Ok(());
    }
    let Some(session) = caller.agent_session.clone() else { return Ok(()) };
    let calls = db.read(|r| ops::call::in_flight(r, Some(&session)))?;
    if calls.iter().any(|c| c.calls_loom && c.agent.is_some()) {
        let stop = std::env::var("CLAUDE_PID").ok().and_then(|p| p.parse().ok());
        let mut lines = vec![std::env::args().collect::<Vec<_>>().join(" ")];
        lines.extend(ancestry::ancestor_commands(stop));
        if let Some(agent) = ops::call::attribute(&calls, &lines) {
            caller.agent_id = agent;
        }
    }
    caller.session_id = Some(session);
    Ok(())
}

impl App {
    /// A command the owner typed with `!` inside a Claude Code session. It runs in that session's shell, so
    /// it looks like the agent's, but no Bash tool call in flight carries it, while every agent call is recorded by
    /// the session's PreToolUse hook. Only for a session loom sees live (its hooks run).
    pub fn owner_bang(&mut self) -> Result<bool> {
        let Some(session) = self.caller.agent_session.clone() else { return Ok(false) };
        if self.caller.agent_id.is_some() || self.caller.run_id.is_some() {
            return Ok(false);
        }
        let (live, calls) = self.db.read(|r| {
            Ok((r.session(&session)?.is_some_and(|s| s.ended_at.is_none()), ops::call::in_flight(r, Some(&session))?))
        })?;
        if !live {
            return Ok(false);
        }
        let stop = std::env::var("CLAUDE_PID").ok().and_then(|p| p.parse().ok());
        let mut lines = vec![std::env::args().collect::<Vec<_>>().join(" ")];
        lines.extend(ancestry::ancestor_commands(stop));
        Ok(!ops::call::any_holds(&calls, &lines))
    }
}

/// A file's text; "-" reads stdin.
pub fn read_text(path: &Path) -> Result<String> {
    if path == Path::new("-") {
        let mut s = String::new();
        std::io::stdin().read_to_string(&mut s)?;
        return Ok(s);
    }
    std::fs::read_to_string(path).map_err(|e| Error::usage(format!("cannot read {}: {e}", path.display())))
}

/// What a command prints: `json` under `--json`, else `text`; then exits with `exit`.
pub struct Out {
    pub json: Value,
    pub text: String,
    pub exit: i32,
    /// Print `text` with or without `--json` (JSON Lines output).
    pub raw: bool,
    /// Printed as written, ids included: a rekey's report names the ids it moved items from.
    pub as_written: bool,
}

impl Out {
    pub fn new<T: Serialize>(value: &T, text: impl Into<String>) -> Result<Out> {
        Ok(Out { json: serde_json::to_value(value)?, text: text.into(), exit: 0, raw: false, as_written: false })
    }

    /// Nothing at all, in either mode.
    pub fn silent() -> Out {
        Out { json: Value::Null, text: String::new(), exit: 0, raw: false, as_written: false }
    }

    /// Output that is the same in both modes, such as JSON Lines.
    pub fn raw(text: String) -> Out {
        Out { json: Value::Null, text, exit: 0, raw: true, as_written: false }
    }

    pub fn exit(mut self, code: i32) -> Out {
        self.exit = code;
        self
    }

    pub fn as_written(mut self) -> Out {
        self.as_written = true;
        self
    }

    /// What people and agents read: each moved item named by its label now (`item_key::Labels`).
    pub fn labeled(mut self, labels: &crate::domain::item_key::Labels) -> Out {
        if !self.as_written {
            self.text = labels.text(&self.text).into_owned();
            labels.json(&mut self.json);
        }
        self
    }
}
