//! A work item's whole chain: its GitHub issues, every PR with checks, reviews and mergeability, the deploys
//! on each merge commit, the tags that contain it and whether its service's prod tag does, and where the item
//! stands on the way to done (merged, QA deploy, QA verified) and released.

use serde::{Deserialize, Serialize};

use super::claim::{self, Owner};
use crate::clock::Ts;
use crate::config::Config;
use crate::domain::model::*;
use crate::error::Result;
use crate::gh::pipeline::SyncHealth;
use crate::store::{IssueQuery, PrQuery, Reader};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Lineage {
    pub issues: Vec<IssueRow>,
    pub prs: Vec<PrLineage>,
    pub stages: Stages,
    pub owner: Option<Owner>,
    /// When GitHub data was last read successfully.
    pub synced_at: Option<Ts>,
    pub sync_failing: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct IssueRow {
    #[serde(rename = "ref")]
    pub reference: String,
    pub url: Option<String>,
    pub issue: Option<GhIssue>,
    /// Linked by the owner: loom writes back to it.
    pub link: Option<IssueLink>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PrLineage {
    pub pr: Pr,
    pub owner: Option<Owner>,
    pub deploys: Vec<Deploy>,
    /// The tags that contain the merge commit, newest first, and when they were read.
    pub tags: Option<CommitTags>,
    pub prod: Option<Prod>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Prod {
    pub service: String,
    /// The service's newest recorded prod tag.
    pub tag: Option<String>,
    pub in_prod: bool,
}

/// The derived path to done and released; nobody sets these.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stages {
    pub prs_merged: u32,
    pub prs_total: u32,
    pub qa_deployed: bool,
    pub qa_verified: bool,
    pub done: bool,
    pub released_in: Option<String>,
}

pub fn for_work(r: &dyn Reader, cfg: &Config, now: Ts, work: &Work) -> Result<Lineage> {
    let services = crate::gh::release::status(r, &cfg.gh)?;
    let mut prs = Vec::new();
    let mut refs: Vec<String> = Vec::new();
    for pr in r.prs(&PrQuery { work_id: Some(work.id.clone()), ..Default::default() })? {
        refs.extend(pr.detail.issues.iter().cloned());
        let name = pr.repo.rsplit('/').next().unwrap_or(&pr.repo).to_string();
        let (deploys, tags) = match &pr.merge_sha {
            Some(sha) => (r.deploys(&pr.repo, sha)?, r.commit_tags(&pr.repo, sha)?),
            None => (Vec::new(), None),
        };
        let prod = cfg.gh.resolve(&name).map(|(key, _)| {
            let tag = services.iter().find(|s| s.key == key).and_then(|s| s.tag.clone());
            let in_prod = pr.state == PrState::Merged
                && (work.released_in.is_some() && tag.is_some()
                    || tag.as_ref().is_some_and(|t| tags.as_ref().is_some_and(|c| c.tags.contains(t))));
            Prod { service: key, tag, in_prod }
        });
        let owner = claim::owner(r, now, ClaimKind::Pr, &pr.url)?;
        prs.push(PrLineage { pr, owner, deploys, tags, prod });
    }
    prs.sort_by_key(|p| std::cmp::Reverse(p.pr.opened_at));
    let links = r.issue_links(Some(&work.id))?;
    refs.extend(links.iter().map(|l| l.reference.clone()));
    if work.ext_source == Some(ExtSource::Github)
        && let Some(r) = &work.ext_ref
    {
        refs.push(r.clone());
    }
    refs.sort();
    refs.dedup();
    let known = r.issues(&IssueQuery { refs: refs.clone(), ..Default::default() })?;
    let issues = refs
        .into_iter()
        .map(|reference| IssueRow {
            url: crate::gh::writeback::issue_url(&reference),
            issue: known.iter().find(|i| i.reference == reference).cloned(),
            link: links.iter().find(|l| l.reference == reference).cloned(),
            reference,
        })
        .collect();
    let evidence = r.evidence(&work.id)?;
    let passing = |k: EvidenceKind| evidence.iter().rev().find(|e| e.kind == k).is_some_and(|e| e.ok);
    let health = SyncHealth::read(r)?;
    Ok(Lineage {
        stages: Stages {
            prs_merged: prs.iter().filter(|p| p.pr.state == PrState::Merged).count() as u32,
            prs_total: prs.iter().filter(|p| p.pr.state != PrState::Closed).count() as u32,
            qa_deployed: passing(EvidenceKind::QaDeploy),
            qa_verified: passing(EvidenceKind::QaVerified),
            done: work.state == WorkState::Done,
            released_in: work.released_in.clone(),
        },
        issues,
        prs,
        owner: claim::owner(r, now, ClaimKind::Work, &work.id)?,
        synced_at: health.ok_at,
        sync_failing: health.failing(),
    })
}
