use std::path::{Path, PathBuf};

use loom::cli::app::{App, Caller};
use loom::clock::SystemClock;
use loom::config::Config;
use loom::contract::{ChangesArgs, ChangesPage, ItemArgs, Operation};
use loom::domain::ops::{today_board, work};
use loom::error::{Error, Result};
use loom::store::{Db, EventQuery, Store, WorkQuery};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Paths {
    config: Option<PathBuf>,
    database: PathBuf,
    repo: PathBuf,
    gh: Option<PathBuf>,
    git: Option<PathBuf>,
    acli: Option<PathBuf>,
    caller: Identity,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Identity {
    Owner,
    Session { id: String },
}

impl Paths {
    pub(crate) fn discover() -> Result<Self> {
        let cfg = Config::load()?;
        let config = Config::user_file().filter(|path| path.is_file());
        Ok(Self {
            config,
            database: cfg.store.db_path()?,
            repo: std::env::current_dir()?,
            gh: find_tool("gh"),
            git: find_tool("git"),
            acli: find_tool("acli"),
            caller: Identity::Owner,
        })
    }

    fn config(&self) -> Result<Config> {
        for path in [Some(&self.database), Some(&self.repo), self.config.as_ref(), self.gh.as_ref(), self.git.as_ref(), self.acli.as_ref()]
            .into_iter()
            .flatten()
        {
            if !path.is_absolute() {
                return Err(Error::usage("the desktop instance requires absolute paths"));
            }
        }
        match &self.config {
            Some(path) => Config::layered(&std::fs::read_to_string(path)?, &path.display().to_string()),
            None => Config::layered("", "embedded defaults"),
        }
    }
}

fn find_tool(name: &str) -> Option<PathBuf> {
    std::env::var_os("PATH")
        .iter()
        .flat_map(std::env::split_paths)
        .chain(["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"].into_iter().map(PathBuf::from))
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(name))
        .find(|path| path.is_file())
}

pub(crate) struct Runtime {
    app: App,
    poller: ChangePoller,
}

impl Runtime {
    pub(crate) fn open(paths: Paths) -> Result<Self> {
        let cfg = paths.config()?;
        let mut caller = match paths.caller {
            Identity::Owner => Caller::default(),
            Identity::Session { id } if !id.trim().is_empty() => Caller { session_id: Some(id), ..Default::default() },
            Identity::Session { .. } => return Err(Error::usage("a desktop session needs an id")),
        };
        let host = Caller::from_env();
        if host.has_env_signal() || loom::cli::ancestry::agent_ancestor(&cfg.agent.ancestors) {
            caller.in_agent = true;
            caller.agent_session = host.session_id.or(host.agent_session);
        }
        let app = App::open_embedded(cfg, &paths.database, caller, Box::new(SystemClock))?;
        let poller = ChangePoller::new(&app, &paths.database)?;
        Ok(Self { app, poller })
    }

    pub(crate) fn dispatch(&mut self, name: &str, raw: &str) -> Result<Value> {
        let operation = Operation::parse(name).ok_or_else(|| Error::usage("unknown desktop operation"))?;
        let args = decode::<Value>(raw)?;
        match operation {
            Operation::Today => {
                empty(args)?;
                value(self.app.read(today_board::read)?)
            }
            Operation::AgentList => {
                empty(args)?;
                value(self.app.read(|r, _| r.works(&WorkQuery::default()))?)
            }
            Operation::AgentGet => {
                let args: ItemArgs = arguments(args)?;
                self.app.read(|r, _| {
                    let detail = work::show(r, &args.id)?;
                    let shared_id = today_board::linked_id(r, &detail.work.id)?;
                    let history = r.events(&EventQuery { work_id: Some(detail.work.id.clone()), ..Default::default() })?;
                    Ok(json!({"detail": detail, "shared_id": shared_id, "history": history}))
                })
            }
            Operation::ChangesPoll => value(self.poller.poll(arguments(args)?)?),
            _ => Err(Error::unimplemented(name)),
        }
    }
}

struct ChangePoller {
    db: Db,
    version: Option<i64>,
    drained: Option<i64>,
}

impl ChangePoller {
    fn new(app: &App, path: &Path) -> Result<Self> {
        Ok(Self { db: app.embedded_reader(path)?, version: None, drained: None })
    }

    fn poll(&mut self, args: ChangesArgs) -> Result<ChangesPage> {
        if args.after_seq < -1 || !(1..=1000).contains(&args.limit) {
            return Err(Error::usage("poll needs a cursor of -1 or greater and a limit from 1 to 1000"));
        }
        let version = self.db.data_version()?;
        let changed = self.version != Some(version);
        if args.after_seq == -1 {
            let next_seq = self.db.read(|r| r.last_seq())?;
            self.version = Some(version);
            self.drained = Some(next_seq);
            return Ok(ChangesPage { events: vec![], next_seq, changed, has_more: false });
        }
        if !changed && self.drained == Some(args.after_seq) {
            return Ok(ChangesPage { next_seq: args.after_seq, events: vec![], changed: false, has_more: false });
        }
        let page = self.db.read(|r| {
            let query = EventQuery { after_seq: Some(args.after_seq), limit: Some(args.limit + 1), ..Default::default() };
            let mut events = r.events(&query)?;
            let has_more = events.len() > args.limit;
            events.truncate(args.limit);
            let next_seq = if has_more {
                events.last().map_or(args.after_seq, |event| event.seq)
            } else {
                r.last_seq()?.max(args.after_seq)
            };
            Ok(ChangesPage { events, next_seq, changed, has_more })
        })?;
        self.version = Some(version);
        self.drained = (!page.has_more).then_some(page.next_seq);
        Ok(page)
    }
}

pub(crate) fn arguments<T: DeserializeOwned>(args: Value) -> Result<T> {
    serde_json::from_value(args).map_err(|e| Error::usage(format!("invalid arguments: {e}")))
}

pub(crate) fn decode<T: DeserializeOwned>(raw: &str) -> Result<T> {
    serde_json::from_str(raw).map_err(|e| Error::usage(format!("invalid JSON: {e}")))
}

fn empty(args: Value) -> Result<()> {
    if args.as_object().is_some_and(|fields| fields.is_empty()) {
        return Ok(());
    }
    Err(Error::usage("this operation takes an empty JSON object"))
}

pub(crate) fn value(result: impl Serialize) -> Result<Value> {
    Ok(serde_json::to_value(result)?)
}
