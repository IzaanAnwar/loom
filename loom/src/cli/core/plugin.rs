//! Every Claude config dir, and the Codex home, runs the plugin this binary was built with. `loom plugin
//! status` lists each dir's installed version, `loom plugin update` updates the stale ones (the install runs it), and
//! SessionStart tells a session whose plugin is older than the binary how to fix it.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::Serialize;
use serde_json::Value;

use crate::cli::app::{App, Out};
use crate::domain::runtime;
use crate::error::Result;

const PLUGIN_JSON: &str = include_str!("../../../../.claude-plugin/plugin.json");
const MARKETPLACE_JSON: &str = include_str!("../../../../.claude-plugin/marketplace.json");
#[cfg(test)]
const CODEX_PLUGIN_JSON: &str = include_str!("../../../../.codex-plugin/plugin.json");
#[cfg(test)]
const CODEX_MARKETPLACE_JSON: &str = include_str!("../../../../.agents/plugins/marketplace.json");

fn field(json: &str, key: &str) -> Option<String> {
    serde_json::from_str::<Value>(json).ok()?.get(key)?.as_str().map(str::to_string)
}

/// The plugin's name, as its manifest says.
fn name() -> String {
    field(PLUGIN_JSON, "name").unwrap_or_else(|| "loom".into())
}

/// The marketplace the plugin is installed from, as its manifest says.
fn marketplace() -> String {
    field(MARKETPLACE_JSON, "name").unwrap_or_else(|| "loom".into())
}

/// The plugin version this binary was built with.
pub fn built() -> String {
    serde_json::from_str::<Value>(PLUGIN_JSON)
        .ok()
        .and_then(|v| v.get("version")?.as_str().map(str::to_string))
        .unwrap_or_default()
}

fn parts(v: &str) -> Vec<u64> {
    v.split(['.', '-']).map(|p| p.parse().unwrap_or(0)).collect()
}

pub fn older(have: &str, want: &str) -> bool {
    parts(have) < parts(want)
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ConfigDir {
    pub dir: String,
    /// The installed version; None when the plugin isn't installed there.
    pub version: Option<String>,
    /// An older name of the plugin (`[plugin] legacy`) still installed there.
    pub legacy: Option<String>,
    /// Older than this binary's plugin, only under an older name, or (Codex) from another source than Claude's.
    pub stale: bool,
    /// The runtime the dir belongs to, by its process name (`claude`, `codex`).
    pub runtime: &'static str,
}

/// What is wrong with an installed version that needs an update.
pub fn why_stale(version: &str) -> String {
    let want = built();
    if older(version, &want) { format!("older than {want}") } else { "from another source than Claude's".into() }
}

/// `~/.claude` and every `~/.claude-*` that has an installed-plugins list.
pub fn config_dirs() -> Vec<PathBuf> {
    let home = PathBuf::from(std::env::var("HOME").unwrap_or_default());
    let mut out: Vec<PathBuf> = std::fs::read_dir(&home)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(".claude"))
        .map(|e| e.path())
        .filter(|p| p.join("plugins/installed_plugins.json").is_file())
        .collect();
    out.sort();
    out
}

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

/// The newest installed version of `key` (`name@marketplace`) in a config dir.
fn installed(dir: &Path, key: &str) -> Option<String> {
    read_json(&dir.join("plugins/installed_plugins.json"))?
        .get("plugins")?
        .get(key)?
        .as_array()?
        .iter()
        .filter_map(|i| i.get("version")?.as_str())
        .max_by(|a, b| parts(a).cmp(&parts(b)))
        .map(str::to_string)
}

/// The plugin version installed in one config dir, if any.
pub fn version_in(dir: &Path) -> Option<String> {
    installed(dir, &format!("{}@{}", name(), marketplace()))
}

/// The Codex home (`CODEX_HOME`, else `~/.codex`) when Codex keeps one here.
fn codex_home() -> Option<PathBuf> {
    let home = std::env::var_os(runtime::CODEX.config_dir_var)
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(runtime::CODEX.config_dir?)))?;
    home.is_dir().then_some(home)
}

/// The newest plugin version Codex installed: its plugin cache keeps a folder per version.
fn codex_installed(home: &Path) -> Option<String> {
    std::fs::read_dir(home.join("plugins/cache").join(marketplace()).join(name()))
        .ok()?
        .flatten()
        .filter(|e| e.path().join(".codex-plugin/plugin.json").is_file())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .max_by(|a, b| parts(a).cmp(&parts(b)))
}

pub fn status(legacy: &[String]) -> Vec<ConfigDir> {
    let want = built();
    let key = format!("{}@{}", name(), marketplace());
    let mut dirs: Vec<ConfigDir> = config_dirs()
        .into_iter()
        .map(|d| {
            let version = installed(&d, &key);
            let legacy = legacy.iter().find(|l| installed(&d, l).is_some()).cloned();
            let stale = version.as_deref().map_or(legacy.is_some(), |v| older(v, &want));
            let runtime = runtime::CLAUDE_CODE.process;
            ConfigDir { dir: d.display().to_string(), version, legacy, stale, runtime }
        })
        .collect();
    dirs.extend(codex_home().map(|h| {
        let version = codex_installed(&h);
        let moved = || claude_source().is_some_and(|src| !codex_source(&h).is_some_and(|have| same_source(&have, &src)));
        let stale = version.as_deref().is_some_and(|v| older(v, &want) || moved());
        ConfigDir { dir: h.display().to_string(), version, legacy: None, stale, runtime: runtime::CODEX.process }
    }));
    dirs
}

/// What `claude plugin marketplace add` takes for a marketplace this config dir knows: a GitHub repo, a path or a URL.
fn marketplace_source(dir: &Path, marketplace: &str) -> Option<String> {
    let src = read_json(&dir.join("plugins/known_marketplaces.json"))?.get(marketplace)?.get("source")?.clone();
    let field = |k: &str| src.get(k).and_then(Value::as_str).map(str::to_string);
    match src.get("source")?.as_str()? {
        "github" => field("repo"),
        "directory" => field("path"),
        _ => field("url"),
    }
}

/// Where the Claude config dirs have the marketplace from.
fn claude_source() -> Option<String> {
    config_dirs().iter().find_map(|d| marketplace_source(d, &marketplace()))
}

/// Where Codex has the marketplace from, as its config records it.
fn codex_source(home: &Path) -> Option<String> {
    let config: toml::Value = toml::from_str(&std::fs::read_to_string(home.join("config.toml")).ok()?).ok()?;
    config.get("marketplaces")?.get(marketplace())?.get("source")?.as_str().map(str::to_string)
}

/// Claude names a GitHub repo `owner/repo`; Codex may keep its URL.
fn same_source(a: &str, b: &str) -> bool {
    let plain = |s: &str| s.trim_start_matches("https://github.com/").trim_end_matches('/').trim_end_matches(".git").to_string();
    plain(a) == plain(b)
}

fn remove_legacy_hint(key: &str) -> String {
    let market = key.split_once('@').map_or(key, |(_, m)| m);
    format!(
        "once every session there has restarted, remove the old plugin: `claude plugin uninstall {key}` and `claude plugin marketplace remove {market}`"
    )
}

/// Runs a runtime's own CLI (`claude`, `codex`) on one of its config dirs.
fn cli(runtime: &str, dir: &Path, args: &[&str]) -> bool {
    let var = runtime::ALL.iter().find(|r| r.process == runtime).map_or("CLAUDE_CONFIG_DIR", |r| r.config_dir_var);
    Command::new(runtime)
        .args(args)
        .env(var, dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

#[derive(Debug, clap::Subcommand)]
pub enum PluginCmd {
    /// The plugin version in each Claude config dir and the Codex home against this binary's.
    Status,
    /// Update the plugin in every config dir where it is older, and install it in the Codex home (`--all`: in every
    /// Claude config dir too).
    Update {
        #[arg(long)]
        all: bool,
    },
}

pub fn run(app: &mut App, cmd: PluginCmd) -> Result<Out> {
    let want = built();
    let legacy = app.cfg.plugin.legacy.clone();
    match cmd {
        PluginCmd::Status => {
            let dirs = status(&legacy);
            let lines: Vec<String> = dirs
                .iter()
                .map(|d| {
                    let line = match (&d.version, d.stale) {
                        (None, _) if d.legacy.is_some() => {
                            format!("{}: only under its old name: `loom plugin update`", d.dir)
                        }
                        (None, _) => format!("{}: not installed", d.dir),
                        (Some(v), true) => format!("{}: {v}, {}: `loom plugin update`", d.dir, why_stale(v)),
                        (Some(v), false) => format!("{}: {v} ✓", d.dir),
                    };
                    match (&d.version, &d.legacy) {
                        (Some(_), Some(l)) => format!("{line}; {}", remove_legacy_hint(l)),
                        _ => line,
                    }
                })
                .collect();
            Out::new(&dirs, lines.join("\n"))
        }
        PluginCmd::Update { all } => {
            let mut done = Vec::new();
            let plugin = format!("{}@{}", name(), marketplace());
            let codex = runtime::CODEX.process;
            let due = |d: &ConfigDir| d.stale || (d.version.is_none() && (all || d.runtime == codex));
            for d in status(&legacy).into_iter().filter(due) {
                let dir = PathBuf::from(&d.dir);
                if d.runtime == codex {
                    let ok = update_codex(&dir, &plugin);
                    done.push(serde_json::json!({"dir": d.dir, "from": d.version, "ok": ok, "runtime": codex}));
                    continue;
                }
                let claude = |args: &[&str]| cli(runtime::CLAUDE_CODE.process, &dir, args);
                let verb = if d.version.is_some() { "update" } else { "install" };
                // A dir with only the old name has no marketplace for the new one yet: add it from the old one's
                // source. The old plugin stays installed, so its running sessions keep their hooks, and is disabled
                // so new sessions load only the new one; a session that still loads both runs only the new hooks
                // (legacy_stands_down).
                let added = match (&d.version, &d.legacy) {
                    (None, Some(old)) => old
                        .split_once('@')
                        .and_then(|(_, m)| marketplace_source(&dir, m))
                        .is_some_and(|src| claude(&["plugin", "marketplace", "add", &src])),
                    _ => claude(&["plugin", "marketplace", "update", &marketplace()]),
                };
                let mut ok = added && claude(&["plugin", verb, &plugin]);
                if ok && let Some(old) = &d.legacy {
                    ok = switched_off(&dir, old) || claude(&["plugin", "disable", old]);
                }
                done.push(serde_json::json!({"dir": d.dir, "from": d.version, "legacy": d.legacy, "ok": ok}));
            }
            let text = if done.is_empty() {
                format!("Every config dir runs {want} or newer.")
            } else {
                let lines: Vec<String> = done
                    .iter()
                    .map(|d| {
                        let dir = d["dir"].as_str().unwrap_or("");
                        match (d["ok"] == true, d["legacy"].as_str()) {
                            (false, _) => format!("{dir}: update failed"),
                            (true, _) if d["runtime"] == codex => format!(
                                "{dir}: updated; in Codex, trust loom's hooks once (`/hooks`, or Settings > Hooks in \
                                 the app), then restart its sessions"
                            ),
                            (true, Some(old)) => {
                                format!("{dir}: {plugin} installed (restart its sessions); {}", remove_legacy_hint(old))
                            }
                            (true, None) => format!("{dir}: updated (restart its sessions)"),
                        }
                    })
                    .collect();
                lines.join("\n")
            };
            Out::new(&done, text)
        }
    }
}

/// A plugin the dir's settings already switch off; `claude plugin disable` fails on one.
fn switched_off(dir: &Path, key: &str) -> bool {
    read_json(&dir.join("settings.json")).is_some_and(|s| s["enabledPlugins"][key] == false)
}

/// Codex installs the plugin from the same marketplace the Claude config dirs know (a GitHub repo or a path): the
/// marketplace is added (a no-op when it is there), refreshed when it is a Git one, and the plugin installed anew.
/// Codex refuses to add a marketplace it has from another source, so that one is removed first. When the move fails, the
/// old one is put back if it can be reached; either way Codex isn't on the new source, so the next update tries again.
/// Codex runs a new or changed plugin's hooks only once they are trusted in it (`/hooks`).
fn update_codex(home: &Path, plugin: &str) -> bool {
    let Some(src) = claude_source() else { return false };
    let codex = |args: &[&str]| cli(runtime::CODEX.process, home, args);
    let add = |src: &str| codex(&["plugin", "marketplace", "add", src]);
    let old = codex_source(home).filter(|have| !same_source(have, &src));
    let remove = || codex(&["plugin", "marketplace", "remove", &marketplace()]);
    if old.is_some() && !remove() {
        return false;
    }
    let added = add(&src);
    if added {
        codex(&["plugin", "marketplace", "upgrade", &marketplace()]);
        if codex(&["plugin", "add", plugin]) {
            return true;
        }
    }
    if let Some(old) = &old {
        if added {
            remove();
        }
        add(old);
    }
    false
}

/// A hook run from the plugin under an older name (`[plugin] legacy`) while the current plugin is installed in the
/// same Claude config dir stands down, so a session that loads both runs one set: no doubled failure counts, notes or
/// deliveries.
pub fn legacy_stands_down(cfg: &crate::config::Config) -> bool {
    let Some(root) = std::env::var_os("CLAUDE_PLUGIN_ROOT") else { return false };
    let Some(have) = read_json(&Path::new(&root).join(".claude-plugin/plugin.json"))
        .and_then(|m| m.get("name")?.as_str().map(str::to_string))
    else {
        return false;
    };
    let legacy = cfg.plugin.legacy.iter().any(|l| l.split_once('@').map_or(l.as_str(), |(n, _)| n) == have);
    let dir = match std::env::var_os("CLAUDE_CONFIG_DIR").filter(|d| !d.is_empty()) {
        Some(d) => PathBuf::from(d),
        None => PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".claude"),
    };
    legacy && have != name() && installed(&dir, &format!("{}@{}", name(), marketplace())).is_some()
}

/// For SessionStart: this session's plugin, when older than the binary, with the fix.
pub fn stale_note() -> Option<String> {
    let root = std::env::var_os("CLAUDE_PLUGIN_ROOT")?;
    let manifest = read_json(&Path::new(&root).join(".claude-plugin/plugin.json"))?;
    let have = manifest.get("version")?.as_str()?.to_string();
    let want = built();
    if manifest.get("name").and_then(Value::as_str).is_some_and(|n| n != name()) {
        return Some(format!(
            "loom: this session runs loom's plugin under an older name. Fix: `loom plugin update` (it installs `{}`), \
             then restart this session.",
            name()
        ));
    }
    older(&have, &want).then(|| {
        format!(
            "loom: this session runs plugin {have}, older than loom's {want}, so some hooks are missing. Fix: \
             `loom plugin update`, then restart this session."
        )
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn versions_compare_as_numbers() {
        assert!(super::older("0.9.4", "0.14.24"));
        assert!(super::older("0.14.2", "0.14.24"));
        assert!(!super::older("0.14.24", "0.14.24"));
        assert!(!super::older("1.0.0", "0.14.24"));
        assert!(!super::built().is_empty());
    }

    #[test]
    fn codex_installs_the_same_plugin_from_the_same_marketplace() {
        use super::{CODEX_MARKETPLACE_JSON, CODEX_PLUGIN_JSON, field};
        assert_eq!(field(CODEX_PLUGIN_JSON, "version"), Some(super::built()));
        assert_eq!(field(CODEX_PLUGIN_JSON, "name"), Some(super::name()));
        assert_eq!(field(CODEX_MARKETPLACE_JSON, "name"), Some(super::marketplace()));
    }
}
