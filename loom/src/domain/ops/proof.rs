//! The proof matrix: one row of evidence per item, computed from facts loom already holds (reviews, CI per head, QA
//! deploys, QA verification, deploy audits, dependencies and prod tags). Nothing in it is typed by hand.

use serde::{Deserialize, Serialize};

use super::council::{self, CheckKind, Mark as CouncilMark, Verdict, When};
use super::evidence::{has_qa_deploy, needs_qa_deploy};
use super::gate::same_sha;
use crate::config::Config;
use crate::domain::item_key::ItemKeys;
use crate::domain::model::*;
use crate::error::Result;
use crate::gh::heads::PrCommits;
use crate::gh::release::ServiceStatus;
use crate::kpi::insights::is_promotion;
use crate::store::{PrQuery, Reader};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mark {
    Yes,
    No,
    Na,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CellKey {
    Review,
    Ci,
    QaDeploy,
    QaVerified,
    DeployAudit,
    Rollout,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Link {
    pub label: String,
    pub url: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Cell {
    pub key: CellKey,
    pub label: String,
    pub mark: Mark,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<Link>,
}

/// Something the item needs in prod before it ships: a PR or item its PRs' bodies name
/// on a `Needs:` (or `Depends on:`, `Deploy after:`, `Requires:`) line.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Dep {
    pub label: String,
    pub url: String,
    /// The `[gh.repos]` key it ships from, when known.
    pub service: Option<String>,
    pub in_prod: bool,
    pub state: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Matrix {
    pub work_id: String,
    pub cells: Vec<Cell>,
    pub deps: Vec<Dep>,
    /// The council per PR: the merge checks of open PRs, the release checks of merged ones.
    pub council: Vec<Verdict>,
    /// Every cell ✓ or n/a and no release check failing: nothing on the item stands between it and a prod tag.
    pub ready: bool,
}

/// What every matrix of one read shares: each service's latest prod tag and the releases.
pub struct Facts {
    pub services: Vec<ServiceStatus>,
    pub releases: Vec<Release>,
}

impl Facts {
    pub fn read(r: &dyn Reader, cfg: &Config) -> Result<Facts> {
        Ok(Facts { services: crate::gh::release::status(r, &cfg.gh)?, releases: r.releases()? })
    }
}

fn name_of(pr: &Pr) -> &str {
    pr.repo.rsplit('/').next().unwrap_or(&pr.repo)
}

/// How people name a PR: `app#501` (its `[gh.repos]` key), else `<repo name>#501`.
pub fn label(cfg: &Config, pr: &Pr) -> String {
    format!("{}#{}", service_of(cfg, pr).unwrap_or_else(|| name_of(pr).to_string()), pr.number)
}

pub fn service_of(cfg: &Config, pr: &Pr) -> Option<String> {
    cfg.gh.resolve(&pr.repo).map(|(k, _)| k)
}

/// A PR as people write it: its URL (`/files`, `#…` after it allowed), `owner/name#N`, or `<key or name>#N`.
pub fn pr_url(cfg: &Config, s: &str) -> Option<String> {
    let s = s.trim().trim_end_matches(['.', ',', ';', ')']);
    let web = cfg.gh.web();
    if let Some(rest) = s.get(..web.len()).filter(|p| p.eq_ignore_ascii_case(&web)).and(s.get(web.len()..)) {
        let parts: Vec<&str> = rest.trim_start_matches('/').split(['/', '#', '?']).collect();
        if parts.len() >= 4 && parts[2] == "pull" && parts[3].parse::<u64>().is_ok() {
            return Some(format!("{web}/{}/{}/pull/{}", parts[0], parts[1], parts[3]));
        }
        return None;
    }
    let (repo, n) = s.split_once('#')?;
    let n: u64 = n.parse().ok()?;
    cfg.gh.pr_url(&format!("{repo}#{n}")).ok()
}

/// The line starts that name what must merge or ship first.
pub const NEEDS: [&str; 5] = ["needs:", "depends on:", "deploy after:", "requires:", "ship after:"];

/// The line starts that name what must merge first; `Deploy after:` and `Ship after:` order a release, not a merge.
pub const MERGE_NEEDS: [&str; 3] = ["needs:", "depends on:", "requires:"];

/// The references on a text's `Needs:` lines: item ids and PRs, as written.
pub fn needs(text: &str, keys: &ItemKeys) -> Vec<String> {
    needs_in(text, keys, &NEEDS)
}

/// The references on a text's lines that start with one of `starts`.
pub fn needs_in(text: &str, keys: &ItemKeys, starts: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let l = line.trim().trim_start_matches(['-', '*', '>', ' ']).trim_start_matches("**").trim();
        let lower = l.to_ascii_lowercase();
        let Some(n) = starts.iter().find(|n| lower.starts_with(*n)) else { continue };
        let rest = l[n.len()..].trim_start_matches("**");
        for word in rest.split(|c: char| c.is_whitespace() || c == ',' || c == ';' || c == '(' || c == ')' || c == '`')
        {
            let w = word.trim_matches(|c: char| c == '.' || c == '*' || c == '[' || c == ']');
            // Any https URL is a candidate: `pr_url` keeps the ones on the configured GitHub host, a GitHub
            // Enterprise Server's included.
            let found = match keys.parse(w) {
                Some(id) => Some(id),
                None => (w.contains('#') || w.starts_with("https://")).then(|| w.to_string()),
            };
            if let Some(f) = found.filter(|f| !out.contains(f)) {
                out.push(f);
            }
        }
    }
    out
}

/// A merged PR is in prod once its service's latest prod tag contains its merge commit, a release of its service
/// recorded after the merge names its item, or its item reached prod (an install for a repo without tags).
pub fn pr_in_prod(r: &dyn Reader, cfg: &Config, facts: &Facts, pr: &Pr) -> Result<bool> {
    if pr.state != PrState::Merged {
        return Ok(false);
    }
    let key = service_of(cfg, pr);
    if let (Some(key), Some(sha)) = (&key, pr.merge_sha.as_deref()) {
        let tag = facts.services.iter().find(|s| &s.key == key).and_then(|s| s.tag.as_deref());
        if let (Some(tag), Some(tags)) = (tag, r.commit_tags(&pr.repo, sha)?)
            && tags.tags.iter().any(|t| t == tag)
        {
            return Ok(true);
        }
    }
    let items: Vec<&String> = pr.work_id.iter().chain(&pr.also_work).collect();
    let released = facts.releases.iter().any(|rel| {
        key.as_ref().is_some_and(|k| rel.tags.contains_key(k))
            && pr.merged_at.is_some_and(|m| rel.recorded_at > m)
            && rel.work_ids.iter().any(|w| items.contains(&w))
    });
    if released {
        return Ok(true);
    }
    let installed = key.as_ref().is_some_and(|k| !cfg.deploy.repos.contains_key(k))
        && pr.work_id.as_deref().map(|w| r.work(w)).transpose()?.flatten().is_some_and(|w| w.stage == Stage::InProd);
    Ok(installed)
}

fn work_dep(r: &dyn Reader, cfg: &Config, id: &str) -> Result<Option<Dep>> {
    let Some(w) = r.work(id)? else { return Ok(None) };
    let prs = r.prs(&PrQuery { work_id: Some(w.id.clone()), ..Default::default() })?;
    let in_prod =
        w.stage == Stage::InProd || w.stage == Stage::Cancelled || (prs.is_empty() && w.state == WorkState::Done);
    let shipping = prs.iter().filter(|p| p.state != PrState::Closed).find_map(|p| service_of(cfg, p));
    let service = shipping.or_else(|| w.repo.as_deref().and_then(|n| cfg.gh.resolve(n)).map(|(k, _)| k));
    Ok(Some(Dep { label: w.id.clone(), url: format!("/work/{}", w.id), service, in_prod, state: w.stage.to_string() }))
}

/// Explicit rollout dependencies from `Needs:` lines in the work and PR bodies. Build blockers only govern when
/// work can start.
pub fn deps(r: &dyn Reader, cfg: &Config, facts: &Facts, work: &Work) -> Result<Vec<Dep>> {
    let mut out: Vec<Dep> = Vec::new();
    let mut texts = vec![work.body_md.clone()];
    texts.extend(r.thread(&work.id)?.into_iter().filter(|t| t.kind == ThreadKind::PrBody).map(|t| t.body_md));
    let keys = ItemKeys::load(cfg, r)?;
    for reference in texts.iter().flat_map(|t| needs(t, &keys)) {
        if keys.parse(&reference).is_some() {
            let dep = work_dep(r, cfg, &reference)?.filter(|d| d.label != work.id);
            if let Some(d) = dep.filter(|d| !out.iter().any(|o| o.label == d.label)) {
                out.push(d);
            }
            continue;
        }
        let Some(url) = pr_url(cfg, &reference) else { continue };
        if out.iter().any(|d| d.url == url) {
            continue;
        }
        let dep = match r.pr(&url)? {
            Some(p) => Dep {
                label: label(cfg, &p),
                in_prod: pr_in_prod(r, cfg, facts, &p)?,
                service: service_of(cfg, &p),
                state: p.state.to_string(),
                url,
            },
            None => Dep { label: reference.clone(), url, service: None, in_prod: false, state: "not synced".into() },
        };
        out.push(dep);
    }
    Ok(out)
}

fn ev_link(work_id: &str, e: &Evidence, label: &str) -> Link {
    Link { label: label.to_string(), url: format!("/work/{work_id}#evidence-{}", e.id) }
}

/// What a QA verification rests on: who ran it (the session and agent, not just "agent:general-purpose"),
/// at which revision, the check it ran, and links to the record, the run and the output it names.
fn verified_by(r: &dyn Reader, work_id: &str, e: &Evidence) -> Result<(String, Vec<Link>)> {
    let run = e.run_id.as_deref().map(|id| r.run(id)).transpose()?.flatten();
    let who = match &run {
        Some(run) => {
            let session = super::reask::handle_of(r, run.session_id.as_deref())?;
            let agent = super::names::agent_name(r, run)?;
            match session {
                Some(s) if run.kind != RunKind::Session => format!("{s}/{agent}"),
                Some(s) => s,
                None => agent,
            }
        }
        None => e.created_by.clone(),
    };
    let mut text = format!("verified by {who}");
    if let Some(rev) = &e.revision {
        text.push_str(&format!(" at {}", rev.chars().take(7).collect::<String>()));
    }
    let field = |name: &str| {
        e.body_md.lines().find_map(|l| l.trim().strip_prefix(name).map(|v| v.trim().to_string())).filter(|v| !v.is_empty())
    };
    if let Some(checks) = field("Checks:").or_else(|| field("Result:")) {
        let short: String = checks.chars().take(80).collect();
        text.push_str(&format!(": {short}{}", if checks.chars().count() > 80 { "…" } else { "" }));
    }
    let mut links = vec![ev_link(work_id, e, "verification")];
    if let Some(run) = &run {
        links.push(Link { label: "the run".into(), url: format!("/runs/{}", run.id) });
    }
    let output = e.reference.clone().filter(|u| u.starts_with("http")).or_else(|| field("Evidence:").filter(|u| u.starts_with("http")));
    match output {
        Some(url) => links.push(Link { label: "its output".into(), url }),
        None if run.is_none() => text.push_str(" (no run or output linked)"),
        None => {}
    }
    Ok((text, links))
}

fn pr_link(cfg: &Config, pr: &Pr) -> Link {
    Link { label: label(cfg, pr), url: pr.url.clone() }
}

fn cell(key: CellKey, label: &str, mark: Mark, text: impl Into<String>, links: Vec<Link>) -> Cell {
    Cell { key, label: label.to_string(), mark, text: text.into(), links }
}

/// A PR that only carries another shared branch's commits (release into patch-release or main): the PRs that merged
/// those commits are the item's change, not it. Without a clone only a PR from a shared branch is known to be one.
pub fn carrier(r: &dyn Reader, cfg: &Config, pr: &Pr) -> Result<bool> {
    Ok(carrier_known(r, cfg, pr)?.unwrap_or(false))
}

/// `carrier`, or None when it hangs on GitHub's commits and they haven't been read.
pub fn carrier_known(r: &dyn Reader, cfg: &Config, pr: &Pr) -> Result<Option<bool>> {
    if is_promotion(pr) {
        return Ok(Some(true));
    }
    if let Some(b) = pr.branch.as_deref()
        && ItemKeys::load(cfg, r)?.from_branch(b).is_some()
    {
        return Ok(Some(false));
    }
    let Some(commits) = PrCommits::of(r, cfg, pr) else { return Ok(Some(false)) };
    let Some(tip) = commits.own_tip() else { return Ok(None) };
    let merged = r.prs(&PrQuery { states: vec![PrState::Merged], ..Default::default() })?;
    Ok(Some(merged.iter().any(|o| {
        o.repo == pr.repo
            && o.url != pr.url
            && o.base != pr.base
            && o.merge_sha.as_deref().is_some_and(|m| same_sha(m, &tip))
    })))
}

/// Fills the item page's matrix and next step.
pub fn fill(r: &dyn Reader, cfg: &Config, now: crate::clock::Ts, d: &mut WorkDetail) -> Result<()> {
    let m = for_work(r, cfg, &d.work)?;
    d.standing = super::standing::of(r, cfg, now, &d.work)?;
    d.standing.with_matrix(&m, ci_red(r, &d.work.id)?);
    d.next = Some(super::next_step::derive(r, cfg, now, &d.work, &d.standing, &m)?);
    d.matrix = Some(m);
    Ok(())
}

/// A PR of the item that isn't closed has failed checks: the one CI ✗ that counts before the merge.
pub fn ci_red(r: &dyn Reader, work_id: &str) -> Result<bool> {
    let prs = r.prs(&PrQuery { work_id: Some(work_id.to_string()), ..Default::default() })?;
    Ok(prs.iter().any(|p| p.state != PrState::Closed && p.ci == CiState::Failure))
}

pub fn for_work(r: &dyn Reader, cfg: &Config, work: &Work) -> Result<Matrix> {
    matrix(r, cfg, &Facts::read(r, cfg)?, work)
}

pub fn matrix(r: &dyn Reader, cfg: &Config, facts: &Facts, work: &Work) -> Result<Matrix> {
    scoped(r, cfg, facts, work, None)
}

/// The item's matrix as one service's train judges it: only its PRs in that service's repo that the service's last
/// prod tag does not contain. The others are judged where they ship, or have shipped.
pub fn for_service(r: &dyn Reader, cfg: &Config, facts: &Facts, work: &Work, s: &ServiceStatus) -> Result<Matrix> {
    scoped(r, cfg, facts, work, Some(s))
}

fn scoped(r: &dyn Reader, cfg: &Config, facts: &Facts, work: &Work, service: Option<&ServiceStatus>) -> Result<Matrix> {
    let evidence = r.evidence(&work.id)?;
    let mut prs: Vec<Pr> = Vec::new();
    for p in r.prs(&PrQuery { work_id: Some(work.id.clone()), ..Default::default() })? {
        let outside = service.is_some_and(|s| {
            service_of(cfg, &p).as_deref() != Some(s.key.as_str())
                || (p.state == PrState::Merged && !s.unshipped.contains(&p.url))
        });
        if p.state == PrState::Closed || outside || carrier(r, cfg, &p)? {
            continue;
        }
        prs.push(p);
    }
    prs.sort_by_key(|p| p.opened_at);
    let merged: Vec<&Pr> = prs.iter().filter(|p| p.state == PrState::Merged).collect();
    let mut cells = Vec::new();

    let mut missing = Vec::new();
    let mut links = Vec::new();
    for p in &prs {
        let (ok, why, e) = council::review_on(r, cfg, &evidence, p, p.head_sha.as_deref())?;
        match e.and_then(|id| evidence.iter().find(|x| x.id == id)) {
            Some(e) => links.push(ev_link(&work.id, e, &format!("review of {}", label(cfg, p)))),
            None => links.push(pr_link(cfg, p)),
        }
        if !ok {
            missing.push(format!("{}: {why}", label(cfg, p)));
        }
    }
    cells.push(match (prs.is_empty(), missing.is_empty()) {
        (true, _) => cell(CellKey::Review, "Independent review on head", Mark::Na, "no PR", vec![]),
        (false, true) => {
            cell(CellKey::Review, "Independent review on head", Mark::Yes, "every PR reviewed at its head", links)
        }
        (false, false) => cell(CellKey::Review, "Independent review on head", Mark::No, missing.join("; "), links),
    });

    let (mut failing, mut local) = (Vec::new(), Vec::new());
    let mut ran = false;
    for p in &prs {
        let ci = super::local_proof::ci_on(r, cfg, p)?;
        ran |= p.ci != CiState::None || ci.proof.is_some();
        if !ci.ok {
            failing.push(format!("{}: {}", label(cfg, p), ci.why));
        } else if let Some(proof) = &ci.proof {
            local.push(format!("{}: local proof on tree {}", label(cfg, p), super::gate::short(&proof.tree)));
        }
    }
    let ci_links = prs
        .iter()
        .map(|p| Link { label: format!("{} checks", label(cfg, p)), url: format!("{}/checks", p.url) })
        .collect();
    cells.push(match (prs.is_empty() || !ran, failing.is_empty()) {
        (true, _) => cell(
            CellKey::Ci,
            "CI green on head",
            Mark::Na,
            if prs.is_empty() { "no PR" } else { "no checks run" },
            vec![],
        ),
        (false, true) if local.is_empty() => {
            cell(CellKey::Ci, "CI green on head", Mark::Yes, "green on every head", ci_links)
        }
        (false, true) => cell(CellKey::Ci, "CI green on head", Mark::Yes, local.join("; "), ci_links),
        (false, false) => cell(CellKey::Ci, "CI green on head", Mark::No, failing.join("; "), ci_links),
    });

    let on_qa = |p: &Pr| p.merge_sha.as_deref().is_some_and(|s| has_qa_deploy(&evidence, s));
    let needs: Vec<&&Pr> = merged.iter().filter(|p| needs_qa_deploy(cfg, p)).collect();
    // A merge a release took to prod, whose prod checks passed, is past QA.
    let past = match needs.iter().any(|p| !on_qa(p)) {
        true => crate::domain::project::past_qa(r, cfg, work)?,
        false => Default::default(),
    };
    let (qa, past): (Vec<&&Pr>, Vec<&&Pr>) = needs.into_iter().partition(|p| !past.contains(&p.url));
    let undeployed: Vec<String> = qa.iter().filter(|p| !on_qa(p)).map(|p| label(cfg, p)).collect();
    let deploy_links: Vec<Link> = evidence
        .iter()
        .filter(|e| e.kind == EvidenceKind::QaDeploy && e.ok)
        .filter(|e| {
            qa.iter().any(|p| {
                p.merge_sha.as_deref().zip(e.revision.as_deref()).is_some_and(|(s, rev)| super::gate::same_sha(s, rev))
            })
        })
        .filter_map(|e| {
            e.reference.clone().filter(|u| u.starts_with("http")).map(|url| Link { label: "QA deploy".into(), url })
        })
        .collect();
    let open_left = prs.iter().any(|p| p.state != PrState::Merged);
    let no_qa = !prs.is_empty() && !prs.iter().any(|p| needs_qa_deploy(cfg, p));
    cells.push(if prs.is_empty() {
        cell(CellKey::QaDeploy, "QA deploy contains the merge", Mark::Na, "no PR", vec![])
    } else if no_qa {
        cell(CellKey::QaDeploy, "QA deploy contains the merge", Mark::Na, "no QA environment for these changes", vec![])
    } else if merged.is_empty() {
        cell(CellKey::QaDeploy, "QA deploy contains the merge", Mark::No, "not merged yet", vec![])
    } else if qa.is_empty() && !past.is_empty() {
        let labels: Vec<String> = past.iter().map(|p| label(cfg, p)).collect();
        let text = format!("in prod, its prod checks passed: {}", labels.join(", "));
        cell(CellKey::QaDeploy, "QA deploy contains the merge", Mark::Na, text, vec![])
    } else if qa.is_empty() {
        cell(CellKey::QaDeploy, "QA deploy contains the merge", Mark::Na, "no QA environment for these changes", vec![])
    } else if !undeployed.is_empty() {
        cell(
            CellKey::QaDeploy,
            "QA deploy contains the merge",
            Mark::No,
            format!("no QA deploy yet: {}", undeployed.join(", ")),
            deploy_links,
        )
    } else if open_left {
        cell(CellKey::QaDeploy, "QA deploy contains the merge", Mark::No, "an open PR is not merged yet", deploy_links)
    } else {
        cell(CellKey::QaDeploy, "QA deploy contains the merge", Mark::Yes, "every merge deployed to QA", deploy_links)
    });

    let last_qa_merge = qa.iter().filter_map(|p| p.merged_at).max();
    let verified = evidence.iter().rev().find(|e| e.kind == EvidenceKind::QaVerified);
    cells.push(match (last_qa_merge, verified) {
        _ if no_qa => cell(CellKey::QaVerified, "QA verified", Mark::Na, "nothing to verify on QA", vec![]),
        (None, _) if prs.is_empty() || merged.is_empty() => {
            let text = if prs.is_empty() { "no PR" } else { "not merged yet" };
            cell(CellKey::QaVerified, "QA verified", if prs.is_empty() { Mark::Na } else { Mark::No }, text, vec![])
        }
        (None, _) => cell(CellKey::QaVerified, "QA verified", Mark::Na, "nothing to verify on QA", vec![]),
        (Some(m), Some(e)) if e.ok && e.created_at >= m => {
            let (text, links) = verified_by(r, &work.id, e)?;
            cell(CellKey::QaVerified, "QA verified", Mark::Yes, text, links)
        }
        (Some(_), Some(e)) if !e.ok => cell(
            CellKey::QaVerified,
            "QA verified",
            Mark::No,
            "the latest verification failed",
            vec![ev_link(&work.id, e, "verification")],
        ),
        (Some(_), Some(e)) => cell(
            CellKey::QaVerified,
            "QA verified",
            Mark::No,
            "verified before the last merge",
            vec![ev_link(&work.id, e, "verification")],
        ),
        (Some(_), None) => {
            cell(CellKey::QaVerified, "QA verified", Mark::No, "no QA verification (templates/verification.md)", vec![])
        }
    });

    let required: Vec<&Pr> = prs
        .iter()
        .filter(|p| {
            cfg.council.check.iter().any(|c| c.kind == CheckKind::DeployAudit && council::applies(cfg, c, p, work))
        })
        .collect();
    let latest_audit = evidence.iter().rev().find(|e| e.kind == EvidenceKind::DeployAudit);
    let audit_links: Vec<Link> = latest_audit.map(|e| ev_link(&work.id, e, "deploy audit")).into_iter().collect();
    cells.push(if required.is_empty() {
        match latest_audit {
            Some(e) if e.ok => cell(
                CellKey::DeployAudit,
                "Deploy-time audit",
                Mark::Yes,
                "audit on file (not required here)",
                audit_links,
            ),
            _ => cell(
                CellKey::DeployAudit,
                "Deploy-time audit",
                Mark::Na,
                "not required: no council audit check applies",
                vec![],
            ),
        }
    } else {
        let failing: Vec<String> = required
            .iter()
            .filter_map(|p| {
                let when = if p.state == PrState::Merged { When::Release } else { When::Merge };
                let (ok, why, _) = council::audited(cfg, &evidence, p, when);
                (!ok).then(|| format!("{}: {why}", label(cfg, p)))
            })
            .collect();
        match failing.is_empty() {
            true => {
                cell(CellKey::DeployAudit, "Deploy-time audit", Mark::Yes, "audited after the last change", audit_links)
            }
            false => cell(CellKey::DeployAudit, "Deploy-time audit", Mark::No, failing.join("; "), audit_links),
        }
    });

    let deps = deps(r, cfg, facts, work)?;
    let unmet: Vec<&Dep> = deps.iter().filter(|d| !d.in_prod).collect();
    let dep_links = deps.iter().map(|d| Link { label: d.label.clone(), url: d.url.clone() }).collect();
    cells.push(match (deps.is_empty(), unmet.is_empty()) {
        (true, _) => cell(CellKey::Rollout, "Rollout order", Mark::Na, "depends on nothing", vec![]),
        (false, true) => cell(CellKey::Rollout, "Rollout order", Mark::Yes, "every dependency is in prod", dep_links),
        (false, false) => {
            let names: Vec<String> = unmet.iter().map(|d| format!("{} ({})", d.label, d.state)).collect();
            cell(
                CellKey::Rollout,
                "Rollout order",
                Mark::No,
                format!("not in prod yet: {}", names.join(", ")),
                dep_links,
            )
        }
    });

    let mut verdicts = Vec::new();
    for p in &prs {
        let when = if p.state == PrState::Merged { When::Release } else { When::Merge };
        let v = council::evaluate(r, cfg, p, work, when)?;
        if !v.checks.is_empty() {
            verdicts.push(v);
        }
    }
    let release_fails = verdicts
        .iter()
        .filter(|v| v.when == When::Release)
        .any(|v| v.checks.iter().any(|c| c.mark == CouncilMark::Fail));
    let ready = !prs.is_empty() && cells.iter().all(|c| c.mark != Mark::No) && !release_fails;
    Ok(Matrix { work_id: work.id.clone(), cells, deps, council: verdicts, ready })
}

impl Mark {
    pub fn symbol(self) -> &'static str {
        match self {
            Mark::Yes => "✓",
            Mark::No => "✗",
            Mark::Na => "n/a",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::TEST_CONFIG;

    #[test]
    fn needs_lines_name_items_and_prs() {
        let body = "Fixes the thing.\n\nNeeds: domains#813, ITEM-171\n- **Depends on:** https://github.com/o/r/pull/9/files\n\
                    Mentions app#1 in passing.\nDeploy after: `cm#12`.";
        assert_eq!(needs(body, &ItemKeys::new(["ITEM"])), vec!["domains#813", "ITEM-171", "https://github.com/o/r/pull/9/files", "cm#12"]);
    }

    /// A GitHub Enterprise Server PR URL on a `Needs:` line reaches the host-aware parser.
    #[test]
    fn needs_lines_keep_enterprise_pr_urls() {
        let body = "Needs: https://github.acme.example/acme/acme-domains/pull/813";
        let found = needs(body, &ItemKeys::new(["ITEM"]));
        assert_eq!(found, vec!["https://github.acme.example/acme/acme-domains/pull/813"]);
        let mut cfg = Config::parse(TEST_CONFIG, "test").unwrap();
        cfg.gh.host = "github.acme.example".into();
        assert_eq!(pr_url(&cfg, &found[0]).as_deref(), Some("https://github.acme.example/acme/acme-domains/pull/813"));
    }

    #[test]
    fn pr_refs_resolve() {
        let cfg = Config::parse(TEST_CONFIG, "test").unwrap();
        let want = Some("https://github.com/acme/acme-domains/pull/813".to_string());
        assert_eq!(pr_url(&cfg, "domains#813"), want);
        assert_eq!(pr_url(&cfg, "acme-domains#813"), want);
        assert_eq!(pr_url(&cfg, "https://github.com/acme/acme-domains/pull/813/files"), want);
        assert_eq!(pr_url(&cfg, "acme/acme-domains#813"), want);
        assert_eq!(pr_url(&cfg, "nowhere#1"), None);
        assert_eq!(pr_url(&cfg, "ITEM-12"), None);
    }
}
