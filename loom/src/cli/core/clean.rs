//! `loom clean` (v3, the machine guardian): frees disk from what is safe to remove. Worktrees whose branch merged
//! and that have no changes and no live owner, build folders of worktrees that are gone, loom's own build units that
//! are provably unused (`units`), and, while the machine is quiet (`busy`), the Go test cache, the pnpm store's unused
//! packages and Docker's old build cache. Every external command it runs is stopped after a deadline (`command`). It
//! prints what it would remove unless `--apply`. When a heavy run does not fit, `lock run heavy` frees by itself what
//! loom can prove unused: build units, orphaned build folders and the build output of merged worktrees (never a shared
//! cache, never a worktree), and the room hears what it freed. A worktree is only ever removed by `loom clean
//! --apply`, and never one with uncommitted, untracked or ignored files (caches aside) or commits that are on no
//! remote and in no merged PR.

mod busy;
pub(super) mod cargo;
mod command;
pub(super) mod units;

use std::path::{Path, PathBuf};
use std::time::Duration;

use command::{Ran, cut_words};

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
    /// Names it to `clean.apply`: its `what`, but for build units its worktree and reason too.
    pub id: String,
    /// worktree, build, cache, units, or kept (named to `clean.apply` but no longer safe to remove).
    pub kind: &'static str,
    pub what: String,
    /// Its size before removal.
    pub bytes: u64,
    /// Only part of `bytes` may go: a store's unused packages, a build cache's older entries.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub at_most: bool,
    pub why: String,
    /// The folder a cache lives in, measured before and after its prune.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// What its removal freed, measured; only after `--apply`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub freed_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Why it is left alone this time (a cache while the machine is busy); never removed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skipped: Option<String>,
}

impl Item {
    fn new(kind: &'static str, what: impl Into<String>, bytes: u64, why: impl Into<String>) -> Item {
        let what = what.into();
        Item {
            id: what.clone(),
            kind,
            what,
            bytes,
            at_most: false,
            why: why.into(),
            path: None,
            freed_bytes: None,
            error: None,
            skipped: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Report {
    pub applied: bool,
    pub items: Vec<Item>,
    /// Applied: the sum of what each removal measurably freed. Listed: what the exactly sized items hold.
    pub freed_bytes: u64,
    /// Listed: what the items that free only part of their size could add at most.
    #[serde(skip_serializing_if = "is_zero")]
    pub up_to_bytes: u64,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// `scheduler.target_root` as a folder; an empty path when it is off or can't be resolved.
fn target_root(r: &dyn Reader, cfg: &crate::config::Config) -> Result<PathBuf> {
    let setting = settings::get(r, cfg, "scheduler.target_root")?;
    Ok(super::shared_target::root(&setting).ok().flatten().unwrap_or_default())
}

fn expand(p: &str) -> PathBuf {
    match p.strip_prefix("~/") {
        Some(rest) => PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(rest),
        None => PathBuf::from(p),
    }
}

/// How long `docker info` may take before Docker counts as not answering.
const DOCKER_ANSWER: Duration = Duration::from_secs(5);

fn run(dir: Option<&Path>, prog: &str, args: &[&str]) -> Ran {
    command::run_for(dir, prog, args, command::DEADLINE)
}

/// Bytes under `p` (`du -sk`), never following links.
fn size(p: &Path) -> u64 {
    run(None, "du", &["-skP", &p.to_string_lossy()])
        .ok()
        .and_then(|o| o.split_whitespace().next()?.parse::<u64>().ok())
        .map_or(0, |k| k * 1024)
}

/// Ignored folders a worktree may hold and still be removed: rebuilt on demand, never anyone's work.
const CACHES: &[&str] = &["node_modules", "target", ".svelte-kit", "dist", "build", ".next", ".turbo", "__pycache__"];

/// Why a merged worktree must stay, if anything in it would be lost: uncommitted, untracked or ignored files other
/// than caches, or commits on no remote that no merged PR's head contains.
fn keeps_work(dir: &Path, merged_heads: &[String]) -> Option<String> {
    let status = match run(Some(dir), "git", &["status", "--porcelain", "--ignored", "--untracked-files=all"]) {
        Ran::Done(status) => status,
        Ran::Failed => return Some("git status failed".into()),
        Ran::Cut(after) => return Some(format!("git status {}", cut_words(after))),
    };
    let kept: Vec<&str> = status
        .lines()
        .filter_map(|l| l.get(3..))
        .filter(|path| !path.split('/').any(|part| CACHES.contains(&part)))
        .collect();
    if let Some(first) = kept.first() {
        return Some(format!("{} file(s) not in git or not committed, e.g. {first}", kept.len()));
    }
    let local = run(Some(dir), "git", &["rev-list", "HEAD", "--not", "--remotes"]).ok().unwrap_or_default();
    let shipped = |sha: &str| {
        merged_heads.iter().any(|h| run(Some(dir), "git", &["merge-base", "--is-ancestor", sha, h]).ok().is_some())
    };
    let unpushed = local.lines().filter(|sha| !shipped(sha)).count();
    (unpushed > 0).then(|| format!("{unpushed} commit(s) on no remote and in no merged PR"))
}

/// What is safe to remove now: worktrees too only for an explicit `loom clean`, never the automatic one.
pub fn plan(r: &dyn Reader, ctx: &ops::Ctx) -> Result<Vec<Item>> {
    plan_with(r, ctx, true)
}

/// A branch is done when a PR of it merged and none of it is open, and no session holds it.
pub(super) fn branch_done(r: &dyn Reader, branch: &str) -> Result<bool> {
    let held = r.claims(None)?.iter().any(|c| c.kind == ClaimKind::Branch && c.target == branch);
    let prs = r.prs(&PrQuery { branch: Some(branch.to_string()), ..Default::default() })?;
    let merged = prs.iter().any(|p| p.state == PrState::Merged) && prs.iter().all(|p| p.state != PrState::Open);
    Ok(merged && !held)
}

fn plan_with(r: &dyn Reader, ctx: &ops::Ctx, worktrees_too: bool) -> Result<Vec<Item>> {
    let mut items = Vec::new();
    let worktrees = expand(&settings::get(r, ctx.cfg, "clean.worktrees")?);
    let builds = target_root(r, ctx.cfg)?;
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
            let Some(branch) = run(Some(&dir), "git", &["rev-parse", "--abbrev-ref", "HEAD"]).ok() else { continue };
            if !worktrees_too {
                continue;
            }
            let held = claims.iter().any(|c| c.kind == ClaimKind::Branch && c.target == branch);
            let prs = r.prs(&PrQuery { branch: Some(branch.clone()), ..Default::default() })?;
            let merged = prs.iter().any(|p| p.state == PrState::Merged) && prs.iter().all(|p| p.state != PrState::Open);
            if !merged || held {
                continue;
            }
            let heads: Vec<String> =
                prs.iter().filter(|p| p.state == PrState::Merged).filter_map(|p| p.head_sha.clone()).collect();
            if let Some(why) = keeps_work(&dir, &heads) {
                crate::errln!("loom clean: keeps {} ({branch} merged, but {why})", dir.display());
                continue;
            }
            {
                let why = format!("{branch} merged, no changes, nobody holds it");
                items.push(Item::new("worktree", dir.display().to_string(), size(&dir), why));
                names.remove(&name);
            }
        }
    }
    let going: std::collections::BTreeSet<String> = items
        .iter()
        .filter(|i| i.kind == "worktree")
        .filter_map(|i| Path::new(&i.what).file_name().map(|n| n.to_string_lossy().into_owned()))
        .collect();
    let gone = gone_worktrees(r)?;
    if builds.is_dir() && builds != worktrees {
        for entry in std::fs::read_dir(&builds).into_iter().flatten().flatten() {
            let dir = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || !std::fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir()) {
                continue;
            }
            let removed = going.contains(&name);
            let builders = builders(&dir);
            let gone_here =
                if builders.is_empty() { gone.contains(&name) } else { builders.iter().all(|b| !b.exists()) };
            let orphan = removed || (gone_here && !names.contains(&name) && !worktrees.join(&name).exists());
            if !orphan {
                continue;
            }
            if let Some(why) = in_use(&dir) {
                if worktrees_too {
                    crate::errln!("loom clean: keeps {} (orphaned, but {why})", dir.display());
                }
                continue;
            }
            let why = if removed { "its worktree goes too" } else { "its worktree is gone" };
            items.push(Item::new("build", dir.display().to_string(), size(&dir), format!("{why} ({name})")));
        }
    }
    // Shared caches are the user's, not loom's: only an explicit `loom clean` touches them, and only while the machine
    // is quiet. A lease whose command has not started (this run's own, waiting on disk) is not a build in progress.
    if worktrees_too {
        let leased = ops::lock::held(r, "heavy", ctx.now)?.iter().any(|l| l.child_pid.is_some());
        let busy = if leased { Some("a heavy run holds the lock".to_string()) } else { busy::heavy_run(ctx.cfg) };
        items.extend(caches(busy));
    }
    Ok(items)
}

const GO: &str = "go build cache";
const PNPM: &str = "pnpm store";
const DOCKER: &str = "docker build cache";

fn cache(what: &str, why: impl Into<String>) -> Item {
    Item::new("cache", what, 0, why)
}

fn skip(mut item: Item, why: String) -> Item {
    item.skipped = Some(why);
    item
}

/// A cache with the folder it lives in and that folder's size now.
fn sized(mut item: Item, dir: &str, at_most: bool) -> Item {
    item.bytes = size(Path::new(dir));
    item.path = Some(dir.to_string());
    item.at_most = at_most;
    item
}

/// The machine-wide caches, pruned only while the machine is quiet (`busy` is None); one left alone (the machine
/// is busy, or its tool hangs on the probe) is noted as skipped.
fn caches(busy: Option<String>) -> Vec<Item> {
    let go = cache(GO, "rebuilt on demand by the next build");
    let pnpm = cache(PNPM, "packages no project uses");
    let mut items = Vec::new();
    if let Some(why) = &busy {
        let installed = [("go", go), ("pnpm", pnpm)].into_iter().filter(|(tool, _)| command::on_path(tool).is_some());
        items.extend(installed.map(|(_, item)| skip(item, why.clone())));
    } else {
        match run(None, "go", &["env", "GOCACHE"]) {
            // `off` when the cache is turned off: nothing to free.
            Ran::Done(dir) if !dir.is_empty() && dir != "off" => items.push(sized(go, &dir, false)),
            Ran::Cut(after) => items.push(skip(go, format!("`go env` {}", cut_words(after)))),
            _ => {}
        }
        match run(None, "pnpm", &["--version"]) {
            Ran::Done(_) => items.push(match run(None, "pnpm", &["store", "path"]) {
                Ran::Done(dir) if !dir.is_empty() => sized(pnpm, &dir, true),
                _ => pnpm,
            }),
            Ran::Cut(after) => items.push(skip(pnpm, format!("`pnpm --version` {}", cut_words(after)))),
            Ran::Failed => {}
        }
    }
    items.extend(docker_cache(busy));
    items
}

/// Docker's old build cache, when Docker is installed. It is pruned only while no heavy run or container build is
/// going and `docker info` answers within `DOCKER_ANSWER`; otherwise it is noted as skipped.
fn docker_cache(busy: Option<String>) -> Option<Item> {
    command::on_path("docker")?;
    let mut item = cache(DOCKER, "older than 3 days");
    if let Some(why) = busy.or_else(busy::container_build_going) {
        return Some(skip(item, why));
    }
    match command::run_for(None, "docker", &["info", "--format", "{{.ServerVersion}}"], DOCKER_ANSWER) {
        Ran::Done(_) => {
            let format = "{{.Type}}\t{{.Reclaimable}}";
            let df = command::run_for(None, "docker", &["system", "df", "--format", format], DOCKER_ANSWER);
            item.bytes = df.ok().as_deref().and_then(build_cache_reclaimable).unwrap_or(0);
            item.at_most = true;
            Some(item)
        }
        Ran::Cut(after) => Some(skip(item, format!("`docker info` {}", cut_words(after)))),
        Ran::Failed => None,
    }
}

/// The build cache's reclaimable size from `docker system df` rows (`Build Cache\t1.2GB (40%)`).
fn build_cache_reclaimable(rows: &str) -> Option<u64> {
    let row = rows.lines().find_map(|l| l.strip_prefix("Build Cache"))?;
    docker_size(row.split_whitespace().next()?)
}

/// What `docker builder prune` says it reclaimed (`Total:\t1.2GB`, or `Total reclaimed space: 1.2GB`).
fn docker_reclaimed(out: &str) -> u64 {
    out.lines()
        .filter(|l| l.trim_start().starts_with("Total"))
        .find_map(|l| docker_size(l.trim_end().rsplit(|c: char| c.is_whitespace() || c == ':').next()?))
        .unwrap_or(0)
}

/// A size as Docker prints it: `0B`, `512kB`, `1.2GB` (powers of 1000).
fn docker_size(text: &str) -> Option<u64> {
    let split = text.find(|c: char| !(c.is_ascii_digit() || c == '.'))?;
    let (number, unit) = text.split_at(split);
    let scale = match unit.to_ascii_lowercase().as_str() {
        "b" => 1.0,
        "kb" => 1e3,
        "mb" => 1e6,
        "gb" => 1e9,
        "tb" => 1e12,
        _ => return None,
    };
    Some((number.parse::<f64>().ok()? * scale) as u64)
}

fn remove(item: &mut Item, cfg: &crate::config::Config) {
    if item.skipped.is_some() {
        return;
    }
    if let Some(why) = command::refused() {
        item.error = Some(format!("not removed: {why}"));
        item.bytes = 0;
        return;
    }
    // The machine may have got busy since the plan.
    if item.kind == "cache" {
        let busy = if item.what == DOCKER { busy::container_busy(cfg) } else { busy::heavy_run(cfg) };
        if let Some(why) = busy {
            item.skipped = Some(why);
            return;
        }
    }
    let ran = match (item.kind, item.what.as_str()) {
        ("worktree", dir) => run(None, "git", &["-C", dir, "worktree", "remove", dir]),
        ("build", dir) => {
            if std::fs::remove_dir_all(dir).is_ok() {
                Ran::Done(String::new())
            } else {
                Ran::Failed
            }
        }
        (_, GO) => command::prune("go", &["clean", "-cache"]),
        (_, PNPM) => command::prune("pnpm", &["store", "prune"]),
        (_, DOCKER) => command::prune("docker", &["builder", "prune", "-f", "--filter", "until=72h"]),
        _ => Ran::Failed,
    };
    let error = match ran {
        Ran::Done(out) => {
            item.freed_bytes = Some(freed(item, &out));
            return;
        }
        Ran::Failed => "not removed".to_string(),
        Ran::Cut(after) => format!("not removed: it {}", cut_words(after)),
    };
    item.error = Some(error);
    item.bytes = 0;
}

/// What a removal freed, measured on disk: its folder's size before less what is left of it. Docker's cache lives
/// in its own VM, so there it is what the prune says it reclaimed.
fn freed(item: &Item, out: &str) -> u64 {
    let left = match (item.kind, &item.path) {
        ("worktree" | "build", _) => size_if_there(Path::new(&item.what)),
        (_, Some(dir)) => size_if_there(Path::new(dir)),
        _ if item.what == DOCKER => return docker_reclaimed(out),
        _ => return 0,
    };
    item.bytes.saturating_sub(left)
}

fn size_if_there(p: &Path) -> u64 {
    if p.exists() { size(p) } else { 0 }
}

/// Removed or about to be: neither failed nor skipped.
fn counts(i: &Item) -> bool {
    i.error.is_none() && i.skipped.is_none()
}

pub fn clean(app: &mut App, apply: bool) -> Result<Report> {
    clean_with(app, apply, true, None)
}

/// `clean --apply` limited to the items named by `id` (as a preview listed them); the rest stay. One that is no
/// longer safe to remove is reported as kept.
pub fn clean_only(app: &mut App, only: &[String]) -> Result<Report> {
    let mut report = clean_with(app, true, true, Some(only))?;
    let gone: Vec<String> = only.iter().filter(|id| !report.items.iter().any(|i| &i.id == *id)).cloned().collect();
    for id in gone {
        let mut kept = Item::new("kept", id, 0, "it changed since the preview");
        kept.skipped = Some("no longer safe to remove; kept".into());
        report.items.push(kept);
    }
    Ok(report)
}

fn clean_with(app: &mut App, apply: bool, worktrees_too: bool, only: Option<&[String]>) -> Result<Report> {
    let mut items = app.read(|r, ctx| plan_with(r, ctx, worktrees_too))?;
    let going: Vec<String> = items.iter().filter(|i| i.kind == "worktree").map(|i| i.what.clone()).collect();
    let finished = app.read(|r, ctx| finished_builds(r, ctx, &going))?;
    let new: Vec<Item> = finished.into_iter().filter(|f| !items.iter().any(|i| i.what == f.what)).collect();
    items.extend(new);
    let scans = cargo::scan_all(app)?;
    cargo::record(app, &scans)?;
    items.extend(unit_items(&scans));
    let cap = app.read(|r, ctx| settings::count(r, ctx.cfg, "clean.shared_keep_gb"))?;
    items.extend(trim_items(&scans, cap));
    if let Some(only) = only {
        items.retain(|i| only.contains(&i.id));
    }
    if !apply {
        let sum = |at_most: bool| items.iter().filter(|i| i.at_most == at_most && counts(i)).map(|i| i.bytes).sum();
        return Ok(Report { applied: false, freed_bytes: sum(false), up_to_bytes: sum(true), items });
    }
    for item in items.iter_mut().filter(|i| i.kind != UNITS) {
        remove(item, &app.cfg);
    }
    // Only the listed units go when items were named; a plain `--apply` also takes what an interrupted removal left.
    let mut unlisted = 0;
    if let Some(why) = command::refused() {
        for item in items.iter_mut().filter(|i| i.kind == UNITS) {
            item.error = Some(format!("not removed: {why}"));
            item.bytes = 0;
        }
    } else if items.iter().any(|i| i.kind == UNITS) {
        let ids: std::collections::BTreeSet<String> =
            items.iter().filter(|i| i.kind == UNITS).map(|i| i.id.clone()).collect();
        let freed = cargo::reclaim(app, u64::MAX, only.map(|_| &ids))?;
        crate::errln!("loom clean: freed {} build units ({})", freed.units.len(), size_words(freed.bytes));
        for item in items.iter_mut().filter(|i| i.kind == UNITS) {
            item.freed_bytes = Some(freed.by_item.get(&item.id).copied().unwrap_or(0));
        }
        unlisted =
            freed.bytes.saturating_sub(freed.by_item.iter().filter(|(id, _)| ids.contains(*id)).map(|(_, b)| b).sum());
    }
    let freed_bytes = items.iter().filter_map(|i| i.freed_bytes).sum::<u64>() + unlisted;
    Ok(Report { applied: true, freed_bytes, up_to_bytes: 0, items })
}

const UNITS: &str = "units";

/// The shared folders that go whole, then the workspace build outputs past the `cap_gb` all of them keep together,
/// least recently used first, one line per folder.
fn trim_items(scans: &[cargo::TargetScan], cap_gb: u64) -> Vec<Item> {
    let mut items: Vec<Item> = scans
        .iter()
        .filter_map(|t| {
            let why = t.stale.clone()?;
            let bytes = crate::host::usage::dir_bytes(&t.target);
            Some(Item::new(UNITS, cargo::folder_id(&t.target), bytes, format!("the whole folder: {why}")))
        })
        .collect();
    let kept: Vec<PathBuf> = scans.iter().filter(|t| t.shared && t.stale.is_none()).map(|t| t.target.clone()).collect();
    let mut per: std::collections::BTreeMap<PathBuf, (u64, usize)> = Default::default();
    for o in units::over_cap(&kept, cap_gb.saturating_mul(1 << 30)) {
        let e = per.entry(o.target).or_default();
        e.0 += o.bytes;
        e.1 += 1;
    }
    items.extend(per.into_iter().map(|(target, (bytes, n))| {
        let why = format!(
            "{n} of the workspace's own build outputs past the {cap_gb} GB all shared folders keep, least recently used"
        );
        Item::new(UNITS, cargo::folder_id(&target), bytes, why)
    }));
    items
}

/// loom's provably unused build units, one line per worktree and reason.
fn unit_items(scans: &[cargo::TargetScan]) -> Vec<Item> {
    let mut groups: std::collections::BTreeMap<String, (String, String, bool, u64, usize)> = Default::default();
    for t in scans {
        for r in &t.scan.reclaimable {
            let what = format!("{} in {}", r.worktree, t.target.display());
            let e =
                groups.entry(cargo::unit_id(&t.target, r)).or_insert((what, cargo::unit_why(r), r.incremental, 0, 0));
            e.3 += r.bytes;
            e.4 += 1;
        }
    }
    let mut items: Vec<Item> = groups
        .into_iter()
        .map(|(id, (what, why, cache, bytes, n))| {
            let n = match (cache, n) {
                (true, 1) => "1 folder".to_string(),
                (true, n) => format!("{n} folders"),
                (false, 1) => "1 build unit".to_string(),
                (false, n) => format!("{n} build units"),
            };
            let mut item = Item::new(UNITS, what, bytes, format!("{n}: {why}"));
            item.id = id;
            item
        })
        .collect();
    let unknown: u64 = scans.iter().map(|t| t.scan.owner_unknown).sum();
    if unknown > 0 {
        crate::errln!(
            "loom clean: keeps {} of build units no ledger traces to a worktree (owner unknown)",
            size_words(unknown)
        );
    }
    items.sort_by_key(|i| std::cmp::Reverse(i.bytes));
    items
}

/// Build output folders a finished worktree may hold, each with the files that prove what built it (any one will do;
/// none listed: the name is proof enough). Only ever these names, and only when git ignores them.
const BUILD_OUTPUT: &[(&str, &[&str])] = &[
    ("target", &["CACHEDIR.TAG", ".rustc_info.json"]),
    (".build", &["CACHEDIR.TAG", "workspace-state.json"]),
    ("node_modules", &[]),
];

/// How deep under a worktree its build output is looked for (`desktop/macos/.build` is three down).
const BUILD_OUTPUT_DEPTH: usize = 4;

/// The build output folders under `worktree` (`BUILD_OUTPUT`), never inside one another, never through a link, each
/// ignored by git there.
fn build_outputs(worktree: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut dirs = vec![(worktree.to_path_buf(), 0)];
    while let Some((dir, depth)) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if !entry.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            match BUILD_OUTPUT.iter().find(|(n, _)| *n == name) {
                Some((_, marks)) => {
                    if marks.is_empty() || marks.iter().any(|m| path.join(m).exists()) {
                        found.push(path);
                    }
                }
                None if name != ".git" && depth + 1 < BUILD_OUTPUT_DEPTH => dirs.push((path, depth + 1)),
                None => {}
            }
        }
    }
    found.retain(|p| ignored(worktree, p));
    found.sort();
    found
}

/// Whether git ignores `path` in the checkout at `worktree` and tracks nothing under it: tracked content is never
/// build output.
fn ignored(worktree: &Path, path: &Path) -> bool {
    let rel = path.strip_prefix(worktree).unwrap_or(path).to_string_lossy().into_owned();
    let ignored = matches!(run(Some(worktree), "git", &["check-ignore", "-q", &rel]), Ran::Done(_));
    ignored && run(Some(worktree), "git", &["ls-files", "--", &rel]).ok().is_some_and(|out| out.is_empty())
}

/// Build output nobody needs again: in each worktree under `clean.worktrees` whose branch is done (`branch_done`) and
/// that no process has a file open in, its own build folders (`build_outputs`) and its folder under
/// `scheduler.target_root`. `skip` names worktrees that go whole anyway.
fn finished_builds(r: &dyn Reader, ctx: &ops::Ctx, skip: &[String]) -> Result<Vec<Item>> {
    let worktrees = expand(&settings::get(r, ctx.cfg, "clean.worktrees")?);
    let builds = target_root(r, ctx.cfg)?;
    let mut items = Vec::new();
    for entry in std::fs::read_dir(&worktrees).into_iter().flatten().flatten() {
        let dir = entry.path();
        let is_worktree = std::fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir()) && dir.join(".git").exists();
        if !is_worktree || skip.iter().any(|s| Path::new(s) == dir) {
            continue;
        }
        let Some(branch) = run(Some(&dir), "git", &["rev-parse", "--abbrev-ref", "HEAD"]).ok() else { continue };
        if branch == "HEAD" || !branch_done(r, &branch)? {
            continue;
        }
        // A file open anywhere in the worktree keeps all of it: someone still works there.
        let mut folders = build_outputs(&dir);
        if !folders.is_empty() && in_use(&dir).is_some() {
            folders.clear();
        }
        let shared = builds.join(entry.file_name());
        if builds.is_dir() && builds != worktrees && shared.is_dir() && in_use(&shared).is_none() {
            folders.push(shared);
        }
        for f in folders {
            let why = format!("{branch} merged: its build output");
            items.push(Item::new("build", f.display().to_string(), size(&f), why));
        }
    }
    Ok(items)
}

/// Inside a build folder: the checkouts that built into it, one path a line.
const BUILT_BY: &str = ".loom-worktrees";

/// Records that the checkout at `worktree` builds into `build`, so `clean` knows the folder's owner however the
/// worktree was added.
pub(crate) fn note_builder(build: &Path, worktree: &str) -> std::io::Result<()> {
    use std::io::Write;
    let file = build.join(BUILT_BY);
    if std::fs::read_to_string(&file).is_ok_and(|known| known.lines().any(|l| l == worktree)) {
        return Ok(());
    }
    std::fs::create_dir_all(build)?;
    writeln!(std::fs::OpenOptions::new().create(true).append(true).open(file)?, "{worktree}")
}

pub(crate) fn builders(build: &Path) -> Vec<PathBuf> {
    let known = std::fs::read_to_string(build.join(BUILT_BY)).unwrap_or_default();
    known.lines().filter(|l| !l.is_empty()).map(PathBuf::from).collect()
}

/// For a build folder that names no builder (made before `note_builder`): folder names of worktrees loom saw added
/// whose directory is gone, never a main clone's, which has no worktree event. A path with a shell variable left in
/// it names no real directory.
fn gone_worktrees(r: &dyn Reader) -> Result<std::collections::BTreeSet<String>> {
    let q =
        crate::store::EventQuery { kinds: vec![crate::domain::event::ty::WORKTREE_ADDED.into()], ..Default::default() };
    Ok(r.events(&q)?
        .into_iter()
        .filter_map(|e| e.subject)
        .filter(|p| !p.contains('$') && !Path::new(p).exists())
        .filter_map(|p| Path::new(&p).file_name().map(|n| n.to_string_lossy().into_owned()))
        .collect())
}

/// Why a build folder is in use, if it is: a Cargo build holds one of its profiles, or a process has a file in it
/// open. When the open files can't be listed it counts as in use: nothing is removed on a guess.
fn in_use(dir: &Path) -> Option<String> {
    if units::building(dir) {
        return Some("a Cargo build holds it".into());
    }
    match crate::host::usage::open_under(&std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf())) {
        Ok(open) if open.is_empty() => None,
        Ok(open) => Some(format!("{} of its files are open", open.len())),
        Err(why) => Some(why),
    }
}

/// "1.4 GB", or "35 MB" under a tenth of one.
pub fn size_words(b: u64) -> String {
    if b >= 100_000_000 { format!("{:.1} GB", b as f64 / 1e9) } else { format!("{} MB", b / 1_000_000) }
}

pub fn text(r: &Report) -> String {
    if r.items.is_empty() {
        return "Nothing to clean: no merged worktrees, orphaned build folders, provably unused build units or idle \
                caches."
            .into();
    }
    let mut lines: Vec<String> = r
        .items
        .iter()
        .map(|i| {
            let size = match (i.freed_bytes, i.bytes, i.at_most) {
                (Some(freed), _, _) => format!(" (freed {})", size_words(freed)),
                (None, 0, _) => String::new(),
                (None, b, true) => format!(" (up to {})", size_words(b)),
                (None, b, false) => format!(" ({})", size_words(b)),
            };
            let err = i.error.as_deref().map(|e| format!(" — {e}")).unwrap_or_default();
            let skipped = i.skipped.as_deref().map(|s| format!(" — skipped: {s}")).unwrap_or_default();
            format!("{:<8} {}{size}: {}{err}{skipped}", i.kind, i.what, i.why)
        })
        .collect();
    lines.push(if r.items.iter().all(|i| i.skipped.is_some()) {
        "Nothing to clean now.".into()
    } else if r.applied {
        format!("Freed {}.", size_words(r.freed_bytes))
    } else {
        let more =
            if r.up_to_bytes > 0 { format!(", and up to {} more", size_words(r.up_to_bytes)) } else { String::new() };
        format!("Would free at least {}{more}. next: `loom clean --apply`", size_words(r.freed_bytes))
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

/// Below this a clean is the caller's business, not every session's: a broadcast per heavy run of "freed 0.0 GB"
/// was pure noise.
const WORTH_TELLING: u64 = 1_000_000_000;

/// The room hears what was freed, when it is enough to matter.
pub fn tell_room(app: &mut App, r: &Report) {
    if r.freed_bytes < WORTH_TELLING {
        return;
    }
    let what: Vec<String> = r
        .items
        .iter()
        .filter(|i| counts(i))
        .map(|i| i.what.rsplit('/').next().unwrap_or(&i.what).to_string())
        .collect();
    let text = format!("loom clean freed {} ({})", size_words(r.freed_bytes), what.join(", "));
    let p = ops::msg::Post { kind: ops::msg::Kind::Fyi, to: Some("all".into()), text, ..Default::default() };
    if let Err(e) = app.write(Source::Cli, |tx, ctx| {
        ops::msg::post(tx, &ops::Ctx { session_id: None, run_id: None, ..ctx.clone() }, &p)
    }) {
        crate::errln!("loom: could not tell the room what was freed: {e}");
    }
}

/// Before a heavy run that does not fit, while no heavy run goes and nobody else cleans: orphaned build folders, the
/// build output of worktrees whose branch merged (`finished_builds`: Cargo targets, Swift `.build`, `node_modules`),
/// provably unused build units, shared folders unused for 14 days and their least recently used outputs past
/// `clean.shared_keep_gb` go, at most until `enough` bytes are free, and the room hears it. Worktrees and shared
/// caches never go here. With a heavy
/// run going nothing could be freed, so nothing is scanned either (None). The bytes freed, so the caller measures
/// again.
pub fn before_heavy(app: &mut App, enough: u64) -> Option<u64> {
    match cargo::quiet(app) {
        Ok(true) => {}
        Ok(false) => return None,
        Err(e) => {
            crate::errln!("loom: could not tell whether a heavy run goes: {e}");
            return None;
        }
    }
    if command::refused().is_some() {
        return None;
    }
    let orphans = match app.read(|r, ctx| plan_with(r, ctx, false)) {
        Ok(items) => items,
        Err(e) => {
            crate::errln!("loom: could not list orphaned build folders: {e}");
            Vec::new()
        }
    };
    let mut items: Vec<Item> = orphans.into_iter().filter(|i| i.kind == "build").collect();
    match app.read(|r, ctx| finished_builds(r, ctx, &[])) {
        Ok(finished) => {
            let new: Vec<Item> = finished.into_iter().filter(|f| !items.iter().any(|i| i.what == f.what)).collect();
            items.extend(new);
        }
        Err(e) => crate::errln!("loom: could not list merged worktrees' build output: {e}"),
    }
    for item in &mut items {
        remove(item, &app.cfg);
    }
    let mut freed: u64 = items.iter().filter(|i| counts(i)).map(|i| i.bytes).sum();
    match cargo::reclaim(app, enough.saturating_sub(freed), None) {
        Ok(f) => {
            freed += f.bytes;
            if f.bytes > 0 {
                let what = format!("{} build units", f.units.len());
                items.push(Item::new(UNITS, what, f.bytes, "unused or past the shared cap"));
            }
        }
        Err(e) => crate::errln!("loom: could not reclaim build units: {e}"),
    }
    if !items.is_empty() {
        let r = Report { applied: true, items, freed_bytes: freed, up_to_bytes: 0 };
        crate::errln!("loom: the build did not fit; {}", text(&r).lines().last().unwrap_or_default());
        tell_room(app, &r);
    }
    Some(freed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn git(dir: &Path, args: &[&str]) {
        let ok = Command::new("git")
            .current_dir(dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .output()
            .unwrap();
        assert!(ok.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&ok.stderr));
    }

    /// Docker's sizes are read from what it prints, in powers of 1000.
    #[test]
    fn docker_sizes_are_read_from_its_output() {
        assert_eq!(docker_size("1.5GB"), Some(1_500_000_000));
        assert_eq!(docker_size("512kB"), Some(512_000));
        assert_eq!(docker_size("0B"), Some(0));
        assert_eq!(docker_size("lots"), None);
        let rows = "Images\t2GB (50%)\nBuild Cache\t1.2GB (100%)\n";
        assert_eq!(build_cache_reclaimable(rows), Some(1_200_000_000));
        assert_eq!(docker_reclaimed("ID\tRECLAIMABLE\nabc\ttrue\nTotal:\t740.3MB\n"), 740_300_000);
        assert_eq!(docker_reclaimed("Total reclaimed space: 2GB"), 2_000_000_000);
        assert_eq!(docker_reclaimed(""), 0);
    }

    /// The preview gives each item's size, "up to" where only part may go; an applied clean gives what each freed.
    #[test]
    fn the_text_gives_sizes_before_and_what_was_freed_after() {
        let mut store = Item::new("cache", PNPM, 3_000_000_000, "packages no project uses");
        store.at_most = true;
        let go = Item::new("cache", GO, 1_200_000_000, "rebuilt on demand by the next build");
        let preview = Report {
            applied: false,
            items: vec![go.clone(), store],
            freed_bytes: 1_200_000_000,
            up_to_bytes: 3_000_000_000,
        };
        let text = text(&preview);
        assert!(text.contains("go build cache (1.2 GB)") && text.contains("pnpm store (up to 3.0 GB)"), "{text}");
        assert!(text.contains("Would free at least 1.2 GB, and up to 3.0 GB more"), "{text}");
        let done = Item { freed_bytes: Some(1_100_000_000), ..go };
        let applied = Report { applied: true, items: vec![done], freed_bytes: 1_100_000_000, up_to_bytes: 0 };
        let text = super::text(&applied);
        assert!(text.contains("(freed 1.1 GB)") && text.ends_with("Freed 1.1 GB."), "{text}");
    }

    /// A finished worktree's build output is its ignored Cargo, Swift and node folders that say what built them;
    /// tracked folders, unmarked ones and anything else stay.
    #[test]
    fn build_output_is_only_ignored_build_folders_with_their_marks() {
        let dir = std::env::temp_dir().join(format!("loom-clean-outputs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        git(&dir, &["init", "-q", "-b", "main"]);
        std::fs::write(dir.join(".gitignore"), "target/\n.build/\nnode_modules/\nnotes/\n").unwrap();
        let file = |rel: &str| {
            let p = dir.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "x").unwrap();
        };
        file("loom/target/CACHEDIR.TAG");
        file("desktop/macos/.build/workspace-state.json");
        file("web/node_modules/.modules.yaml");
        file("docs/target/CACHEDIR.TAG");
        file("notes/.build/no-mark.txt");
        file("src/lib.rs");
        git(&dir, &["add", "-f", ".gitignore", "docs/target/CACHEDIR.TAG", "src/lib.rs"]);
        git(&dir, &["commit", "-q", "-m", "base"]);
        let found: Vec<String> =
            build_outputs(&dir).iter().map(|p| p.strip_prefix(&dir).unwrap().display().to_string()).collect();
        assert_eq!(found, ["desktop/macos/.build", "loom/target", "web/node_modules"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Ignored files such as `.env.local`, untracked files and commits nobody has keep a merged
    /// worktree; caches don't.
    #[test]
    fn a_worktree_with_anything_of_value_is_kept() {
        let dir = std::env::temp_dir().join(format!("loom-clean-keep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        git(&dir, &["init", "-q", "-b", "main"]);
        std::fs::write(dir.join(".gitignore"), ".env*\nnode_modules\n").unwrap();
        git(&dir, &["add", "."]);
        git(&dir, &["commit", "-q", "-m", "base"]);
        let head = run(Some(&dir), "git", &["rev-parse", "HEAD"]).ok().unwrap();
        assert!(keeps_work(&dir, std::slice::from_ref(&head)).is_none(), "clean and in a merged PR");

        std::fs::create_dir_all(dir.join("node_modules/x")).unwrap();
        std::fs::write(dir.join("node_modules/x/i.js"), "1").unwrap();
        assert!(keeps_work(&dir, std::slice::from_ref(&head)).is_none(), "caches don't keep it");

        std::fs::write(dir.join(".env.local"), "TOKEN=1").unwrap();
        let why = keeps_work(&dir, std::slice::from_ref(&head)).unwrap();
        assert!(why.contains(".env.local"), "{why}");
        std::fs::remove_file(dir.join(".env.local")).unwrap();

        std::fs::write(dir.join("notes.md"), "qa").unwrap();
        assert!(keeps_work(&dir, std::slice::from_ref(&head)).is_some(), "untracked");
        git(&dir, &["add", "notes.md"]);
        git(&dir, &["commit", "-q", "-m", "later"]);
        let why = keeps_work(&dir, std::slice::from_ref(&head)).unwrap();
        assert!(why.contains("1 commit"), "a commit after the merged head: {why}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
