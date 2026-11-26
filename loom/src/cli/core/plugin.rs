//! CER-246: every Claude config dir runs the plugin this binary was built with. `loom plugin status` lists each
//! dir's installed version, `loom plugin update` updates the stale ones (the install runs it), and SessionStart
//! tells a session whose plugin is older than the binary how to fix it.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::Serialize;
use serde_json::Value;

use crate::cli::app::{App, Out};
use crate::error::Result;

const PLUGIN_JSON: &str = include_str!("../../../../.claude-plugin/plugin.json");
const MARKETPLACE_JSON: &str = include_str!("../../../../.claude-plugin/marketplace.json");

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
    /// Older than this binary's plugin, or only under an older name.
    pub stale: bool,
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

pub fn status(legacy: &[String]) -> Vec<ConfigDir> {
    let want = built();
    let key = format!("{}@{}", name(), marketplace());
    config_dirs()
        .into_iter()
        .map(|d| {
            let version = installed(&d, &key);
            let legacy = legacy.iter().find(|l| installed(&d, l).is_some()).cloned();
            let stale = version.as_deref().map_or(legacy.is_some(), |v| older(v, &want));
            ConfigDir { dir: d.display().to_string(), version, legacy, stale }
        })
        .collect()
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

fn remove_legacy_hint(key: &str) -> String {
    let market = key.split_once('@').map_or(key, |(_, m)| m);
    format!(
        "once every session there has restarted, remove the old plugin: `claude plugin uninstall {key}` and `claude plugin marketplace remove {market}`"
    )
}

fn claude(dir: &Path, args: &[&str]) -> bool {
    Command::new("claude")
        .args(args)
        .env("CLAUDE_CONFIG_DIR", dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

#[derive(Debug, clap::Subcommand)]
pub enum PluginCmd {
    /// The plugin version in each Claude config dir against this binary's.
    Status,
    /// Update the plugin in every config dir where it is older (`--all`: also where it is missing).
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
                        (Some(v), true) => format!("{}: {v}, older than {want}: `loom plugin update`", d.dir),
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
            for d in status(&legacy).into_iter().filter(|d| d.stale || (all && d.version.is_none())) {
                let dir = PathBuf::from(&d.dir);
                let verb = if d.version.is_some() { "update" } else { "install" };
                // A dir with only the old name has no marketplace for the new one yet: add it from the old one's
                // source. The old plugin stays installed, so its running sessions keep their hooks, and is disabled
                // so new sessions load only the new one; a session that still loads both runs only the new hooks
                // (legacy_stands_down).
                let added = match (&d.version, &d.legacy) {
                    (None, Some(old)) => old
                        .split_once('@')
                        .and_then(|(_, m)| marketplace_source(&dir, m))
                        .is_some_and(|src| claude(&dir, &["plugin", "marketplace", "add", &src])),
                    _ => claude(&dir, &["plugin", "marketplace", "update", &marketplace()]),
                };
                let mut ok = added && claude(&dir, &["plugin", verb, &plugin]);
                if ok && let Some(old) = &d.legacy {
                    ok = claude(&dir, &["plugin", "disable", old]);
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
}
