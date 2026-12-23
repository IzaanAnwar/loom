use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;

use crate::clock::parse_duration;
use crate::domain::model::DomainMode;
use crate::error::{Error, Result};

pub const BUILT_IN: &str = include_str!("../loom.toml");

/// A complete config with every value set, for tests: a made-up company's repos, owner and team.
#[cfg(test)]
pub(crate) const TEST_CONFIG: &str = include_str!("../fixtures/test-loom.toml");

/// The account's home directory from the password database, not `$HOME`.
pub fn real_home() -> Option<PathBuf> {
    crate::sys::account_home()
}

/// `HOME` and `XDG_CONFIG_HOME` as loom trusts them: inside an agent runtime (its markers, which pre-bash keeps agents
/// from changing) a `HOME` other than the account's real one, or an `XDG_CONFIG_HOME` outside it, is ignored, so a
/// command prefix can't point loom at a config or database the agent wrote.
pub fn trusted_var(k: &str) -> Option<OsString> {
    let v = std::env::var_os(k);
    if k != "HOME" && k != "XDG_CONFIG_HOME" {
        return v;
    }
    let agent = crate::domain::runtime::session_markers().any(|a| std::env::var_os(a).is_some_and(|x| !x.is_empty()));
    // A passwd home that isn't a directory (containers, service users) would split the DB from the terminal's.
    let Some(home) = real_home().filter(|h| agent && h.is_dir()) else { return v };
    match k {
        "HOME" => Some(home.into_os_string()),
        _ => v.filter(|x| Path::new(x).starts_with(&home)),
    }
}

/// `over` laid onto `base`: a table merges key by key, anything else replaces.
pub fn merge(base: &mut toml::Table, over: toml::Table) {
    for (k, v) in over {
        match (base.get_mut(&k), v) {
            (Some(toml::Value::Table(b)), toml::Value::Table(o)) => merge(b, o),
            (_, v) => {
                base.insert(k, v);
            }
        }
    }
}

/// Unknown sections are kept out of the way, so WI-4's gates and repos can be added without breaking older binaries.
#[derive(Clone, Debug, Deserialize)]
pub struct Config {
    pub work: WorkConfig,
    #[serde(rename = "self")]
    pub me: SelfConfig,
    #[serde(default)]
    pub agent: AgentConfig,
    pub runs: RunsConfig,
    pub capacity: CapacityConfig,
    #[serde(default)]
    pub today: TodayConfig,
    #[serde(default)]
    pub domain: BTreeMap<String, DomainConfig>,
    #[serde(default)]
    pub gh: crate::gh::GhConfig,
    #[serde(default)]
    pub jira: crate::jira::JiraConfig,
    #[serde(default)]
    pub kpi: crate::kpi::KpiConfig,
    #[serde(default)]
    pub team: TeamConfig,
    #[serde(default)]
    pub link: LinkConfig,
    #[serde(default)]
    pub sync: SyncConfig,
    #[serde(default)]
    pub deploy: DeployConfig,
    #[serde(default)]
    pub mistakes: MistakesConfig,
    #[serde(default)]
    pub search: SearchConfig,
    #[serde(default)]
    pub skills: SkillsConfig,
    #[serde(default)]
    pub doc: crate::doc::DocConfig,
    #[serde(default)]
    pub council: crate::domain::ops::council::CouncilConfig,
    #[serde(default)]
    pub guard: crate::domain::health::GuardConfig,
    #[serde(default)]
    pub coord: CoordConfig,
    #[serde(default)]
    pub merge: MergeConfig,
    /// The layers a change passes through, earliest first; `layers()` falls back to the built-in ones.
    #[serde(default, rename = "layer")]
    pub layer: Vec<Layer>,
    #[serde(default)]
    pub review: crate::domain::ops::review::ReviewConfig,
    /// Per `[gh.repos]` key, the ordered steps that put the service back on its previous prod tag, with
    /// `{prev}` (that tag) and `{tag}` (the release's). `release record` stores them filled in; nothing runs them.
    #[serde(default)]
    pub rollback: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub qa: QaConfig,
    /// Per `[gh.repos]` key (or `owner/name`), the checks `loom pr prove` runs on a PR's head commit, which must pass
    /// before it merges on local proof where `merge.local_proof_repos` allows that while GitHub refuses its CI.
    #[serde(default)]
    pub local_proof: BTreeMap<String, Vec<crate::domain::ops::local_proof::LocalCheck>>,
    /// Defaults for the runtime settings (`ops::settings`), by key.
    #[serde(default)]
    pub settings: BTreeMap<String, String>,
    /// The `[settings]` keys the user's file sets, whatever their value: one set to the built-in value is still the
    /// user's choice (`ops::settings::is_default`).
    #[serde(skip)]
    pub user_settings: BTreeSet<String>,
    #[serde(default)]
    pub store: StoreConfig,
    #[serde(default)]
    pub plugin: PluginConfig,
    #[serde(skip)]
    pub source: String,
}

/// `legacy`: older `name@marketplace` ids of loom's Claude Code plugin; `loom plugin update` moves a config dir that
/// has one installed to the current plugin, from the same source.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct PluginConfig {
    #[serde(default)]
    pub legacy: Vec<String>,
}

/// Where the database lives: `path` (a leading `~/` is the home directory), unless `LOOM_DB` is set.
#[derive(Clone, Debug, Deserialize)]
pub struct StoreConfig {
    pub path: String,
}

impl Default for StoreConfig {
    fn default() -> StoreConfig {
        StoreConfig { path: "~/.local/share/loom/loom.db".into() }
    }
}

impl StoreConfig {
    /// `LOOM_DB` when set and not empty, else `path` under `home`.
    pub fn resolve(&self, loom_db: Option<OsString>, home: Option<OsString>) -> Result<PathBuf> {
        if let Some(p) = loom_db.filter(|p| !p.is_empty()) {
            return Ok(PathBuf::from(p));
        }
        match self.path.strip_prefix("~/") {
            Some(rest) => {
                let home = home.filter(|h| !h.is_empty()).ok_or_else(|| Error::internal("HOME is not set"))?;
                Ok(PathBuf::from(home).join(rest))
            }
            None if Path::new(&self.path).is_absolute() => Ok(PathBuf::from(&self.path)),
            None => {
                Err(Error::usage(format!("loom.toml [store] path must be absolute or start with ~/: {}", self.path)))
            }
        }
    }

    pub fn db_path(&self) -> Result<PathBuf> {
        self.resolve(std::env::var_os("LOOM_DB"), trusted_var("HOME"))
    }
}

/// A layer that can catch a mistake. A record was caught at the first layer whose selectors all match its facts:
/// who caught it, its signal, whether it was after the merge, and the branch or tag it ran on (globs). A layer with no
/// selectors matches nothing.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Layer {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub detected_by: Vec<crate::domain::model::DetectedBy>,
    #[serde(default)]
    pub signals: Vec<String>,
    pub merged: Option<bool>,
    #[serde(default)]
    pub refs: Vec<String>,
}

/// How items are keyed (`domain::item_key`): a project's items take its key and count on their own (`LOOM-1`,
/// `VCS-1`); an item in a repo no project names takes `prefix`.
#[derive(Clone, Debug, Deserialize)]
pub struct WorkConfig {
    pub prefix: String,
    /// Projects by name, the name `loom work rekey --project` takes.
    #[serde(default)]
    pub projects: BTreeMap<String, ProjectConfig>,
}

/// `[work.projects.<name>]`: the key its items take and the repos (`[gh.repos]` keys or repo names) it holds.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectConfig {
    pub key: String,
    #[serde(default)]
    pub repos: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct SelfConfig {
    pub id: String,
    pub name: Option<String>,
    pub gh_login: Option<String>,
    /// Other GitHub logins of the same person: their PRs and commits are theirs too.
    #[serde(default)]
    pub aliases: Vec<String>,
}

impl SelfConfig {
    /// `gh_login`, then the aliases.
    pub fn logins(&self) -> Vec<String> {
        self.gh_login.iter().chain(&self.aliases).cloned().collect()
    }
}

/// The people besides `[self]` whose PRs and issues loom follows and shows as their own lane.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct TeamConfig {
    #[serde(default)]
    pub members: Vec<SelfConfig>,
    /// LOOM-561, the team room's inbound rules: per sender (a member's id, or `*` for every member) and kind
    /// (fyi, request, reply, ack, handoff, status), `deliver`, `hold` or `drop` (`domain::team::rules`).
    #[serde(default)]
    pub inbound: BTreeMap<String, BTreeMap<String, String>>,
    /// LOOM-561, what may leave this laptop: items, presence, usage and messages, each on unless turned off.
    #[serde(default)]
    pub share: ShareConfig,
}

/// `[team.share]`: the four things a laptop may share. Anything else named here is refused when read
/// (`domain::team::rules::Share`): decisions, approvals, desk chats, commands, files, transcripts and secrets never
/// leave.
#[derive(Clone, Debug, Deserialize)]
pub struct ShareConfig {
    #[serde(default = "on")]
    pub items: bool,
    #[serde(default = "on")]
    pub presence: bool,
    #[serde(default = "on")]
    pub usage: bool,
    #[serde(default = "on")]
    pub messages: bool,
    #[serde(flatten)]
    pub other: BTreeMap<String, toml::Value>,
}

impl Default for ShareConfig {
    fn default() -> ShareConfig {
        ShareConfig { items: true, presence: true, usage: true, messages: true, other: BTreeMap::new() }
    }
}

/// How often GitHub is synced on its own; `full_every` re-reads everything, not only what changed. With `hooks`, a
/// session's tool calls start a one-off sync once nothing synced for `interval`, so the sync keeps going without
/// `loom serve`.
#[derive(Clone, Debug, Deserialize)]
pub struct SyncConfig {
    interval: String,
    full_every: String,
    #[serde(default = "on")]
    pub hooks: bool,
}

fn on() -> bool {
    true
}

impl Default for SyncConfig {
    fn default() -> SyncConfig {
        SyncConfig { interval: "2m".into(), full_every: "30m".into(), hooks: true }
    }
}

/// The mistake history: `auto` lets hooks record the significant tool errors on their own (guard blocks, denials,
/// the same tool failing three times in a row). Off, only `loom mistake add` records.
impl Config {
    pub fn layers(&self) -> Vec<Layer> {
        if !self.layer.is_empty() {
            return self.layer.clone();
        }
        Config::parse(BUILT_IN, "built-in loom.toml").map(|c| c.layer).unwrap_or_default()
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct MistakesConfig {
    pub auto: bool,
}

/// What `loom serve` indexes for search besides loom's own rows: transcript directories (Claude Code project
/// dirs: `*.jsonl` main sessions, `*/subagents/*.jsonl` subagents) and Markdown docs, as globs with `~/`;
/// `exclude` keeps paths out (globs over the expanded path).
#[derive(Clone, Debug, Default, Deserialize)]
pub struct SearchConfig {
    #[serde(default)]
    pub transcripts: Vec<String>,
    #[serde(default)]
    pub docs: Vec<String>,
    #[serde(default)]
    pub exclude: Vec<String>,
    /// Where the board's "this was the one" key appends a case (`~/` allowed); unset, the key is off.
    #[serde(default)]
    pub eval_file: Option<String>,
    /// The Claude account folders (a glob such as `~/.claude*`) whose transcripts (`projects/*`) and
    /// memories (`projects/*/memory/*.md`) are searched beside `transcripts` and `docs`, so every account's history
    /// is found whichever one a session ran in. Unset, only the globs above.
    #[serde(default)]
    pub accounts: Option<String>,
}

/// Whose history `loom skills audit` reads: transcripts hold whoever typed into them, so only the folders the owner
/// names here (or passes to the command) are read as his.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct SkillsConfig {
    /// His Claude account folders (`~/` allowed, or a glob such as `~/.claude*`).
    #[serde(default)]
    pub claude: Vec<String>,
    /// His Codex folder (`~/.codex`).
    #[serde(default)]
    pub codex: Option<String>,
    /// His project folders, whose `.claude/skills` and `.agents/skills` are read and whose names the report may use.
    #[serde(default)]
    pub projects: Vec<String>,
}

impl Default for MistakesConfig {
    fn default() -> MistakesConfig {
        MistakesConfig { auto: true }
    }
}

/// Per repo key, the workflow names whose successful run on a PR's merge commit is its QA deploy.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct DeployConfig {
    #[serde(default)]
    pub repos: BTreeMap<String, Vec<String>>,
    /// Per repo key, the tags (globs) whose deploy run deploys QA, for repos that deploy on a tag push.
    #[serde(default)]
    pub qa_tags: BTreeMap<String, Vec<String>>,
    /// Per repo key, path globs with no QA environment: a merge that changes only these needs no QA deploy, and
    /// it leaves an item's QA verification standing. The key `"*"` applies to every repo.
    #[serde(default)]
    pub no_qa: BTreeMap<String, Vec<String>>,
    /// Repo keys whose merge is their deploy (a GitOps repo Argo syncs, a docs site): a merged PR there is
    /// in prod, as an install is for loom.
    #[serde(default)]
    pub on_merge: Vec<String>,
    /// Per tag line, `"<repo key>:<tag glob>"` (`"infra:obs.*"`), the path globs it deploys: a release of
    /// that line claims only items whose merged PRs change one of them.
    #[serde(default)]
    pub tag_paths: BTreeMap<String, Vec<String>>,
}

impl DeployConfig {
    pub fn is_qa_deploy(&self, repo_key: Option<&str>, workflow: &str) -> bool {
        self.workflows(repo_key).iter().any(|n| n.eq_ignore_ascii_case(workflow))
    }

    /// A run of `workflow` on `ran_on` (a branch or tag) deploys QA for a PR into `base`.
    pub fn deploys_qa_for(
        &self,
        repo_key: Option<&str>,
        workflow: &str,
        ran_on: Option<&str>,
        base: Option<&str>,
    ) -> bool {
        let Some(ran_on) = ran_on else { return false };
        let qa_tag = || {
            let tags = repo_key.and_then(|k| self.qa_tags.get(k)).map(Vec::as_slice).unwrap_or_default();
            tags.iter().any(|t| crate::gh::glob::glob_match(t, ran_on))
        };
        self.is_qa_deploy(repo_key, workflow) && (base == Some(ran_on) || qa_tag())
    }

    /// The (workflow, job) pairs `[deploy.repos]` entries name as `workflow/job`, over every repo.
    pub fn jobs(&self) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = self
            .repos
            .values()
            .flatten()
            .filter_map(|e| e.split_once('/'))
            .map(|(w, j)| (w.trim().to_string(), j.trim().to_string()))
            .filter(|(w, j)| !w.is_empty() && !j.is_empty())
            .collect();
        out.sort();
        out.dedup();
        out
    }

    /// A merge in this repo ships it (`on_merge`).
    pub fn merge_ships(&self, repo_key: Option<&str>) -> bool {
        repo_key.is_some_and(|k| self.on_merge.iter().any(|x| x == k))
    }

    pub fn deploys(&self, repo_key: Option<&str>) -> bool {
        !self.workflows(repo_key).is_empty()
    }

    /// A merge in `repo_key` changing `files` (`changed` in all) must reach QA: the repo deploys to QA and the
    /// change isn't wholly under its `no_qa` paths. An unknown or cut-short file list needs QA.
    pub fn needs_qa(&self, repo_key: Option<&str>, files: &[String], changed: Option<u32>) -> bool {
        if !self.deploys(repo_key) {
            return false;
        }
        let own = repo_key.and_then(|k| self.no_qa.get(k)).map(Vec::as_slice).unwrap_or_default();
        let every = self.no_qa.get("*").map(Vec::as_slice).unwrap_or_default();
        let complete = !files.is_empty() && changed.is_none_or(|n| n as usize <= files.len());
        !(complete && files.iter().all(|f| own.iter().chain(every).any(|p| crate::gh::glob::glob_match(p, f))))
    }

    fn workflows(&self, repo_key: Option<&str>) -> &[String] {
        repo_key.and_then(|k| self.repos.get(k)).map(Vec::as_slice).unwrap_or_default()
    }
}

/// `[qa]`: per `[gh.repos]` key, the repo's own dispatchable E2E workflow, which `loom qa e2e <pr>` runs on
/// the PR's branch while the PR holds the QA slot. Only repos that already have one are listed.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct QaConfig {
    #[serde(default)]
    pub e2e: BTreeMap<String, E2eWorkflow>,
}

#[derive(Clone, Debug, Deserialize, serde::Serialize)]
pub struct E2eWorkflow {
    /// The workflow file or name, as `gh workflow run` takes it.
    pub workflow: String,
    /// Its `workflow_dispatch` inputs (`-f key=value`).
    #[serde(default)]
    pub inputs: BTreeMap<String, String>,
}

/// `[link]`: what this laptop's link to the team hub keeps back.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct LinkConfig {
    #[serde(default)]
    pub private: LinkPrivate,
}

/// `[link.private]`: repos (by name or owner/name) and areas whose work never leaves this laptop.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct LinkPrivate {
    #[serde(default)]
    pub repos: Vec<String>,
    #[serde(default)]
    pub areas: Vec<String>,
}

/// `[merge]`: what merges guard.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct MergeConfig {
    /// Per repo (`owner/name` or a `[gh.repos]` key), branches no agent pushes to or moves through the API besides
    /// the default branch and the long-lived names: they change only through `loom pr merge`. In the user's own
    /// config, so a PR can't weaken it.
    #[serde(default)]
    pub protected_branches: BTreeMap<String, Vec<String>>,
}

/// `[coord]`: what sessions share besides items and PRs.
#[derive(Clone, Debug, Deserialize)]
pub struct CoordConfig {
    /// Files two open branches may both change without a warning (globs as in `[domain.*] paths`).
    #[serde(default)]
    pub overlap_ignore: Vec<String>,
    /// The ports `loom reserve port` hands out, `first-last`.
    #[serde(default = "default_ports")]
    pub ports: String,
    /// A registered process whose session has been idle or gone this long gets a stop hint.
    #[serde(default = "default_idle")]
    process_idle: String,
    /// A queued builder start whose session hasn't asked again for this long leaves the queue.
    #[serde(default = "default_queue_ttl")]
    queue_ttl: String,
    /// Prod release tags (globs): cutting or pushing one outside `loom lock run release:<service>` warns.
    #[serde(default)]
    pub prod_tags: Vec<String>,
    /// Environments a service is also released to, each under its own lease `release:<service>-<env>`, so a
    /// preprod tag doesn't wait on a prod one.
    #[serde(default = "default_release_envs")]
    pub release_envs: Vec<String>,
    /// A PR with no activity for this long takes no part in overlaps.
    #[serde(default = "default_overlap_idle")]
    overlap_idle: String,
}

fn default_overlap_idle() -> String {
    "7d".into()
}

fn default_release_envs() -> Vec<String> {
    vec!["preprod".into()]
}

fn default_ports() -> String {
    "7300-7399".into()
}
fn default_idle() -> String {
    "2h".into()
}
fn default_queue_ttl() -> String {
    "2h".into()
}

impl Default for CoordConfig {
    fn default() -> CoordConfig {
        CoordConfig {
            overlap_ignore: Vec::new(),
            ports: default_ports(),
            process_idle: default_idle(),
            queue_ttl: default_queue_ttl(),
            prod_tags: Vec::new(),
            release_envs: default_release_envs(),
            overlap_idle: default_overlap_idle(),
        }
    }
}

impl CoordConfig {
    pub fn port_range(&self) -> Result<(u16, u16)> {
        let bad = || Error::usage(format!("loom.toml [coord] ports must be first-last, not {:?}", self.ports));
        let (a, b) = self.ports.split_once('-').ok_or_else(bad)?;
        let (a, b): (u16, u16) = (a.trim().parse().map_err(|_| bad())?, b.trim().parse().map_err(|_| bad())?);
        if a == 0 || a > b {
            return Err(bad());
        }
        Ok((a, b))
    }

    pub fn process_idle(&self) -> Result<Duration> {
        parse_duration(&self.process_idle)
    }

    pub fn queue_ttl(&self) -> Result<Duration> {
        parse_duration(&self.queue_ttl)
    }

    pub fn overlap_idle(&self) -> Result<Duration> {
        parse_duration(&self.overlap_idle)
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct AgentConfig {
    pub ancestors: Vec<String>,
}

impl Default for AgentConfig {
    fn default() -> AgentConfig {
        AgentConfig { ancestors: crate::domain::runtime::ALL.iter().map(|r| r.process.to_string()).collect() }
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct RunsConfig {
    lost_after: String,
    /// A run with a Bash call in flight this young is alive however long the call takes (a long test run, a
    /// backgrounded command it waits on): it is never marked lost meanwhile.
    #[serde(default = "default_call_alive")]
    call_alive: String,
}

fn default_call_alive() -> String {
    "2h".into()
}

/// Where Today's day starts: `utc_offset_minutes` when set, else this computer's local midnight. Its load warnings
/// use `[capacity]`.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct TodayConfig {
    pub utc_offset_minutes: Option<i16>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct CapacityConfig {
    /// The owner's ceiling on shared builders. None (the default): as many as the machine has room for (CER-919).
    #[serde(default)]
    pub builders: Option<u32>,
    pub review: ReviewLimits,
    pub model: ModelLimits,
    pub retry: RetryLimits,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ReviewLimits {
    pub owner: u32,
    pub team: u32,
    /// Days without activity after which a PR no longer counts as owner review load.
    #[serde(default = "default_stale_days")]
    pub stale_days: u32,
}

fn default_stale_days() -> u32 {
    14
}

#[derive(Clone, Debug, Deserialize)]
pub struct ModelLimits {
    pub weekly_stop_pct: f64,
    stale_after: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct RetryLimits {
    pub max_failures: u32,
    window: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct DomainConfig {
    pub mode: DomainMode,
    /// Changed paths that put a PR in this domain (WI-4 gates).
    #[serde(default)]
    pub paths: Vec<String>,
    /// Command patterns PreToolUse denies unless wrapped in `loom lock run <domain> --` (WI-2).
    #[serde(default)]
    pub commands: Vec<String>,
    /// How many `lock run` leases an exclusive domain admits at once.
    #[serde(default = "one_holder")]
    pub holders: u32,
}

fn one_holder() -> u32 {
    1
}

impl Config {
    pub fn parse(text: &str, source: &str) -> Result<Config> {
        let mut cfg: Config = toml::from_str(text).map_err(|e| Error::usage(format!("bad config {source}: {e}")))?;
        cfg.source = source.to_string();
        cfg.lost_after()?;
        cfg.usage_stale_after()?;
        cfg.retry_window()?;
        cfg.sync_interval()?;
        cfg.sync_full_every()?;
        cfg.jira.interval()?;
        cfg.council.validate()?;
        cfg.gh.validate()?;
        crate::domain::item_key::normalize(&mut cfg);
        crate::domain::item_key::validate(&cfg)?;
        cfg.coord.port_range()?;
        cfg.coord.process_idle()?;
        cfg.coord.queue_ttl()?;
        parse_duration(&cfg.guard.wait)?;
        parse_duration(&cfg.review.external.timeout)?;
        cfg.check_rollback()?;
        for (key, w) in &cfg.qa.e2e {
            let word = |s: &str| {
                !s.is_empty()
                    && !s.starts_with('-')
                    && s.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
            };
            if !word(&w.workflow)
                || !w.inputs.keys().all(|k| word(k))
                || w.inputs.values().any(|v| v.contains(['\n', '\r']))
            {
                return Err(Error::usage(format!(
                    "loom.toml [qa.e2e.{key}]: a workflow and its input names are plain words"
                )));
            }
        }
        Ok(cfg)
    }

    /// `LOOM_CONFIG` if set, else the user's `loom/loom.toml` (see `user_dir`) when it exists, laid over the built-in
    /// defaults: the user's file holds only what it changes. `./loom.toml` is never read: loom runs from
    /// every directory.
    pub fn load() -> Result<Config> {
        let path = Config::locate(&trusted_var, &|p| p.is_file());
        match path {
            Some(path) => {
                let text = std::fs::read_to_string(&path)
                    .map_err(|e| Error::usage(format!("cannot read {}: {e}", path.display())))?;
                Config::layered(&text, &path.display().to_string())
            }
            None => Config::parse(BUILT_IN, "built-in loom.toml"),
        }
    }

    /// The user's `text` over the built-in defaults: tables merge key by key, any other value replaces.
    pub fn layered(text: &str, source: &str) -> Result<Config> {
        let user: toml::Table = toml::from_str(text).map_err(|e| Error::usage(format!("bad config {source}: {e}")))?;
        let user_settings: BTreeSet<String> =
            user.get("settings").and_then(toml::Value::as_table).into_iter().flat_map(|t| t.keys().cloned()).collect();
        let mut base: toml::Table = toml::from_str(BUILT_IN).expect("the built-in config parses");
        merge(&mut base, user);
        let mut cfg = Config::parse(&toml::to_string(&base).map_err(|e| Error::internal(e.to_string()))?, source)?;
        cfg.user_settings = user_settings;
        Ok(cfg)
    }

    /// Where the user's config is or would be written: `LOOM_CONFIG`, else `<user_dir>/loom.toml`.
    pub fn user_file() -> Option<PathBuf> {
        let env = |k: &str| trusted_var(k);
        match env("LOOM_CONFIG").filter(|p| !p.is_empty()) {
            Some(p) => Some(PathBuf::from(p)),
            None => Config::user_dir_from(&env).map(|d| d.join("loom.toml")),
        }
    }

    fn locate(env: &dyn Fn(&str) -> Option<OsString>, exists: &dyn Fn(&Path) -> bool) -> Option<PathBuf> {
        if let Some(p) = env("LOOM_CONFIG").filter(|p| !p.is_empty()) {
            return Some(PathBuf::from(p));
        }
        Config::user_dir_from(env).map(|d| d.join("loom.toml")).filter(|p| exists(p))
    }

    /// `$XDG_CONFIG_HOME/loom`, or `~/.config/loom` when it is unset or not absolute (the XDG rule).
    pub fn user_dir() -> Option<PathBuf> {
        Config::user_dir_from(&trusted_var)
    }

    fn user_dir_from(env: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
        let xdg = env("XDG_CONFIG_HOME").map(PathBuf::from).filter(|p| p.is_absolute());
        let base = xdg.or_else(|| env("HOME").filter(|h| !h.is_empty()).map(|h| PathBuf::from(h).join(".config")))?;
        Some(base.join("loom"))
    }

    fn check_rollback(&self) -> Result<()> {
        for (key, steps) in &self.rollback {
            for step in steps {
                let mut rest = step.as_str();
                while let Some(i) = rest.find('{') {
                    let tail = &rest[i..];
                    let end = tail.find('}').map_or(tail.len(), |e| e + 1);
                    if !matches!(&tail[..end], "{prev}" | "{tag}") {
                        return Err(Error::usage(format!(
                            "loom.toml [rollback] {key}: {} is not a placeholder; use {{prev}} or {{tag}}",
                            &tail[..end]
                        )));
                    }
                    rest = &tail[end..];
                }
            }
        }
        Ok(())
    }

    /// The `[rollback]` steps of `key` with `{prev}` and `{tag}` filled in; None when the key has none.
    pub fn rollback_steps(&self, key: &str, prev: &str, tag: &str) -> Option<Vec<String>> {
        let steps = self.rollback.get(key).filter(|s| !s.is_empty())?;
        Some(steps.iter().map(|s| s.replace("{prev}", prev).replace("{tag}", tag)).collect())
    }

    pub fn lost_after(&self) -> Result<Duration> {
        parse_duration(&self.runs.lost_after)
    }

    pub fn call_alive(&self) -> Result<Duration> {
        parse_duration(&self.runs.call_alive)
    }

    pub fn usage_stale_after(&self) -> Result<Duration> {
        parse_duration(&self.capacity.model.stale_after)
    }

    pub fn retry_window(&self) -> Result<Duration> {
        parse_duration(&self.capacity.retry.window)
    }

    pub fn sync_interval(&self) -> Result<Duration> {
        parse_duration(&self.sync.interval)
    }

    pub fn sync_full_every(&self) -> Result<Duration> {
        parse_duration(&self.sync.full_every)
    }

    /// `[self]` first, then `[team] members`.
    pub fn people(&self) -> Vec<&SelfConfig> {
        std::iter::once(&self.me).chain(self.team.members.iter()).collect()
    }

    pub fn lost_after_label(&self) -> &str {
        &self.runs.lost_after
    }

    pub fn retry_window_label(&self) -> &str {
        &self.capacity.retry.window
    }

    pub fn domain_mode(&self, name: &str) -> DomainMode {
        self.domain.get(name).map(|d| d.mode).unwrap_or(DomainMode::Advisory)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn github_config_accepts_bare_and_qualified_repo_entries() {
        let text = BUILT_IN
            .replace("[gh]\nowner = \"\"", "[gh]\nowner = \"acme\"")
            .replace("\n[gh.repos]\n", "\n[gh.repos]\napp = \"acme-app\"\nloom = \"otherowner/loom\"\n");
        let cfg = Config::parse(&text, "test").unwrap();
        assert_eq!(cfg.gh.owner, "acme");
        assert_eq!(cfg.gh.repos["app"], "acme-app");
        assert_eq!(cfg.gh.repos["loom"], "otherowner/loom");
    }

    #[test]
    fn built_in_config_has_the_owner_approved_limits() {
        let c = Config::parse(BUILT_IN, "test").unwrap();
        assert_eq!(c.capacity.builders, None, "builders follow the machine unless the owner sets a ceiling");
        assert_eq!(c.capacity.review.owner, 6);
        assert_eq!(c.capacity.review.team, 8);
        assert_eq!(c.capacity.model.weekly_stop_pct, 85.0);
        assert_eq!(c.capacity.retry.max_failures, 3);
        assert_eq!(c.retry_window().unwrap(), Duration::from_secs(86_400));
        assert_eq!(c.lost_after().unwrap(), Duration::from_secs(900));
        assert_eq!(c.domain_mode("heavy"), DomainMode::Exclusive);
        assert_eq!(c.domain_mode("qa"), DomainMode::Exclusive);
        assert_eq!(c.guard, crate::domain::health::GuardConfig::default(), "the owner's guard limits");
        assert_eq!(c.coord.port_range().unwrap(), (7300, 7399));
    }

    #[test]
    fn the_built_in_names_no_one() {
        let c = Config::parse(BUILT_IN, "test").unwrap();
        assert_eq!((c.me.id.as_str(), c.me.gh_login.as_deref()), ("owner", None));
        assert!(c.team.members.is_empty() && c.gh.owner.is_empty() && c.gh.repos.is_empty());
        assert!(c.gh.name_prefixes.is_empty() && c.gh.clones.is_none() && c.guard.shared_heavy_lock.is_none());
        assert!(c.deploy.repos.is_empty() && c.rollback.is_empty() && c.qa.e2e.is_empty());
        assert_eq!(c.store.path, "~/.local/share/loom/loom.db");
    }

    #[test]
    fn the_test_config_sets_every_built_in_key() {
        let full: toml::Table = toml::from_str(TEST_CONFIG).unwrap();
        let mut merged: toml::Table = toml::from_str(BUILT_IN).unwrap();
        merge(&mut merged, full.clone());
        assert_eq!(merged, full, "a key the built-in has is missing from fixtures/test-loom.toml");
    }

    #[cfg(unix)] // Unix path fixtures
    #[test]
    fn the_database_is_loom_db_else_the_configured_path_under_home() {
        let s = StoreConfig { path: "~/.local/share/acme/loom.db".into() };
        let os = |v: &str| Some(OsString::from(v));
        assert_eq!(s.resolve(os("/tmp/t.db"), os("/h")).unwrap(), PathBuf::from("/tmp/t.db"));
        assert_eq!(s.resolve(os(""), os("/h")).unwrap(), PathBuf::from("/h/.local/share/acme/loom.db"));
        assert_eq!(s.resolve(None, os("/h")).unwrap(), PathBuf::from("/h/.local/share/acme/loom.db"));
        assert!(s.resolve(None, None).is_err(), "no HOME");
        let abs = StoreConfig { path: "/var/loom/loom.db".into() };
        assert_eq!(abs.resolve(None, None).unwrap(), PathBuf::from("/var/loom/loom.db"));
        assert!(StoreConfig { path: "rel/loom.db".into() }.resolve(None, os("/h")).is_err());
        assert_eq!(
            StoreConfig::default().resolve(None, os("/h")).unwrap(),
            PathBuf::from("/h/.local/share/loom/loom.db")
        );
    }

    #[test]
    fn qa_tags_and_no_qa_paths() {
        let d = Config::parse(TEST_CONFIG, "test").unwrap().deploy;
        let infra = Some("infra");
        let tf = "Terraform Deploy";
        assert!(d.deploys_qa_for(infra, tf, Some("pre.v0.8.35"), Some("main")));
        assert!(!d.deploys_qa_for(infra, tf, Some("rel.v0.8.34"), Some("main")), "a prod tag");
        assert!(!d.deploys_qa_for(infra, "Terraform Validate", Some("main"), Some("main")));
        assert!(d.deploys_qa_for(Some("dns-infra"), tf, Some("dnsdev.v1.2.3"), Some("main")));
        assert!(d.deploys_qa_for(Some("app"), "Build and Deploy", Some("release"), Some("release")));
        assert!(!d.deploys_qa_for(Some("app"), "Build and Deploy", Some("pre.v1"), Some("release")));
        assert!(!d.deploys_qa_for(Some("app"), "Build and Deploy", None, Some("release")));

        let files = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let front_door = files(&["modules/landing_site/main.tf", "tests/landing_site_unit_test.tftest.hcl"]);
        assert!(!d.needs_qa(infra, &front_door, Some(2)), "infra #186/#187");
        assert!(d.needs_qa(infra, &front_door, Some(3)), "a file not listed could be anywhere");
        assert!(d.needs_qa(infra, &files(&["modules/landing_site/main.tf", "modules/frontdoor/main.tf"]), Some(2)));
        assert!(d.needs_qa(infra, &[], None), "files unknown");
        assert!(!d.needs_qa(Some("gitops"), &[], None), "no QA deploy at all");
        let guide = files(&["REVIEW.md", ".github/pull_request_template.md"]);
        assert!(!d.needs_qa(Some("cm"), &guide, Some(2)), "review guides are never deployed");
        assert!(d.needs_qa(Some("cm"), &files(&["REVIEW.md", "src/main/App.java"]), Some(2)));
        // App#539 changed one test after ITEM-214's QA verification; tests and docs ship nowhere.
        assert!(!d.needs_qa(Some("app"), &files(&["src/components/domains/dns-setup-status.test.tsx"]), Some(1)));
        assert!(!d.needs_qa(
            Some("domains"),
            &files(&["docs/migration/DECISIONS.md", "internal/x/y_test.go"]),
            Some(2)
        ));
        assert!(d.needs_qa(Some("domains"), &files(&["docs/migration/DECISIONS.md", "internal/x/y.go"]), Some(2)));
        assert!(d.needs_qa(Some("docs"), &files(&["docs/getting-started.md"]), Some(1)), "the docs site's docs ship");
    }

    fn env_of(vars: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<OsString> {
        move |k| vars.iter().find(|(n, _)| *n == k).map(|(_, v)| OsString::from(v))
    }

    #[test]
    fn loom_config_comes_first_even_when_a_user_file_exists() {
        let env = env_of(&[("LOOM_CONFIG", "/tmp/x.toml"), ("XDG_CONFIG_HOME", "/xdg"), ("HOME", "/h")]);
        assert_eq!(Config::locate(&env, &|_| true), Some(PathBuf::from("/tmp/x.toml")));
    }

    #[cfg(unix)] // Unix path fixtures
    #[test]
    fn the_xdg_file_is_next_then_the_home_config() {
        let env = env_of(&[("LOOM_CONFIG", ""), ("XDG_CONFIG_HOME", "/xdg"), ("HOME", "/h")]);
        assert_eq!(Config::locate(&env, &|_| true), Some(PathBuf::from("/xdg/loom/loom.toml")));
        let env = env_of(&[("HOME", "/h")]);
        assert_eq!(Config::locate(&env, &|_| true), Some(PathBuf::from("/h/.config/loom/loom.toml")));
        let env = env_of(&[("XDG_CONFIG_HOME", "rel/dir"), ("HOME", "/h")]);
        assert_eq!(Config::locate(&env, &|_| true), Some(PathBuf::from("/h/.config/loom/loom.toml")), "not absolute");
    }

    #[cfg(unix)] // Unix path fixtures
    #[test]
    fn no_file_means_the_built_in_and_the_working_directory_is_never_read() {
        let env = env_of(&[("XDG_CONFIG_HOME", "/xdg"), ("HOME", "/h")]);
        let asked = std::cell::RefCell::new(Vec::new());
        let exists = |p: &Path| {
            asked.borrow_mut().push(p.to_path_buf());
            false
        };
        assert_eq!(Config::locate(&env, &exists), None);
        assert_eq!(*asked.borrow(), vec![PathBuf::from("/xdg/loom/loom.toml")], "no ./loom.toml, no ~/.config");
        assert_eq!(Config::locate(&env_of(&[]), &|_| true), None, "no HOME");
    }

    #[test]
    fn rollback_steps_fill_prev_and_tag_and_refuse_other_placeholders() {
        let c = Config::parse(TEST_CONFIG, "test").unwrap();
        let steps = c.rollback_steps("landing", "v0.1.33", "v0.1.34").unwrap();
        assert_eq!(steps, vec!["Actions → Deploy → Run workflow on v0.1.33 (a full rebuild, up to 45 min)"]);
        assert_eq!(c.rollback_steps("rdap", "a", "b"), None);
        let bad = format!("{TEST_CONFIG}\n[rollback.x]\n");
        assert!(Config::parse(&bad, "t").is_err(), "a table is not a step list");
        let bad = TEST_CONFIG.replace("[rollback]\n", "[rollback]\nrdap = [\"go back to {previous}\"]\n");
        let err = Config::parse(&bad, "t").unwrap_err();
        assert!(err.message.contains("{previous} is not a placeholder"), "{}", err.message);
    }
}
