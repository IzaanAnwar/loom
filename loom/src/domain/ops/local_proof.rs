//! Local proof: when GitHub refuses to start a repo's CI, its PR merges on the checks loom itself ran on this machine,
//! on exactly the head commit's tree.
//!
//! What it guards against is an agent cutting corners (tests skipped, the wrong tree, a stale run, a check list
//! changed), not a deliberately malicious one: an agent runs as the owner's OS user, so nothing on this machine is
//! unforgeable against it. loom's database is guarded as everywhere else, by the hook that refuses direct writes to it.
//!
//! - The owner names each repo's checks in loom.toml (`[local_proof]`: the program by its full path, the exact
//!   arguments, the folder, the environment) and allows local proof per repo (`LOCAL_PROOF_REPOS`, confirmed like who
//!   merges). What he confirms binds a digest of exactly those checks and the repo's GitHub id, since an agent can
//!   write a config file: a check changed afterwards counts for nothing until he confirms again.
//! - `loom pr prove` runs them (`plan`, then `record` per check): in a fresh read-only export of the head commit, never
//!   a working checkout, with only the environment the check names, each under the heavy lock. The program is named by
//!   full path; what it starts in turn is found on the check's own PATH (`LocalCheck::path`), which the digest binds.
//!   HOME and the other `BASE_ENV` variables still come from loom's environment, recorded with each run, so a tool's
//!   own config there (`~/.cargo/config.toml`) is the agent's.
//! - A PR passes CI on local proof (`ci_on`) only when every check GitHub left red is one it refused to start, in its
//!   own words (`NOT_STARTED`), and every confirmed check's latest run on the head's tree passed. A check that ran
//!   and failed, one still running, no checks at all, or more checks than the sync reads all still block.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::evidence;
use super::gate::short;
use super::settings::list;
use super::{Ctx, emit};
use crate::clock::Ts;
use crate::config::Config;
use crate::domain::event::ty;
use crate::domain::input::EvidenceAdd;
use crate::domain::model::*;
use crate::error::{Error, Result};
use crate::store::{EventQuery, Reader, Tx};

/// The repos whose PRs may merge on local proof when GitHub refuses to start their CI, each stored as
/// `owner/name@id#digest` (`stored_grant`), comma separated. The owner confirms the exact repos and checks.
pub const LOCAL_PROOF_REPOS: &str = "merge.local_proof_repos";

/// The flag on the passing CI evidence a merge on local proof leaves on the PR's items.
pub const MERGED_ON_LOCAL_PROOF: &str = "merged_on_local_proof";

/// The app whose check runs are a workflow's jobs.
const ACTIONS: &str = "github-actions";

/// How GitHub's annotation on a job it refused to start begins its reason (a failed payment, a spending limit, a
/// locked account): "The job was not started because ...". The sync keeps it as the check's `not_started`.
pub const NOT_STARTED: &str = "The job was not started because";

/// Variables every check gets from loom's environment where set: who and where it runs, and its locale.
pub const BASE_ENV: &[&str] = &["HOME", "USER", "LOGNAME", "SHELL", "TMPDIR", "TERM", "LANG", "LC_ALL", "LC_CTYPE"];

/// The system's own program folders, after the check's program's folder on a PATH the check doesn't name.
#[cfg(not(windows))]
const SYSTEM_PATH: &[&str] = &["/usr/local/bin", "/usr/bin", "/bin", "/usr/sbin", "/sbin"];
#[cfg(windows)]
const SYSTEM_PATH: &[&str] = &[r"C:\Windows\System32", r"C:\Windows"];

/// A check a repo's PRs need from a machine when GitHub refuses to run their CI: `argv` (the program by its full path,
/// then each argument exactly) run in `dir`, a folder of the repo ("" for its top), with `BASE_ENV`, its own PATH
/// (`path`), the variables `pass_env` names as loom's environment has them (each set and not empty; never PATH), and
/// `env` exactly.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalCheck {
    #[serde(default)]
    pub dir: String,
    pub argv: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pass_env: Vec<String>,
}

impl LocalCheck {
    /// Why the check can't be run as given, if it can't.
    pub fn problem(&self) -> Option<String> {
        let Some(program) = self.argv.first() else { return Some("a check has an empty argv".into()) };
        if !std::path::Path::new(program).is_absolute() {
            return Some(format!("{program:?} is no full path: name each check's program by its full path"));
        }
        let dir = std::path::Path::new(&self.dir);
        // `\tmp` and `C:tmp` aren't absolute on Windows, but joined to the repo they still leave it.
        let leaves =
            |c: std::path::Component| matches!(c, std::path::Component::ParentDir | std::path::Component::Prefix(_));
        if dir.has_root() || dir.components().any(leaves) {
            return Some(format!("{:?} is no folder inside the repo", self.dir));
        }
        if self.pass_env.iter().any(|n| n.eq_ignore_ascii_case("PATH")) {
            return Some("pass_env names PATH, which would be loom's own: pin PATH in env instead".into());
        }
        None
    }

    /// The folder it runs in, without slashes at either end ("" at the top).
    pub fn folder(&self) -> &str {
        self.dir.trim_matches('/')
    }

    /// The PATH its program's children are found on: `env`'s when it names one, else the program's own folder, then
    /// the system's (`SYSTEM_PATH`). Never loom's own, which differs from one agent to the next.
    pub fn path(&self) -> String {
        if let Some(path) = self.env.get("PATH") {
            return path.clone();
        }
        let program = self.argv.first().map(std::path::Path::new);
        let own = program.and_then(std::path::Path::parent).map(|d| d.to_string_lossy().into_owned());
        let sep = if cfg!(windows) { ";" } else { ":" };
        own.into_iter().chain(SYSTEM_PATH.iter().map(|d| d.to_string())).collect::<Vec<_>>().join(sep)
    }

    /// The environment it runs with, from `inherited` (loom's own): `BASE_ENV` where set, its PATH, each `pass_env`
    /// variable, then `env`. Refused when a `pass_env` variable is unset or empty: a suite that skips its tests
    /// without one would pass and prove nothing.
    pub fn environment(&self, inherited: impl Fn(&str) -> Option<String>) -> Result<BTreeMap<String, String>> {
        let mut out: BTreeMap<String, String> =
            BASE_ENV.iter().filter_map(|n| Some((n.to_string(), inherited(n)?))).collect();
        out.insert("PATH".into(), self.path());
        for name in self.pass_env.iter().filter(|n| !self.env.contains_key(*n)) {
            let value = inherited(name).filter(|v| !v.is_empty()).ok_or_else(|| {
                Error::refused(format!(
                    "{} takes {name} from the environment, where it is unset or empty: set it, or the owner drops it \
                     from the check's pass_env",
                    self.shown()
                ))
            })?;
            out.insert(name.clone(), value);
        }
        out.extend(self.env.clone());
        Ok(out)
    }

    /// What makes it this check and no other: its folder, argv, `env`, `pass_env` names and PATH. Two checks with the
    /// same identity are one check named twice.
    pub fn identity(&self) -> String {
        let mut pass = self.pass_env.clone();
        pass.sort();
        pass.dedup();
        let exact =
            json!({"dir": self.folder(), "argv": self.argv, "env": self.env, "pass_env": pass, "path": self.path()});
        sha256_hex(exact.to_string().as_bytes())
    }

    /// Every value as it is, controls and invisible characters written out, for the owner's confirmation.
    fn exact(&self) -> String {
        let q = |s: &str| super::proven::shown(&format!("{s:?}"));
        let argv: Vec<String> = self.argv.iter().map(|a| q(a)).collect();
        let mut out = format!("[{}] in {}", argv.join(", "), q(&format!("{}/", self.folder())));
        if !self.env.contains_key("PATH") {
            out.push_str(&format!(" on PATH {}", q(&self.path())));
        }
        if !self.env.is_empty() {
            let env: Vec<String> = self.env.iter().map(|(k, v)| format!("{}={}", q(k), q(v))).collect();
            out.push_str(&format!(" with {}", env.join(", ")));
        }
        if !self.pass_env.is_empty() {
            let pass: Vec<String> = self.pass_env.iter().map(|n| q(n)).collect();
            out.push_str(&format!(" passing {}", pass.join(", ")));
        }
        out
    }

    /// Short, for a PR comment.
    fn shown(&self) -> String {
        // The program's own name, on Windows too: no folder, no `.exe`.
        let program = self
            .argv
            .first()
            .map(|p| {
                let name = std::path::Path::new(p).file_name().and_then(|n| n.to_str()).unwrap_or(p);
                name.strip_suffix(".exe").unwrap_or(name)
            })
            .unwrap_or_default();
        let words: Vec<&str> = std::iter::once(program).chain(self.argv.iter().skip(1).map(String::as_str)).collect();
        match self.folder() {
            "" => format!("`{}`", words.join(" ")),
            dir => format!("`{}` in {dir}/", words.join(" ")),
        }
    }
}

/// One check `loom pr prove` ran, in a fresh export of `commit`, whose tree is `tree`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Ran {
    /// `owner/name`.
    pub repo: String,
    pub commit: String,
    pub tree: String,
    /// The digest of the confirmed checks it ran as one of (`fingerprint`).
    pub checks: String,
    /// Which of them it ran as (`LocalCheck::identity`).
    pub check: String,
    pub dir: String,
    pub argv: Vec<String>,
    /// The whole environment it ran with.
    pub env: BTreeMap<String, String>,
    /// The program file `argv[0]` resolved to (links followed), and its SHA-256.
    pub program: String,
    pub program_sha256: String,
    pub exit: i32,
    /// It changed a file of the commit while it ran: a failure, whatever its exit.
    #[serde(default)]
    pub changed: bool,
    pub ms: i64,
    pub machine: String,
    pub os: String,
    /// When loom recorded it (the fact's time).
    #[serde(default, skip_serializing)]
    pub at: Option<Ts>,
}

impl Ran {
    fn is(&self, check: &LocalCheck) -> bool {
        self.check == check.identity()
    }

    /// It ran as its check and left the commit as it was.
    pub fn passed(&self) -> bool {
        self.exit == 0 && !self.changed
    }

    fn shown(&self) -> String {
        let secs = self.ms / 1000;
        let check = LocalCheck { dir: self.dir.clone(), argv: self.argv.clone(), ..Default::default() };
        let at = self.at.map(|t| format!(" at {t}")).unwrap_or_default();
        format!("{} passed on {} ({}){at} in {}m{:02}s", check.shown(), self.machine, self.os, secs / 60, secs % 60)
    }
}

/// Records that `ran` ran: by `loom pr prove` only, from the run itself.
pub fn record(tx: &mut dyn Tx, ctx: &Ctx, ran: &Ran) -> Result<()> {
    let ev = ctx.event(ty::CHECK_RAN_LOCALLY).subject(subject(&ran.tree)).data(serde_json::to_value(ran)?);
    emit(tx, ctx, ev).map(|_| ())
}

fn subject(tree: &str) -> String {
    format!("tree:{tree}")
}

/// The checks recorded on `tree` by `as_of` (all when None), newest first.
pub fn runs_on(r: &dyn Reader, tree: &str, as_of: Option<Ts>) -> Result<Vec<Ran>> {
    let q = EventQuery {
        kinds: vec![ty::CHECK_RAN_LOCALLY.into()],
        subject: Some(subject(tree)),
        newest_first: true,
        ..Default::default()
    };
    Ok(r.events(&q)?
        .into_iter()
        .filter(|e| e.source == Source::Cli && as_of.is_none_or(|t| e.ts <= t))
        .filter_map(|e| Some(Ran { at: Some(e.ts), ..serde_json::from_value(e.data).ok()? }))
        .filter(|ran| ran.tree == tree)
        .collect())
}

/// A check GitHub refused to start: its name and its link, as both GitHub and the merge script name it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Refused {
    pub name: String,
    pub url: Option<String>,
}

/// How the checks on a PR's head stand, for a merge on local proof.
#[derive(Clone, Debug, PartialEq)]
pub enum CiStart {
    Green,
    Running,
    /// GitHub reported no check: nothing says it refused one.
    NoChecks,
    /// Checks that failed without GitHub's refusal, by name: they ran, or nothing says they didn't.
    Failed(Vec<String>),
    /// Every check that isn't green is one GitHub refused to start.
    Refused(Vec<Refused>),
    /// GitHub lists more checks than loom reads, so it can't tell that none of the rest ran.
    Unread,
}

/// How the checks on `pr`'s head stand, as the latest sync read them.
pub fn ci_start(pr: &Pr) -> CiStart {
    match pr.ci {
        CiState::Success => return CiStart::Green,
        CiState::None => return CiStart::NoChecks,
        CiState::Pending => return CiStart::Running,
        CiState::Failure if pr.detail.more_checks => return CiStart::Unread,
        CiState::Failure => {}
    }
    let (mut refused, mut failed, mut running) = (Vec::new(), Vec::new(), false);
    for c in pr.checks.as_array().into_iter().flatten() {
        let name = c.get("name").and_then(Value::as_str).unwrap_or("a check").to_string();
        match crate::gh::snapshot::stored_state(c) {
            CiState::Success | CiState::None => {}
            CiState::Pending => running = true,
            CiState::Failure if refused_to_start(c) => {
                refused.push(Refused { name, url: c.get("url").and_then(Value::as_str).map(str::to_string) })
            }
            CiState::Failure => failed.push(name),
        }
    }
    match (failed.is_empty(), running, refused.is_empty()) {
        (false, _, _) => CiStart::Failed(failed),
        (true, true, _) => CiStart::Running,
        (true, false, true) => CiStart::Failed(Vec::new()),
        (true, false, false) => CiStart::Refused(refused),
    }
}

/// A workflow job GitHub refused to start, by its own account: failed with no step run and GitHub's annotation saying
/// the job was not started. Zero steps alone is no proof.
pub(crate) fn refused_to_start(check: &Value) -> bool {
    check.get("app").and_then(Value::as_str) == Some(ACTIONS)
        && check.get("conclusion").and_then(Value::as_str) == Some("failure")
        && check.get("steps").and_then(Value::as_u64) == Some(0)
        && check.get("not_started").and_then(Value::as_str).is_some_and(|a| a.starts_with(NOT_STARTED))
}

/// A GitHub Actions job that really ran: it took at least one step. A refused job also has a start time, so the
/// time alone does not say it ran.
pub(crate) fn ran_steps(check: &Value) -> bool {
    check.get("app").and_then(Value::as_str) == Some(ACTIONS)
        && check.get("steps").and_then(Value::as_u64).is_some_and(|n| n > 0)
}

/// What a merge on local proof stands on: the head's tree, the checks GitHub refused to start, and each confirmed
/// check's passing run on that tree.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LocalProof {
    pub tree: String,
    pub refused: Vec<Refused>,
    pub runs: Vec<Ran>,
    /// Which checks ran where, as the PR and its items say it.
    pub summary: String,
}

/// The verdict on CI for `pr`'s head: green, or local proof standing in for CI GitHub refused to start.
#[derive(Clone, Debug, PartialEq)]
pub struct CiOn {
    pub ok: bool,
    pub why: String,
    pub proof: Option<LocalProof>,
}

/// What the gate says when no check ran on a PR's head.
const NO_CHECKS: &str = "this repo runs no checks on pull requests: add one, or merge with the owner's approval";

/// Every failed check on the head was cancelled or superseded.
fn only_cancelled(pr: &Pr) -> bool {
    crate::gh::snapshot::only_cancelled(pr.checks.as_array().map_or(&[], Vec::as_slice))
}

/// CI on `pr`'s head now.
pub fn ci_on(r: &dyn Reader, cfg: &Config, pr: &Pr) -> Result<CiOn> {
    ci_on_as_of(r, cfg, pr, None)
}

/// CI on `pr`'s head with the runs recorded by `as_of`: green; or, where the owner allows it with the checks in force,
/// GitHub refused to start every check it left red and every confirmed check's latest run on the head's tree passed.
pub fn ci_on_as_of(r: &dyn Reader, cfg: &Config, pr: &Pr, as_of: Option<Ts>) -> Result<CiOn> {
    let at = pr.head_sha.as_deref().map(short).unwrap_or("its head");
    let no = |why: String| Ok(CiOn { ok: false, why, proof: None });
    let refused = match ci_start(pr) {
        CiStart::Green => return Ok(CiOn { ok: true, why: format!("checks green on {at}"), proof: None }),
        CiStart::Running => match &pr.detail.ci_hold {
            Some(hold) if pr.detail.ci_blocked => return no(format!("CI held on {at}: {hold}")),
            Some(hold) => return no(format!("checks still running on {at}: {hold}")),
            None => return no(format!("checks still running on {at}")),
        },
        CiStart::NoChecks => return no(format!("no checks ran on {at}: {NO_CHECKS}")),
        CiStart::Failed(names) if names.is_empty() => match &pr.detail.ci_hold {
            Some(hold) => return no(format!("checks failed on {at}: {hold}")),
            None => return no(format!("checks failed on {at}")),
        },
        CiStart::Failed(names) if only_cancelled(pr) => {
            return no(format!("CI was cancelled on {at}: {}; re-run it", names.join(", ")));
        }
        CiStart::Failed(names) => return no(format!("checks failed on {at}: {}", names.join(", "))),
        CiStart::Unread => return no(format!("checks failed on {at}, among more checks than loom reads")),
        CiStart::Refused(refused) => refused,
    };
    let names: Vec<&str> = refused.iter().map(|c| c.name.as_str()).collect();
    let unstarted = format!("checks failed on {at}: GitHub refused to start {}", names.join(", "));
    let digest = match granted(r, cfg, pr)? {
        Grant::None => return no(unstarted),
        Grant::Changed => {
            return no(format!(
                "{unstarted}; the [local_proof] checks changed since the owner allowed local proof for {}: he confirms \
                 `{LOCAL_PROOF_REPOS}` again",
                pr.repo
            ));
        }
        Grant::Holds(digest) => digest,
    };
    let Some(tree) = pr.detail.head_tree.clone() else {
        return no(format!("{unstarted}; loom hasn't read the tree of {at} yet: `loom sync gh --pr {}`", pr.url));
    };
    let ran: Vec<Ran> = runs_on(r, &tree, as_of)?.into_iter().filter(|x| x.checks == digest).collect();
    let (mut runs, mut missing) = (Vec::new(), Vec::new());
    for check in &checks_for(cfg, &pr.repo) {
        match ran.iter().find(|x| x.is(check)) {
            Some(x) if x.passed() => runs.push(x.clone()),
            Some(x) if x.changed => {
                missing.push(format!("{} changed files of the commit on tree {}", check.shown(), short(&tree)))
            }
            Some(x) => missing.push(format!("{} failed (exit {}) on tree {}", check.shown(), x.exit, short(&tree))),
            None => missing.push(format!("{} hasn't run on tree {}", check.shown(), short(&tree))),
        }
    }
    if !missing.is_empty() {
        return no(format!("{unstarted}; local proof: {}. Run them: `loom pr prove {}`", missing.join("; "), pr.url));
    }
    let summary = summary(pr, &tree, &names, &runs);
    let why = format!("GitHub refused to start CI on {at}; local proof on tree {}", short(&tree));
    Ok(CiOn { ok: true, why, proof: Some(LocalProof { tree, refused, runs, summary }) })
}

fn summary(pr: &Pr, tree: &str, refused: &[&str], runs: &[Ran]) -> String {
    let at = pr.head_sha.as_deref().map(short).unwrap_or("the head");
    let mut out = format!(
        "Merged on local proof: GitHub refused to start {} on {at}. These ran on its exact tree ({}), in a fresh export \
         of the commit:",
        refused.join(", "),
        short(tree)
    );
    for run in runs {
        out.push_str(&format!("\n- {}", run.shown()));
    }
    out
}

/// What `loom pr prove` runs for `pr`: its head commit and tree, the checks the owner confirmed, and their digest.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub repo: String,
    pub commit: String,
    pub tree: String,
    pub checks: Vec<LocalCheck>,
    pub digest: String,
}

/// The run `loom pr prove` makes for `pr`: refused unless loom synced its head and tree and the owner's grant holds
/// for exactly the checks in force.
pub fn plan(r: &dyn Reader, cfg: &Config, pr: &Pr) -> Result<Plan> {
    let (Some(commit), Some(tree)) = (pr.head_sha.clone(), pr.detail.head_tree.clone()) else {
        return Err(Error::usage(format!(
            "loom hasn't read {}'s head and tree yet: `loom sync gh --pr {}`",
            pr.url, pr.url
        )));
    };
    let digest = match granted(r, cfg, pr)? {
        Grant::Holds(digest) => digest,
        Grant::None => {
            return Err(Error::refused(format!(
                "the owner hasn't allowed local proof for {} (`{LOCAL_PROOF_REPOS}`)",
                pr.repo
            )));
        }
        Grant::Changed => {
            return Err(Error::refused(format!(
                "the [local_proof] checks for {} changed since the owner allowed them: he confirms \
                 `{LOCAL_PROOF_REPOS}` again",
                pr.repo
            )));
        }
    };
    Ok(Plan { repo: pr.repo.clone(), commit, tree, checks: checks_for(cfg, &pr.repo), digest })
}

/// The checks `[local_proof]` names for the repo `full` (`owner/name`), keyed by its `[gh.repos]` key, name or
/// `owner/name`.
fn checks_for(cfg: &Config, full: &str) -> Vec<LocalCheck> {
    let names = |key: &str| match key.contains('/') {
        true => Some(key.to_string()),
        false => cfg.gh.resolve(key).and_then(|(k, _)| cfg.gh.repo_full(&cfg.gh.repos[&k]).ok()),
    };
    let found = cfg.local_proof.iter().find(|(k, _)| names(k).is_some_and(|n| n.eq_ignore_ascii_case(full)));
    found.map(|(_, checks)| checks.clone()).unwrap_or_default()
}

fn how_to_name(key: &str) -> String {
    format!("`[local_proof] {key} = [{{ dir = \"...\", argv = [\"/full/path/to/program\", \"...\"] }}]` in loom.toml")
}

/// The digest the owner's confirmation binds: the repo, its GitHub id and its checks, each value exactly, with the
/// PATH each runs on.
fn fingerprint(full: &str, id: i64, checks: &[LocalCheck]) -> String {
    let paths: Vec<String> = checks.iter().map(LocalCheck::path).collect();
    let exact = json!({"repo": full.to_ascii_lowercase(), "id": id, "checks": checks, "paths": paths});
    sha256_hex(exact.to_string().as_bytes())[..32].to_string()
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// The grant as loom stores it once the owner confirms `repos` (`merge::canonical_repos`): each `owner/name@id` with
/// the digest of the checks he was shown for it. `*` is refused, as is a repo with no checks or one that can't run.
pub fn stored_grant(cfg: &Config, repos: &str) -> Result<String> {
    if repos.trim() == "*" {
        return Err(Error::usage("local proof binds each repo's own checks: name each repo, not *"));
    }
    let entry = |e: &str| {
        let Some((full, id)) = e.split_once('@').and_then(|(f, id)| Some((f, id.parse::<i64>().ok()?))) else {
            return Err(Error::internal(format!("{e} is no owner/name@id")));
        };
        let checks = checks_for(cfg, full);
        if checks.is_empty() {
            let key = cfg.gh.resolve(full).map(|(k, _)| k).unwrap_or_else(|| full.to_string());
            let how = how_to_name(&key);
            return Err(Error::usage(format!("{full} has no checks for local proof; name them first: {how}")));
        }
        if let Some(problem) = checks.iter().find_map(LocalCheck::problem) {
            return Err(Error::usage(format!("{full}'s [local_proof]: {problem}")));
        }
        let mut seen = std::collections::BTreeSet::new();
        if let Some(twice) = checks.iter().find(|c| !seen.insert(c.identity())) {
            return Err(Error::usage(format!("{full}'s [local_proof] names {} twice", twice.shown())));
        }
        Ok(format!("{e}#{}", fingerprint(full, id, &checks)))
    };
    let entries: Vec<String> =
        repos.split(',').map(str::trim).filter(|e| !e.is_empty()).map(entry).collect::<Result<_>>()?;
    Ok(entries.join(","))
}

/// loom's words for the grant changing from `before` to `after` (both as stored, `stored_grant`): each repo it adds,
/// or whose checks or GitHub id changed, with its checks, every value exactly; each repo it takes away; how many then.
pub fn change_words(cfg: &Config, before: &str, after: &str) -> String {
    let d = list::diff(before, after, list::By::Name);
    if d.count == 0 {
        return "Merge PRs only on green CI (no local proof)".to_string();
    }
    let checked = |entry: &str, note: &str| {
        let full = list::name(entry);
        let checks: Vec<String> = checks_for(cfg, full).iter().map(LocalCheck::exact).collect();
        format!("{}{note}: {}", super::proven::shown(full), checks.join("; "))
    };
    let mut gained: Vec<String> = d.added.iter().map(|e| checked(e, "")).collect();
    gained.extend(d.replaced.iter().map(|(was, e)| match list::id(was) == list::id(e) {
        true => checked(e, " (checks changed)"),
        false => checked(e, &format!(" ({})", super::merge::ANOTHER_REPO)),
    }));
    let removed: Vec<String> = d.removed.iter().map(|e| super::proven::shown(list::name(e))).collect();
    let allowed = format!(
        "Let PRs merge when GitHub refuses to start their CI, on loom's own passing runs, in a fresh export of the head \
         commit, of: {}",
        gained.join(" | ")
    );
    if list::entries(before).is_empty() {
        return allowed;
    }
    let (removed, n) = (removed.join(", "), super::merge::repo_count(d.count));
    match (gained.is_empty(), removed.is_empty()) {
        (false, false) => format!("{allowed}; no longer for {removed} ({n} in all)"),
        (false, true) => format!("{allowed} ({n} in all)"),
        (true, false) => format!("Stop local proof for {removed} ({n} left)"),
        (true, true) => format!("Keep local proof for the same {n} (nothing changes)"),
    }
}

/// The owner's grant for a PR's repo.
#[derive(Debug, PartialEq)]
enum Grant {
    None,
    /// It names the repo, but the checks in force are not the ones he confirmed.
    Changed,
    /// It names the repo with the checks in force: their digest.
    Holds(String),
}

/// Whether the owner's grant holds for `pr`: the same GitHub repo by name and id, with the checks in force still the
/// ones he confirmed.
fn granted(r: &dyn Reader, cfg: &Config, pr: &Pr) -> Result<Grant> {
    let grant = super::settings::get(r, cfg, LOCAL_PROOF_REPOS)?;
    let Some(id) = pr.detail.repo_id else { return Ok(Grant::None) };
    for e in grant.split(',').map(str::trim) {
        let Some((who, confirmed)) = e.rsplit_once('#') else { continue };
        let same =
            who.split_once('@').is_some_and(|(name, i)| name.eq_ignore_ascii_case(&pr.repo) && i.parse() == Ok(id));
        if !same {
            continue;
        }
        let now = fingerprint(&pr.repo, id, &checks_for(cfg, &pr.repo));
        return Ok(if now == confirmed { Grant::Holds(now) } else { Grant::Changed });
    }
    Ok(Grant::None)
}

/// The local proof a merge gate passed on, for `head`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Authorized {
    pub head: String,
    pub proof: LocalProof,
}

/// The merge gate for `pr` at its head passed on `proof`: kept, so the merge is recorded on what authorized it, not
/// on what holds when the merge is seen.
pub fn authorize(tx: &mut dyn Tx, ctx: &Ctx, pr: &Pr, proof: &LocalProof) -> Result<()> {
    let Some(head) = pr.head_sha.clone() else { return Ok(()) };
    let data = serde_json::to_value(Authorized { head, proof: proof.clone() })?;
    emit(tx, ctx, ctx.event(ty::MERGE_ON_LOCAL_PROOF).subject(pr_subject(&pr.url)).data(data)).map(|_| ())
}

fn pr_subject(url: &str) -> String {
    format!("pr:{url}")
}

/// The local proof the latest merge gate for `pr` passed on, when it was for the head that merged.
pub fn authorized(r: &dyn Reader, pr: &Pr) -> Result<Option<LocalProof>> {
    let Some(head) = pr.head_sha.as_deref() else { return Ok(None) };
    let q = EventQuery {
        kinds: vec![ty::MERGE_ON_LOCAL_PROOF.into()],
        subject: Some(pr_subject(&pr.url)),
        newest_first: true,
        ..Default::default()
    };
    let latest = r.events(&q)?.into_iter().find(|e| e.source == Source::Cli);
    let latest = latest.and_then(|e| serde_json::from_value::<Authorized>(e.data).ok());
    Ok(latest.filter(|a| a.head == head).map(|a| a.proof))
}

/// The PR merged on local proof: one passing CI fact on each of its items, naming that head, the tree and which checks
/// ran where. Once per item and head.
pub fn record_merged(tx: &mut dyn Tx, ctx: &Ctx, pr: &Pr, proof: &LocalProof) -> Result<()> {
    let Some(head) = pr.head_sha.as_deref() else { return Ok(()) };
    for work in pr.work_id.iter().chain(&pr.also_work) {
        let recorded = tx
            .evidence(work)?
            .into_iter()
            .any(|e| e.flags.iter().any(|f| f == MERGED_ON_LOCAL_PROOF) && e.revision.as_deref() == Some(head));
        if recorded || tx.work(work)?.is_none() {
            continue;
        }
        let input = EvidenceAdd {
            work_id: work.clone(),
            kind: EvidenceKind::Ci,
            proof_n: None,
            revision: Some(head.to_string()),
            reference: Some(format!("{}/checks", pr.url)),
            body_md: proof.summary.clone(),
            ok: true,
            flags: vec![MERGED_ON_LOCAL_PROOF.to_string()],
        };
        evidence::add(tx, ctx, &input)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pr(ci: CiState, checks: Value) -> Pr {
        let mut p: Pr = serde_json::from_value(json!({
            "url": "https://github.com/acme/acme-app/pull/7", "repo": "acme/acme-app", "number": 7,
            "author_id": null, "branch": null, "base": null, "work_id": null, "title": null, "state": "open",
            "review": "none", "awaiting": "none", "review_rounds": 0, "ci": "none", "checks": [],
            "head_sha": "1234567abcd", "merge_sha": null, "opened_at": null, "merged_at": null,
            "synced_at": "2026-11-03T10:00:00.000Z", "detail": {}
        }))
        .unwrap();
        p.ci = ci;
        p.checks = checks;
        p
    }

    const BILLING: &str = "The job was not started because recent account payments have failed or your spending \
                           limit needs to be increased.";

    fn job(name: &str, conclusion: Option<&str>, steps: Option<u64>, annotation: Option<&str>) -> Value {
        let state = match conclusion {
            Some("success" | "skipped") => "success",
            Some(_) => "failure",
            None => "pending",
        };
        json!({"name": name, "conclusion": conclusion, "state": state, "app": ACTIONS, "steps": steps,
            "not_started": annotation, "url": format!("https://ci.example/{name}")})
    }

    fn refused(name: &str) -> Value {
        job(name, Some("failure"), Some(0), Some(BILLING))
    }

    fn by(names: &[&str]) -> CiStart {
        let each = names.iter().map(|n| Refused { name: n.to_string(), url: Some(format!("https://ci.example/{n}")) });
        CiStart::Refused(each.collect())
    }

    /// Only jobs GitHub itself says it refused to start give way to local proof. A red check that ran blocks, and so
    /// does a job with no steps but no refusal, another app's check, a status context, one still running, no checks
    /// at all, and one stored before loom read steps and annotations.
    #[test]
    fn ci_start_takes_only_githubs_own_refusal() {
        let cases: Vec<(&str, CiState, Value, CiStart)> = vec![
            ("green", CiState::Success, json!([job("build", Some("success"), Some(9), None)]), CiStart::Green),
            ("none reported", CiState::None, json!([]), CiStart::NoChecks),
            ("every job refused", CiState::Failure, json!([refused("a"), refused("b")]), by(&["a", "b"])),
            (
                "refused beside green and skipped",
                CiState::Failure,
                json!([
                    refused("a"),
                    job("lint", Some("success"), Some(3), None),
                    job("deploy", Some("skipped"), Some(0), None)
                ]),
                by(&["a"]),
            ),
            (
                "a job that ran and failed",
                CiState::Failure,
                json!([refused("a"), job("test", Some("failure"), Some(4), None)]),
                CiStart::Failed(vec!["test".into()]),
            ),
            (
                "no steps but no refusal",
                CiState::Failure,
                json!([job("a", Some("failure"), Some(0), None)]),
                CiStart::Failed(vec!["a".into()]),
            ),
            (
                "another annotation",
                CiState::Failure,
                json!([job("a", Some("failure"), Some(0), Some("Process completed with exit code 1."))]),
                CiStart::Failed(vec!["a".into()]),
            ),
            (
                "a cancelled job",
                CiState::Failure,
                json!([job("test", Some("cancelled"), Some(0), Some(BILLING))]),
                CiStart::Failed(vec!["test".into()]),
            ),
            (
                "another app's red check",
                CiState::Failure,
                json!([{"name": "coverage", "conclusion": "failure", "state": "failure", "app": "codecov", "steps": 0,
                    "not_started": BILLING}]),
                CiStart::Failed(vec!["coverage".into()]),
            ),
            (
                "a status context failed",
                CiState::Failure,
                json!([{"name": "ci/jenkins", "conclusion": "failure", "state": "failure"}]),
                CiStart::Failed(vec!["ci/jenkins".into()]),
            ),
            (
                "stored before steps were read",
                CiState::Failure,
                json!([{"name": "a", "conclusion": "failure", "state": "failure", "app": ACTIONS}]),
                CiStart::Failed(vec!["a".into()]),
            ),
            ("still running", CiState::Pending, json!([refused("a"), job("t", None, None, None)]), CiStart::Running),
            ("pending with no check listed", CiState::Pending, json!([refused("a")]), CiStart::Running),
            (
                "failed while a job is still queued",
                CiState::Failure,
                json!([refused("a"), job("test", None, None, None)]),
                CiStart::Running,
            ),
            ("failed with no check listed", CiState::Failure, json!([]), CiStart::Failed(vec![])),
        ];
        for (case, ci, checks, want) in cases {
            assert_eq!(ci_start(&pr(ci, checks)), want, "{case}");
        }
        let mut unread = pr(CiState::Failure, json!([refused("a")]));
        unread.detail.more_checks = true;
        assert_eq!(ci_start(&unread), CiStart::Unread, "a check loom never read may have run");
    }

    /// A check runs exactly as named: its program by full path, inside the repo, with only the environment it names.
    #[test]
    fn a_check_runs_only_as_named() {
        let check = |dir: &str, argv: &[&str]| LocalCheck {
            dir: dir.into(),
            argv: argv.iter().map(|a| a.to_string()).collect(),
            ..Default::default()
        };
        // A full path on this platform.
        let (bin, cargo) = if cfg!(windows) {
            (r"C:\rust\bin", r"C:\rust\bin\cargo.exe")
        } else {
            ("/opt/rust/bin", "/opt/rust/bin/cargo")
        };
        assert_eq!(check("loom", &[cargo, "test"]).problem(), None);
        let mut refused = vec![
            ("relative program", check("", &["cargo", "test"])),
            ("empty argv", check("", &[])),
            ("absolute dir", check("/tmp", &[cargo])),
            ("dir outside the repo", check("loom/../..", &[cargo])),
        ];
        if cfg!(windows) {
            refused.push(("drive dir", check(r"C:\tmp", &[cargo])));
            refused.push(("drive-relative dir", check("C:tmp", &[cargo])));
        }
        for (case, c) in refused {
            assert!(c.problem().is_some(), "{case}");
        }
        for name in ["PATH", "Path", "path"] {
            let loom_path = LocalCheck { pass_env: vec![name.into()], ..check("loom", &[cargo]) };
            let problem = loom_path.problem().unwrap_or_default();
            assert!(problem.contains("pin PATH in env"), "{name} is the check's own, never loom's: {problem:?}");
        }
        let c = LocalCheck {
            env: BTreeMap::from([("RUST_TEST_THREADS".into(), "2".into())]),
            pass_env: vec!["CARGO_TARGET_DIR".into()],
            ..check("loom", &[cargo, "test"])
        };
        let mine = BTreeMap::from([
            ("PATH", "/agent/bin"),
            ("CARGO_TARGET_DIR", "/t"),
            ("RUSTFLAGS", "-C x"),
            ("HOME", "/h"),
            ("DATABASE_URL", ""),
        ]);
        let inherited = |k: &str| mine.get(k).map(|v| v.to_string());
        let sep = if cfg!(windows) { ";" } else { ":" };
        let path = format!("{bin}{sep}{}", SYSTEM_PATH.join(sep));
        let want = BTreeMap::from([
            ("CARGO_TARGET_DIR".to_string(), "/t".to_string()),
            ("HOME".into(), "/h".into()),
            ("PATH".into(), path),
            ("RUST_TEST_THREADS".into(), "2".into()),
        ]);
        assert_eq!(c.environment(inherited).unwrap(), want, "RUSTFLAGS isn't named, and PATH is the check's own");
        let pinned = LocalCheck { env: BTreeMap::from([("PATH".into(), "/only".into())]), ..c.clone() };
        assert_eq!(pinned.environment(inherited).unwrap()["PATH"], "/only", "a PATH the check names");

        for (case, name) in [("set to the empty string", "DATABASE_URL"), ("unset", "REDIS_URL")] {
            let unset = LocalCheck { pass_env: vec![name.into()], ..c.clone() };
            let e = unset.environment(inherited).expect_err(case);
            let want = format!("takes {name} from the environment, where it is unset or empty");
            assert!(e.message.contains(&want), "{case}: {}", e.message);
        }
    }

    /// A check's identity is everything it runs with: its environment and PATH too, so two alike but for those are
    /// two checks; the order of `pass_env` and a folder's slashes are not.
    #[test]
    fn a_checks_identity_is_everything_it_runs_with() {
        let base =
            LocalCheck { dir: "loom".into(), argv: vec!["/bin/cargo".into(), "test".into()], ..Default::default() };
        let differs = [
            LocalCheck { env: BTreeMap::from([("FEATURES".into(), "x".into())]), ..base.clone() },
            LocalCheck { env: BTreeMap::from([("PATH".into(), "/bin".into())]), ..base.clone() },
            LocalCheck { pass_env: vec!["DATABASE_URL".into()], ..base.clone() },
            LocalCheck { argv: vec!["/usr/bin/cargo".into(), "test".into()], ..base.clone() },
        ];
        for other in differs {
            assert_ne!(other.identity(), base.identity(), "{other:?}");
        }
        let same = LocalCheck { dir: "/loom/".into(), ..base.clone() };
        assert_eq!(same.identity(), base.identity());
        let ab = LocalCheck { pass_env: vec!["A".into(), "B".into()], ..base.clone() };
        let ba = LocalCheck { pass_env: vec!["B".into(), "A".into()], ..base };
        assert_eq!(ab.identity(), ba.identity());
    }

    /// The digest changes with any byte of any value, an argument's spaces and boundaries included, and with the
    /// repo's GitHub id; the words show every value with controls written out.
    #[test]
    fn the_digest_binds_every_exact_value() {
        let check =
            |argv: &[&str]| LocalCheck { argv: argv.iter().map(|a| a.to_string()).collect(), ..Default::default() };
        let base = fingerprint("acme/app", 1, &[check(&["/bin/sh", "-c", "cargo test"])]);
        let variants = [
            fingerprint("acme/app", 1, &[check(&["/bin/sh", "-c", "cargo  test"])]),
            fingerprint("acme/app", 1, &[check(&["/bin/sh", "-c", "cargo", "test"])]),
            fingerprint("acme/app", 1, &[check(&["/bin/sh", "-c cargo test"])]),
            fingerprint("acme/app", 2, &[check(&["/bin/sh", "-c", "cargo test"])]),
            fingerprint("acme/other", 1, &[check(&["/bin/sh", "-c", "cargo test"])]),
        ];
        for v in variants {
            assert_ne!(v, base);
        }
        assert_eq!(
            base,
            fingerprint("ACME/app", 1, &[check(&["/bin/sh", "-c", "cargo test"])]),
            "a name's case is not"
        );
        let shown = check(&["/bin/sh", "-c", "echo\u{1b}[2Jok\u{202e}"]).exact();
        assert!(!shown.contains('\u{1b}') && !shown.contains('\u{202e}'), "{shown}");
        assert!(shown.contains("\\u{202e}"), "{shown}");
    }
}
