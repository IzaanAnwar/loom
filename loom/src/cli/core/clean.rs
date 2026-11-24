//! `loom clean` (v3, the machine guardian): frees disk from what is safe to remove. Worktrees whose branch merged
//! and that have no changes and no live owner, build folders of worktrees that are gone, and, while no heavy run
//! holds the machine, the Go test cache, the pnpm store's unused packages and Docker's old build cache. It prints
//! what it would remove unless `--apply`; below `clean.auto_below_gb` free disk, `lock run heavy` removes all of it
//! by itself before it waits on disk, and the room hears what it freed.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::Serialize;

use crate::cli::app::{App, Out};
use crate::domain::model::*;
use crate::domain::ops::{self, settings};
use crate::error::Result;
use crate::store::{PrQuery, Reader};

#[derive(Debug, clap::Args)]
pub struct CleanArgs {
    /// Remove them; without it, only list what would go.
    #[arg(long)]
    pub apply: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Item {
    /// worktree, build, cache.
    pub kind: &'static str,
    pub what: String,
    pub bytes: u64,
    pub why: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Report {
    pub applied: bool,
    pub items: Vec<Item>,
    pub freed_bytes: u64,
}

fn expand(p: &str) -> PathBuf {
    match p.strip_prefix("~/") {
        Some(rest) => PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(rest),
        None => PathBuf::from(p),
    }
}

fn run(dir: Option<&Path>, prog: &str, args: &[&str]) -> Option<String> {
    let mut c = Command::new(prog);
    c.args(args).stdin(Stdio::null()).stderr(Stdio::null());
    if let Some(d) = dir {
        c.current_dir(d);
    }
    let out = c.output().ok().filter(|o| o.status.success())?;
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Bytes under `p` (`du -sk`), never following links.
fn size(p: &Path) -> u64 {
    run(None, "du", &["-skP", &p.to_string_lossy()])
        .and_then(|o| o.split_whitespace().next()?.parse::<u64>().ok())
        .map_or(0, |k| k * 1024)
}

fn idle_for(p: &Path) -> Option<std::time::Duration> {
    std::fs::symlink_metadata(p).ok()?.modified().ok()?.elapsed().ok()
}

/// What is safe to remove now.
pub fn plan(r: &dyn Reader, ctx: &ops::Ctx) -> Result<Vec<Item>> {
    let mut items = Vec::new();
    let worktrees = expand(&settings::get(r, ctx.cfg, "clean.worktrees")?);
    let builds = expand(&settings::get(r, ctx.cfg, "scheduler.target_root")?);
    let claims = r.claims(None)?;
    let mut names = std::collections::BTreeSet::new();
    if worktrees.is_dir() {
        for entry in std::fs::read_dir(&worktrees).into_iter().flatten().flatten() {
            let dir = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&dir) else { continue };
            if !meta.is_dir() || !dir.join(".git").exists() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            names.insert(name.clone());
            let Some(branch) = run(Some(&dir), "git", &["rev-parse", "--abbrev-ref", "HEAD"]) else { continue };
            let dirty = run(Some(&dir), "git", &["status", "--porcelain"]).is_none_or(|s| !s.is_empty());
            let held = claims.iter().any(|c| c.kind == ClaimKind::Branch && c.target == branch);
            let prs = r.prs(&PrQuery { branch: Some(branch.clone()), ..Default::default() })?;
            let merged = prs.iter().any(|p| p.state == PrState::Merged) && prs.iter().all(|p| p.state != PrState::Open);
            if merged && !dirty && !held {
                items.push(Item {
                    kind: "worktree",
                    what: dir.display().to_string(),
                    bytes: size(&dir),
                    why: format!("{branch} merged, no changes, nobody holds it"),
                    error: None,
                });
                names.remove(&name);
            }
        }
    }
    let idle = settings::duration(r, ctx.cfg, "clean.build_idle")?.min(ORPHAN_QUIET);
    let going: std::collections::BTreeSet<String> = items
        .iter()
        .filter(|i| i.kind == "worktree")
        .filter_map(|i| Path::new(&i.what).file_name().map(|n| n.to_string_lossy().into_owned()))
        .collect();
    if builds.is_dir() && builds != worktrees {
        for entry in std::fs::read_dir(&builds).into_iter().flatten().flatten() {
            let dir = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            let is_dir = std::fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir());
            let removed = going.contains(&name);
            let gone = removed || (!names.contains(&name) && !worktrees.join(&name).exists());
            if is_dir && !name.starts_with('.') && gone && (removed || idle_for(&dir).is_some_and(|d| d >= idle)) {
                let why = if removed { "its worktree goes too" } else { "its worktree is gone" };
                items.push(Item {
                    kind: "build",
                    what: dir.display().to_string(),
                    bytes: size(&dir),
                    why: format!("{why} ({name})"),
                    error: None,
                });
            }
        }
    }
    let quiet = ops::lock::held(r, "heavy", ctx.now)?.is_empty();
    if quiet {
        if let Some(go) = run(None, "go", &["env", "GOCACHE"]).filter(|p| !p.is_empty()) {
            items.push(Item {
                kind: "cache",
                what: "go test cache".into(),
                bytes: 0,
                why: format!("{go}, rebuilt on demand"),
                error: None,
            });
        }
        if run(None, "pnpm", &["--version"]).is_some() {
            items.push(Item {
                kind: "cache",
                what: "pnpm store".into(),
                bytes: 0,
                why: "packages no project uses".into(),
                error: None,
            });
        }
        if run(None, "docker", &["info", "--format", "{{.ServerVersion}}"]).is_some() {
            items.push(Item {
                kind: "cache",
                what: "docker build cache".into(),
                bytes: 0,
                why: "older than 3 days".into(),
                error: None,
            });
        }
    }
    Ok(items)
}

fn remove(item: &mut Item) {
    let ok = match (item.kind, item.what.as_str()) {
        ("worktree", dir) => run(None, "git", &["-C", dir, "worktree", "remove", dir]).is_some(),
        ("build", dir) => std::fs::remove_dir_all(dir).is_ok(),
        (_, "go test cache") => run(None, "go", &["clean", "-testcache"]).is_some(),
        (_, "pnpm store") => run(None, "pnpm", &["store", "prune"]).is_some(),
        (_, "docker build cache") => {
            run(None, "docker", &["builder", "prune", "-f", "--filter", "until=72h"]).is_some()
        }
        _ => false,
    };
    if !ok {
        item.error = Some("not removed".into());
        item.bytes = 0;
    }
}

pub fn clean(app: &mut App, apply: bool) -> Result<Report> {
    let mut items = app.read(plan)?;
    if apply {
        let before = crate::host::facts(&crate::server::machine::work_dir(&app.cfg)).disk_free_bytes;
        items.iter_mut().for_each(remove);
        let after = crate::host::facts(&crate::server::machine::work_dir(&app.cfg)).disk_free_bytes;
        let freed =
            after.zip(before).map(|(a, b)| a.saturating_sub(b)).unwrap_or_else(|| items.iter().map(|i| i.bytes).sum());
        return Ok(Report { applied: true, freed_bytes: freed, items });
    }
    let freed_bytes = items.iter().map(|i| i.bytes).sum();
    Ok(Report { applied: false, items, freed_bytes })
}

/// A build folder whose worktree is gone is removed once it has been quiet this long (CER-323: a 2.5 GB orphan sat
/// for days under the old 3-day rule), so a build started a moment ago is never pulled from under it.
const ORPHAN_QUIET: std::time::Duration = std::time::Duration::from_secs(15 * 60);

pub fn gb(b: u64) -> String {
    format!("{:.1} GB", b as f64 / 1e9)
}

pub fn text(r: &Report) -> String {
    if r.items.is_empty() {
        return "Nothing to clean: no merged worktrees, orphaned build folders or idle caches.".into();
    }
    let mut lines: Vec<String> = r
        .items
        .iter()
        .map(|i| {
            let size = if i.bytes > 0 { format!(" ({})", gb(i.bytes)) } else { String::new() };
            let err = i.error.as_deref().map(|e| format!(" — {e}")).unwrap_or_default();
            format!("{:<8} {}{size}: {}{err}", i.kind, i.what, i.why)
        })
        .collect();
    lines.push(if r.applied {
        format!("Freed {}.", gb(r.freed_bytes))
    } else {
        format!("Would free at least {}. next: `loom clean --apply`", gb(r.freed_bytes))
    });
    lines.join("\n")
}

pub fn run_cmd(app: &mut App, a: CleanArgs) -> Result<Out> {
    let report = clean(app, a.apply)?;
    if a.apply && report.freed_bytes > 0 {
        tell_room(app, &report);
    }
    let t = text(&report);
    Out::new(&report, t)
}

/// The room hears what was freed.
pub fn tell_room(app: &mut App, r: &Report) {
    let what: Vec<String> = r
        .items
        .iter()
        .filter(|i| i.error.is_none())
        .map(|i| i.what.rsplit('/').next().unwrap_or(&i.what).to_string())
        .collect();
    let text = format!("loom clean freed {} ({})", gb(r.freed_bytes), what.join(", "));
    let p = ops::msg::Post { kind: ops::msg::Kind::Fyi, to: Some("all".into()), text, ..Default::default() };
    if let Err(e) = app.write(Source::Cli, |tx, ctx| {
        ops::msg::post(tx, &ops::Ctx { session_id: None, run_id: None, ..ctx.clone() }, &p)
    }) {
        eprintln!("loom: could not tell the room what was freed: {e}");
    }
}

/// Before a heavy run (CER-484): below `clean.auto_below_gb` free, everything `loom clean` calls safe goes (merged
/// worktrees, orphaned build folders, idle caches while no heavy run holds the machine) before the run is made to
/// wait on disk, and the room hears it. True when something was removed, so the caller measures again.
pub fn auto(app: &mut App, disk_free: Option<u64>) -> bool {
    let below = app.read(|r, ctx| settings::count(r, ctx.cfg, "clean.auto_below_gb")).unwrap_or(0);
    if disk_free.is_none_or(|b| b >= below * 1_000_000_000) {
        return false;
    }
    match clean(app, true) {
        Ok(r) if r.items.iter().any(|i| i.error.is_none()) => {
            eprintln!("loom: free disk was low; {}", text(&r).lines().last().unwrap_or_default());
            tell_room(app, &r);
            true
        }
        Ok(_) => false,
        Err(e) => {
            eprintln!("loom: the automatic clean failed: {e}");
            false
        }
    }
}
