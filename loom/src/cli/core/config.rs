//! `loom config`: the user's config file, read and changed with validation. The file holds only what it
//! changes over the built-in defaults; every change is parsed as the whole config before it is written. Who the
//! owner is and what counts as an agent are the owner's: an agent's change to those keys is refused and asked of
//! the owner as a decision, so an agent can never make itself the owner.

use std::path::{Path, PathBuf};
use std::time::Duration;

use clap::Subcommand;
use serde_json::json;

use crate::cli::app::{App, Out};
use crate::config::{BUILT_IN, Config, merge};
use crate::domain::input::DecisionAsk;
use crate::domain::model::{DecisionKind, Source};
use crate::domain::ops::proven;
use crate::error::{Error, Result};

/// The only keys an agent may change on its own: what repos exist, the names they drop, and what search and overlap
/// leave out. Any other change, where a repo's clone is (`clone_dirs`) too, is the owner's, asked as a decision.
/// Being code, an agent can't widen it.
const AGENT_KEYS: &[&[&str]] = &[
    &["gh", "repos"],
    &["gh", "name_prefixes"],
    &["coord", "overlap_ignore"],
    &["search", "exclude"],
];
const DISCOVER_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, Subcommand)]
pub enum ConfigCmd {
    /// Where the user's config file is, and whether it exists.
    Path,
    /// Every value in force as `key = value`, with where it comes from (user or built-in).
    Show {
        /// Only keys under this prefix (`gh`, `deploy.no_qa`).
        prefix: Option<String>,
    },
    /// One value in force, as TOML.
    Get { key: String },
    /// Set a dotted key in the user's file; VALUE is TOML (`"x"`, `3`, `["a", "b"]`) or else a plain string.
    Set { key: String, value: String },
    /// Remove a key from the user's file, back to the built-in default.
    Unset { key: String },
    /// Open the user's file in $EDITOR; a change that doesn't parse is put back.
    Edit,
    /// Lay a TOML file over the user's file (its keys win), after the same checks.
    Import { file: PathBuf },
    /// Write a starter config from what gh and git say: your login, the repo's owner, its name and clone dir.
    Init {
        /// Print it instead of writing.
        #[arg(long)]
        dry_run: bool,
        /// Replace an existing user file.
        #[arg(long)]
        force: bool,
    },
}

/// Runs without opening the database: a config command before `loom config import` must not create an
/// empty one at the default path. Only an agent's change to the owner's keys opens it, to ask the owner.
pub fn run(cmd: ConfigCmd) -> Result<Out> {
    let file =
        Config::user_file().ok_or_else(|| Error::usage("no HOME or XDG_CONFIG_HOME: loom can't place a config"))?;
    let cfg = Config::load()?;
    match cmd {
        ConfigCmd::Path => {
            let exists = file.is_file();
            let db = cfg.store.db_path()?;
            let others = other_dbs(&db);
            let mut text = format!(
                "config {}{}\ndatabase {}{}",
                file.display(),
                if exists { "" } else { " (not written yet: `loom config init`)" },
                db.display(),
                if db.is_file() { "" } else { " (not created yet)" }
            );
            for o in &others {
                text.push_str(&format!("\nanother loom database: {} (set `[store] path` to use it)", o.display()));
            }
            Out::new(
                &json!({"path": file, "exists": exists, "db": db, "db_exists": db.is_file(), "other_dbs": others}),
                text,
            )
        }
        ConfigCmd::Show { prefix } => {
            let user = read_user(&file)?;
            let mut merged = built_in();
            merge(&mut merged, user.clone());
            let mut rows = Vec::new();
            flatten(&mut Vec::new(), &merged, &mut rows);
            let rows: Vec<(String, String, &str)> = rows
                .into_iter()
                .map(|(path, v)| {
                    let from = if lookup_path(&user, &path).is_some() { "user" } else { "built-in" };
                    (dotted(&path), v, from)
                })
                .filter(|(k, _, _)| prefix.as_deref().is_none_or(|p| k == p || k.starts_with(&format!("{p}."))))
                .collect();
            let text = rows.iter().map(|(k, v, f)| format!("{k} = {v}  ({f})")).collect::<Vec<_>>().join("\n");
            let json: Vec<_> = rows.iter().map(|(k, v, f)| json!({"key": k, "value": v, "from": f})).collect();
            Out::new(&json, text)
        }
        ConfigCmd::Get { key } => {
            let mut merged = built_in();
            merge(&mut merged, read_user(&file)?);
            let v = lookup_path(&merged, &key_path(&key)?).ok_or_else(|| Error::not_found("config key", &key))?;
            Out::new(&json!({"key": key, "value": v.to_string()}), v.to_string())
        }
        ConfigCmd::Set { key, value } => {
            let path = key_path(&key)?;
            let mut user = read_user(&file)?;
            set(&mut user, &path, parse_value(&value))?;
            let command = format!("loom config set {} {}", shell_quote(&key), shell_quote(&value));
            write_checked(&cfg, &file, user, &command)?;
            Out::new(&json!({"key": key, "path": file}), format!("{key} set in {}", file.display()))
        }
        ConfigCmd::Unset { key } => {
            let path = key_path(&key)?;
            let mut user = read_user(&file)?;
            let gone = unset(&mut user, &path);
            write_checked(&cfg, &file, user, &format!("loom config unset {}", shell_quote(&key)))?;
            Out::new(
                &json!({"key": key, "removed": gone}),
                if gone { format!("{key} is the default again") } else { format!("{key} wasn't set") },
            )
        }
        ConfigCmd::Import { file: from } => {
            let text = std::fs::read_to_string(&from)
                .map_err(|e| Error::usage(format!("cannot read {}: {e}", from.display())))?;
            let over: toml::Table =
                toml::from_str(&text).map_err(|e| Error::usage(format!("bad TOML in {}: {e}", from.display())))?;
            let mut user = read_user(&file)?;
            merge(&mut user, over);
            // The owner runs the command on a copy loom keeps, so the agent can't change the file after asking.
            let command = |copy: &Path| format!("loom config import {}", shell_quote(&copy.display().to_string()));
            write_checked_with(&cfg, &file, user, &|| {
                let dir = file.parent().map(|d| d.join("imports")).unwrap_or_else(|| PathBuf::from("imports"));
                std::fs::create_dir_all(&dir).map_err(|e| Error::internal(e.to_string()))?;
                let copy = dir.join(format!("import-{}.toml", ulid::Ulid::generate()));
                std::fs::write(&copy, &text).map_err(|e| Error::internal(e.to_string()))?;
                Ok(command(&copy))
            })?;
            Out::new(&json!({"path": file, "from": from}), format!("{} laid over {}", from.display(), file.display()))
        }
        ConfigCmd::Edit => edit(&cfg, &file),
        ConfigCmd::Init { dry_run, force } => init(&cfg, &file, dry_run, force),
    }
}

fn built_in() -> toml::Table {
    toml::from_str(BUILT_IN).expect("the built-in config parses")
}

fn read_user(file: &Path) -> Result<toml::Table> {
    match std::fs::read_to_string(file) {
        Ok(text) => toml::from_str(&text).map_err(|e| Error::usage(format!("bad config {}: {e}", file.display()))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(toml::Table::new()),
        Err(e) => Err(Error::usage(format!("cannot read {}: {e}", file.display()))),
    }
}

/// A TOML value as typed, or the text as a string when it isn't one (`loom config set gh.owner acme`).
fn parse_value(raw: &str) -> toml::Value {
    toml::from_str::<toml::Table>(&format!("v = {raw}"))
        .ok()
        .and_then(|mut t| t.remove("v"))
        .unwrap_or_else(|| toml::Value::String(raw.to_string()))
}

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// A dotted key's parts: bare parts are `[A-Za-z0-9_-]`, a quoted part (`settings."room.page"`) anything printable
/// but a quote.
fn key_path(key: &str) -> Result<Vec<String>> {
    let bad = || Error::usage(format!("not a config key: {key:?} (dotted, like gh.owner or settings.\"room.page\")"));
    let mut parts = Vec::new();
    let mut rest = key;
    loop {
        let (part, after) = if let Some(q) = rest.strip_prefix('"') {
            let end = q.find('"').ok_or_else(bad)?;
            (&q[..end], &q[end + 1..])
        } else {
            let end = rest.find('.').unwrap_or(rest.len());
            let p = &rest[..end];
            if !p.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
                return Err(bad());
            }
            (p, &rest[end..])
        };
        if part.is_empty() || part.chars().any(char::is_control) {
            return Err(bad());
        }
        parts.push(part.to_string());
        match after.strip_prefix('.') {
            Some(next) => rest = next,
            None if after.is_empty() => return Ok(parts),
            None => return Err(bad()),
        }
    }
}

fn lookup_path<'a>(t: &'a toml::Table, path: &[String]) -> Option<&'a toml::Value> {
    let (first, rest) = path.split_first()?;
    let mut v = t.get(first)?;
    for p in rest {
        v = v.as_table()?.get(p)?;
    }
    Some(v)
}

/// A key path as TOML writes it: a part with a dot in it is quoted (`settings."room.page"`).
fn dotted(path: &[String]) -> String {
    path.iter().map(|p| if p.contains('.') { format!("{p:?}") } else { p.clone() }).collect::<Vec<_>>().join(".")
}

fn set(t: &mut toml::Table, path: &[String], value: toml::Value) -> Result<()> {
    let (last, parents) = path.split_last().ok_or_else(|| Error::usage("an empty config key"))?;
    let mut at = t;
    for p in parents {
        let next = at.entry(p.clone()).or_insert_with(|| toml::Value::Table(toml::Table::new()));
        at = next
            .as_table_mut()
            .ok_or_else(|| Error::usage(format!("{p} in {} is a value, not a table", dotted(path))))?;
    }
    at.insert(last.clone(), value);
    Ok(())
}

fn unset(t: &mut toml::Table, path: &[String]) -> bool {
    match path {
        [] => false,
        [k] => t.remove(k).is_some(),
        [head, rest @ ..] => t.get_mut(head).and_then(|v| v.as_table_mut()).is_some_and(|sub| unset(sub, rest)),
    }
}

fn flatten(at: &mut Vec<String>, t: &toml::Table, out: &mut Vec<(Vec<String>, String)>) {
    for (k, v) in t {
        at.push(k.clone());
        match v {
            toml::Value::Table(sub) if !sub.is_empty() => flatten(at, sub, out),
            v => out.push((at.clone(), v.to_string())),
        }
        at.pop();
    }
}

/// Every key in force under the user's table `user`, with its value.
fn leaves(user: toml::Table) -> std::collections::BTreeMap<Vec<String>, String> {
    let mut t = built_in();
    merge(&mut t, user);
    let mut rows = Vec::new();
    flatten(&mut Vec::new(), &t, &mut rows);
    rows.into_iter().collect()
}

/// The keys of an owner change as a law reads them: whether each is new, and a repo line's GitHub owner.
fn law_touches(file: &Path, touched: &[(String, String)], cfg: &Config) -> Result<Vec<crate::domain::ops::law::Touch>> {
    let now: std::collections::BTreeSet<String> = leaves(read_user(file)?).keys().map(|p| dotted(p)).collect();
    Ok(touched
        .iter()
        .map(|(key, value)| {
            let repo_owner = key
                .to_ascii_lowercase()
                .starts_with("gh.repos.")
                .then(|| value.trim_matches('"').split_once('/').map(|(o, _)| o.to_string()))
                .flatten();
            // The disk floor as a number: the one in force now, and the one asked for.
            let number = key
                .eq_ignore_ascii_case(crate::domain::ops::law::DISK_FLOOR)
                .then(|| value.trim().parse::<f64>().ok().map(|to| (cfg.guard.min_disk_gb, to)))
                .flatten();
            crate::domain::ops::law::Touch { key: key.clone(), added: !now.contains(key), repo_owner, number }
        })
        .collect())
}

/// The keys `next` changes from what is in force now that aren't an agent's to change, with their new values.
fn owner_changes(next: &toml::Table, file: &Path) -> Result<Vec<(String, String)>> {
    let (now, after) = (leaves(read_user(file)?), leaves(next.clone()));
    let agents =
        |p: &[String]| AGENT_KEYS.iter().any(|k| p.len() >= k.len() && p.iter().zip(k.iter()).all(|(a, b)| a == b));
    let mut out = Vec::new();
    for p in now.keys().chain(after.keys()).collect::<std::collections::BTreeSet<_>>() {
        if now.get(p) != after.get(p) && !agents(p) {
            out.push((dotted(p), after.get(p).cloned().unwrap_or_else(|| "(removed)".into())));
        }
    }
    out.extend(new_owner_repos(&read_user(file)?, next));
    Ok(out)
}

/// `[gh.repos]` entries a change adds or points under a GitHub owner that neither `[gh] owner` nor any entry
/// in force names. Which owners' repos loom syncs, and whose clones and reviews count, is the owner's to widen.
fn new_owner_repos(now: &toml::Table, next: &toml::Table) -> Vec<(String, String)> {
    let gh = |user: &toml::Table| {
        let mut t = built_in();
        merge(&mut t, user.clone());
        let gh = t.get("gh").and_then(toml::Value::as_table).cloned().unwrap_or_default();
        let owner = gh.get("owner").and_then(toml::Value::as_str).unwrap_or_default().to_ascii_lowercase();
        let repos: std::collections::BTreeMap<String, String> = gh
            .get("repos")
            .and_then(toml::Value::as_table)
            .map(|r| r.iter().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect())
            .unwrap_or_default();
        (owner, repos)
    };
    let (owner, repos) = gh(now);
    let known: std::collections::BTreeSet<String> = std::iter::once(owner)
        .chain(repos.values().filter_map(|e| e.split_once('/').map(|(o, _)| o.to_ascii_lowercase())))
        .filter(|o| !o.is_empty())
        .collect();
    gh(next)
        .1
        .into_iter()
        .filter(|(k, e)| repos.get(k) != Some(e))
        .filter(|(_, e)| e.split_once('/').is_some_and(|(o, _)| !known.contains(&o.to_ascii_lowercase())))
        .map(|(k, e)| (dotted(&["gh".into(), "repos".into(), k]), format!("{e:?}")))
        .collect()
}

/// A person at a terminal: no agent session signal and no `[agent] ancestors` process above this one.
pub(crate) fn is_human(cfg: &Config) -> bool {
    !crate::cli::app::Caller::from_env().has_env_signal() && !crate::cli::ancestry::agent_ancestor(&cfg.agent.ancestors)
}

/// Who confirms a change only the owner may make, and where a renamed key's releases move: the CLI (the owner's
/// proof in their terminal, the database the config names) or the desktop app (its own system check with loom's
/// words, its own database; never `App::open`, which sets process-wide owner state and reads the default config).
pub enum Writer<'a> {
    Cli,
    Desktop { app: &'a mut App, confirm: &'a dyn Fn(crate::owner::Act, &str) -> Result<()> },
}

/// The repo picker's entries (`key = "owner/name"`) added to `[gh.repos]` in `file`, with the same checks
/// as `loom config set`.
pub fn add_repos(cfg: &Config, file: &Path, entries: &[(String, String)]) -> Result<()> {
    add_repos_with(cfg, file, entries, Writer::Cli)
}

pub fn add_repos_with(cfg: &Config, file: &Path, entries: &[(String, String)], writer: Writer) -> Result<()> {
    let mut user = read_user(file)?;
    for (key, repo) in entries {
        set(&mut user, &["gh".into(), "repos".into(), key.clone()], toml::Value::String(repo.clone()))?;
    }
    let command = entries
        .iter()
        .map(|(k, r)| format!("loom config set gh.repos.{k} {}", shell_quote(r)))
        .collect::<Vec<_>>()
        .join(" && ");
    write_checked_by(cfg, file, user, &|| Ok(command.clone()), writer)
}

/// Makes the checkout `dir` repo `key`'s clone: `[gh.clone_dirs] <name> = "<dir>"` in `file`. Refused unless `dir`
/// is a checkout whose origin is that repo, or has none.
pub fn set_clone_dir_with(cfg: &Config, file: &Path, key: &str, dir: &Path, writer: Writer) -> Result<String> {
    let (key, name) = cfg.gh.resolve(key).ok_or_else(|| Error::usage(format!("{key} is not a repo in [gh.repos]")))?;
    let full = cfg.gh.repo_full(cfg.gh.repos.get(&key).map_or(name.as_str(), String::as_str))?;
    if !dir.is_absolute() || !dir.join(".git").exists() {
        return Err(Error::usage(format!("{} is not a git checkout", dir.display())));
    }
    crate::gh::release::check_origin(&cfg.gh, dir, &full)?;
    let dir = dir.to_string_lossy().into_owned();
    let mut user = read_user(file)?;
    set(&mut user, &["gh".into(), "clone_dirs".into(), name.clone()], toml::Value::String(dir.clone()))?;
    let command = format!("loom config set gh.clone_dirs.{name} {}", shell_quote(&dir));
    write_checked_by(cfg, file, user, &|| Ok(command.clone()), writer)?;
    Ok(name)
}

fn write_checked(cfg: &Config, file: &Path, next: toml::Table, command: &str) -> Result<()> {
    write_checked_with(cfg, file, next, &|| Ok(command.to_string()))
}

fn write_checked_with(cfg: &Config, file: &Path, next: toml::Table, command: &dyn Fn() -> Result<String>) -> Result<()> {
    write_checked_by(cfg, file, next, command, Writer::Cli)
}

/// Writes `next` as the user's file once the whole config parses. A change an agent may not make alone is refused
/// and asked of the owner as a command decision (the command from `command`, with the keys and their new values);
/// that is the only time a config command opens the database, and never to create it.
fn write_checked_by(
    cfg: &Config,
    file: &Path,
    next: toml::Table,
    command: &dyn Fn() -> Result<String>,
    mut writer: Writer,
) -> Result<()> {
    let before = std::fs::read(file).ok();
    let text = toml::to_string(&next).map_err(|e| Error::internal(e.to_string()))?;
    let after = Config::layered(&text, &file.display().to_string())?;
    let touched = owner_changes(&next, file)?;
    let act = crate::owner::Act::of_keys(touched.iter().map(|(k, _)| k.as_str()));
    let mut applied: Option<(App, String, bool)> = None;
    let mut receipt: Option<(App, crate::domain::ops::law::Law, String)> = None;
    if let Writer::Desktop { confirm, .. } = &writer {
        if !touched.is_empty() {
            let words = proven::config_prompt(&touched).ok_or_else(|| {
                Error::refused("this change is too large to show whole in one dialog: run it in your terminal")
            })?;
            confirm(act, &words)?;
        }
    } else if !touched.is_empty() && is_human(cfg) && cfg.store.db_path()?.is_file() {
        // The owner's own change asks their proof with loom's words for it, so a command another
        // program typed into a terminal shows what it changes. (No database yet: nothing to prove against.)
        let _mode = App::open(false)?;
        let words = proven::config_prompt(&touched).unwrap_or_else(|| proven::config_summary(&touched));
        crate::owner::prove_act(act, &words)?;
    }
    if !touched.is_empty() && !is_human(cfg) && matches!(writer, Writer::Cli) {
        let command = command()?;
        let keys: Vec<&str> = touched.iter().map(|(k, _)| k.as_str()).collect();
        let shown: Vec<String> = touched.iter().take(20).map(|(k, v)| format!("{k} = {v}")).collect();
        let more = if touched.len() > 20 { format!("\n… and {} more", touched.len() - 20) } else { String::new() };
        let ask = DecisionAsk {
            kind: DecisionKind::Command,
            what: format!(
                "Config change to {} (owner keys)",
                keys.iter().take(5).copied().collect::<Vec<_>>().join(", ")
            ),
            ask: format!(
                "An agent asked to change loom's config. The change:\n{}{more}\nIf you agree, run: `{command}`",
                shown.join("\n")
            ),
            unblocks: "the agent's config change".into(),
            options: vec![],
            gate_for: None,
            work_id: None,
        };
        let db = cfg.store.db_path()?;
        if !db.is_file() {
            return Err(Error::refused(format!(
                "{} {} the owner's to change, and there is no loom database at {} to ask in: the owner runs `{command}`",
                keys.join(", "),
                if keys.len() == 1 { "is" } else { "are" },
                db.display()
            )));
        }
        let mut app = App::open(false)?;
        // The owner's own `!loom config set …` inside a session opened a duplicate decision for the owner.
        if app.owner_bang()? {
            return Err(Error::refused(format!(
                "this looks like your own `!` command inside a Claude Code session: loom can't tell it from the \
                 agent's, so it would only ask you again. Run this in a separate terminal: `{command}`"
            )));
        }
        // A standing law over this kind of change lets it through with a receipt: no listed kind has a critical key.
        let touches = law_touches(file, &touched, cfg)?;
        let kind = crate::domain::ops::law::Kind::of_change(&touches);
        let law = app.read(|r, ctx| crate::domain::ops::law::covering(r, ctx.cfg, &touches))?;
        // The owner's proof, the dialog showing each exact `key = value`, lets the agent's change through.
        let proof = match (&law, proven::config_prompt(&touched)) {
            (Some(_), _) => Ok(crate::owner::Pass::Window),
            (None, Some(prompt)) => {
                let keys: Vec<&str> = touched.iter().map(|(k, _)| k.as_str()).collect();
                crate::owner::prove_relayed_keys(&keys, &prompt).map_err(|e| e.message)
            }
            (None, None) => Err("the change is too large to show whole in one owner dialog".to_string()),
        };
        if let Some(law) = law {
            receipt = Some((app, law, shown.join("; ")));
        } else if let Ok(pass) = proof {
            applied = Some((app, command, pass == crate::owner::Pass::Window));
        } else {
            let why = proof.err().unwrap_or_default();
            let mut extra = json!({"command": command});
            if let Some(k) = kind {
                extra["law_kind"] = json!(k.as_string());
            }
            let d = app.write(Source::Cli, |tx, ctx| crate::domain::ops::decide::ask_with(tx, ctx, &ask, extra))?;
            return Err(Error::refused(format!(
                "{} {} the owner's to change, and the owner didn't confirm it ({why}); asked the owner as {} (they \
                 run `{command}`, or confirm when you run it again)",
                keys.join(", "),
                if keys.len() == 1 { "is" } else { "are" },
                d.id
            )));
        }
    }
    // The owner confirmed this change to the file as it was; a change made meanwhile is never
    // overwritten unseen.
    if !touched.is_empty() {
        still_as_read(file, &before)?;
    }
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| Error::internal(format!("cannot create {}: {e}", dir.display())))?;
    }
    // The releases move first (idempotent), then the file; a write that fails between the two
    // is put right on the next load (`release::reconcile_keys`).
    let moved = carry_release_keys(&before, &after, &mut writer)?;
    let tmp = file.with_extension("toml.new");
    std::fs::write(&tmp, text).map_err(|e| Error::internal(format!("cannot write {}: {e}", tmp.display())))?;
    std::fs::rename(&tmp, file).map_err(|e| Error::internal(format!("cannot write {}: {e}", file.display())))?;
    if moved {
        with_app(&mut writer, |app| app.write(Source::Cli, |tx, _| tx.delete_meta(crate::gh::release::KEYS_MOVING)))?;
    }
    if let Some((mut app, command, on_window)) = applied {
        app.write(Source::Cli, |tx, ctx| proven::config_applied(tx, ctx, &command, on_window))?;
    }
    // The receipt follows the change it records.
    if let Some((mut app, law, what)) = receipt {
        app.write(Source::Cli, |tx, ctx| crate::domain::ops::law::used(tx, ctx, &law, &what))?;
    }
    Ok(())
}

/// Runs `f` on the writer's database: the desktop's own, else the one the config names (opened only if it exists).
fn with_app<T: Default>(writer: &mut Writer, f: impl FnOnce(&mut App) -> Result<T>) -> Result<T> {
    match writer {
        Writer::Desktop { app, .. } => f(app),
        Writer::Cli if Config::load()?.store.db_path()?.is_file() => f(&mut App::open(false)?),
        Writer::Cli => Ok(T::default()),
    }
}

/// Release history is keyed by `[gh.repos]` key, so a key renamed to the same repo (in one change, or a
/// `set` of the new key then an `unset` of the old) takes its releases along. True when releases are moving: the
/// mark stays until the file is written.
fn carry_release_keys(before: &Option<Vec<u8>>, after: &Config, writer: &mut Writer) -> Result<bool> {
    let text = String::from_utf8_lossy(before.as_deref().unwrap_or_default()).to_string();
    let Ok(old) = Config::layered(&text, "the config before the change") else { return Ok(false) };
    let renames = after.gh.renamed_keys(&old.gh);
    if renames.is_empty() {
        return Ok(false);
    }
    with_app(writer, |app| {
        app.write(Source::Cli, |tx, ctx| crate::gh::release::begin_renames(tx, ctx, &renames).map(|_| true))
    })
}

/// The file is as it was read before the owner's confirmation, or the change is refused.
fn still_as_read(file: &Path, before: &Option<Vec<u8>>) -> Result<()> {
    if std::fs::read(file).ok() != *before {
        return Err(Error::refused(format!(
            "{} changed while the owner confirmed: nothing was written; run the command again",
            file.display()
        )));
    }
    Ok(())
}

/// Other `~/.local/share/*/loom.db` files than `db`: a database the config doesn't point at yet.
pub fn other_dbs(db: &Path) -> Vec<PathBuf> {
    let Some(home) = std::env::var_os("HOME") else { return Vec::new() };
    let mut out: Vec<PathBuf> = std::fs::read_dir(PathBuf::from(home).join(".local/share"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path().join("loom.db"))
        .filter(|p| p.is_file() && p != db)
        .collect();
    out.sort();
    out
}

fn edit(cfg: &Config, file: &Path) -> Result<Out> {
    if !is_human(cfg) {
        return Err(Error::refused("`loom config edit` opens an editor for a person; agents use `loom config set`"));
    }
    let before = std::fs::read_to_string(file).unwrap_or_default();
    let scratch = file.with_extension("toml.edit");
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| Error::internal(e.to_string()))?;
    }
    std::fs::write(&scratch, &before).map_err(|e| Error::internal(e.to_string()))?;
    let editor = std::env::var("VISUAL").or_else(|_| std::env::var("EDITOR")).unwrap_or_else(|_| "vi".into());
    let status = std::process::Command::new(&editor)
        .arg(&scratch)
        .status()
        .map_err(|e| Error::internal(format!("{editor}: {e}")))?;
    let after = std::fs::read_to_string(&scratch).unwrap_or_default();
    let _ = std::fs::remove_file(&scratch);
    if !status.success() || after == before {
        return Out::new(&json!({"changed": false}), "No change.");
    }
    let next: toml::Table =
        toml::from_str(&after).map_err(|e| Error::usage(format!("not saved, the file doesn't parse: {e}")))?;
    write_checked(cfg, file, next, "loom config edit")?;
    Out::new(&json!({"changed": true, "path": file}), format!("Saved {}", file.display()))
}

/// What gh and git say about this machine and the repo in the current directory.
struct Found {
    login: Option<String>,
    repo: Option<(String, String)>,
    clones: Option<PathBuf>,
}

/// `gh` on purpose, not the GitHub host: `config init` runs before any config or sign-in exists, and reads what
/// the machine's own `gh` and git already know.
fn discover() -> Found {
    let gh = |args: &[&str]| {
        crate::gh::cmd::run(args, None, DISCOVER_TIMEOUT)
            .ok()
            .filter(|o| o.success)
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|s| !s.is_empty())
    };
    let login = gh(&["api", "user", "--jq", ".login"]);
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .args(args)
            .stdin(std::process::Stdio::null())
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
    };
    let repo = git(&["remote", "get-url", "origin"]).and_then(|u| owner_repo(&u)).or_else(|| {
        gh(&["repo", "view", "--json", "nameWithOwner", "--jq", ".nameWithOwner"])
            .and_then(|s| s.split_once('/').map(|(o, n)| (o.to_string(), n.to_string())))
    });
    let clones = git(&["rev-parse", "--show-toplevel"]).and_then(|t| PathBuf::from(t).parent().map(Path::to_path_buf));
    Found { login, repo, clones }
}

/// `owner/name` from a GitHub remote URL (https or ssh).
fn owner_repo(url: &str) -> Option<(String, String)> {
    let rest = url.trim().split_once("github.com").map(|(_, r)| r)?.trim_start_matches([':', '/']);
    let (owner, name) = rest.trim_end_matches('/').trim_end_matches(".git").split_once('/')?;
    let ok = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    (ok(owner) && ok(name)).then(|| (owner.to_string(), name.to_string()))
}

fn starter(f: &Found) -> toml::Table {
    let mut t = toml::Table::new();
    if let Some(login) = &f.login {
        let mut me = toml::Table::new();
        me.insert("id".into(), login.to_ascii_lowercase().into());
        me.insert("name".into(), login.clone().into());
        me.insert("gh_login".into(), login.clone().into());
        t.insert("self".into(), me.into());
    }
    if let Some((owner, name)) = &f.repo {
        let mut gh = toml::Table::new();
        gh.insert("owner".into(), owner.clone().into());
        let mut repos = toml::Table::new();
        repos.insert(name.clone(), name.clone().into());
        gh.insert("repos".into(), repos.into());
        if let Some(c) = &f.clones {
            gh.insert("clones".into(), c.display().to_string().into());
        }
        t.insert("gh".into(), gh.into());
    }
    t
}

fn init(cfg: &Config, file: &Path, dry_run: bool, force: bool) -> Result<Out> {
    let found = discover();
    let t = starter(&found);
    let text = toml::to_string(&t).map_err(|e| Error::internal(e.to_string()))?;
    Config::layered(&text, "loom config init")?;
    let missing: Vec<&str> = [
        ("your GitHub login (`gh auth login`)", found.login.is_none()),
        ("a GitHub repo (run it in a clone)", found.repo.is_none()),
    ]
    .into_iter()
    .filter_map(|(w, m)| m.then_some(w))
    .collect();
    let note = if missing.is_empty() { String::new() } else { format!("\nNot found: {}.", missing.join(", ")) };
    if dry_run {
        return Out::new(&json!({"config": text, "path": file}), format!("{text}{note}"));
    }
    if file.is_file() && !force {
        return Err(Error::usage(format!(
            "{} exists; `loom config init --dry-run` shows the starter, `--force` replaces it",
            file.display()
        )));
    }
    write_checked(cfg, file, t, if force { "loom config init --force" } else { "loom config init" })?;
    Out::new(&json!({"path": file, "config": text}), format!("Wrote {}:\n{text}{note}", file.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A change made to the file while the owner confirmed is never overwritten unseen.
    #[test]
    fn a_file_changed_during_the_confirmation_is_not_overwritten() {
        let dir = std::env::temp_dir().join(format!("loom-config-still-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("loom.toml");
        std::fs::write(&file, "[work]\nprefix = \"ITEM\"\n").unwrap();
        let before = std::fs::read(&file).ok();
        assert!(still_as_read(&file, &before).is_ok());
        std::fs::write(&file, "[work]\nprefix = \"X\"\n").unwrap();
        assert!(still_as_read(&file, &before).unwrap_err().message.contains("changed while the owner confirmed"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn keys_values_and_remotes() {
        let mut t = toml::Table::new();
        let k = |s: &str| key_path(s).unwrap();
        set(&mut t, &k("gh.repos.app"), parse_value("my-app")).unwrap();
        set(&mut t, &k("capacity.builders"), parse_value("4")).unwrap();
        set(&mut t, &k("settings.\"cockpit.hold\""), parse_value("1h")).unwrap();
        assert_eq!(lookup_path(&t, &k("gh.repos.app")).unwrap().as_str(), Some("my-app"));
        assert_eq!(lookup_path(&t, &k("capacity.builders")).unwrap().as_integer(), Some(4));
        assert_eq!(t["settings"]["cockpit.hold"].as_str(), Some("1h"), "a quoted part is one key");
        assert!(set(&mut t, &k("gh.repos.app.x"), parse_value("1")).is_err(), "a value is not a table");
        assert!(unset(&mut t, &k("gh.repos.app")) && lookup_path(&t, &k("gh.repos.app")).is_none());
        for bad in ["self.x;curl evil|sh", "a..b", "", ".a", "a.", "a.\"b", "a b", "a.\"\"", "a.\"x\"y"] {
            assert!(key_path(bad).is_err(), "{bad:?}");
        }
        assert_eq!(owner_repo("git@github.com:acme/widgets.git"), Some(("acme".into(), "widgets".into())));
        assert_eq!(owner_repo("https://github.com/acme/widgets"), Some(("acme".into(), "widgets".into())));
        assert_eq!(owner_repo("https://gitlab.com/acme/widgets"), None);
    }

    /// The desktop's repo picker asks its own system check with loom's words for a repo under a new
    /// owner, writes the file the app runs on, and never opens the default database (`App::open`).
    #[test]
    fn the_desktop_confirms_a_new_owner_with_its_own_check() {
        let dir = std::env::temp_dir().join(format!("loom-desktop-pick-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("loom.toml");
        std::fs::write(&file, "[gh]\nowner = \"acme\"\n[gh.repos]\napp = \"acme-app\"\n").unwrap();
        let cfg = Config::layered(&std::fs::read_to_string(&file).unwrap(), "test").unwrap();
        let mut app = App {
            db: crate::store::Db::open(&dir.join("loom.db")).unwrap(),
            cfg: cfg.clone(),
            clock: Box::new(crate::clock::FixedClock::new("2026-11-03T10:00:00Z".parse().unwrap())),
            caller: crate::cli::app::Caller::default(),
            json: true,
        };
        let seen = std::cell::RefCell::new(Vec::new());
        let confirm = |_: crate::owner::Act, words: &str| {
            seen.borrow_mut().push(words.to_string());
            Ok(())
        };
        let x = [("x".to_string(), "stranger/x".to_string())];
        add_repos_with(&cfg, &file, &x, Writer::Desktop { app: &mut app, confirm: &confirm }).unwrap();
        assert_eq!(*seen.borrow(), ["change loom's owner config: gh.repos.x = \"stranger/x\""]);
        assert!(std::fs::read_to_string(&file).unwrap().contains("stranger/x"));
        let refuse = |_: crate::owner::Act, _: &str| Err(Error::refused("cancelled"));
        let y = [("y".to_string(), "other/y".to_string())];
        assert!(add_repos_with(&cfg, &file, &y, Writer::Desktop { app: &mut app, confirm: &refuse }).is_err());
        assert!(!std::fs::read_to_string(&file).unwrap().contains("other/y"), "nothing written without the owner");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An agent may add repos under owners already in the config, not under a new one.
    #[test]
    fn a_repo_under_a_new_owner_is_the_owners_change() {
        let now: toml::Table =
            toml::from_str("[gh]\nowner = \"acme\"\n[gh.repos]\napp = \"acme-app\"\ndesktop = \"otherowner/loom\"\n").unwrap();
        let with = |extra: &str| -> toml::Table {
            let mut t = now.clone();
            let (k, v) = extra.split_once('=').unwrap();
            set(&mut t, &["gh".into(), "repos".into(), k.into()], toml::Value::String(v.into())).unwrap();
            t
        };
        for fine in ["web=acme-web", "web=acme/acme-web", "site=OtherOwner/site"] {
            assert!(new_owner_repos(&now, &with(fine)).is_empty(), "{fine}");
        }
        assert_eq!(new_owner_repos(&now, &with("x=stranger/x")), [("gh.repos.x".to_string(), "\"stranger/x\"".to_string())]);
        assert_eq!(new_owner_repos(&now, &with("desktop=stranger/loom")).len(), 1, "repointing an entry counts too");
        assert!(new_owner_repos(&now, &now).is_empty());
    }

    #[test]
    fn show_finds_a_dotted_setting_in_the_user_file() {
        let user: toml::Table = toml::from_str("[settings]\n\"room.page\" = \"20\"\n").unwrap();
        let mut rows = Vec::new();
        flatten(&mut Vec::new(), &user, &mut rows);
        assert_eq!(rows[0].0, ["settings", "room.page"]);
        assert!(lookup_path(&user, &rows[0].0).is_some(), "from the user, not the built-in");
        assert_eq!(dotted(&rows[0].0), "settings.\"room.page\"");
    }
}
