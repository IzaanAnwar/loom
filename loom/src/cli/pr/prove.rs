//! `loom pr prove`: runs a PR's confirmed local-proof checks (`local_proof::plan`) on exactly its head commit and
//! records each run (`local_proof::record`).
//!
//! The run never touches a working checkout: for each check, loom makes a fresh git checkout of exactly the head
//! commit in a new folder (a repo of its own that borrows the source repo's objects, so tools that use git work there
//! and nothing is written to the source repo), the commit's files are made read-only, and the check runs there under
//! the heavy lock with only the environment it names. A run that changed a file of the commit is recorded as failed;
//! the next check still gets the commit as it is.

use std::collections::{BTreeMap, BTreeSet};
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
    if crate::gh::heads::trusted_git_here().is_none() {
        return Err(Error::refused(format!("loom pr prove can't check the commit out: {}", crate::gh::heads::no_trusted_git())));
    }
    if app.read(|r, _| r.pr(url))?.is_none() {
        crate::cli::sync::sync_pr(app, url)?;
    }
    let pr = app.read(|r, _| r.pr(url))?.ok_or_else(|| Error::not_found("PR", url))?;
    let plan = app.read(|r, ctx| local_proof::plan(r, ctx.cfg, &pr))?;
    let repo = repo_with(app, &pr, &plan.commit)?;
    let local = git(&repo, &["rev-parse", &format!("{}^{{tree}}", plan.commit)])?;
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
    crate::errln!("loom: {}", check.argv.join(" "));
    let started = Instant::now();
    // The check builds in a fresh export with its own target folder, so it is priced as a fresh build of the repo,
    // never by a shared folder's growth. A CARGO_TARGET_DIR the check is given is a target it takes turns in, handed
    // on as the absolute path it resolves to from the check's folder, with no compiler cache when worktrees share it.
    let target = env.get("CARGO_TARGET_DIR").filter(|t| !t.is_empty()).map(|t| dir.join(t));
    if let Some(t) = &target {
        cmd.env("CARGO_TARGET_DIR", t);
        if crate::cli::core::shared_target::given_is_shared(t, &export.dir) {
            cmd.env("CARGO_INCREMENTAL", "0");
        }
    }
    let repo = pr.repo.rsplit('/').next().map(str::to_string);
    let build = crate::cli::core::heavy::Build::new(
        check.argv.clone(),
        dir.clone(),
        Some(export.dir.display().to_string()),
        target,
        repo,
    );
    let exit = hold(app, HEAVY, LEASE, wait, false, &text, cmd, Some(build))?;
    let ms = started.elapsed().as_millis() as i64;
    let changed = !export.unchanged();
    if changed {
        crate::errln!("loom: {} changed files of the commit while it ran, so it failed", check.argv.join(" "));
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

/// A git checkout of exactly the head commit in a folder made new for this run (never one left by another), removed
/// when dropped. Its repo (`tree/.git`) is its own: made empty (no template, so no hooks), its HEAD detached at the
/// commit, no refs, remotes or alternates, holding only the commit's own objects copied in by content (`own_objects`),
/// so a forged object in the source repo is missing here and refused; the source repo is read, never written. Its
/// `core.hooksPath` is `NO_HOOKS`, so neither a user's hooks nor the source repo's run for git in the check. loom
/// writes it with no system or global git config (`checkout_git`), so its files are the commit's bytes, and refuses a
/// commit whose files it doesn't hold path for path (`holds_the_commit`). The commit's files are read-only; its `.git`
/// stays writable, as in any checkout.
///
/// Whether the check changed a file of the commit is judged without git, against what loom recorded in its own memory
/// before the check ran (`written`): each file's bytes and executable bit, each link's target. No config, attributes,
/// filter, hook or index that the check could write in the checkout takes part in the verdict.
struct Export {
    dir: PathBuf,
    written: BTreeMap<PathBuf, Written>,
}

impl Export {
    fn new(repo: &Path, plan: &Plan) -> Result<Export> {
        let base = std::env::temp_dir().join(format!("loom-prove-{}-{}", short(&plan.tree), random_hex(8)?));
        std::fs::create_dir(&base).map_err(|e| Error::internal(format!("{}: {e}", base.display())))?;
        let mut export = Export { dir: base.join("tree"), written: BTreeMap::new() };
        checkout_git(&base, &["init", "--quiet", "--template=", "tree"])?;
        own_objects(repo, &export.dir, &plan.commit)?;
        checkout_git(&export.dir, &["config", "core.hooksPath", NO_HOOKS])?;
        checkout_git(&export.dir, &["update-ref", "--no-deref", "HEAD", &plan.commit])?;
        checkout_git(&export.dir, &["read-tree", "--reset", "-u", "HEAD"])?;
        let tree = checkout_git(&export.dir, &["rev-parse", "HEAD^{tree}"])?;
        if tree != plan.tree {
            return Err(Error::internal(format!("the checkout of {} holds tree {tree}", short(&plan.commit))));
        }
        let io = |e: std::io::Error| Error::internal(format!("{}: {e}", export.dir.display()));
        read_only(&export.dir).map_err(io)?;
        let mut written = BTreeMap::new();
        record(&export.dir, Path::new(""), &mut written).map_err(io)?;
        export.written = written;
        export.holds_the_commit(&plan.commit)?;
        Ok(export)
    }

    /// The files and links loom recorded are exactly the commit's, by path, before any check runs. A submodule
    /// (gitlink) is refused: its folder is left empty, so nothing would judge it. A path the disk can't hold as the
    /// commit names it (two that differ only in case, on a case-insensitive disk) is refused too, since the checkout
    /// would lack a file of the commit.
    fn holds_the_commit(&self, commit: &str) -> Result<()> {
        let listing = checkout_git(&self.dir, &["ls-tree", "-r", "-z", "--full-tree", "HEAD"])?;
        let mut paths = BTreeSet::new();
        for entry in listing.split('\0').filter(|e| !e.is_empty()) {
            let (meta, path) = entry.split_once('\t').unwrap_or((entry, ""));
            if meta.starts_with("160000 ") {
                return Err(Error::refused(format!(
                    "{} has a submodule at {path}: pr prove can't judge whether a check changed a submodule, so it \
                     proves no commit that has one",
                    short(commit)
                )));
            }
            paths.insert(PathBuf::from(path));
        }
        let recorded: BTreeSet<&PathBuf> = self.written.keys().collect();
        let missing: Vec<_> = paths.iter().filter(|p| !recorded.contains(p)).map(|p| p.display().to_string()).collect();
        let extra = recorded.len() + missing.len() - paths.len();
        match (missing.first(), extra) {
            (None, 0) => Ok(()),
            (first, _) => Err(Error::refused(format!(
                "the checkout of {} doesn't hold the commit's files as it names them ({} missing, e.g. {}; {extra} \
                 not in the commit), as on a disk that folds case: proving it here would prove a tree the checkout \
                 doesn't hold",
                short(commit),
                missing.len(),
                first.map_or("none", String::as_str),
            ))),
        }
    }

    /// Whether every file of the commit is still as loom wrote it: the same bytes, executable bit or link target, under
    /// real folders (not links) of the checkout.
    fn unchanged(&self) -> bool {
        let mut real = BTreeSet::new();
        let mut is_real = |dir: PathBuf| {
            real.contains(&dir)
                || (std::fs::symlink_metadata(&dir).is_ok_and(|m| m.file_type().is_dir()) && real.insert(dir))
        };
        self.written.iter().all(|(rel, was)| {
            rel.ancestors().all(|a| a == rel.as_path() || is_real(self.dir.join(a)))
                && still(&self.dir.join(rel), was).unwrap_or(false)
        })
    }
}

/// What loom wrote at one path of the commit: a file's size, bytes (by SHA-256) and whether it is executable, or a
/// link's target.
#[derive(Debug, PartialEq)]
enum Written {
    File { len: u64, sha256: String, exec: bool },
    Link(PathBuf),
}

/// What is at `path` now, never following a link; `None` for a folder or anything else.
fn written(path: &Path) -> std::io::Result<Option<Written>> {
    let meta = std::fs::symlink_metadata(path)?;
    let kind = meta.file_type();
    Ok(if kind.is_symlink() {
        Some(Written::Link(std::fs::read_link(path)?))
    } else if kind.is_file() {
        Some(Written::File { len: meta.len(), sha256: sha256_file(path)?, exec: executable(&meta) })
    } else {
        None
    })
}

/// Whether `path` is still `was`, never following a link: a file of another size or executable bit differs without
/// being read.
fn still(path: &Path, was: &Written) -> std::io::Result<bool> {
    let meta = std::fs::symlink_metadata(path)?;
    let kind = meta.file_type();
    Ok(match was {
        Written::Link(target) => kind.is_symlink() && std::fs::read_link(path)? == *target,
        Written::File { len, sha256, exec } => {
            kind.is_file() && meta.len() == *len && executable(&meta) == *exec && sha256_file(path)? == *sha256
        }
    })
}

/// Every file and link under `root/rel` but the checkout's own `.git`, by its path from `root`.
fn record(root: &Path, rel: &Path, out: &mut BTreeMap<PathBuf, Written>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(root.join(rel))? {
        let entry = entry?;
        let path = rel.join(entry.file_name());
        if path == Path::new(".git") {
            continue;
        }
        match written(&entry.path())? {
            Some(w) => {
                out.insert(path, w);
            }
            None if entry.file_type()?.is_dir() => record(root, &path, out)?,
            None => {}
        }
    }
    Ok(())
}

#[cfg(unix)]
fn executable(meta: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode() & 0o100 != 0
}

#[cfg(not(unix))]
fn executable(_: &std::fs::Metadata) -> bool {
    false
}

impl Drop for Export {
    fn drop(&mut self) {
        if let Some(base) = self.dir.parent() {
            removable(base);
            let _ = std::fs::remove_dir_all(base);
        }
    }
}

/// Every file under `dir` read-only but its repo's own `.git`, so a check can't change the code it proves.
fn read_only(dir: &Path) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if entry.file_name() == ".git" {
            continue;
        } else if kind.is_dir() {
            read_only(&entry.path())?;
        } else if kind.is_file() {
            let mut perms = entry.metadata()?.permissions();
            perms.set_readonly(true);
            std::fs::set_permissions(entry.path(), perms)?;
        }
    }
    Ok(())
}

/// Everything under `dir` removable, links never followed: each folder writable and searchable (a check may leave
/// one read-only, or unreadable), and on Windows each file writable, since Windows won't delete a read-only one.
fn removable(dir: &Path) {
    let Ok(meta) = std::fs::symlink_metadata(dir) else { return };
    if !meta.file_type().is_dir() {
        return;
    }
    let mut perms = meta.permissions();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        perms.set_mode(perms.mode() | 0o700);
    }
    #[cfg(not(unix))]
    #[allow(clippy::permissions_set_readonly_false)]
    perms.set_readonly(false);
    let _ = std::fs::set_permissions(dir, perms);
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        match entry.file_type() {
            Ok(k) if k.is_dir() => removable(&entry.path()),
            #[cfg(windows)]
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

/// A repo here that has `commit`: this folder's, else the PR's clone; fetched from origin once when neither has it.
fn repo_with(app: &App, pr: &Pr, commit: &str) -> Result<PathBuf> {
    let here = git(Path::new("."), &["rev-parse", "--show-toplevel"]).ok().map(PathBuf::from);
    let name = pr.repo.rsplit('/').next().unwrap_or(&pr.repo);
    let clone = app.cfg.gh.clone_dir(name).ok().filter(|d| d.join(".git").exists());
    let repos: Vec<PathBuf> = here.into_iter().chain(clone).collect();
    let has = |dir: &Path| git(dir, &["cat-file", "-e", &format!("{commit}^{{commit}}")]).is_ok();
    if let Some(dir) = repos.iter().find(|d| has(d)) {
        return Ok(dir.clone());
    }
    if let Some(dir) = repos.first() {
        // No `git maintenance run --auto` (gc, commit-graph) in the source repo afterwards.
        let head = format!("refs/pull/{}/head", pr.number);
        let _ = git(dir, &["-c", "maintenance.auto=false", "-c", "gc.auto=0", "fetch", "--quiet", "origin", &head]);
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

/// The variables that would point git at another repo, index or object store than the one at `-C`.
const GIT_REPO_ENV: &[&str] = &[
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_NAMESPACE",
    "GIT_PREFIX",
    "GIT_CONFIG",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
    "GIT_GRAFT_FILE",
    "GIT_REPLACE_REF_BASE",
    "GIT_SHALLOW_FILE",
    "GIT_IMPLICIT_WORK_TREE",
];

/// A hooks folder that can't exist, so no hook runs: `core.hooksPath` on every git call loom makes here, and in each
/// checkout's own config for the git a check runs.
#[cfg(not(windows))]
const NO_HOOKS: &str = "/dev/null";
#[cfg(windows)]
const NO_HOOKS: &str = "NUL";

/// The git `pr prove` runs: the one the merge gate trusts (`gh::heads`). `prove` refuses first when there is none;
/// past that, a path that runs nothing, never the one PATH finds.
fn git_program() -> PathBuf {
    crate::gh::heads::trusted_git_here().unwrap_or_else(|| PathBuf::from("/nonexistent/loom-has-no-trusted-git"))
}

/// git in `dir` as loom runs it here: no hook (the user's global `core.hooksPath` included), no fsmonitor daemon, no
/// replace refs, and none of the variables that would point it at another repo.
fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let mut c = Command::new(git_program());
    c.arg("-c").arg(format!("core.hooksPath={NO_HOOKS}")).args(["-c", "core.fsmonitor=false"]);
    c.arg("-C").arg(dir).args(args).stdin(Stdio::null());
    for name in GIT_REPO_ENV {
        c.env_remove(name);
    }
    c.env("GIT_NO_REPLACE_OBJECTS", "1");
    run_git(c, args)
}

/// git in the checkout loom makes: as `git`, and with no system or global config, so the user's settings
/// (`core.autocrlf`, filters, sparse checkout, the object format) can't make the checkout's files differ from the
/// commit's; only the commit's own `.gitattributes` applies, as in any checkout.
fn checkout_git(dir: &Path, args: &[&str]) -> Result<String> {
    run_git(checkout_cmd(dir, args), args)
}

/// The command `checkout_git` runs. No system attributes file, no user one (`core.attributesFile`), and no
/// `GIT_ATTR_SOURCE`: only the commit's own `.gitattributes` applies.
fn checkout_cmd(dir: &Path, args: &[&str]) -> Command {
    let mut c = Command::new(git_program());
    c.arg("-c").arg(format!("core.hooksPath={NO_HOOKS}")).args(["-c", "core.fsmonitor=false"]);
    c.args(["-c", "core.autocrlf=false", "-c", "core.eol=lf", "-c", "core.attributesFile="]);
    c.arg("-C").arg(dir).args(args).stdin(Stdio::null());
    for name in GIT_REPO_ENV.iter().chain(&["GIT_ATTR_SOURCE"]) {
        c.env_remove(name);
    }
    c.env("GIT_CONFIG_NOSYSTEM", "1").env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_ATTR_NOSYSTEM", "1");
    c.env("GIT_NO_REPLACE_OBJECTS", "1");
    c
}

/// Copies the head commit's own objects (the commit, its trees and files; no history) from `repo` into the export's
/// repo at `dir`, through a pack: `index-pack` names each object from its content, so one stored in `repo` under an id
/// that isn't its content's is missing here under that id. Refused unless every object `repo` lists for the commit is
/// here under its id. The export then reads only these objects: no alternate, nothing else of `repo`.
fn own_objects(repo: &Path, dir: &Path, commit: &str) -> Result<()> {
    let listed = git(repo, &["rev-list", "--objects", "--no-walk", commit])?;
    let ids: Vec<&str> = listed.lines().filter_map(|l| l.split_whitespace().next()).collect();
    let wanted = format!("{}\n", ids.join("\n"));
    let mut pack = Command::new(git_program());
    pack.arg("-c").arg(format!("core.hooksPath={NO_HOOKS}")).arg("-C").arg(repo);
    pack.args(["pack-objects", "--stdout", "-q"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    for name in GIT_REPO_ENV {
        pack.env_remove(name);
    }
    pack.env("GIT_NO_REPLACE_OBJECTS", "1");
    let spawn = |e: std::io::Error| Error::internal(format!("cannot run git: {e}"));
    let mut packing = pack.spawn().map_err(spawn)?;
    let packed = packing.stdout.take().ok_or_else(|| Error::internal("git pack-objects gave no output"))?;
    let mut index = checkout_cmd(dir, &["index-pack", "--stdin"]);
    index.stdin(Stdio::from(packed)).stdout(Stdio::null()).stderr(Stdio::null());
    let mut indexing = index.spawn().map_err(spawn)?;
    let mut input = packing.stdin.take().ok_or_else(|| Error::internal("git pack-objects took no input"))?;
    let writer = std::thread::spawn(move || {
        use std::io::Write;
        input.write_all(wanted.as_bytes())
    });
    let indexed = indexing.wait().map_err(spawn)?.success();
    let packed = packing.wait().map_err(spawn)?.success();
    let written = writer.join().is_ok_and(|w| w.is_ok());
    let mut check = checkout_cmd(dir, &["cat-file", "--batch-check=%(objectname)"]);
    check.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut checking = check.spawn().map_err(spawn)?;
    // Written from its own thread while the answers are read here, so neither pipe fills and blocks git.
    let asked = checking.stdin.take().map(|mut stdin| {
        let ids = format!("{}\n", ids.join("\n"));
        std::thread::spawn(move || {
            use std::io::Write;
            stdin.write_all(ids.as_bytes())
        })
    });
    let out = checking.wait_with_output().map_err(spawn)?;
    let asked = asked.is_some_and(|w| w.join().is_ok_and(|w| w.is_ok()));
    let missing = String::from_utf8_lossy(&out.stdout).lines().find(|l| l.ends_with(" missing")).map(str::to_string);
    match (indexed && packed && written && asked, missing) {
        (true, None) if out.status.success() => Ok(()),
        (_, m) => Err(Error::refused(format!(
            "an object of {} in {} is missing or doesn't match its id{}: fetching the commit again may fix it, or \
             prove from a fresh clone",
            short(commit),
            repo.display(),
            m.map(|l| format!(" ({})", l.trim_end_matches(" missing"))).unwrap_or_default()
        ))),
    }
}

fn run_git(mut c: Command, args: &[&str]) -> Result<String> {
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

/// A file's SHA-256, read in chunks.
fn sha256_file(path: &Path) -> std::io::Result<String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let (mut hasher, mut buf) = (Sha256::new(), vec![0u8; 1 << 16]);
    loop {
        match file.read(&mut buf)? {
            0 => break,
            n => hasher.update(&buf[..n]),
        }
    }
    Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

fn short(sha: &str) -> &str {
    crate::domain::ops::gate::short(sha)
}
