//! `loom doctor` for a session outside the terminal (a desktop app, an IDE). loom's hooks fail open by
//! design, so a session whose hooks never run, or run an old plugin, or can't find the binary, shows nothing wrong.
//! Each hook run leaves a mark (meta `hook.ran.<config dir>.<hook>`: when, and how the launcher found the binary);
//! the doctor names the session's settings folder, the plugin version there, each hook's last run and how the
//! binary was found, with the fix for each problem.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::clock::Ts;
use crate::error::Result;
use crate::store::{Reader, Tx};

const RAN: &str = "hook.ran.";
/// A mark is rewritten at most this often per hook and folder: one meta read per hook call otherwise.
const MARK_EVERY_SECS: i64 = 60;
/// The hooks every working session runs within minutes; the others fire only on their own events.
pub const CORE_HOOKS: [&str; 6] = ["session-start", "context", "pre-bash", "pre-read", "post-tool", "stop"];
/// A core hook whose last run is older than this, while another ran since, is reported.
const SILENT_SECS: i64 = 24 * 3600;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HookMark {
    pub at: Ts,
    /// How the hook launcher found loom: `LOOM_BIN`, `path` or `fallback` (`~/.local/bin`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
}

/// The settings folder a Claude process runs under: `CLAUDE_CONFIG_DIR`, else the `.claude*` folder its transcript
/// lives in, else the default `~/.claude`. The name only (`.claude`, `.claude-work`), as `session.account` keeps it.
pub fn folder_name(config_dir: Option<&str>, transcript: Option<&str>) -> String {
    if let Some(d) = config_dir.map(str::trim).filter(|d| !d.is_empty()) {
        return Path::new(d.trim_end_matches('/')).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    }
    transcript
        .and_then(|t| t.split_once("/projects/"))
        .and_then(|(d, _)| d.rsplit('/').next())
        .filter(|n| n.starts_with(".claude"))
        .map(str::to_string)
        .unwrap_or_else(|| ".claude".into())
}

fn key(folder: &str, hook: &str) -> String {
    format!("{RAN}{folder}.{hook}")
}

fn clean_via(via: Option<&str>) -> Option<String> {
    via.filter(|v| matches!(*v, "env" | "path" | "fallback")).map(str::to_string)
}

/// Whether `hook`'s mark under `folder` is due: none yet, a minute old, or the binary found another way.
pub fn due(r: &dyn Reader, folder: &str, hook: &str, via: Option<&str>, now: Ts) -> Result<bool> {
    let last: Option<HookMark> = r.meta(&key(folder, hook))?.and_then(|v| serde_json::from_str(&v).ok());
    Ok(!last.is_some_and(|m| now.secs_since(m.at) < MARK_EVERY_SECS && m.via == clean_via(via)))
}

/// Records that `hook` ran under `folder`, at most once a minute.
pub fn mark(tx: &mut dyn Tx, folder: &str, hook: &str, via: Option<&str>, now: Ts) -> Result<()> {
    if !due(&*tx, folder, hook, via, now)? {
        return Ok(());
    }
    tx.set_meta(&key(folder, hook), &serde_json::to_string(&HookMark { at: now, via: clean_via(via) })?)
}

/// Each hook's last run under `folder`, by hook name.
pub fn marks(r: &dyn Reader, folder: &str) -> Result<Vec<(String, HookMark)>> {
    let prefix = format!("{RAN}{folder}.");
    Ok(r.meta_prefix(&prefix)?
        .into_iter()
        .filter_map(|(k, v)| Some((k.strip_prefix(&prefix)?.to_string(), serde_json::from_str(&v).ok()?)))
        .collect())
}

/// One hook as the doctor reports it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct HookRun {
    pub hook: String,
    pub last: Option<Ts>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
}

/// What the doctor found about the session's setup.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Setup {
    /// The settings folder, its full path, and where that came from.
    pub folder: String,
    pub folder_path: String,
    pub folder_from: String,
    /// The plugin installed there, and the one this binary was built with.
    pub plugin: Option<String>,
    pub plugin_built: String,
    pub hooks: Vec<HookRun>,
    /// This binary, and the `loom` the shell's PATH finds (None: not on PATH).
    pub binary: String,
    pub on_path: Option<String>,
    /// Each problem with its fix.
    pub problems: Vec<String>,
}

/// The first executable `loom` along `path` (a PATH value).
pub fn on_path(path: &str) -> Option<PathBuf> {
    program_on(path, "loom")
}

/// The first executable `program` along `path` (a PATH value).
pub fn program_on(path: &str, program: &str) -> Option<PathBuf> {
    std::env::split_paths(path).map(|d| d.join(crate::sys::exe_name(program))).find(|p| crate::sys::executable(p))
}

/// The doctor's setup check for a caller whose settings folder is `folder` (found `from`), with `home` and `path`
/// as the caller's environment has them.
pub fn check(r: &dyn Reader, now: Ts, folder: &str, from: &str, home: &Path, path: &str) -> Result<Setup> {
    let folder_path = home.join(folder);
    let plugin = super::plugin::version_in(&folder_path);
    let built = super::plugin::built();
    let ran = marks(r, folder)?;
    let mut hooks: Vec<HookRun> = CORE_HOOKS
        .iter()
        .map(|h| {
            let m = ran.iter().find(|(n, _)| n == h).map(|(_, m)| m.clone());
            HookRun { hook: h.to_string(), last: m.as_ref().map(|m| m.at), via: m.and_then(|m| m.via) }
        })
        .collect();
    for (n, m) in ran.iter().filter(|(n, _)| !CORE_HOOKS.contains(&n.as_str())) {
        hooks.push(HookRun { hook: n.clone(), last: Some(m.at), via: m.via.clone() });
    }
    let binary = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default();
    let found = on_path(path);
    let mut problems = Vec::new();
    let shown = folder_path.display().to_string();
    match plugin.as_deref() {
        None => problems.push(format!(
            "no loom plugin in {shown}, so no hook runs for sessions there: `CLAUDE_CONFIG_DIR={shown} loom plugin update`, then start a new session"
        )),
        Some(v) if super::plugin::older(v, &built) => problems.push(format!(
            "{shown} runs plugin {v}, older than this binary's {built}: `loom plugin update`, then start a new session"
        )),
        Some(_) => {}
    }
    let newest = hooks.iter().filter_map(|h| h.last).max();
    match newest {
        None if plugin.is_some() => problems.push(format!(
            "no loom hook has ever run under {shown}: the app may use another settings folder (set CLAUDE_CONFIG_DIR to \
             the one it uses) or not run plugin hooks; start a new session there and run `loom doctor` again"
        )),
        _ => {}
    }
    if let Some(newest) = newest {
        for h in hooks.iter().filter(|h| CORE_HOOKS.contains(&h.hook.as_str())) {
            let silent = match h.last {
                None => true,
                Some(t) => newest.secs_since(t) > SILENT_SECS,
            };
            if silent && h.hook != "stop" {
                problems.push(format!(
                    "hook {} has not run under {shown} while others did: `loom plugin update` and restart the session \
                     (an app that runs only some hooks misses what this one records)",
                    h.hook
                ));
            }
        }
        if hooks.iter().any(|h| h.via.as_deref() == Some("fallback")) {
            problems.push(format!(
                "hooks find loom only at the fallback ~/.local/bin/loom: put {} on the PATH the app starts with (or set \
                 LOOM_BIN in its environment) so hooks and agents run the same binary",
                home.join(".local/bin").display()
            ));
        }
    }
    if found.is_none() {
        problems.push(format!(
            "`loom` is not on this PATH, so an agent's `loom` commands fail: add {} to PATH (the shell profile the app \
             reads, e.g. ~/.zprofile), or run `make -C loom install`",
            home.join(".local/bin").display()
        ));
    }
    let _ = now;
    Ok(Setup {
        folder: folder.to_string(),
        folder_path: shown,
        folder_from: from.to_string(),
        plugin,
        plugin_built: built,
        hooks,
        binary,
        on_path: found.map(|p| p.display().to_string()),
        problems,
    })
}

#[cfg(test)]
mod tests {
    use super::folder_name;

    #[test]
    fn the_settings_folder_comes_from_the_env_then_the_transcript() {
        assert_eq!(folder_name(Some("/Users/a/.claude-acme/"), None), ".claude-acme");
        assert_eq!(folder_name(None, Some("/Users/a/.claude-work/projects/x/s.jsonl")), ".claude-work");
        assert_eq!(folder_name(None, Some("/tmp/elsewhere.jsonl")), ".claude");
        assert_eq!(folder_name(Some(""), None), ".claude");
    }
}
