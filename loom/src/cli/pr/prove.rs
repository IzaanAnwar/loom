//! `loom pr prove`: runs a PR's confirmed local-proof checks (`local_proof::plan`) on exactly its head commit and
//! records each run (`local_proof::record`).
//!
//! The run never touches a working checkout: for each check, git writes the head commit's tree into a fresh folder
//! from its own index, the files are made read-only, and the check runs there under the heavy lock with only the
//! environment it names. A run that changed a file of the commit is recorded as failed; the next check still gets the
//! commit as it is.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::cli::app::{App, Out};
use crate::cli::core::lock::{HEAVY, hold, hostname};
use crate::domain::model::{Pr, Source};
use crate::domain::ops::local_proof::{self, LocalCheck, Plan, Ran};
use crate::error::{Error, Result};
use crate::server::random_hex;

/// How long a check's heavy lease lasts unless renewed; it renews while the check runs.
const LEASE: Duration = Duration::from_secs(30 * 60);

/// Runs `pr`'s checks on its head commit, waiting at most `wait` for each heavy slot.
pub fn prove(app: &mut App, url: &str, wait: Option<Duration>) -> Result<Out> {
    if app.read(|r, _| r.pr(url))?.is_none() {
        crate::cli::sync::sync_pr(app, url)?;
    }
    let pr = app.read(|r, _| r.pr(url))?.ok_or_else(|| Error::not_found("PR", url))?;
    let plan = app.read(|r, ctx| local_proof::plan(r, ctx.cfg, &pr))?;
    let repo = repo_with(app, &pr, &plan.commit)?;
    let local = git(&repo, &["rev-parse", &format!("{}^{{tree}}", plan.commit)], None)?;
    if local != plan.tree {
        return Err(Error::refused(format!(
            "GitHub says {} has tree {}, but {} holds tree {local} for it",
            short(&plan.commit),
            short(&plan.tree),
            repo.display()
        )));
    }
    let inherited = |k: &str| std::env::var(k).ok();
    let envs: Vec<_> = plan.checks.iter().map(|c| c.environment(inherited)).collect::<Result<_>>()?;
    let mut runs = Vec::new();
    for (check, env) in plan.checks.iter().zip(envs) {
        let export = Export::new(&repo, &plan)?;
        let ran = run_one(app, &pr, &plan, &export, check, env, wait)?;
        app.write(Source::Cli, |tx, ctx| local_proof::record(tx, ctx, &ran))?;
        runs.push(ran);
    }
    let failed = !runs.iter().all(Ran::passed);
    let text = runs
        .iter()
        .map(|r| {
            let verdict = match (r.changed, r.exit) {
                (true, _) => "changed files of the commit".to_string(),
                (false, 0) => "passed".to_string(),
                (false, exit) => format!("failed (exit {exit})"),
            };
            format!("{} in {}/: {verdict} in {}s", r.argv.join(" "), r.dir, r.ms / 1000)
        })
        .chain(std::iter::once(format!(
            "{} of {} checks passed on tree {} ({}, {})",
            runs.iter().filter(|r| r.passed()).count(),
            plan.checks.len(),
            short(&plan.tree),
            plan.repo,
            short(&plan.commit)
        )))
        .collect::<Vec<_>>()
        .join("\n");
    Ok(Out::new(&runs, text)?.exit(if failed { 1 } else { 0 }))
}

/// Runs `check` in the export with `env` under the heavy lock.
fn run_one(
    app: &mut App,
    pr: &Pr,
    plan: &Plan,
    export: &Export,
    check: &LocalCheck,
    env: BTreeMap<String, String>,
    wait: Option<Duration>,
) -> Result<Ran> {
    let program = &check.argv[0];
    let unreadable = |e: std::io::Error| Error::refused(format!("cannot read the check's program {program}: {e}"));
    let resolved = std::fs::canonicalize(program).map_err(unreadable)?;
    let program_sha256 = sha256_file(&resolved).map_err(unreadable)?;
    let dir = export.dir.join(check.folder());
    if !dir.is_dir() {
        return Err(Error::refused(format!("{} has no folder {}/", short(&plan.commit), check.folder())));
    }
    let mut cmd = Command::new(program);
    cmd.args(&check.argv[1..]).current_dir(&dir).env_clear().envs(&env);
    let text = format!("loom pr prove {}#{}: {}", pr.repo, pr.number, check.argv.join(" "));
    eprintln!("loom: {}", check.argv.join(" "));
    let started = Instant::now();
    // The check builds in a fresh export: its kind is the repo's, cold, and only a CARGO_TARGET_DIR the check is given
    // is a target it could share with anyone.
    let target = env.get("CARGO_TARGET_DIR").filter(|t| !t.is_empty()).map(std::path::PathBuf::from);
    let repo = pr.repo.rsplit('/').next().map(str::to_string);
    let build = crate::cli::core::heavy::Build::new(check.argv.clone(), dir.clone(), Some(export.dir.display().to_string()), target, repo);
    let exit = hold(app, HEAVY, LEASE, wait, false, &text, cmd, Some(build))?;
    let ms = started.elapsed().as_millis() as i64;
    let changed = !export.unchanged()?;
    if changed {
        eprintln!("loom: {} changed files of the commit while it ran, so it failed", check.argv.join(" "));
    }
    Ok(Ran {
        repo: plan.repo.clone(),
        commit: plan.commit.clone(),
        tree: plan.tree.clone(),
        checks: plan.digest.clone(),
        check: check.identity(),
        dir: check.folder().to_string(),
        argv: check.argv.clone(),
        env: recorded_env(check, env),
        program: resolved.to_string_lossy().into_owned(),
        program_sha256,
        exit,
        changed,
        ms,
        machine: hostname(),
        os: format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
        at: None,
    })
}

/// The environment as recorded: values the check names (`env`, `BASE_ENV`) as they were; those it takes from loom's
/// environment (`pass_env`) only by digest, since they may be secrets.
fn recorded_env(check: &LocalCheck, mut env: BTreeMap<String, String>) -> BTreeMap<String, String> {
    for name in check.pass_env.iter().filter(|n| !check.env.contains_key(*n)) {
        if let Some(v) = env.get_mut(name) {
            *v = format!("sha256:{}", &sha256(v.as_bytes())[..16]);
        }
    }
    env
}

/// The head commit's tree written into a folder made new for this run (never one left by another), from a private
/// index, read-only; removed when dropped.
struct Export {
    repo: PathBuf,
    dir: PathBuf,
    index: PathBuf,
}

impl Export {
    fn new(repo: &Path, plan: &Plan) -> Result<Export> {
        let base = std::env::temp_dir().join(format!("loom-prove-{}-{}", short(&plan.tree), random_hex(8)?));
        std::fs::create_dir(&base).map_err(|e| Error::internal(format!("{}: {e}", base.display())))?;
        let export = Export { repo: repo.to_path_buf(), dir: base.join("tree"), index: base.join("index") };
        std::fs::create_dir(&export.dir).map_err(|e| Error::internal(format!("{}: {e}", export.dir.display())))?;
        git(repo, &["read-tree", &plan.commit], Some(&export.index))?;
        let prefix = format!("--prefix={}/", export.dir.display());
        git(repo, &["checkout-index", "--all", "--force", &prefix], Some(&export.index))?;
        read_only(&export.dir).map_err(|e| Error::internal(format!("{}: {e}", export.dir.display())))?;
        Ok(export)
    }

    /// Whether every file of the commit is still as git wrote it.
    fn unchanged(&self) -> Result<bool> {
        let tree = format!("--work-tree={}", self.dir.display());
        let _ = git(&self.repo, &[&tree, "update-index", "-q", "--refresh"], Some(&self.index));
        Ok(git(&self.repo, &[&tree, "diff-files", "--quiet"], Some(&self.index)).is_ok())
    }
}

impl Drop for Export {
    fn drop(&mut self) {
        if let Some(base) = self.dir.parent() {
            writable(&self.dir);
            let _ = std::fs::remove_dir_all(base);
        }
    }
}

/// Every file under `dir` read-only, so a check can't change the code it proves.
fn read_only(dir: &Path) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_dir() {
            read_only(&entry.path())?;
        } else if kind.is_file() {
            let mut perms = entry.metadata()?.permissions();
            perms.set_readonly(true);
            std::fs::set_permissions(entry.path(), perms)?;
        }
    }
    Ok(())
}

/// Windows won't delete a read-only file.
#[cfg(windows)]
fn writable(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        match entry.file_type() {
            Ok(k) if k.is_dir() => writable(&entry.path()),
            Ok(k) if k.is_file() => {
                if let Ok(m) = entry.metadata() {
                    let mut perms = m.permissions();
                    #[allow(clippy::permissions_set_readonly_false)]
                    perms.set_readonly(false);
                    let _ = std::fs::set_permissions(entry.path(), perms);
                }
            }
            _ => {}
        }
    }
}

#[cfg(not(windows))]
fn writable(_: &Path) {}

/// A repo here that has `commit`: this folder's, else the PR's clone; fetched from origin once when neither has it.
fn repo_with(app: &App, pr: &Pr, commit: &str) -> Result<PathBuf> {
    let here = git(Path::new("."), &["rev-parse", "--show-toplevel"], None).ok().map(PathBuf::from);
    let name = pr.repo.rsplit('/').next().unwrap_or(&pr.repo);
    let clone = app.cfg.gh.clone_dir(name).ok().filter(|d| d.join(".git").exists());
    let repos: Vec<PathBuf> = here.into_iter().chain(clone).collect();
    let has = |dir: &Path| git(dir, &["cat-file", "-e", &format!("{commit}^{{commit}}")], None).is_ok();
    if let Some(dir) = repos.iter().find(|d| has(d)) {
        return Ok(dir.clone());
    }
    if let Some(dir) = repos.first() {
        let _ = git(dir, &["fetch", "--quiet", "origin", &format!("refs/pull/{}/head", pr.number)], None);
        if has(dir) {
            return Ok(dir.clone());
        }
    }
    Err(Error::usage(format!(
        "no repo here has {}: run it from a clone of {} that has the commit",
        short(commit),
        pr.repo
    )))
}

fn git(dir: &Path, args: &[&str], index: Option<&Path>) -> Result<String> {
    let mut c = Command::new("git");
    c.arg("-C").arg(dir).args(args).stdin(Stdio::null());
    if let Some(i) = index {
        c.env("GIT_INDEX_FILE", i);
    }
    let out = c.output().map_err(|e| Error::internal(format!("cannot run git: {e}")))?;
    match out.status.success() {
        true => Ok(String::from_utf8_lossy(&out.stdout).trim().to_string()),
        false => Err(Error::internal(format!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        ))),
    }
}

fn sha256(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

fn sha256_file(path: &Path) -> std::io::Result<String> {
    Ok(sha256(&std::fs::read(path)?))
}

fn short(sha: &str) -> &str {
    crate::domain::ops::gate::short(sha)
}
