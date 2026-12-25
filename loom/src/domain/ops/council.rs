//! The council (`[[council.check]]` in loom.toml): checks computed from loom's facts for one PR at one head. Each
//! result is recorded as a `council.checked` fact when it changes. A PR is ready to merge once every merge check that
//! applies to it passes on its current head (`ops::merge`).

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::gate::{names_other_pr, same_sha, short};
use super::{Ctx, emit};
use crate::config::Config;
use crate::domain::event::ty;
use crate::domain::model::*;
use crate::error::{Error, Result};
use crate::gh::glob::glob_match;
use crate::store::{EventQuery, PrQuery, Reader, Tx};

pub const ACTOR: &str = "service:council";

#[derive(Clone, Debug, Default, Deserialize)]
pub struct CouncilConfig {
    #[serde(default)]
    pub check: Vec<CheckConfig>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckKind {
    /// Passing review evidence on the PR's head, recorded by anyone but a builder run.
    ReviewOnHead,
    /// The head's checks green (or the repo runs none).
    CiOnHead,
    /// Passing evidence carrying `flag` (on the head unless `on_head = false`).
    EvidenceFlag,
    /// The PR's migration numbers appear in no other open or merged PR of the repo under another file name.
    MigrationUnique,
    /// A passing `deploy_audit` (templates/deploy-audit.md) on the head, or for a release after the last merge.
    DeployAudit,
    /// The owner's look: passes once the owner looked at this PR (`merge::looked`), once per PR.
    Owner,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum When {
    #[default]
    Merge,
    Release,
}

/// One check. Its scope: every selector given must match (any value within one): `repos` (keys or names),
/// `paths` (globs over the PR's changed files), `domains` (`[domain.X] paths`), `areas` and `types` of the item.
#[derive(Clone, Debug, Deserialize)]
pub struct CheckConfig {
    pub id: String,
    pub kind: CheckKind,
    pub name: Option<String>,
    pub flag: Option<String>,
    #[serde(default)]
    pub when: When,
    #[serde(default)]
    pub repos: Vec<String>,
    #[serde(default)]
    pub paths: Vec<String>,
    #[serde(default)]
    pub domains: Vec<String>,
    #[serde(default)]
    pub areas: Vec<String>,
    #[serde(default)]
    pub types: Vec<WorkType>,
    #[serde(default = "yes")]
    pub on_head: bool,
    pub why: Option<String>,
    /// An evidence_flag check whose latest flagged evidence failed (an honest self-check that didn't pass) needs
    /// the owner instead of failing: only the owner merges the PR then, with the failure shown.
    #[serde(default = "yes")]
    pub owner_on_fail: bool,
}

fn yes() -> bool {
    true
}

impl CouncilConfig {
    pub fn validate(&self) -> Result<()> {
        let mut seen = std::collections::BTreeSet::new();
        for c in &self.check {
            if c.id.trim().is_empty() || !seen.insert(c.id.as_str()) {
                return Err(Error::usage(format!("council check ids must be unique and non-empty: {:?}", c.id)));
            }
            if c.kind == CheckKind::EvidenceFlag && c.flag.as_deref().is_none_or(|f| f.trim().is_empty()) {
                return Err(Error::usage(format!("council check {} needs a `flag`", c.id)));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mark {
    Pass,
    Fail,
    /// Needs the owner whatever the facts say.
    Owner,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CheckResult {
    pub id: String,
    pub name: String,
    pub kind: CheckKind,
    pub mark: Mark,
    pub why: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    /// What clears it: the command to run, or who acts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fix: Option<String>,
    /// CI on the head passed on local proof (`local_proof::ci_on`) instead of green checks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_proof: Option<super::local_proof::LocalProof>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Verdict {
    pub pr: String,
    pub label: String,
    pub head: Option<String>,
    pub when: When,
    pub checks: Vec<CheckResult>,
    /// Every check applies and passes, and there is at least one.
    pub passed: bool,
    pub needs_owner: bool,
}

fn repo_key(cfg: &Config, pr: &Pr) -> Option<String> {
    cfg.gh.resolve(&pr.repo).map(|(k, _)| k)
}

/// The files a check's paths and domains select (a rename counts by its old path too), and whether the PR's list may
/// hide a path: cut short, or with a rename whose old path loom couldn't read (then a path scope counts as matched).
fn scoped_files<'a>(cfg: &Config, c: &CheckConfig, pr: &'a Pr) -> (Vec<&'a String>, bool) {
    let mut globs: Vec<&String> = c.paths.iter().collect();
    for d in &c.domains {
        globs.extend(cfg.domain.get(d).map(|d| d.paths.iter()).into_iter().flatten());
    }
    let cut = pr.detail.changed_files.is_some_and(|n| n as usize > pr.detail.files.len()) || pr.detail.renamed;
    let all = pr.detail.files.iter().chain(&pr.detail.previous_files);
    let files = all.filter(|f| globs.iter().any(|g| glob_match(g, f))).collect();
    (files, cut)
}

pub fn applies(cfg: &Config, c: &CheckConfig, pr: &Pr, work: &Work) -> bool {
    if !c.repos.is_empty() {
        let name = pr.repo.rsplit('/').next().unwrap_or(&pr.repo);
        let key = repo_key(cfg, pr);
        if !c.repos.iter().any(|r| r == name || key.as_deref() == Some(r.as_str())) {
            return false;
        }
    }
    if !c.paths.is_empty() || !c.domains.is_empty() {
        let (files, cut) = scoped_files(cfg, c, pr);
        if files.is_empty() && !cut {
            return false;
        }
    }
    if !c.areas.is_empty() && !c.areas.iter().any(|a| work.areas.contains(a)) {
        return false;
    }
    c.types.is_empty() || c.types.contains(&work.kind)
}

/// Whether review evidence on `pr` was recorded by someone other than its builder: not a builder run, and not a
/// session or subagent that committed to or pushed the PR's branch (`builders`). The owner's own (no session) is.
fn independent(r: &dyn Reader, builders: &BTreeSet<String>, e: &Evidence) -> Result<bool> {
    if e.run_id.as_deref().map(|id| r.run(id)).transpose()?.flatten().is_some_and(|run| run.kind == RunKind::Builder) {
        return Ok(false);
    }
    let q = EventQuery {
        kinds: vec![ty::EVIDENCE_ADDED.to_string()],
        subject: Some(e.id.clone()),
        limit: Some(1),
        ..Default::default()
    };
    let recorded = r.events(&q)?.into_iter().next();
    let (session, run) = match &recorded {
        Some(ev) => (ev.session_id.as_deref(), ev.run_id.as_deref()),
        None => (None, e.run_id.as_deref()),
    };
    Ok(identity(r, session, run)?.is_none_or(|who| !builders.contains(&who)))
}

/// Who acted: a subagent by its run, a session's own agent by its session; none for the owner's terminal or board.
fn identity(r: &dyn Reader, session: Option<&str>, run: Option<&str>) -> Result<Option<String>> {
    if let Some(run) = run.map(|id| r.run(id)).transpose()?.flatten().filter(|run| run.kind != RunKind::Session) {
        return Ok(Some(format!("run:{}", run.id)));
    }
    Ok(session.map(|s| format!("session:{s}")))
}

/// Everyone who committed to or pushed the PR's branch in its repo, as `identity` names them: any recorded push or
/// commit, however long before the PR opened and with or without an item, whose branch (a push's every ref) is the
/// PR's.
fn builders(r: &dyn Reader, pr: &Pr) -> Result<BTreeSet<String>> {
    let mut out = BTreeSet::new();
    let Some(branch) = pr.branch.as_deref() else { return Ok(out) };
    let names_branch = |n: &str| n.rsplit(':').next().unwrap_or(n).trim_start_matches("refs/heads/") == branch;
    let built = |e: &Event| {
        let repo = e.data.get("repo").and_then(|v| v.as_str());
        if repo.is_some_and(|x| !x.eq_ignore_ascii_case(&pr.repo)) {
            return false;
        }
        match e.kind.as_str() {
            ty::GIT_PUSH => {
                let refs =
                    e.data.get("refs").and_then(|v| v.as_array()).into_iter().flatten().filter_map(|v| v.as_str());
                e.subject.as_deref().is_some_and(names_branch) || refs.into_iter().any(names_branch)
            }
            _ => e.data.get("branch").and_then(|b| b.as_str()).is_some_and(names_branch),
        }
    };
    let q = EventQuery { kinds: vec![ty::GIT_PUSH.to_string(), ty::GIT_COMMIT.to_string()], ..Default::default() };
    for e in r.events(&q)?.iter().filter(|e| built(e)) {
        out.extend(identity(r, e.session_id.as_deref(), e.run_id.as_deref())?);
    }
    Ok(out)
}

/// The PRs a review's ref names (URLs, `app#519`, `domains#847@0a653a08`), as loom resolves them.
pub fn named_prs(cfg: &Config, e: &Evidence) -> Vec<String> {
    prs_in_ref(cfg, e.reference.as_deref())
}

/// The PRs an evidence ref names (`app#560`, `acme/app#560@<sha>`, a PR URL), as URLs.
pub fn prs_in_ref(cfg: &Config, reference: Option<&str>) -> Vec<String> {
    let words = reference.unwrap_or_default().split(|c: char| c.is_whitespace() || c == ',');
    words.filter_map(|w| super::proof::pr_url(cfg, w.split('@').next().unwrap_or(w))).collect()
}

/// The heads a review evidence is for: its revision, and each `<PR>@<sha>` in its ref that names this PR (or a PR
/// loom can't resolve), as agents write a review of several PRs (`domains#847@0a653a08 app#520@a45308ac`).
fn reviewed_heads(cfg: &Config, e: &Evidence, pr: &Pr) -> Vec<String> {
    let mut out: Vec<String> = e.revision.iter().cloned().collect();
    for word in e.reference.as_deref().unwrap_or_default().split(|c: char| c.is_whitespace() || c == ',') {
        let Some((target, sha)) = word.rsplit_once('@') else { continue };
        let names = super::proof::pr_url(cfg, target).is_none_or(|u| u == pr.url);
        if names && sha.len() >= 7 && sha.chars().all(|c| c.is_ascii_hexdigit()) {
            out.push(sha.to_string());
        }
    }
    out
}

/// The heads the council saw on the PR while it was open.
fn seen_heads(r: &dyn Reader, pr: &Pr) -> Result<Vec<String>> {
    let q = EventQuery {
        kinds: vec![ty::COUNCIL_CHECKED.to_string()],
        subject: Some(pr.url.clone()),
        ..Default::default()
    };
    Ok(r.events(&q)?.iter().filter_map(|e| e.data.get("head").and_then(|h| h.as_str()).map(str::to_string)).collect())
}

/// The latest review evidence about `pr`, passing, independent and for `head` (or for an older head the PR only
/// merged its base into since). A review is about the PR when its ref names it, or names no PR and its revision is
/// one of the PR's heads, so another PR's review never stands in for this one's.
pub fn review_on(
    r: &dyn Reader,
    cfg: &Config,
    evidence: &[Evidence],
    pr: &Pr,
    head: Option<&str>,
) -> Result<(bool, String, Option<String>)> {
    review_at(r, cfg, evidence, pr, head, Carry::Forward)
}

/// Whether a review of an older head may stand for `head`.
#[derive(Clone, Copy, PartialEq)]
enum Carry {
    /// When the head only merged its base in since, or has the same tree.
    Forward,
    /// Never: a merge on local proof stands on a review of exactly the head it merges.
    Never,
}

fn review_at(
    r: &dyn Reader,
    cfg: &Config,
    evidence: &[Evidence],
    pr: &Pr,
    head: Option<&str>,
    carry: Carry,
) -> Result<(bool, String, Option<String>)> {
    let Some(head) = head else { return Ok((false, "no synced head".into(), None)) };
    let seen = seen_heads(r, pr)?;
    let builders = builders(r, pr)?;
    let commits = crate::gh::heads::PrCommits::of(r, cfg, pr);
    let clone = || commits.as_ref();
    // A question about a commit takes its full id: a short one is widened only from the heads loom saw.
    let full = |h: &str| -> Option<String> {
        if crate::gh::heads::is_full(h) {
            return Some(h.to_ascii_lowercase());
        }
        let mut known =
            seen.iter().map(String::as_str).chain([head]).filter(|s| crate::gh::heads::is_full(s) && same_sha(s, h));
        let one = known.next()?.to_ascii_lowercase();
        known.all(|s| s.eq_ignore_ascii_case(&one)).then_some(one)
    };
    let mut about: Vec<(&Evidence, Vec<String>)> = Vec::new();
    for e in evidence.iter().filter(|e| e.kind == EvidenceKind::Review) {
        let named = named_prs(cfg, e);
        if !named.is_empty() && !named.contains(&pr.url) {
            continue;
        }
        let mut heads = reviewed_heads(cfg, e, pr);
        if named.is_empty() {
            heads.retain(|h| {
                same_sha(h, head)
                    || seen.iter().any(|s| same_sha(s, h))
                    || full(h).is_some_and(|h| clone().is_some_and(|c| c.owns(&h)))
            });
        }
        if !heads.is_empty() {
            about.push((e, heads));
        }
    }
    let at_head =
        about.iter().rev().find(|(_, heads)| heads.iter().any(|h| same_sha(h, head))).map(|(e, _)| (*e, None));
    let found = match at_head {
        Some(f) => Some(f),
        None if carry == Carry::Never => None,
        None => about.iter().rev().find_map(|(e, heads)| {
            heads
                .iter()
                .find(|h| full(h).is_some_and(|h| clone().is_some_and(|c| c.carries(&h))))
                .map(|h| (*e, Some(h.as_str())))
        }),
    };
    let at = |carried: Option<&str>| match carried {
        Some(old) if full(old).is_some_and(|old| clone().is_some_and(|c| c.same_tree(&old))) => {
            format!("{} (head {} has the same tree)", short(old), short(head))
        }
        Some(old) => {
            format!("{} (head {} only merges {} in)", short(old), short(head), pr.base.as_deref().unwrap_or("its base"))
        }
        None => short(head).to_string(),
    };
    Ok(match found {
        Some((e, c)) => {
            // Every way the review falls short, at once, so one fix answers them all.
            let mut short = Vec::new();
            if !e.ok {
                short.push("failed".to_string());
            }
            if !independent(r, &builders, e)? {
                short.push("was recorded by its builder".to_string());
            }
            if !first_principles_answered(r, cfg, pr, e)? {
                short.push(format!(
                    "has no \"First principles\" section: it must ask of the change \"{}\" and what it settled for",
                    super::principles::QUESTION
                ));
            }
            match short.is_empty() {
                true => (true, format!("reviewed at {} by {}", at(c), e.created_by), Some(e.id.clone())),
                false => (false, format!("the review of {} {}", at(c), short.join(", and it ")), Some(e.id.clone())),
            }
        }
        None => match about.iter().rev().find_map(|(_, heads)| heads.first().cloned()) {
            Some(old) if carry == Carry::Never => (
                false,
                format!(
                    "reviewed at {}, head is now {}: a merge on local proof needs a review of exactly its head",
                    short(&old),
                    short(head)
                ),
                None,
            ),
            Some(old) => {
                // Why loom couldn't tell whether the review carries, when GitHub's commits couldn't be read.
                let why = full(&old)
                    .and_then(|o| clone().and_then(|c| c.why_carry_unknown(&o)))
                    .map(|t| format!(" (loom couldn't read GitHub's commits to tell whether it carries: {t})"))
                    .unwrap_or_default();
                (false, format!("reviewed at {}, head is now {}{why}", short(&old), short(head)), None)
            }
            None => (false, format!("no review recorded for {}", short(head)), None),
        },
    })
}

/// With `principles.first_principles` on for the PR's repo, a review counts only with its first-principles answer,
/// unless it was recorded before the switch was last turned on.
fn first_principles_answered(r: &dyn Reader, cfg: &Config, pr: &Pr, e: &Evidence) -> Result<bool> {
    let key = super::principles::FIRST_PRINCIPLES;
    if !super::principles::on(r, cfg, key, Some(&pr.repo))? {
        return Ok(true);
    }
    let before_switch = super::settings::turned_on_at(r, key)?.is_some_and(|on| e.created_at < on);
    Ok(before_switch || super::principles::review_answers(&e.body_md))
}

/// A migration file's number: Flyway's `V140__x.sql`, golang-migrate's `000179_x.up.sql`, `0042_ds.sql`.
pub fn migration_number(path: &str) -> Option<u64> {
    let name = path.rsplit('/').next()?;
    let digits = |s: &str| -> Option<u64> {
        let d: String = s.chars().take_while(char::is_ascii_digit).collect();
        (!d.is_empty() && s[d.len()..].starts_with('_')).then(|| d.parse().ok()).flatten()
    };
    match name.strip_prefix('V') {
        Some(rest) => digits(rest),
        None => digits(name),
    }
}

fn migrations(cfg: &Config, c: &CheckConfig, pr: &Pr) -> Vec<(u64, String)> {
    let files = if c.paths.is_empty() && c.domains.is_empty() {
        let schema = CheckConfig { domains: vec!["schema".into()], ..c.clone() };
        scoped_files(cfg, &schema, pr).0
    } else {
        scoped_files(cfg, c, pr).0
    };
    files.into_iter().filter_map(|f| migration_number(f).map(|n| (n, f.clone()))).collect()
}

fn migration_unique(r: &dyn Reader, cfg: &Config, c: &CheckConfig, pr: &Pr) -> Result<(bool, String)> {
    let mine = migrations(cfg, c, pr);
    if mine.is_empty() {
        return Ok((true, "no numbered migration files".into()));
    }
    let q = PrQuery { states: vec![PrState::Open, PrState::Draft, PrState::Merged], ..Default::default() };
    let mut clashes = Vec::new();
    for other in r.prs(&q)?.iter().filter(|o| o.repo == pr.repo && o.url != pr.url) {
        for (n, path) in migrations(cfg, c, other) {
            if let Some((_, mine)) = mine.iter().find(|(m, p)| *m == n && *p != path) {
                clashes.push(format!(
                    "{} in {} ({}) is {} here",
                    n,
                    super::proof::label(cfg, other),
                    other.state,
                    mine
                ));
            }
        }
    }
    let numbers: Vec<String> = mine.iter().map(|(n, _)| n.to_string()).collect();
    Ok(match clashes.is_empty() {
        true => (true, format!("migration {} unique in {}", numbers.join(", "), pr.repo)),
        false => (false, format!("number taken: {}", clashes.join("; "))),
    })
}

/// The PR's new migration files must number above every migration its target branch already has (goose and Flyway
/// don't run older numbers out of order): the base branch at the tip GitHub showed (`base_sha`, read from GitHub, never
/// a clone's `origin/<base>`), and the PRs merged into it. A file the base already has (edited in place) isn't judged,
/// but still counts toward the highest. The refusal, or none; no tip from GitHub, or its files not read yet, are a
/// refusal too.
fn migration_above_base(r: &dyn Reader, cfg: &Config, c: &CheckConfig, pr: &Pr) -> Result<Option<String>> {
    let mine = migrations(cfg, c, pr);
    let Some(base) = pr.base.as_deref().filter(|_| !mine.is_empty()) else { return Ok(None) };
    let mut theirs: Vec<(u64, String, String)> = Vec::new();
    let Some(tip) = pr.detail.base_sha.as_deref().filter(|t| crate::gh::heads::is_full(t)) else {
        return Ok(Some(format!(
            "loom doesn't know {base}'s tip as GitHub has it, so it can't read {base}'s migrations: sync the PR \
             (`loom sync gh --pr {}`)",
            pr.url
        )));
    };
    let Some(list) = crate::gh::heads::numbered_files(r, cfg, &pr.repo, tip) else {
        return Ok(Some(format!("loom hasn't read {base}'s migrations at {} from GitHub yet", short(tip))));
    };
    let files = Pr { detail: PrDetail { files: list, ..Default::default() }, ..pr.clone() };
    theirs.extend(migrations(cfg, c, &files).into_iter().map(|(n, p)| (n, p, format!("{base} at {}", short(tip)))));
    let q = PrQuery { states: vec![PrState::Merged], ..Default::default() };
    for other in r.prs(&q)?.iter().filter(|o| o.repo == pr.repo && o.url != pr.url && o.base.as_deref() == Some(base)) {
        let label = super::proof::label(cfg, other);
        theirs.extend(migrations(cfg, c, other).into_iter().map(|(n, p)| (n, p, label.clone())));
    }
    let on_base = |path: &str| theirs.iter().any(|(_, p, _)| p == path);
    // Every target migration counts, an edited one too; only the files the target has are exempt.
    let Some((top, _, from)) = theirs.iter().max_by_key(|(n, _, _)| *n) else {
        return Ok(None);
    };
    let low: Vec<String> = mine
        .iter()
        .filter(|(n, p)| n <= top && !on_base(p))
        .map(|(_, p)| p.rsplit('/').next().unwrap_or(p).to_string())
        .collect();
    Ok((!low.is_empty()).then(|| {
        format!("{} at or below {base}'s highest migration {top} ({from}); it would run out of order", low.join(", "))
    }))
}

/// Evidence whose ref names a PR and not `url`, a short `repo#n` too: it is about another PR.
pub fn about_other_pr(cfg: &Config, e: &Evidence, url: &str) -> bool {
    let named = named_prs(cfg, e);
    (!named.is_empty() && !named.iter().any(|n| n == url)) || names_other_pr(e.reference.as_deref(), url)
}

/// The latest evidence flagged by `c` about `pr`: on its head when the check is on the head, or on an older head
/// the PR only merged its base into since (a base-only merge changes nothing the evidence proved, so it carries
/// like a review does). The second value names the older head it carried from.
pub fn flagged(
    r: &dyn Reader,
    cfg: &Config,
    evidence: &[Evidence],
    c: &CheckConfig,
    pr: &Pr,
    head: Option<&str>,
) -> (bool, String, Option<String>) {
    let flag = c.flag.as_deref().unwrap_or_default().replace('-', "_");
    let about: Vec<&Evidence> =
        evidence.iter().filter(|e| e.flags.contains(&flag) && !about_other_pr(cfg, e, &pr.url)).collect();
    let on_head = |e: &&&Evidence| head.zip(e.revision.as_deref()).is_some_and(|(h, rev)| same_sha(rev, h));
    let mut carried: Option<String> = None;
    let latest = match c.on_head {
        false => about.last().copied(),
        true => about.iter().rev().find(on_head).copied().or_else(|| {
            let clone = crate::gh::heads::PrCommits::of(r, cfg, pr)?;
            let mut tried = std::collections::BTreeSet::new();
            about.iter().rev().find_map(|e| {
                let rev = e.revision.as_deref()?;
                (tried.insert(rev) && clone.carries(rev)).then(|| {
                    carried = Some(rev.to_string());
                    *e
                })
            })
        }),
    };
    let at = |why: String| match (&carried, head) {
        (Some(old), Some(h)) => {
            format!("{why} on {} (head {} only merges {} in)", short(old), short(h), pr.base.as_deref().unwrap_or("its base"))
        }
        _ => why,
    };
    match latest {
        Some(e) if e.ok => (true, at(format!("{flag}: {} evidence by {}", e.kind, e.created_by)), Some(e.id.clone())),
        Some(e) => (false, at(format!("{flag}: the latest {} evidence failed", e.kind)), Some(e.id.clone())),
        None if c.on_head => {
            let at = head.map(short).unwrap_or("the head");
            (false, format!("no evidence flagged {flag} on {at}"), None)
        }
        None => (false, format!("no evidence flagged {flag}"), None),
    }
}

/// A passing deploy audit on the head (before a merge) or, for a release, one recorded after the PR merged.
pub fn audited(cfg: &Config, evidence: &[Evidence], pr: &Pr, when: When) -> (bool, String, Option<String>) {
    let latest =
        evidence.iter().rev().find(|e| e.kind == EvidenceKind::DeployAudit && !about_other_pr(cfg, e, &pr.url));
    let fits = |e: &Evidence| match when {
        When::Merge => pr.head_sha.as_deref().zip(e.revision.as_deref()).is_some_and(|(h, rev)| same_sha(rev, h)),
        When::Release => pr.merged_at.is_none_or(|m| e.created_at >= m),
    };
    match latest {
        Some(e) if e.ok && fits(e) => (true, format!("deploy audit by {}", e.created_by), Some(e.id.clone())),
        Some(e) if !e.ok => (false, "the latest deploy audit failed".into(), Some(e.id.clone())),
        Some(e) => (false, "the deploy audit is older than the change".into(), Some(e.id.clone())),
        None => (false, "no deploy audit (templates/deploy-audit.md)".into(), None),
    }
}

fn evidence_link(work_id: &str, id: Option<String>) -> Option<String> {
    id.map(|id| format!("/work/{work_id}#evidence-{id}"))
}

/// The evidence of every item `pr` delivers, `work` first: a grouped PR's review or flag recorded on another of its
/// items counts for it. Oldest first within each item.
pub fn pr_evidence(r: &dyn Reader, pr: &Pr, work: &str) -> Result<Vec<Evidence>> {
    let mut items = vec![work.to_string()];
    for w in pr.work_id.iter().chain(&pr.also_work) {
        if !items.contains(w) {
            items.push(w.clone());
        }
    }
    let mut out = Vec::new();
    for w in &items {
        out.extend(r.evidence(w)?);
    }
    out.sort_by_key(|e| e.created_at);
    Ok(out)
}

/// The command or step that clears a failing check of `pr` on `work`.
fn fix_for(cfg: &Config, c: &CheckConfig, pr: &Pr, work: &str) -> String {
    let label = super::proof::label(cfg, pr);
    let head = pr.head_sha.as_deref().map(short).unwrap_or("<head>");
    match c.kind {
        CheckKind::ReviewOnHead => format!(
            "a reviewer (not the builder) records `loom evidence add --work {work} --kind review --revision {head} --ref {label}`"
        ),
        CheckKind::CiOnHead => format!("the checks pass on {head}: `gh pr checks {}`", pr.url),
        CheckKind::EvidenceFlag => {
            let flag = c.flag.as_deref().unwrap_or_default().replace('-', "_");
            let rev = if c.on_head { format!(" --revision {head}") } else { String::new() };
            format!(
                "`loom evidence add --work {work} --kind manual --flag {flag}{rev} --ref {label} --note \"<what shows it>\"`"
            )
        }
        CheckKind::MigrationUnique => {
            format!(
                "renumber the migration above the target's highest: `loom reserve migration {}`",
                repo_key(cfg, pr).unwrap_or_else(|| pr.repo.clone())
            )
        }
        CheckKind::DeployAudit => {
            format!("`loom evidence add --work {work} --kind deploy_audit --file <filled templates/deploy-audit.md>`")
        }
        CheckKind::Owner => format!(
            "the owner looks at it once: loom asks when its other checks pass, or the owner merges it himself \
             (`loom decide list --work {work}`)"
        ),
    }
}

/// A check loom runs before every merge whatever loom.toml lists.
fn built_in(id: &str, name: &str, kind: CheckKind) -> CheckConfig {
    CheckConfig {
        id: id.to_string(),
        kind,
        name: Some(name.to_string()),
        flag: None,
        when: When::Merge,
        repos: Vec::new(),
        paths: Vec::new(),
        domains: Vec::new(),
        areas: Vec::new(),
        types: Vec::new(),
        on_head: true,
        why: None,
        owner_on_fail: true,
    }
}

impl CheckConfig {
    fn applies_everywhere(&self) -> bool {
        self.repos.is_empty()
            && self.paths.is_empty()
            && self.domains.is_empty()
            && self.areas.is_empty()
            && self.types.is_empty()
    }
}

/// The checks of `when`: loom.toml's, and before a merge an independent review and CI on the head, even where
/// loom.toml lists none for every PR.
fn checks_of(cfg: &Config, when: When) -> Vec<CheckConfig> {
    let mut out: Vec<CheckConfig> = cfg.council.check.iter().filter(|c| c.when == when).cloned().collect();
    if when == When::Merge {
        for (id, name, kind) in [
            ("loom-review", "Independent review on head", CheckKind::ReviewOnHead),
            ("loom-ci", "CI green on head", CheckKind::CiOnHead),
        ] {
            if !out.iter().any(|c| c.kind == kind && c.applies_everywhere()) {
                out.insert(0, built_in(id, name, kind));
            }
        }
    }
    out
}

/// The checks of `when` that apply to `pr` on `work`, each at the PR's current head.
pub fn evaluate(r: &dyn Reader, cfg: &Config, pr: &Pr, work: &Work, when: When) -> Result<Verdict> {
    let evidence = pr_evidence(r, pr, &work.id)?;
    let head = pr.head_sha.as_deref();
    let mut checks = Vec::new();
    let all = checks_of(cfg, when);
    let applying: Vec<&CheckConfig> = all.iter().filter(|c| applies(cfg, c, pr, work)).collect();
    let ci = match applying.iter().any(|c| c.kind == CheckKind::CiOnHead) {
        true => Some(super::local_proof::ci_on(r, cfg, pr)?),
        false => None,
    };
    // A merge on local proof stands on a review of exactly the head it merges.
    let carry = match ci.as_ref().is_some_and(|ci| ci.proof.is_some()) {
        true => Carry::Never,
        false => Carry::Forward,
    };
    for c in applying {
        let mut local_proof = None;
        let (ok, why, link) = match c.kind {
            CheckKind::ReviewOnHead => {
                let (ok, why, e) = review_at(r, cfg, &evidence, pr, head, carry)?;
                (ok, why, evidence_link(&work.id, e))
            }
            CheckKind::CiOnHead => {
                let ci = match &ci {
                    Some(ci) => ci.clone(),
                    None => super::local_proof::ci_on(r, cfg, pr)?,
                };
                local_proof = ci.proof;
                (ci.ok, ci.why, Some(format!("{}/checks", pr.url)))
            }
            CheckKind::EvidenceFlag => {
                let (ok, why, e) = flagged(r, cfg, &evidence, c, pr, head);
                (ok, why, evidence_link(&work.id, e))
            }
            CheckKind::MigrationUnique => {
                let (ok, why) = migration_unique(r, cfg, c, pr)?;
                let (ok, why) = match (ok, migration_above_base(r, cfg, c, pr)?) {
                    (true, Some(low)) => (false, low),
                    (ok, _) => (ok, why),
                };
                (ok, why, Some(format!("{}/files", pr.url)))
            }
            CheckKind::DeployAudit => {
                let (ok, why, e) = audited(cfg, &evidence, pr, when);
                (ok, why, evidence_link(&work.id, e))
            }
            CheckKind::Owner => {
                let why = c.why.clone().unwrap_or_else(|| "the owner looks at this one".into());
                let looked = super::merge::looked(r, pr)?;
                checks.push(CheckResult {
                    id: c.id.clone(),
                    name: c.name.clone().unwrap_or_else(|| c.id.clone()),
                    kind: c.kind,
                    mark: if looked.is_some() { Mark::Pass } else { Mark::Owner },
                    why: match &looked {
                        Some(d) => format!("{why}: the owner looked ({d})"),
                        None => why,
                    },
                    link: None,
                    fix: looked.is_none().then(|| fix_for(cfg, c, pr, &work.id)),
                    local_proof: None,
                });
                continue;
            }
        };
        let honest_fail = c.kind == CheckKind::EvidenceFlag && c.owner_on_fail && !ok && link.is_some();
        let mark = match (ok, honest_fail) {
            (true, _) => Mark::Pass,
            (false, true) => Mark::Owner,
            (false, false) => Mark::Fail,
        };
        let why = if honest_fail { format!("{why}: the owner decides") } else { why };
        checks.push(CheckResult {
            id: c.id.clone(),
            name: c.name.clone().unwrap_or_else(|| c.id.clone()),
            kind: c.kind,
            mark,
            why,
            link,
            fix: (mark != Mark::Pass).then(|| fix_for(cfg, c, pr, &work.id)),
            local_proof,
        });
    }
    let needs_owner = checks.iter().any(|c| c.mark == Mark::Owner);
    let passed = !checks.is_empty() && checks.iter().all(|c| c.mark == Mark::Pass);
    Ok(Verdict {
        pr: pr.url.clone(),
        label: super::proof::label(cfg, pr),
        head: head.map(str::to_string),
        when,
        checks,
        passed,
        needs_owner,
    })
}

fn council_actor() -> Actor {
    Actor {
        id: ACTOR.to_string(),
        kind: ActorKind::Service,
        name: Some("Council".to_string()),
        gh_login: None,
        linear_id: None,
        is_self: false,
    }
}

/// Records the merge council of `pr` on `work_id` as a `council.checked` fact when its result at the head changed.
pub fn record(tx: &mut dyn Tx, ctx: &Ctx, work_id: &str, v: &Verdict) -> Result<()> {
    if tx.actor(ACTOR)?.is_none() {
        tx.upsert_actor(&council_actor())?;
    }
    let council =
        Ctx { actor: council_actor(), session_id: None, run_id: None, grant: None, on_behalf_of: None, ..ctx.clone() };
    let marks: Vec<String> = v.checks.iter().map(|c| format!("{}={:?}", c.id, c.mark)).collect();
    let key = format!("council:{}:{}:{}", v.pr, v.head.as_deref().unwrap_or("-"), marks.join(","));
    let ev = council.event(ty::COUNCIL_CHECKED).work(Some(work_id)).subject(v.pr.clone()).dedupe(key);
    emit(tx, &council, ev.outcome(if v.passed { "ok" } else { "fail" }).data(serde_json::to_value(v)?))?;
    Ok(())
}
