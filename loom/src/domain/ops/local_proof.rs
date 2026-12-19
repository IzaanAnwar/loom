//! Local proof: when GitHub can't start a repo's CI, its PR merges on the checks loom saw pass on this machine, on
//! exactly the head's tree. `loom lock run heavy` records each command it ran (`record`), keyed by the tree it ran on,
//! never by branch or commit: a rebase onto the same tree keeps its proof. The owner names each repo's checks in
//! loom.toml (`[local_proof]`) and allows it per repo (`LOCAL_PROOF_REPOS`, confirmed like who merges): what he confirms
//! binds the exact checks he was shown, since an agent can write a config file. Only CI that never started gives way: a
//! job GitHub put on no runner, or no check at all. A red check that ran still blocks.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::evidence;
use super::gate::short;
use super::{Ctx, emit};
use crate::clock::Ts;
use crate::config::Config;
use crate::domain::event::ty;
use crate::domain::input::EvidenceAdd;
use crate::domain::model::*;
use crate::error::{Error, Result};
use crate::store::{EventQuery, Reader, Tx};

/// The repos whose PRs may merge on local proof when GitHub can't start their CI, each stored as `owner/name@id#checks`
/// (`stored_grant`), comma separated, or `*#checks`. The owner confirms the exact repos and checks, as for who merges.
pub const LOCAL_PROOF_REPOS: &str = "merge.local_proof_repos";

/// The flag on the passing CI evidence a merge on local proof leaves on the PR's items.
pub const MERGED_ON_LOCAL_PROOF: &str = "merged_on_local_proof";

/// The app whose check runs are a workflow's jobs.
const ACTIONS: &str = "github-actions";

/// A check a repo's PRs need from a machine when GitHub can't run its CI: `run`, the command as given to `loom lock
/// run heavy --`, in `dir`, a folder of the repo ("" for its top).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LocalCheck {
    #[serde(default)]
    pub dir: String,
    pub run: String,
}

impl LocalCheck {
    /// Whether `ran` is this check: the same folder and the same words.
    fn is(&self, ran: &Ran) -> bool {
        let words = |s: &str| s.split_whitespace().map(str::to_string).collect::<Vec<_>>();
        folder(&self.dir) == folder(&ran.dir) && words(&self.run) == words(&ran.command)
    }

    fn shown(&self) -> String {
        match folder(&self.dir) {
            "" => format!("`{}`", self.run),
            dir => format!("`{}` in {dir}/", self.run),
        }
    }
}

fn folder(dir: &str) -> &str {
    dir.trim_matches('/')
}

/// One command `loom lock run heavy` ran on a tree: the files were the same before and after it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Ran {
    pub tree: String,
    /// The folder it ran in, from the top of the repo ("" at the top).
    pub dir: String,
    pub command: String,
    /// The file the command's program resolved to, so a look can tell the real tool from a stand-in on PATH.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<String>,
    pub exit: i32,
    pub ms: i64,
    pub machine: String,
    pub os: String,
    /// The commit checked out; the tree is what counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    /// When loom recorded it (the fact's time).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<Ts>,
}

impl Ran {
    fn shown(&self) -> String {
        let secs = self.ms / 1000;
        let check = LocalCheck { dir: self.dir.clone(), run: self.command.clone() };
        let at = self.at.map(|t| format!(" at {t}")).unwrap_or_default();
        format!("{} passed on {} ({}){at} in {}m{:02}s", check.shown(), self.machine, self.os, secs / 60, secs % 60)
    }
}

/// Records that `ran` ran: by `loom lock run heavy` only, from the run itself.
pub fn record(tx: &mut dyn Tx, ctx: &Ctx, ran: &Ran) -> Result<()> {
    let ev = ctx.event(ty::CHECK_RAN_LOCALLY).subject(&subject(&ran.tree)).data(serde_json::to_value(ran)?);
    emit(tx, ctx, ev).map(|_| ())
}

fn subject(tree: &str) -> String {
    format!("tree:{tree}")
}

/// The commands recorded on `tree`, newest first.
pub fn runs_on(r: &dyn Reader, tree: &str) -> Result<Vec<Ran>> {
    let q = EventQuery {
        kinds: vec![ty::CHECK_RAN_LOCALLY.into()],
        subject: Some(subject(tree)),
        newest_first: true,
        ..Default::default()
    };
    Ok(r.events(&q)?
        .into_iter()
        .filter(|e| e.source == Source::Cli)
        .filter_map(|e| Some(Ran { at: Some(e.ts), ..serde_json::from_value(e.data).ok()? }))
        .filter(|ran| ran.tree == tree)
        .collect())
}

/// How the checks on a PR's head stand, for a merge on local proof.
#[derive(Clone, Debug, PartialEq)]
pub enum CiStart {
    Green,
    Running,
    /// Checks that ran and failed, by name: a red CI that ran blocks.
    Failed(Vec<String>),
    /// GitHub started none of the checks that aren't green: the jobs it never put on a runner, by name; none when it
    /// reported no check at all.
    NotStarted(Vec<String>),
    /// GitHub lists more checks than loom reads, so it can't tell that none of the rest ran.
    Unread,
}

/// How the checks on `pr`'s head stand, as the latest sync read them.
pub fn ci_start(pr: &Pr) -> CiStart {
    match pr.ci {
        CiState::Success => return CiStart::Green,
        CiState::None => return CiStart::NotStarted(Vec::new()),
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
            CiState::Failure if never_started(c) => refused.push(name),
            CiState::Failure => failed.push(name),
        }
    }
    match (failed.is_empty(), running, refused.is_empty()) {
        (false, _, _) => CiStart::Failed(failed),
        (true, true, _) => CiStart::Running,
        (true, false, true) => CiStart::Failed(Vec::new()),
        (true, false, false) => CiStart::NotStarted(refused),
    }
}

/// A workflow job that failed without running a single step: GitHub never put it on a runner (billing, a spending
/// limit, no runner for its labels). Another app's check reports no steps at all, so only a job's count tells.
fn never_started(check: &Value) -> bool {
    check.get("app").and_then(Value::as_str) == Some(ACTIONS)
        && check.get("conclusion").and_then(Value::as_str) == Some("failure")
        && check.get("steps").and_then(Value::as_u64) == Some(0)
}

/// What a merge on local proof stands on: the head's tree, the jobs GitHub never started, and each required check's
/// passing run on that tree.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LocalProof {
    pub tree: String,
    pub refused: Vec<String>,
    pub runs: Vec<Ran>,
    /// Which checks ran where, as the PR and its items say it.
    pub summary: String,
}

/// The verdict on CI for `pr`'s head: green, or local proof standing in for CI GitHub couldn't start.
#[derive(Clone, Debug, PartialEq)]
pub struct CiOn {
    pub ok: bool,
    pub why: String,
    pub proof: Option<LocalProof>,
}

/// CI on `pr`'s head: green; or, where the owner allows it, GitHub started none of it and every check `[local_proof]`
/// names for the repo passed on the head's exact tree, its latest run on that tree deciding.
pub fn ci_on(r: &dyn Reader, cfg: &Config, pr: &Pr) -> Result<CiOn> {
    let at = pr.head_sha.as_deref().map(short).unwrap_or("its head");
    let no = |why: String| Ok(CiOn { ok: false, why, proof: None });
    let refused = match ci_start(pr) {
        CiStart::Green => return Ok(CiOn { ok: true, why: format!("checks green on {at}"), proof: None }),
        CiStart::Running => return no(format!("checks still running on {at}")),
        CiStart::Failed(names) if names.is_empty() => return no(format!("checks failed on {at}")),
        CiStart::Failed(names) => return no(format!("checks failed on {at}: {}", names.join(", "))),
        CiStart::Unread => return no(format!("checks failed on {at}, among more checks than loom reads")),
        CiStart::NotStarted(refused) => refused,
    };
    let unstarted = match refused.as_slice() {
        [] => format!("no checks ran on {at}"),
        names => format!("checks failed on {at}: GitHub never started {}", names.join(", ")),
    };
    match granted(cfg, &super::settings::get(r, cfg, LOCAL_PROOF_REPOS)?, pr) {
        Grant::None => return no(unstarted),
        Grant::Changed => {
            return no(format!(
                "{unstarted}; the [local_proof] checks changed since the owner allowed local proof for {}: he confirms \
                 `{LOCAL_PROOF_REPOS}` again",
                pr.repo
            ));
        }
        Grant::Holds => {}
    }
    let required = checks_for(cfg, &pr.repo);
    if required.is_empty() {
        return no(format!("{unstarted}; local proof needs the repo's checks: {}", how_to_name(&repo_key(cfg, pr))));
    }
    let Some(tree) = pr.detail.head_tree.clone() else {
        return no(format!("{unstarted}; loom hasn't read the tree of {at} yet: `loom sync gh --pr {}`", pr.url));
    };
    let ran = runs_on(r, &tree)?;
    let (mut runs, mut missing) = (Vec::new(), Vec::new());
    for check in &required {
        match ran.iter().find(|x| check.is(x)) {
            Some(x) if x.exit == 0 => runs.push(x.clone()),
            Some(x) => missing.push(format!("{} failed (exit {}) on tree {}", check.shown(), x.exit, short(&tree))),
            None => missing.push(format!("{} hasn't run on tree {}", check.shown(), short(&tree))),
        }
    }
    if !missing.is_empty() {
        return no(format!(
            "{unstarted}; local proof: {}. Run each with `loom lock run heavy -- <command>` in a clean checkout of {at}",
            missing.join("; ")
        ));
    }
    let summary = summary(pr, &tree, &refused, &runs);
    let why = format!("GitHub couldn't start CI on {at}; local proof on tree {}", short(&tree));
    Ok(CiOn { ok: true, why, proof: Some(LocalProof { tree, refused, runs, summary }) })
}

fn summary(pr: &Pr, tree: &str, refused: &[String], runs: &[Ran]) -> String {
    let at = pr.head_sha.as_deref().map(short).unwrap_or("the head");
    let ci = match refused {
        [] => "GitHub reported no checks".to_string(),
        names => format!("GitHub never started {}", names.join(", ")),
    };
    let mut out = format!("Merged on local proof: {ci} on {at}. These ran on its exact tree ({}):", short(tree));
    for run in runs {
        out.push_str(&format!("\n- {}", run.shown()));
    }
    out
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

fn repo_key(cfg: &Config, pr: &Pr) -> String {
    cfg.gh.resolve(&pr.repo).map(|(k, _)| k).unwrap_or_else(|| pr.repo.clone())
}

fn how_to_name(key: &str) -> String {
    format!("`[local_proof] {key} = [{{ dir = \"...\", run = \"...\" }}]` in loom.toml")
}

/// The checks the owner confirmed: a digest of each check's folder and words, in order.
fn fingerprint(checks: &[LocalCheck]) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    for c in checks {
        let words: Vec<&str> = c.run.split_whitespace().collect();
        h.update(format!("{}\u{1f}{}\u{1e}", folder(&c.dir), words.join(" ")).as_bytes());
    }
    h.finalize().iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// Every repo's checks, for a grant of `*`.
fn fingerprint_all(cfg: &Config) -> String {
    let each: Vec<LocalCheck> = cfg
        .local_proof
        .iter()
        .flat_map(|(key, checks)| {
            std::iter::once(LocalCheck { dir: String::new(), run: key.clone() }).chain(checks.clone())
        })
        .collect();
    fingerprint(&each)
}

/// The grant as loom stores it once the owner confirms `repos` (`merge::canonical_repos`): each `owner/name@id` with
/// the fingerprint of the checks he was shown for it, or `*` with every repo's. A repo with no checks is refused: there
/// would be nothing to prove.
pub fn stored_grant(cfg: &Config, repos: &str) -> Result<String> {
    if repos.trim() == "*" {
        return Ok(format!("*#{}", fingerprint_all(cfg)));
    }
    let entry = |e: &str| {
        let full = e.split('@').next().unwrap_or(e);
        match checks_for(cfg, full) {
            none if none.is_empty() => Err(Error::usage(format!(
                "{full} has no checks for local proof; name them first: {}",
                how_to_name(cfg.gh.resolve(full).map(|(k, _)| k).as_deref().unwrap_or(full))
            ))),
            checks => Ok(format!("{e}#{}", fingerprint(&checks))),
        }
    };
    let entries: Vec<String> =
        repos.split(',').map(str::trim).filter(|e| !e.is_empty()).map(entry).collect::<Result<_>>()?;
    Ok(entries.join(","))
}

/// loom's words for the grant `stored` (`stored_grant`) as the owner confirms it: each repo and its exact checks.
pub fn grant_words(cfg: &Config, stored: &str) -> String {
    let shown = |checks: &[LocalCheck]| checks.iter().map(LocalCheck::shown).collect::<Vec<_>>().join(", ");
    let repos: Vec<(String, Vec<LocalCheck>)> = match stored.split('#').next() {
        Some("*") => cfg.local_proof.iter().map(|(k, c)| (k.clone(), c.clone())).collect(),
        _ => stored
            .split(',')
            .filter_map(|e| e.trim().split('@').next().filter(|n| !n.is_empty()))
            .map(|full| (super::proven::shown(full), checks_for(cfg, full)))
            .collect(),
    };
    if repos.is_empty() {
        return "Merge PRs only on green CI (no local proof)".to_string();
    }
    let each: Vec<String> = repos.iter().map(|(repo, checks)| format!("{repo}: {}", shown(checks))).collect();
    let every = if stored.starts_with('*') { " (every repo; these checks)" } else { "" };
    format!(
        "Let PRs merge when GitHub can't start their CI, on loom's recorded passes on the head's exact tree of{every}: {}",
        each.join("; ")
    )
}

/// The owner's grant for `pr`'s repo.
#[derive(Debug, PartialEq)]
enum Grant {
    None,
    /// It names the repo, but the checks are no longer the ones he confirmed.
    Changed,
    /// It names the repo, with the checks he confirmed.
    Holds,
}

/// Whether the stored `grant` holds for `pr`: `*`, or the same GitHub repo by name and id, with the checks in force
/// still the ones the owner confirmed.
fn granted(cfg: &Config, grant: &str, pr: &Pr) -> Grant {
    for e in grant.split(',').map(str::trim) {
        let Some((who, confirmed)) = e.rsplit_once('#') else { continue };
        let same_repo = who.split_once('@').is_some_and(|(name, id)| {
            name.eq_ignore_ascii_case(&pr.repo) && pr.detail.repo_id.is_some_and(|r| id.parse() == Ok(r))
        });
        let now = match (who, same_repo) {
            ("*", _) => fingerprint_all(cfg),
            (_, true) => fingerprint(&checks_for(cfg, &pr.repo)),
            _ => continue,
        };
        return if now == confirmed { Grant::Holds } else { Grant::Changed };
    }
    Grant::None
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
    use serde_json::json;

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

    fn job(name: &str, conclusion: Option<&str>, steps: Option<u64>) -> Value {
        let state = match conclusion {
            Some("success" | "skipped") => "success",
            Some(_) => "failure",
            None => "pending",
        };
        json!({"name": name, "conclusion": conclusion, "state": state, "app": ACTIONS, "steps": steps})
    }

    /// Only jobs GitHub put on no runner give way to local proof; a red check that ran blocks, and so does any check
    /// still running, a check of another app, or one stored before loom read step counts.
    #[test]
    fn ci_start_tells_refused_jobs_from_checks_that_ran() {
        let refused = |n: &str| job(n, Some("failure"), Some(0));
        let cases: Vec<(&str, CiState, Value, CiStart)> = vec![
            ("green", CiState::Success, json!([job("build", Some("success"), Some(9))]), CiStart::Green),
            ("none reported", CiState::None, json!([]), CiStart::NotStarted(vec![])),
            (
                "every job refused",
                CiState::Failure,
                json!([refused("a"), refused("b")]),
                CiStart::NotStarted(vec!["a".into(), "b".into()]),
            ),
            (
                "refused beside green and skipped",
                CiState::Failure,
                json!([refused("a"), job("lint", Some("success"), Some(3)), job("deploy", Some("skipped"), Some(0))]),
                CiStart::NotStarted(vec!["a".into()]),
            ),
            (
                "a job that ran and failed",
                CiState::Failure,
                json!([refused("a"), job("test", Some("failure"), Some(4))]),
                CiStart::Failed(vec!["test".into()]),
            ),
            (
                "a cancelled job",
                CiState::Failure,
                json!([job("test", Some("cancelled"), Some(0))]),
                CiStart::Failed(vec!["test".into()]),
            ),
            (
                "another app's red check has no steps",
                CiState::Failure,
                json!([{"name": "coverage", "conclusion": "failure", "state": "failure", "app": "codecov", "steps": 0}]),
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
            ("still running", CiState::Pending, json!([refused("a"), job("test", None, None)]), CiStart::Running),
            ("pending with no check listed", CiState::Pending, json!([refused("a")]), CiStart::Running),
            (
                "failed while a job is still queued",
                CiState::Failure,
                json!([refused("a"), job("test", None, None)]),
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

    /// A check is its folder and its words: a run elsewhere in the repo, or of another command, is not it.
    #[test]
    fn a_run_is_a_check_by_folder_and_words() {
        let check = LocalCheck { dir: "loom/".into(), run: "cargo test  --locked".into() };
        let ran = |dir: &str, command: &str| Ran {
            tree: "t".into(),
            dir: dir.into(),
            command: command.into(),
            program: None,
            exit: 0,
            ms: 1,
            machine: "m".into(),
            os: "macos".into(),
            head: None,
            at: None,
        };
        let cases = [
            ("same", "loom", "cargo test --locked", true),
            ("slashes", "/loom/", "cargo test --locked", true),
            ("another folder", "", "cargo test --locked", false),
            ("fewer words", "loom", "cargo test", false),
            ("more words", "loom", "cargo test --locked -- skills", false),
        ];
        for (case, dir, command, want) in cases {
            assert_eq!(check.is(&ran(dir, command)), want, "{case}");
        }
    }
}
