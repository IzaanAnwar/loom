//! `loom clean` (v3, the machine guardian): frees disk from what is safe to remove. Worktrees whose branch merged
//! and that have no changes and no live owner, build folders of worktrees that are gone, loom's own build units that
//! are provably unused (`units`), and, while the machine is quiet (`busy`), the Go test cache, the pnpm store's unused
//! packages and Docker's old build cache. Every external command it runs is stopped after a deadline (`command`). It
//! prints what it would remove unless `--apply`. Nothing goes by age. When a heavy run does not fit, `lock run heavy`
//! frees the build units and orphaned build folders loom can prove unused by itself (never a shared cache, never a
//! worktree), and the room hears what it freed. A worktree is only ever removed by `loom clean --apply`, and never one
//! with uncommitted, untracked or ignored files (caches aside) or commits that are on no remote and in no merged PR.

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
    /// worktree, build, cache.
    pub kind: &'static str,
    pub what: String,
    pub bytes: u64,
    pub why: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Why it is left alone this time (a cache while the machine is busy); never removed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skipped: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Report {
    pub applied: bool,
    pub items: Vec<Item>,
    pub freed_bytes: u64,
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
                items.push(Item {
                    kind: "worktree",
                    what: dir.display().to_string(),
                    bytes: size(&dir),
                    why: format!("{branch} merged, no changes, nobody holds it"),
                    error: None,
                    skipped: None,
                });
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
            items.push(Item {
                kind: "build",
                what: dir.display().to_string(),
                bytes: size(&dir),
                why: format!("{why} ({name})"),
                error: None,
                skipped: None,
            });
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

fn cache(what: &str, why: impl Into<String>) -> Item {
    Item { kind: "cache", what: what.into(), bytes: 0, why: why.into(), error: None, skipped: None }
}

fn skip(mut item: Item, why: String) -> Item {
    item.skipped = Some(why);
    item
}

/// The machine-wide caches, pruned only while the machine is quiet (`busy` is None); one left alone (the machine
/// is busy, or its tool hangs on the probe) is noted as skipped.
fn caches(busy: Option<String>) -> Vec<Item> {
    let go = cache("go test cache", "rebuilt on demand");
    let pnpm = cache("pnpm store", "packages no project uses");
    let mut items = Vec::new();
    if let Some(why) = &busy {
        let installed = [("go", go), ("pnpm", pnpm)].into_iter().filter(|(tool, _)| command::on_path(tool).is_some());
        items.extend(installed.map(|(_, item)| skip(item, why.clone())));
    } else {
        match run(None, "go", &["env", "GOCACHE"]) {
            Ran::Done(dir) if !dir.is_empty() => {
                items.push(cache("go test cache", format!("{dir}, rebuilt on demand")))
            }
            Ran::Cut(after) => items.push(skip(go, format!("`go env` {}", cut_words(after)))),
            _ => {}
        }
        match run(None, "pnpm", &["--version"]) {
            Ran::Done(_) => items.push(pnpm),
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
    let item = cache("docker build cache", "older than 3 days");
    if let Some(why) = busy.or_else(busy::container_build_going) {
        return Some(skip(item, why));
    }
    match command::run_for(None, "docker", &["info", "--format", "{{.ServerVersion}}"], DOCKER_ANSWER) {
        Ran::Done(_) => Some(item),
        Ran::Cut(after) => Some(skip(item, format!("`docker info` {}", cut_words(after)))),
        Ran::Failed => None,
    }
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
        let busy = if item.what == "docker build cache" { busy::container_busy(cfg) } else { busy::heavy_run(cfg) };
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
        (_, "go test cache") => command::prune("go", &["clean", "-testcache"]),
        (_, "pnpm store") => command::prune("pnpm", &["store", "prune"]),
        (_, "docker build cache") => command::prune("docker", &["builder", "prune", "-f", "--filter", "until=72h"]),
        _ => Ran::Failed,
    };
    let error = match ran {
        Ran::Done(_) => return,
        Ran::Failed => "not removed".to_string(),
        Ran::Cut(after) => format!("not removed: it {}", cut_words(after)),
    };
    item.error = Some(error);
    item.bytes = 0;
}

/// Removed or about to be: neither failed nor skipped.
fn counts(i: &Item) -> bool {
    i.error.is_none() && i.skipped.is_none()
}

pub fn clean(app: &mut App, apply: bool) -> Result<Report> {
    clean_with(app, apply, true)
}

fn clean_with(app: &mut App, apply: bool, worktrees_too: bool) -> Result<Report> {
    let mut items = app.read(|r, ctx| plan_with(r, ctx, worktrees_too))?;
    let scans = cargo::scan_all(app)?;
    cargo::record(app, &scans)?;
    items.extend(unit_items(&scans));
    let cap = app.read(|r, ctx| settings::count(r, ctx.cfg, "clean.shared_keep_gb"))?;
    items.extend(trim_items(&scans, cap));
    if apply {
        let before = crate::host::facts(&crate::server::machine::work_dir(&app.cfg)).disk_free_bytes;
        for item in items.iter_mut().filter(|i| i.kind != UNITS) {
            remove(item, &app.cfg);
        }
        if let Some(why) = command::refused() {
            for item in items.iter_mut().filter(|i| i.kind == UNITS) {
                item.error = Some(format!("not removed: {why}"));
                item.bytes = 0;
            }
        } else if items.iter().any(|i| i.kind == UNITS) {
            let freed = cargo::reclaim(app, u64::MAX)?;
            crate::errln!("loom clean: freed {} build units ({})", freed.units.len(), gb(freed.bytes));
        }
        let after = crate::host::facts(&crate::server::machine::work_dir(&app.cfg)).disk_free_bytes;
        let freed =
            after.zip(before).map(|(a, b)| a.saturating_sub(b)).unwrap_or_else(|| items.iter().map(|i| i.bytes).sum());
        return Ok(Report { applied: true, freed_bytes: freed, items });
    }
    let freed_bytes = items.iter().map(|i| i.bytes).sum();
    Ok(Report { applied: false, items, freed_bytes })
}

const UNITS: &str = "units";

/// The shared folders that go whole, then the workspace build outputs past the `cap_gb` all of them keep together,
/// least recently used first, one line per folder.
fn trim_items(scans: &[cargo::TargetScan], cap_gb: u64) -> Vec<Item> {
    let mut items: Vec<Item> = scans
        .iter()
        .filter_map(|t| {
            let why = t.stale.clone()?;
            Some(Item {
                kind: UNITS,
                what: format!("shared {}", t.target.display()),
                bytes: crate::host::usage::dir_bytes(&t.target),
                why: format!("the whole folder: {why}"),
                error: None,
                skipped: None,
            })
        })
        .collect();
    let kept: Vec<PathBuf> = scans.iter().filter(|t| t.shared && t.stale.is_none()).map(|t| t.target.clone()).collect();
    let mut per: std::collections::BTreeMap<PathBuf, (u64, usize)> = Default::default();
    for o in units::over_cap(&kept, cap_gb.saturating_mul(1 << 30)) {
        let e = per.entry(o.target).or_default();
        e.0 += o.bytes;
        e.1 += 1;
    }
    items.extend(per.into_iter().map(|(target, (bytes, n))| Item {
        kind: UNITS,
        what: format!("shared {}", target.display()),
        bytes,
        why: format!(
            "{n} of the workspace's own build outputs past the {cap_gb} GB all shared folders keep, least recently used"
        ),
        error: None,
        skipped: None,
    }));
    items
}

/// loom's provably unused build units, one line per worktree and reason.
fn unit_items(scans: &[cargo::TargetScan]) -> Vec<Item> {
    let mut groups: std::collections::BTreeMap<(String, String, bool), (u64, usize)> = Default::default();
    for t in scans {
        for r in &t.scan.reclaimable {
            let why = match (r.incremental, r.superseded) {
                (true, _) => "compiler cache (incremental/) no current build uses".to_string(),
                (false, true) => "superseded by a newer build".to_string(),
                (false, false) => r.why.clone(),
            };
            let e =
                groups.entry((format!("{} in {}", r.worktree, t.target.display()), why, r.incremental)).or_default();
            e.0 += r.bytes;
            e.1 += 1;
        }
    }
    let mut items: Vec<Item> = groups
        .into_iter()
        .map(|((what, why, cache), (bytes, n))| {
            let n = if cache { format!("{n} folder(s)") } else { format!("{n} build unit(s)") };
            Item { kind: UNITS, what, bytes, why: format!("{n}: {why}"), error: None, skipped: None }
        })
        .collect();
    let unknown: u64 = scans.iter().map(|t| t.scan.owner_unknown).sum();
    if unknown > 0 {
        crate::errln!(
            "loom clean: keeps {} of build units no ledger traces to a worktree (owner unknown)",
            gb(unknown)
        );
    }
    items.sort_by_key(|i| std::cmp::Reverse(i.bytes));
    items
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

pub fn gb(b: u64) -> String {
    format!("{:.1} GB", b as f64 / 1e9)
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
            let size = if i.bytes > 0 { format!(" ({})", gb(i.bytes)) } else { String::new() };
            let err = i.error.as_deref().map(|e| format!(" — {e}")).unwrap_or_default();
            let skipped = i.skipped.as_deref().map(|s| format!(" — skipped: {s}")).unwrap_or_default();
            format!("{:<8} {}{size}: {}{err}{skipped}", i.kind, i.what, i.why)
        })
        .collect();
    lines.push(if r.items.iter().all(|i| i.skipped.is_some()) {
        "Nothing to clean now.".into()
    } else if r.applied {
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
    let text = format!("loom clean freed {} ({})", gb(r.freed_bytes), what.join(", "));
    let p = ops::msg::Post { kind: ops::msg::Kind::Fyi, to: Some("all".into()), text, ..Default::default() };
    if let Err(e) = app.write(Source::Cli, |tx, ctx| {
        ops::msg::post(tx, &ops::Ctx { session_id: None, run_id: None, ..ctx.clone() }, &p)
    }) {
        crate::errln!("loom: could not tell the room what was freed: {e}");
    }
}

/// Before a heavy run that does not fit, while no heavy run goes and nobody else cleans: orphaned build folders,
/// provably unused build units and shared folders' least recently used outputs past `clean.shared_keep_gb` go, at
/// most until `enough` bytes are free, and the room hears it. Worktrees and shared caches never go here. With a heavy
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
    for item in &mut items {
        remove(item, &app.cfg);
    }
    let mut freed: u64 = items.iter().filter(|i| counts(i)).map(|i| i.bytes).sum();
    match cargo::reclaim(app, enough.saturating_sub(freed)) {
        Ok(f) => {
            freed += f.bytes;
            if f.bytes > 0 {
                let what = format!("{} build units", f.units.len());
                items.push(Item {
                    kind: UNITS,
                    what,
                    bytes: f.bytes,
                    why: "unused or past the shared cap".into(),
                    error: None,
                    skipped: None,
                });
            }
        }
        Err(e) => crate::errln!("loom: could not reclaim build units: {e}"),
    }
    if !items.is_empty() {
        let r = Report { applied: true, items, freed_bytes: freed };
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
