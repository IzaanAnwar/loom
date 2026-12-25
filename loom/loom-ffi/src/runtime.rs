use std::path::{Path, PathBuf};

use loom::cli::ancestry;
use loom::cli::app::{App, Caller};
use loom::clock::SystemClock;
use loom::config::Config;
use loom::contract::{
    AgentEdit, AgentListArgs, AgentOrder, ChangesArgs, ChangesPage, CloneSetArgs, DecisionAnswerArgs, GithubPoll,
    GithubSignIn, ItemArgs, Operation, RepoPickArgs, SettingArgs, SharedArchive, SharedCommentArgs, SharedEdit,
    SharedId, SharedItem, Space,
};
use loom::domain::event::refreshes_pages;
use loom::domain::input::WorkEdit;
use loom::domain::item_key::Labels;
use loom::domain::model::Source;
use loom::domain::ops::today_board::AgentFilter;
use loom::domain::ops::{Ctx, decide, need_decision, proven, settings};
use loom::domain::ops::{timeline, today_board, work};
use loom::error::{Error, Result};
use loom::gh::api::{self as github_api, DeviceCode, Endpoints, Poll};
use loom::gh::host as github;
use loom::link::desktop;
use loom::store::Reader;
use loom::store::{Db, EventQuery, Store};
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
    /// Opened from `--db` (and `--config`): nothing falls back to the user's files, not even the repo picker's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pinned: bool,
    /// A second instance for calls that take long (a clean, a stop): only the database, with no hub link, change
    /// poller or search keeper, which the window's own instance already runs.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    worker: bool,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Identity {
    Owner,
    Session { id: String },
}

impl Paths {
    /// With `--db` (and maybe `--config`) the app opens exactly those files and reads neither the user's
    /// config nor `LOOM_DB`/`LOOM_CONFIG`, so a test run never reaches the live database. `--config` alone is
    /// refused: its database would come from the user's setup.
    pub(crate) fn launch(config: Option<String>, database: Option<String>) -> Result<Self> {
        let given = |path: Option<String>| path.filter(|path| !path.trim().is_empty()).map(PathBuf::from);
        match (given(config), given(database)) {
            (None, None) => Self::discover(),
            (Some(_), None) => {
                Err(Error::usage("pass --db with --config, so a scratch config never opens the live database"))
            }
            (config, Some(database)) => {
                if config.as_ref().is_some_and(|path| !path.is_file()) {
                    return Err(Error::usage("the --config file does not exist"));
                }
                let paths = Self {
                    config,
                    database,
                    repo: std::env::current_dir()?,
                    gh: find_tool("gh"),
                    git: find_tool("git"),
                    acli: find_tool("acli"),
                    caller: Identity::Owner,
                    pinned: true,
                    worker: false,
                };
                paths.config()?;
                Ok(paths)
            }
        }
    }

    fn discover() -> Result<Self> {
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
            pinned: false,
            worker: false,
        })
    }

    /// The config file the repo picker writes: the one this instance runs on, else (a normal launch on loom's
    /// built-in defaults) the user's file. A pinned instance never writes the user's file.
    fn picker_file(&self) -> Option<PathBuf> {
        if self.pinned { self.config.clone() } else { self.config.clone().or_else(Config::user_file) }
    }

    fn config(&self) -> Result<Config> {
        for path in [
            Some(&self.database),
            Some(&self.repo),
            self.config.as_ref(),
            self.gh.as_ref(),
            self.git.as_ref(),
            self.acli.as_ref(),
        ]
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

/// The programs whose process, among this app's ancestors, makes it an agent's: loom's own runtimes, which a config
/// can't remove (the caller names the config), and any the config adds. The app's own tests open it with
/// `open_with`, so even a test build keeps loom's runtimes here.
pub(crate) fn agent_programs(configured: &[String]) -> Vec<String> {
    ancestry::programs(configured, false)
}

/// Whether an agent's process started this app: one of `names` among its ancestors from `parent` up, in the process
/// table read once (`table`); when it can't be read, the agent's variables (`env_signal`) decide, as the command
/// line's do. An app opened the usual way has no agent ancestor, so the variables an agent's shell passed it change
/// nothing then.
pub(crate) fn agent_started_in(
    names: &[String],
    table: Option<&ancestry::Table>,
    parent: u32,
    env_signal: impl FnOnce() -> bool,
) -> bool {
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    match table {
        Some(table) => ancestry::nearest_in(table, parent, &names).is_some(),
        None => env_signal(),
    }
}

/// [`agent_started_in`] on this machine, with `cfg`'s programs added to loom's own.
fn agent_started(cfg: &Config) -> bool {
    let table = loom::sys::process_table(false);
    let names = agent_programs(&cfg.agent.ancestors);
    agent_started_in(&names, table.as_ref(), loom::sys::parent_pid(), || Caller::from_env().has_env_signal())
}

pub(crate) struct Runtime {
    app: App,
    /// None in a worker instance (`Paths::worker`), as are the link and the keeper.
    poller: Option<ChangePoller>,
    /// The background link; its refusal of a secret is what `shared.list` answers while it stands.
    live_link: Option<desktop::LiveLink>,
    /// The config file this instance runs on, which the repo picker writes; with none (loom's built-in defaults) the
    /// picker makes the user's file, and the instance runs on it from then on.
    config_file: Option<PathBuf>,
    /// A Connect GitHub sign-in waiting for its code; the device code never leaves this process.
    sign_in: Option<(Endpoints, DeviceCode)>,
    /// This app's bid to keep the search index; closing the runtime stops it.
    #[allow(dead_code)]
    keeper: Option<std::sync::Arc<loom::search::fresh::Keeper>>,
    /// The town the page reads, kept between its reads.
    place: crate::town::Place,
}

impl Runtime {
    pub(crate) fn open(paths: Paths) -> Result<Self> {
        Self::open_with(paths, &agent_started)
    }

    /// Opens with `in_agent_tree` saying whether an agent's process started this one. Only that makes the caller an
    /// agent: an agent's variables outlive its shell (an app opened from one keeps them) and prove nothing alone, but a
    /// process an agent started is the agent's, whatever it says.
    pub(crate) fn open_with(paths: Paths, in_agent_tree: &dyn Fn(&Config) -> bool) -> Result<Self> {
        let cfg = paths.config()?;
        let config_file = paths.picker_file();
        let mut caller = match paths.caller {
            Identity::Owner => Caller::default(),
            Identity::Session { id } if !id.trim().is_empty() => Caller { session_id: Some(id), ..Default::default() },
            Identity::Session { .. } => return Err(Error::usage("a desktop session needs an id")),
        };
        if in_agent_tree(&cfg) {
            let host = Caller::from_env();
            caller.in_agent = true;
            caller.agent_session = host.session_id.or(host.agent_session);
        }
        let app = App::open_embedded(cfg, &paths.database, caller, Box::new(SystemClock))?;
        // A launch pinned to its own files (`--db`, a scratch run) never reaches the user's GitHub sign-in: the
        // keychain entry is the host's, shared by every database.
        if paths.pinned {
            github::isolate_thread(&app.cfg.gh);
        }
        // A worker opens the database only; the window's instance follows changes and keeps the index.
        if paths.worker {
            return Ok(Self {
                app,
                poller: None,
                live_link: None,
                config_file,
                sign_in: None,
                keeper: None,
                place: Default::default(),
            });
        }
        // The app keeps the search index fresh and embedded while it runs, unless `loom serve` already does; a
        // launch pinned to its own files indexes loom's rows only, never the owner's transcripts and docs.
        let embedder = loom::search::fresh::embedder(&paths.database);
        let keeper =
            Some(loom::search::fresh::start_keeper(paths.database.clone(), app.cfg.clone(), !paths.pinned, embedder)?);
        let poller = Some(ChangePoller::new(&app, &paths.database)?);
        let live_link = if app.caller.has_env_signal() {
            None
        } else {
            Some(desktop::spawn(paths.database, app.cfg.clone(), config_file.clone())?)
        };
        Ok(Self { app, poller, live_link, config_file, sign_in: None, keeper, place: Default::default() })
    }

    /// One call from the apps. Whatever names an item in its arguments is read as one where it is looked up; the
    /// answer names each moved item by its label now, so the apps show ids as given (`item_key::Labels`).
    pub(crate) fn dispatch(&mut self, name: &str, raw: &str) -> Result<Value> {
        let operation = Operation::parse(name).ok_or_else(|| Error::usage("unknown desktop operation"))?;
        let args = decode::<Value>(raw)?;
        let labels = self.app.db.read(|r| Labels::load(r))?;
        let ran = self.run(operation, args);
        // Each Touch ID the call asked for is recorded (`owner.proof`), whatever the call did.
        let proofs = loom::owner::take_proofs();
        if !proofs.is_empty() {
            let recorded =
                self.app.write(Source::Ui, |tx, ctx| loom::domain::ops::owner_proof::record(tx, ctx, &proofs));
            if let Err(e) = recorded {
                loom::errln!("loom: the owner proofs this call took were not recorded: {}", e.message);
            }
        }
        let mut answer = ran.map_err(|mut e| {
            e.message = labels.text(&e.message).into_owned();
            e
        })?;
        labels.json(&mut answer);
        Ok(answer)
    }

    fn run(&mut self, operation: Operation, args: Value) -> Result<Value> {
        if crate::town::handles(operation) {
            return self.place.dispatch(&mut self.app, operation, args);
        }
        if crate::pages::handles(operation) {
            return crate::pages::dispatch(&mut self.app, operation, args)
                .unwrap_or_else(|| Err(Error::internal("a page operation was not dispatched")));
        }
        match operation {
            Operation::Today => {
                let link_refused = self.live_link.as_ref().and_then(desktop::LiveLink::denied).is_some();
                crate::views::today(&mut self.app, arguments(args)?, link_refused)
            }
            Operation::WorkSince => crate::views::work_since(&mut self.app, arguments(args)?),
            Operation::AgentList => {
                let args: AgentListArgs = arguments(args)?;
                let filter = if args.done { AgentFilter::Done } else { AgentFilter::Open };
                crate::views::agent_board(&mut self.app, filter)
            }
            Operation::AgentLink => crate::views::link(&mut self.app, arguments(args)?),
            Operation::TeamList => {
                empty(args)?;
                value(self.hub()?.teammates()?)
            }
            Operation::AgentGet => {
                let args: ItemArgs = arguments(args)?;
                self.app.read(|r, ctx| {
                    let detail = work::show(r, &args.id)?;
                    let shared_id = today_board::linked_id(r, &detail.work.id)?;
                    // Every change the item ever had, not only the newest events `work show` keeps.
                    let events = r.events(&EventQuery { work_id: Some(detail.work.id.clone()), ..Default::default() })?;
                    let history = timeline::history(&events);
                    let entries = timeline::of_work(r, ctx, &detail.work.id, &events, &history)?;
                    let moved_by = detail.work.stage_cause.as_ref().and_then(|cause| timeline::moved_by(&cause.kind, detail.prs.first().map(|pr| pr.number)));
                    let handoff = loom::domain::ops::handoff::get(r, &detail.work.id)?;
                    let short = loom::domain::ops::epic_rows::short_name(&detail.work.title);
                    let mirror_to = loom::domain::ops::comment::mirror_target(r, &detail.work)?;
                    Ok(json!({
                        "detail": detail, "short": short, "shared_id": shared_id, "history": history, "timeline": entries,
                        "moved_by": moved_by, "handoff": handoff, "mirror_to": mirror_to,
                    }))
                })
            }
            Operation::AgentOrder => {
                let args: AgentOrder = arguments(args)?;
                value(self.app.write(Source::Ui, |tx, ctx| {
                    today_board::order(tx, ctx, &args.id, args.before.as_deref(), args.horizon)
                })?)
            }
            Operation::AgentEdit => {
                let args: AgentEdit = arguments(args)?;
                if args.title.trim().is_empty() {
                    return Err(Error::usage("give the item a title"));
                }
                let edit = WorkEdit { title: Some(args.title.trim().to_owned()), ..Default::default() };
                value(self.app.write(Source::Ui, |tx, ctx| work::edit(tx, ctx, &args.id, &edit))?)
            }
            Operation::SharedLinks => {
                let args: SharedLinksArgs = arguments(args)?;
                value(self.app.read(|r, _| today_board::links(r, args.id))?)
            }
            Operation::SpacesList => {
                empty(args)?;
                self.reload_found_clones()?;
                value(spaces(&self.app.cfg))
            }
            Operation::DecisionAnswer => value(answer(&mut self.app, arguments(args)?)?),
            Operation::SettingsSet => value(set_setting(&mut self.app, arguments(args)?)?),
            Operation::SharedList => {
                empty(args)?;
                if let Some(denied) = self.live_link.as_ref().and_then(desktop::LiveLink::denied) {
                    return Err(denied);
                }
                self.app.read(crate::views::shared_list)
            }
            Operation::SharedCreate
            | Operation::SharedOrder
            | Operation::SharedJira
            | Operation::SharedEdit
            | Operation::SharedComment
            | Operation::SharedArchive => {
                self.app.read(|_, ctx| require_owner(ctx))?;
                let hub = self.hub()?;
                let item = match operation {
                    Operation::SharedCreate => hub.create_shared(arguments(args)?)?,
                    Operation::SharedOrder => hub.order_shared(arguments(args)?)?,
                    Operation::SharedEdit => hub.edit_shared(arguments::<SharedEdit>(args)?)?,
                    Operation::SharedComment => {
                        let args: SharedCommentArgs = arguments(args)?;
                        hub.comment_shared(args.id, &args.text)?
                    }
                    Operation::SharedArchive => hub.archive_shared(arguments::<SharedArchive>(args)?)?,
                    _ => hub.jira_shared(arguments(args)?)?,
                };
                self.keep(&hub, &item)?;
                // The changed item in the shape `shared.list` gives it, so the page puts it in place as it is.
                let marked = self.app.read(|r, ctx| crate::views::mark_shared(r, ctx, json!([item])))?;
                Ok(marked.as_array().and_then(|cards| cards.first()).cloned().unwrap_or(Value::Null))
            }
            Operation::ChangesPoll => {
                let denied = self.live_link.as_ref().and_then(desktop::LiveLink::denied);
                let poller =
                    self.poller.as_mut().ok_or_else(|| Error::usage("a worker instance follows no changes"))?;
                value(poller.poll(arguments(args)?, denied)?)
            }
            Operation::GithubStatus => {
                empty(args)?;
                value(github::status(&self.app.cfg.gh))
            }
            Operation::GithubConnectStart => {
                empty(args)?;
                self.app.read(|_, ctx| require_owner(ctx))?;
                let (ep, code) = github::connect_start(&self.app.cfg.gh)?;
                let shown = GithubSignIn {
                    user_code: code.user_code.clone(),
                    verification_uri: code.verification_uri.clone(),
                    expires_in: code.expires_in,
                    interval: code.interval.max(1),
                };
                self.sign_in = Some((ep, code));
                value(shown)
            }
            Operation::GithubConnectPoll => {
                empty(args)?;
                self.app.read(|_, ctx| require_owner(ctx))?;
                let (ep, code) = self.sign_in.as_mut().ok_or_else(|| Error::usage("start Connect GitHub first"))?;
                let polled = github_api::device_poll(ep, self.app.cfg.gh.client_id.trim(), &code.device_code);
                let poll = match polled {
                    Ok(Poll::Pending) => {
                        GithubPoll { state: "pending".into(), login: None, interval: code.interval.max(1) }
                    }
                    Ok(Poll::SlowDown(n)) => {
                        code.interval = if n > code.interval { n } else { code.interval + 5 };
                        GithubPoll { state: "pending".into(), login: None, interval: code.interval }
                    }
                    Ok(Poll::Token(token)) => {
                        let ep = ep.clone();
                        self.sign_in = None;
                        let login = github::connect_finish(&ep, token)?;
                        GithubPoll { state: "connected".into(), login: Some(login), interval: 0 }
                    }
                    Err(e) => {
                        self.sign_in = None;
                        return Err(Error::refused(e));
                    }
                };
                value(poll)
            }
            Operation::GithubDisconnect => {
                empty(args)?;
                self.app.read(|_, ctx| require_owner(ctx))?;
                self.sign_in = None;
                value(json!({"removed": github::disconnect(&self.app.cfg.gh)?}))
            }
            Operation::GithubRepos => {
                empty(args)?;
                value(github::repos(&self.app.cfg.gh)?)
            }
            Operation::GithubReposPick => {
                let args: RepoPickArgs = arguments(args)?;
                let ask = self.app.read(|r, ctx| {
                    require_owner(ctx)?;
                    ask_native(r)
                })?;
                let file = self.config_file.clone().ok_or_else(|| Error::usage("loom has no config file to write"))?;
                let listed = github::repos(&self.app.cfg.gh)?;
                let entries = github::pick_entries(&self.app.cfg.gh, &listed, &args.repos)?;
                if !entries.is_empty() {
                    // A repo under a new owner is the owner's to add: this app's own system check
                    // with loom's words, on this instance's config and database; never `App::open`.
                    let cfg = self.app.cfg.clone();
                    let confirm = |act: loom::owner::Act, words: &str| {
                        if ask { loom::owner::confirm_action(act, words) } else { Ok(()) }
                    };
                    let writer = loom::cli::core::config::Writer::Desktop { app: &mut self.app, confirm: &confirm };
                    loom::cli::core::config::add_repos_with(&cfg, &file, &entries, writer)?;
                    self.app.cfg = Config::layered(&std::fs::read_to_string(&file)?, &file.display().to_string())?;
                    github::configure_thread(&self.app.cfg.gh, github::keychain_allowed());
                }
                let added: Vec<Value> = entries.iter().map(|(k, r)| json!({"key": k, "repo": r})).collect();
                value(json!({"added": added}))
            }
            Operation::GithubCloneSet => {
                let args: CloneSetArgs = arguments(args)?;
                let ask = self.app.read(|r, ctx| {
                    require_owner(ctx)?;
                    ask_native(r)
                })?;
                let file = self.config_file.clone().ok_or_else(|| Error::usage("loom has no config file to write"))?;
                let cfg = self.app.cfg.clone();
                let confirm = |act: loom::owner::Act, words: &str| {
                    if ask { loom::owner::confirm_action(act, words) } else { Ok(()) }
                };
                let writer = loom::cli::core::config::Writer::Desktop { app: &mut self.app, confirm: &confirm };
                let dir = Path::new(&args.dir);
                let name = loom::cli::core::config::set_clone_dir_with(&cfg, &file, &args.key, dir, writer)?;
                self.app.cfg = Config::layered(&std::fs::read_to_string(&file)?, &file.display().to_string())?;
                github::configure_thread(&self.app.cfg.gh, github::keychain_allowed());
                self.reload_found_clones()?;
                let space = spaces(&self.app.cfg).into_iter().find(|s| s.name == name);
                value(space.ok_or_else(|| Error::internal("the repo's space went away"))?)
            }
            _ => Err(Error::internal("a page operation was not dispatched")),
        }
    }
}

impl Runtime {
    /// The clones loom found since this app opened (a sync in another process may have found one).
    fn reload_found_clones(&mut self) -> Result<()> {
        self.app.cfg.gh.found_clones = self.app.read(|r, _| loom::gh::clones::remembered(r))?;
        Ok(())
    }

    fn hub(&mut self) -> Result<loom::link::HttpTransport> {
        loom::link::linked_hub(&mut self.app)?
            .ok_or_else(|| Error::refused("link this laptop to a hub with loom link join"))
    }

    /// The hub's answer goes into this laptop's copy of the board at once, so the app shows the change before
    /// the live feed brings it.
    fn keep(&mut self, hub: &loom::link::HttpTransport, item: &SharedItem) -> Result<()> {
        self.app.write(Source::Ui, |tx, _| desktop::remember(tx, hub, item))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SharedLinksArgs {
    id: SharedId,
}

/// Each configured repo is a space, by its key.
fn spaces(cfg: &Config) -> Vec<Space> {
    cfg.gh
        .repos
        .iter()
        .map(|(key, entry)| {
            let name = loom::gh::GhConfig::repo_name(entry);
            let clone = cfg.gh.clone_dir(name).ok().filter(|d| d.join(".git").exists());
            let clone_found = clone.is_some() && clone.as_ref() == cfg.gh.found_clones.get(name);
            Space {
                key: key.clone(),
                repo: cfg.gh.repo_full(entry).unwrap_or_else(|_| entry.clone()),
                name: name.to_owned(),
                clone: clone.map(|d| d.to_string_lossy().into_owned()),
                clone_found,
            }
        })
        .collect()
}

pub(crate) fn require_owner(ctx: &Ctx) -> Result<()> {
    if ctx.is_human() && ctx.actor.is_self {
        return Ok(());
    }
    Err(Error::refused("this action needs the desktop owner"))
}

pub(crate) fn ask_native(r: &dyn Reader) -> Result<bool> {
    loom::owner::proof_on(r)
}

pub(crate) fn answer(app: &mut App, args: DecisionAnswerArgs) -> Result<loom::domain::model::Decision> {
    let (decision, gate, ask) = app.read(|r, ctx| {
        require_owner(ctx)?;
        let decision = need_decision(r, &args.id)?;
        if let Some(seen) = &args.seen {
            let card = loom::domain::ops::cockpit::card_for(r, ctx, &args.id)?;
            let now = AskSeen {
                what: decision.what.clone(),
                ask: decision.ask.clone(),
                options: decision.options.clone(),
                does: card.descriptions,
                situation: card.situation,
                why: card.why_given.then_some(card.why),
            };
            if *seen != now {
                return Err(Error::refused("this question changed since you read it: look at it again"));
            }
        }
        let gate = if decision.gate_for.is_none() {
            None
        } else if decide::gate_approves(decision.kind, &decision.options, &args.answer) {
            Some(proven::gate_prompt(r, &decision)?)
        } else {
            Some((proven::gate_words(r, &decision, "reject")?, None))
        };
        Ok((decision, gate, ask_native(r)?))
    })?;
    let proof = gate
        .as_ref()
        .map(|(text, head)| {
            // Approving a release or prod gate is critical; turning a gate down is ordinary (`owner::Act`).
            let act = match decide::gate_approves(decision.kind, &decision.options, &args.answer) {
                true => loom::owner::Act::of_gate(decision.gate_for),
                false => loom::owner::Act::Ordinary,
            };
            proven::Proven::by(text.clone(), head.clone(), &|text| {
                if ask { loom::owner::confirm_action(act, text) } else { Ok(()) }
            })
        })
        .transpose()?;
    app.write(Source::Ui, |tx, ctx| {
        require_owner(ctx)?;
        if need_decision(tx, &args.id)? != decision {
            return Err(Error::refused("this decision changed. Review the current request before answering"));
        }
        if let Some(proof) = &proof
            && decide::gate_approves(decision.kind, &decision.options, &args.answer)
        {
            return proven::answer(tx, ctx, &args.id, &args.answer, proof);
        }
        if let Some((shown, _)) = &gate
            && proven::gate_words(tx, &decision, "reject")? != *shown
        {
            return Err(Error::refused("this gate changed while confirming the answer"));
        }
        decide::answer_with(tx, ctx, &args.id, &args.answer, &decide::How::default())
    })?
}

pub(crate) fn set_setting(app: &mut App, args: SettingArgs) -> Result<settings::Setting> {
    let act = loom::owner::Act::of_key(&args.key);
    set_setting_for(app, args, act, None)
}

/// A setting changed under `act`'s system check, its dialog led by `lead` when given (an Apply ask's own words).
pub(crate) fn set_setting_for(
    app: &mut App,
    args: SettingArgs,
    act: loom::owner::Act,
    lead: Option<&str>,
) -> Result<settings::Setting> {
    let edit = settings::Edit::To(args.value.as_deref());
    let repo_ids =
        |app: &mut App| app.read(|r, ctx| settings::grant_ids(r, ctx.cfg, &args.key, edit))?.complete(loom::gh::repo_id);
    let native = app.read(|r, ctx| {
        require_owner(ctx)?;
        ask_native(r)
    })?;
    let ids = repo_ids(app)?;
    // A change that changes nothing asks nobody and writes nothing.
    let Some(confirmation) = app.read(|r, ctx| settings::confirmation(r, ctx.cfg, &args.key, edit, &ids))? else {
        return app.read(|r, ctx| settings::unchanged(r, ctx.cfg, &args.key, edit));
    };
    if native {
        let words = match lead {
            Some(lead) => format!("{lead}: {}", confirmation.words),
            None => confirmation.words.clone(),
        };
        loom::owner::confirm_action(act, &words)?;
    }
    let ids_after = repo_ids(app)?;
    // A critical key, who merges included, takes the owner's system check; any other takes his click.
    app.write(Source::Ui, |tx, ctx| {
        require_owner(ctx)?;
        match native {
            true => {
                let confirmed =
                    settings::Confirmed { confirmation: &confirmation, proven: None, ids_after: &ids_after };
                settings::set_confirmed(tx, ctx, &args.key, edit, None, &confirmed)
            }
            false => settings::change(tx, ctx, &args.key, edit, None),
        }
    })
}

struct ChangePoller {
    db: Db,
    version: Option<i64>,
    drained: Option<i64>,
    /// The link's refusal of a secret as the last poll saw it: it lives outside the database, so its appearing or
    /// clearing is a change of its own, and the board reloads `shared.list` to show it.
    denied: Option<String>,
}

impl ChangePoller {
    fn new(app: &App, path: &Path) -> Result<Self> {
        Ok(Self { db: app.embedded_reader(path)?, version: None, drained: None, denied: None })
    }

    fn poll(&mut self, args: ChangesArgs, denied: Option<Error>) -> Result<ChangesPage> {
        if args.after_seq < -1 || !(1..=1000).contains(&args.limit) {
            return Err(Error::usage("poll needs a cursor of -1 or greater and a limit from 1 to 1000"));
        }
        let version = self.db.data_version()?;
        let denied = denied.map(|e| e.message);
        let changed = self.version != Some(version) || self.denied != denied;
        self.denied = denied;
        if args.after_seq == -1 {
            let next_seq = self.db.read(|r| r.last_seq())?;
            self.version = Some(version);
            self.drained = Some(next_seq);
            return Ok(ChangesPage { next_seq, changed, has_more: false, has_facts: false });
        }
        if !changed && self.drained == Some(args.after_seq) {
            return Ok(ChangesPage { next_seq: args.after_seq, changed: false, has_more: false, has_facts: false });
        }
        let page = self.db.read(|r| {
            let mut events = r.event_kinds(args.after_seq, args.limit + 1)?;
            let has_more = events.len() > args.limit;
            events.truncate(args.limit);
            let next_seq = if has_more {
                events.last().map_or(args.after_seq, |(seq, _)| *seq)
            } else {
                r.last_seq()?.max(args.after_seq)
            };
            let has_facts = events.iter().any(|(_, kind)| refreshes_pages(kind));
            Ok(ChangesPage { next_seq, changed, has_more, has_facts })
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

pub(crate) fn empty(args: Value) -> Result<()> {
    if args.as_object().is_some_and(|fields| fields.is_empty()) {
        return Ok(());
    }
    Err(Error::usage("this operation takes an empty JSON object"))
}

pub(crate) fn value(result: impl Serialize) -> Result<Value> {
    Ok(serde_json::to_value(result)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use loom::domain::event::ty;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("loom-ffi-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[cfg(not(target_os = "linux"))]
    static DIALOGS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    /// The words the last system check showed.
    #[cfg(not(target_os = "linux"))]
    static SHOWN: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

    /// The database a dialog changes while it is up.
    #[cfg(not(target_os = "linux"))]
    static MEDDLE_DB: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

    /// A system check during which another window changes the logins full throttle covers, then says yes.
    #[cfg(not(target_os = "linux"))]
    fn meddle(_: &str) -> bool {
        let path = MEDDLE_DB.lock().unwrap().clone().unwrap();
        let cfg = Config::layered("", "test").unwrap();
        let mut other = App::open_embedded(cfg, &path, Caller::default(), Box::new(SystemClock)).unwrap();
        other.write(Source::Ui, |tx, ctx| settings::set(tx, ctx, "self.github_logins", Some("other"), None)).unwrap();
        true
    }

    #[cfg(not(target_os = "linux"))]
    fn counted(words: &str) -> bool {
        DIALOGS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        *SHOWN.lock().unwrap() = words.to_string();
        true
    }

    /// The app shows a system check only for critical acts.
    // Not on plain Linux: polkit can't show an act's words, so loom refuses critical acts there instead of asking.
    #[cfg(not(target_os = "linux"))]
    #[test]
    fn only_critical_desktop_acts_ask_for_touch_id() {
        use loom::domain::model::{DecisionKind, GateFor};
        use std::sync::atomic::Ordering;
        let dir = scratch("critical-only");
        let mut app = App::open_embedded(
            Config::layered("", "test").unwrap(),
            &dir.join("loom.db"),
            Caller::default(),
            Box::new(SystemClock),
        )
        .unwrap();
        app.write(Source::Sync, |tx, _| tx.set_meta(loom::owner::META_KEY, "on")).unwrap();
        let _one = crate::steer::tests::PROOF_CHECK.lock().unwrap_or_else(|e| e.into_inner());
        loom::owner::testing::fake(counted);
        let gate = |app: &mut App, gate: GateFor| {
            app.write(Source::Ui, |tx, ctx| {
                let ask = loom::domain::input::DecisionAsk {
                    kind: DecisionKind::Approval,
                    what: format!("The {gate} gate"),
                    ask: "Let it through?".into(),
                    unblocks: "the release".into(),
                    options: vec!["Approve".into(), "Reject".into()],
                    gate_for: Some(gate),
                    work_id: None,
                };
                Ok(decide::ask(tx, ctx, &ask)?.id)
            })
            .unwrap()
        };
        let dialogs = || DIALOGS.load(Ordering::SeqCst);
        let release = gate(&mut app, GateFor::Release);
        answer(&mut app, DecisionAnswerArgs { id: release.clone(), answer: "Reject".into(), seen: None }).unwrap();
        assert_eq!(dialogs(), 0, "turning a gate down");
        set_setting(&mut app, SettingArgs { key: "room.page".into(), value: Some("40".into()) }).unwrap();
        assert_eq!(dialogs(), 0, "a setting");
        let rule = app
            .write(Source::Ui, |tx, ctx| {
                let n = loom::domain::ops::rule::NewRule {
                    text: "Name ids with what they are".into(),
                    source: "test".into(),
                    scope: "all".into(),
                    when_words: vec![],
                    answer: None,
                    proposed: true,
                };
                Ok(loom::domain::ops::rule::add(tx, ctx, &n)?.id)
            })
            .unwrap();
        crate::pages::dispatch(&mut app, Operation::RuleConfirm, json!({"id": rule})).unwrap().unwrap();
        assert_eq!(dialogs(), 0, "a rule");
        let done = gate(&mut app, GateFor::Done);
        answer(&mut app, DecisionAnswerArgs { id: done.clone(), answer: "Approve".into(), seen: None }).unwrap();
        assert_eq!(dialogs(), 0, "approving a done gate");
        let other = gate(&mut app, GateFor::Release);
        answer(&mut app, DecisionAnswerArgs { id: other, answer: "Approve".into(), seen: None }).unwrap();
        assert_eq!(dialogs(), 1, "approving a release gate");
        let dropped = gate(&mut app, GateFor::Release);
        crate::pages::dispatch(&mut app, Operation::DecisionDrop, json!({"id": dropped})).unwrap().unwrap();
        assert_eq!(dialogs(), 2, "dropping a release gate lets it through");
        let shown = SHOWN.lock().unwrap().clone();
        assert!(shown.contains(&format!("Let gate {dropped} through without approval: The release gate")), "{shown}");
        set_setting(&mut app, SettingArgs { key: loom::owner::UNLOCK_FOR.into(), value: Some("4h".into()) }).unwrap();
        assert_eq!(dialogs(), 3, "how the owner is proven");
        let _ = set_setting(&mut app, SettingArgs { key: "merge.agent_repos".into(), value: Some(String::new()) });
        assert_eq!(dialogs(), 3, "a value that changes nothing asks nobody");
        let _ = set_setting(&mut app, SettingArgs { key: "merge.agent_repos".into(), value: Some("*".into()) });
        assert_eq!(dialogs(), 4, "who merges");
        let reset = set_setting(&mut app, SettingArgs { key: "room.page".into(), value: None }).unwrap();
        assert_eq!((reset.value.as_str(), reset.from.as_str()), ("50", "default"), "null goes back to the default");
        assert_eq!(dialogs(), 4, "an ordinary reset asks nobody");
        let unlock = set_setting(&mut app, SettingArgs { key: loom::owner::UNLOCK_FOR.into(), value: None }).unwrap();
        assert_eq!((unlock.value.as_str(), dialogs()), ("8h", 5), "a critical reset asks");
        let shown = SHOWN.lock().unwrap().clone();
        assert!(shown.contains("owner.unlock_for back to its default (8h)"), "{shown}");

        // The logins full throttle covers change while its dialog is up: nothing is turned on.
        set_setting(&mut app, SettingArgs { key: "self.github_logins".into(), value: Some("acme".into()) }).unwrap();
        *MEDDLE_DB.lock().unwrap() = Some(dir.join("loom.db"));
        loom::owner::testing::fake(meddle);
        let changed = crate::pages::dispatch(&mut app, Operation::ThrottleOn, json!({"for": "4h"})).unwrap();
        let changed = changed.unwrap_err();
        assert!(changed.message.contains("logins full throttle covers changed"), "{}", changed.message);
        assert!(app.read(|r, ctx| loom::domain::ops::throttle::active(r, ctx.now)).unwrap().is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Each configured repo is a space, named by its key, its bare name and its owner/name slug.
    #[test]
    fn each_configured_repo_is_a_space() {
        let cfg =
            Config::layered("[gh]\nowner = \"acme\"\n[gh.repos]\napp = \"app\"\ntools = \"other/tools\"\n", "test")
                .unwrap();
        let shown: Vec<(String, String, String)> = spaces(&cfg).into_iter().map(|s| (s.key, s.repo, s.name)).collect();
        let row = |k: &str, r: &str, n: &str| (k.to_string(), r.to_string(), n.to_string());
        assert_eq!(shown, [row("app", "acme/app", "app"), row("tools", "other/tools", "tools")]);
    }

    /// A launch pinned to its own database never reaches the user's GitHub sign-in, loom's stored token or the gh
    /// CLI's, whatever that database's owner-proof setting says.
    #[test]
    fn a_pinned_launch_keeps_the_keychain_closed() {
        let dir = scratch("pinned-keychain");
        let database = dir.join("loom.db");
        let mut app = App::open_embedded(
            Config::layered("", "test").unwrap(),
            &database,
            Caller::default(),
            Box::new(SystemClock),
        )
        .unwrap();
        app.write(Source::Sync, |tx, _| tx.set_meta(loom::owner::META_KEY, "on")).unwrap();
        drop(app);
        let paths = Paths::launch(None, Some(database.display().to_string())).unwrap();
        let runtime = Runtime::open(paths).unwrap();
        assert!(!github::keychain_allowed(), "a scratch launch never touches the user's GitHub token");
        let gh = loom::gh::GhConfig::default();
        assert!(github::repos(&gh).unwrap_err().message.contains("scratch files"), "nor the gh CLI's sign-in");
        assert_eq!(github::status(&gh).via, "none");
        github::configure_thread(&gh, true);
        assert!(github::repos(&gh).is_err() && !github::keychain_allowed(), "a later setup never undoes the isolation");
        drop(runtime);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A worker instance opens the database only: no hub link, change poller or search keeper beside the window's.
    #[test]
    fn a_worker_instance_runs_no_link_poller_or_keeper() {
        let dir = scratch("worker");
        let database = dir.join("loom.db");
        let mut paths = Paths::launch(None, Some(database.display().to_string())).unwrap();
        paths.worker = true;
        let mut runtime = Runtime::open(paths).unwrap();
        assert!(runtime.live_link.is_none() && runtime.poller.is_none() && runtime.keeper.is_none());
        assert!(runtime.dispatch("health.get", "{}").is_ok(), "it answers page calls");
        assert!(runtime.dispatch("changes.poll", r#"{"after_seq": -1, "limit": 1}"#).is_err());
        drop(runtime);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// An app opened from an agent's shell inherits the agent's variables and still acts as the person: it reads
    /// Today as the owner, takes the owner's acts, and a critical setting still asks for the owner's check. The check
    /// runs in a child test process with those variables set.
    #[test]
    fn an_app_launched_from_an_agent_shell_acts_as_the_person() {
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "runtime::tests::opened_with_agent_variables", "--ignored", "--test-threads=1"])
            .env("CLAUDECODE", "1")
            .env("CLAUDE_CODE_SESSION_ID", "6f1c2d3e-0000-4000-8000-0000000000bb")
            .env("LOOM_SESSION", "6f1c2d3e-0000-4000-8000-0000000000bb")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && stdout.contains("1 passed"),
            "{stdout}{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// A config can add agent programs but never remove loom's own: one naming none still finds a `claude` ancestor.
    /// With the process tree unreadable, an agent's variables decide.
    #[test]
    fn a_config_never_removes_an_agent_program() {
        let names = agent_programs(&[]);
        assert!(names.iter().any(|n| n == "claude") && names.iter().any(|n| n == "codex"), "{names:?}");
        let added = agent_programs(&["my-agent".into(), "claude".into()]);
        assert_eq!(added.iter().filter(|n| *n == "claude").count(), 1, "{added:?}");
        assert!(added.iter().any(|n| n == "my-agent"));
        let cfg: Config = Config::layered("[agent]\nancestors = []\n", "test config").unwrap();
        assert!(cfg.agent.ancestors.is_empty(), "the config names no agent program");
        let under_claude: ancestry::Table =
            std::collections::HashMap::from([(30, (20, "zsh".to_string())), (20, (1, "claude".to_string()))]);
        let under_none: ancestry::Table = std::collections::HashMap::from([(30, (1, "zsh".to_string()))]);
        let names = agent_programs(&cfg.agent.ancestors);
        assert!(agent_started_in(&names, Some(&under_claude), 30, || false));
        assert!(!agent_started_in(&names, Some(&under_none), 30, || true), "the tree decides");
        assert!(agent_started_in(&names, None, 30, || true), "no tree: the variables decide");
        assert!(!agent_started_in(&names, None, 30, || false));
    }

    /// `Runtime::open` itself checks the ancestry: a config naming this test's parent program (`cargo`) makes the
    /// app an agent's, and its levers are refused.
    #[cfg(unix)]
    #[test]
    fn opening_the_app_checks_who_started_it() {
        let table = loom::sys::process_table(false).expect("the process table");
        let (_, comm) = table.get(&loom::sys::parent_pid()).expect("this test's parent");
        let parent = comm.rsplit('/').next().unwrap_or(comm).trim_start_matches('-').to_string();
        let dir = scratch("opened-by");
        let config = dir.join("loom.toml");
        std::fs::write(&config, format!("[agent]\nancestors = [{parent:?}]\n")).unwrap();
        let text = |path: &Path| Some(path.display().to_string());
        let mut runtime = Runtime::open(Paths::launch(text(&config), text(&dir.join("loom.db"))).unwrap()).unwrap();
        assert!(runtime.app.caller.in_agent, "started by {parent}, which the config names");
        let refused = runtime.dispatch("work.new", r#"{"title": "An agent's item", "type": "chore"}"#).unwrap_err();
        assert_eq!(refused.code, loom::error::ErrorCode::Refused, "{}", refused.message);
        drop(runtime);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    #[ignore = "run by an_app_launched_from_an_agent_shell_acts_as_the_person, with an agent's variables set"]
    fn opened_with_agent_variables() {
        assert!(Caller::from_env().has_env_signal(), "the parent test sets an agent's variables");
        let dir = scratch("agent-shell");
        let paths = Paths::launch(None, Some(dir.join("loom.db").display().to_string())).unwrap();
        let mut runtime = Runtime::open_with(paths, &|_| false).unwrap();
        let today = runtime.dispatch("today.get", "{}").unwrap();
        assert_eq!((&today["owner"], &today["hidden"]), (&json!(true), &Value::Null), "Today reads as the owner");
        let made = runtime.dispatch("work.new", r#"{"title": "Owner's item", "type": "chore"}"#).unwrap();
        assert_eq!(made["title"], "Owner's item", "an owner's act passes");
        #[cfg(not(target_os = "linux"))]
        {
            static ASKED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            fn decline(_: &str) -> bool {
                ASKED.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                false
            }
            runtime.app.write(Source::Sync, |tx, _| tx.set_meta(loom::owner::META_KEY, "on")).unwrap();
            loom::owner::testing::fake(decline);
            let args = json!({"key": loom::owner::UNLOCK_FOR, "value": "7m"}).to_string();
            let refused = runtime.dispatch("settings.set", &args);
            assert!(refused.is_err(), "the declined check changes nothing");
            assert_eq!(ASKED.load(std::sync::atomic::Ordering::SeqCst), 1, "a critical setting asks the owner's check");
        }
        drop(runtime);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The app opened by an agent's own process is the agent's: every lever is refused, and changes nothing. (Each
    /// lever writing no event at all is `steer::tests::only_the_owner_pulls_a_lever`; here the app's own background
    /// work also runs, so what the levers act on is compared instead.)
    #[test]
    fn an_app_an_agent_started_pulls_no_lever() {
        use crate::steer::tests::{SID, lever_calls, seed};
        let dir = scratch("agent-tree");
        let launch = || Paths::launch(None, Some(dir.join("loom.db").display().to_string())).unwrap();
        let mut owner = Runtime::open_with(launch(), &|_| false).unwrap();
        let (work, run) = seed(&mut owner.app);
        drop(owner);
        let mut runtime = Runtime::open_with(launch(), &|_| true).unwrap();
        let levers_act_on = |rt: &mut Runtime| {
            rt.app
                .read(|r, ctx| {
                    let works = r.works(&loom::store::WorkQuery::default())?.len();
                    let inbox = loom::domain::ops::msg::list(r, ctx.now, SID, true)?.len();
                    let snoozed = r.meta(&format!("today.snooze.{work}"))?;
                    let item = loom::domain::ops::need_work(r, &work)?;
                    let state = (item.state, item.horizon, item.block_note, item.stage);
                    let session = r.session(SID)?.map(|s| (s.rest_since, s.ended_at));
                    let run = loom::domain::ops::need_run(r, &run)?.exec_state;
                    Ok(format!("{works} {inbox} {snoozed:?} {state:?} {session:?} {run:?}"))
                })
                .unwrap()
        };
        let before = levers_act_on(&mut runtime);
        for (op, args) in lever_calls(&work, &run) {
            let refused = runtime.dispatch(op, &args.to_string()).unwrap_err();
            assert_eq!(refused.code, loom::error::ErrorCode::Refused, "{op}: {}", refused.message);
        }
        assert_eq!(levers_act_on(&mut runtime), before, "nothing changed");
        drop(runtime);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The link's refusal of a secret lives outside the database, so its appearing or clearing is itself a change:
    /// the board reloads `shared.list` and shows it even while the database stays idle.
    #[test]
    fn a_refused_secret_appearing_or_clearing_is_a_change() {
        let dir = scratch("refusal-poll");
        let database = dir.join("loom.db");
        let app = App::open_embedded(
            Config::layered("", "test").unwrap(),
            &database,
            Caller::default(),
            Box::new(SystemClock),
        )
        .unwrap();
        let mut poller = ChangePoller::new(&app, &database).unwrap();
        let args = |after_seq| ChangesArgs { after_seq, limit: 10 };
        let start = poller.poll(args(-1), None).unwrap().next_seq;
        assert!(!poller.poll(args(start), None).unwrap().changed, "an idle database");
        let refused = || Some(loom::system_store::denied());
        assert!(poller.poll(args(start), refused()).unwrap().changed, "the refusal appeared");
        assert!(!poller.poll(args(start), refused()).unwrap().changed, "shown once");
        assert!(poller.poll(args(start), None).unwrap().changed, "the refusal cleared");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A poll pages the new events by its limit and says whether any of them changes what a page shows: a document
    /// opened alone changes none, an item's edit does.
    #[test]
    fn a_poll_says_whether_its_events_change_a_page() {
        let dir = scratch("facts-poll");
        let database = dir.join("loom.db");
        let cfg = Config::layered("", "test").unwrap();
        let mut app = App::open_embedded(cfg, &database, Caller::default(), Box::new(SystemClock)).unwrap();
        let mut poller = ChangePoller::new(&app, &database).unwrap();
        let start = poller.poll(ChangesArgs { after_seq: -1, limit: 10 }, None).unwrap().next_seq;
        let mut emit = |kind: &'static str| {
            app.write(Source::Sync, |tx, ctx| loom::domain::ops::emit(tx, ctx, ctx.event(kind))).unwrap().unwrap().seq
        };
        let opened = emit(ty::DOC_OPENED);
        let edit = emit(ty::WORK_EDITED);

        let page =
            |poller: &mut ChangePoller, after_seq, limit| poller.poll(ChangesArgs { after_seq, limit }, None).unwrap();
        let first = page(&mut poller, start, 1);
        assert_eq!((first.next_seq, first.has_more, first.has_facts), (opened, true, false), "a document opened alone");
        let rest = page(&mut poller, first.next_seq, 1);
        assert_eq!((rest.next_seq, rest.has_more, rest.has_facts), (edit, false, true), "an edit");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// After `loom work rekey` the apps see each moved item by its label: in lists, in its detail (its first id only
    /// as "also known as") and in what changed; any label names it, and only item fields read labels.
    #[test]
    fn the_apps_see_labels_and_send_them_back() {
        use loom::domain::input::WorkCreate;
        use loom::domain::model::WorkType;
        use loom::domain::ops::rekey::{Rekey, rekey};
        let dir = scratch("labels");
        let database = dir.join("loom.db");
        let config = dir.join("loom.toml");
        let toml = "[work]\nprefix = \"ITEM\"\n\n[work.projects.ops]\nkey = \"OPS\"\nrepos = [\"infra\"]\n";
        std::fs::write(&config, toml).unwrap();
        let cfg = Config::layered(toml, "test").unwrap();
        let mut app = App::open_embedded(cfg, &database, Caller::default(), Box::new(SystemClock)).unwrap();
        let ids: Vec<String> = ["Alpha", "Beta"]
            .into_iter()
            .map(|title| {
                let input = WorkCreate {
                    title: title.into(),
                    kind: Some(WorkType::Feature),
                    repo: Some("app".into()),
                    ..Default::default()
                };
                app.write(Source::Cli, |tx, ctx| work::create(tx, ctx, &input)).unwrap().work.id
            })
            .collect();
        assert_eq!(ids, ["ITEM-1", "ITEM-2"]);
        let post = loom::domain::ops::msg::Post {
            kind: loom::domain::ops::msg::Kind::Fyi,
            to: Some("all".into()),
            text: "where the first one stands".into(),
            work: Some(ids[0].clone()),
            ..Default::default()
        };
        app.write(Source::Cli, |tx, ctx| loom::domain::ops::msg::post(tx, ctx, &post)).unwrap();
        let moved = vec![ids[0].clone()];
        app.write(Source::Cli, |tx, ctx| rekey(tx, ctx, Rekey::Items(&moved), "OPS", false)).unwrap();
        drop(app);

        let paths = Paths::launch(Some(config.display().to_string()), Some(database.display().to_string())).unwrap();
        let mut runtime = Runtime::open(paths).unwrap();
        let mut call = |name: &str, args: Value| runtime.dispatch(name, &args.to_string()).unwrap();
        fn drop_aka(v: &mut Value) {
            match v {
                Value::Object(m) => {
                    m.remove("also_known_as");
                    m.values_mut().for_each(drop_aka);
                }
                Value::Array(a) => a.iter_mut().for_each(drop_aka),
                _ => {}
            }
        }
        let first_ids = |v: &Value| {
            let mut v = v.clone();
            drop_aka(&mut v);
            v.to_string().contains("ITEM-1")
        };
        for (name, args) in [
            ("agent.list", json!({})),
            ("today.get", json!({})),
            ("board.get", json!({})),
            ("changes.poll", json!({"after_seq": -1, "limit": 100})),
        ] {
            let answer = call(name, args);
            assert!(!first_ids(&answer), "{name}: {answer}");
        }
        for name in ["OPS-1", "ops-1", "ITEM-1"] {
            let detail = call("agent.get", json!({"id": name}));
            assert_eq!(detail["detail"]["work"]["id"], "OPS-1", "{name}");
            assert_eq!(detail["detail"]["also_known_as"], json!(["ITEM-1"]), "{name}");
            assert!(!first_ids(&detail), "{name}: {detail}");
        }
        let posts = |v: &Value| v["posts"].as_array().map_or(0, Vec::len);
        let by_label = call("room.stream", json!({"channel": "OPS-1"}));
        assert_eq!(posts(&by_label), 1, "the item's stream by its label: {by_label}");
        assert!(!first_ids(&by_label), "{by_label}");
        let channels = call("room.channels", json!({}));
        assert!(!first_ids(&channels), "{channels}");
        let edited = call("agent.edit", json!({"id": "OPS-1", "title": "OPS-1"}));
        assert_eq!((&edited["id"], &edited["title"]), (&json!("OPS-1"), &json!("OPS-1")), "a title is text");
        drop(runtime);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Launch arguments name the only files the app opens.
    #[test]
    fn launch_arguments_never_fall_back_to_the_live_database() {
        let dir = scratch("launch");
        let config = dir.join("loom.toml");
        std::fs::write(&config, "").unwrap();
        let database = dir.join("loom.db");
        let text = |path: &Path| Some(path.display().to_string());

        let paths = Paths::launch(text(&config), text(&database)).unwrap();
        assert_eq!((paths.config.as_deref(), paths.database.as_path()), (Some(config.as_path()), database.as_path()));
        let paths = Paths::launch(None, text(&database)).unwrap();
        assert_eq!(paths.picker_file(), None, "the repo picker never writes the user's config either");
        assert_eq!((paths.config, paths.database), (None, database.clone()));

        let refused =
            |config: Option<String>, database: Option<String>| Paths::launch(config, database).unwrap_err().message;
        assert!(refused(text(&config), None).contains("--db"));
        assert!(refused(text(&dir.join("missing.toml")), text(&database)).contains("--config"));
        assert!(refused(None, Some("relative/loom.db".into())).contains("absolute"));
        let _ = std::fs::remove_dir_all(dir);
    }
}
