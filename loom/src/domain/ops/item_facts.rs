//! Everything else an item's page shows ("quiet view does not mean we hide important details"): every commit
//! across repos with the session or person that made it, the files and areas it touches and the overlaps on them,
//! its mistakes, its room thread, its Jira card and how fresh its facts are. Read from the record, nothing typed.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::Ctx;
use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::model::*;
use crate::error::Result;
use crate::store::{EventQuery, MistakeQuery, PrQuery, Reader};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ItemFacts {
    pub commits: Vec<CommitRow>,
    pub files: Vec<String>,
    pub areas: Vec<String>,
    pub overlaps: Vec<super::overlap::Overlap>,
    pub mistakes: Vec<MistakeRow>,
    pub room: Vec<super::msg::Message>,
    pub jira: Option<JiraCard>,
    /// The newest fact or act on it, and the hours since it when the truth check found the item stale (its stage
    /// has gone without news past its normal time).
    pub last_fact_at: Option<Ts>,
    pub stale_hours: Option<u64>,
    /// The fact that set the item's current stage, and when.
    pub stage_set_by: Option<StageFact>,
    /// CI runs per PR head, newest first, with the failed checks.
    pub ci: Vec<CiRun>,
    /// QA deploys (with their revision) and the releases that carried it, each with whether its prod checks passed.
    pub deploys: Vec<DeployRow>,
    pub releases: Vec<ReleaseRow>,
    /// How to put its service back (the `[rollback]` steps for its repo), when it has shipped.
    pub rollback: Vec<String>,
    /// Shipped without a QA proof (D-642): said, never hidden.
    pub no_qa_proof: bool,
    /// What it waits on: each item with its owner and stage.
    pub prereqs: Vec<Prereq>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StageFact {
    pub kind: String,
    pub at: Ts,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CiRun {
    pub pr: String,
    pub head: String,
    pub state: String,
    pub passed: Option<u64>,
    pub total: Option<u64>,
    pub failed: Vec<String>,
    pub at: Ts,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DeployRow {
    pub revision: Option<String>,
    pub reference: Option<String>,
    pub ok: bool,
    pub at: Ts,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReleaseRow {
    pub id: String,
    pub tags: serde_json::Value,
    pub at: Ts,
    pub checked: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Prereq {
    pub work: WorkRef,
    pub owner: Option<String>,
    pub stage: Stage,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CommitRow {
    pub repo: String,
    pub sha: String,
    pub message: String,
    pub at: Option<String>,
    /// The session's handle, or the person or login GitHub names.
    pub by: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MistakeRow {
    pub id: String,
    pub kind: MistakeKind,
    pub outcome: Outcome,
    pub at: Ts,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct JiraCard {
    pub key: String,
    pub url: String,
    /// What the card says that loom left as it is (set in Jira), or a conflict waiting for an answer.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub differs: Vec<String>,
}

pub fn for_work(r: &dyn Reader, ctx: &Ctx, id: &str) -> Result<ItemFacts> {
    let w = super::need_work(r, id)?;
    let id = w.id.as_str();
    let prs = r.prs(&PrQuery { work_id: Some(id.to_string()), ..Default::default() })?;
    let urls: BTreeSet<&str> = prs.iter().map(|p| p.url.as_str()).collect();
    let mut commits = Vec::new();
    let seen = r.events(&EventQuery { kinds: vec![ty::COMMIT_SEEN.into()], ..Default::default() })?;
    for e in seen.iter().filter(|e| e.data.get("pr").and_then(|v| v.as_str()).is_some_and(|p| urls.contains(p))) {
        let s = |k: &str| e.data.get(k).and_then(|v| v.as_str()).map(str::to_string);
        commits.push(CommitRow {
            repo: s("repo").unwrap_or_default(),
            sha: s("sha").unwrap_or_default(),
            message: s("message").unwrap_or_default(),
            at: s("at"),
            by: s("person").or_else(|| s("login")).or_else(|| s("name")),
        });
    }
    let own = r.events(&EventQuery {
        kinds: vec![ty::GIT_COMMIT.into()],
        work_id: Some(id.to_string()),
        ..Default::default()
    })?;
    for e in own {
        let by = match e.session_id.as_deref() {
            Some(s) => Some(super::msg::handle(r, &super::msg::Member::main(s))?),
            None => None,
        };
        let s = |k: &str| e.data.get(k).and_then(|v| v.as_str()).map(str::to_string);
        let sha = s("sha").or_else(|| e.subject.clone()).unwrap_or_default();
        let short = &sha[..sha.len().min(7)];
        // The sync saw the same commit under its GitHub login: the session that made it is who made it.
        if let Some(seen) = commits.iter_mut().find(|c| !sha.is_empty() && c.sha.starts_with(short)) {
            if let Some(handle) = &by {
                seen.by = Some(match &seen.by {
                    Some(login) if login != handle => format!("{handle} (as {login})"),
                    _ => handle.clone(),
                });
            }
        } else {
            commits.push(CommitRow {
                repo: s("repo").unwrap_or_default(),
                sha,
                message: s("message").unwrap_or_default(),
                at: Some(e.ts.to_string()),
                by,
            });
        }
    }
    let mut files: Vec<String> = prs.iter().flat_map(|p| p.detail.files.iter().cloned()).collect();
    files.sort();
    files.dedup();
    let mut areas = w.areas.clone();
    areas.extend(r.work_domains(id)?);
    let overlaps = super::overlap::find(r, ctx)?
        .into_iter()
        .filter(|o| o.a.work_id.as_deref() == Some(id) || o.b.work_id.as_deref() == Some(id))
        .collect();
    let mistakes = r
        .mistakes(&MistakeQuery::default())?
        .into_iter()
        .filter(|m| m.work_id.as_deref() == Some(id))
        .map(|m| MistakeRow { id: m.id, kind: m.kind, outcome: m.outcome, at: m.at })
        .collect();
    let room = super::room::thread(r, ctx, id)?;
    let jira = match crate::jira::map::links(r)?.remove(id) {
        Some(l) => {
            let differs = crate::jira::map::sides(r)?.of_work(id).iter().map(|d| d.line()).collect();
            Some(JiraCard { url: ctx.cfg.jira.browse_url(&l.key), key: l.key, differs })
        }
        None => None,
    };
    let truth = super::truth::Truth::read(r)?;
    let last_fact_at = super::truth::last_fact(r, id)?;
    let stage_set_by = match w.stage_since {
        Some(since) => r
            .events(&EventQuery {
                work_id: Some(id.to_string()),
                newest_first: true,
                limit: Some(400),
                ..Default::default()
            })?
            .into_iter()
            .find(|e| e.ts <= since && super::truth::is_fact(&e.kind))
            .map(|e| StageFact { kind: e.kind.replace(['.', '_'], " "), at: e.ts }),
        None => None,
    };
    let mut ci: Vec<CiRun> = r
        .events(&EventQuery { kinds: vec![ty::PR_CI.into()], work_id: Some(id.to_string()), ..Default::default() })?
        .into_iter()
        .map(|e| {
            let s = |k: &str| e.data.get(k).and_then(|v| v.as_str()).map(str::to_string);
            CiRun {
                pr: e.subject.clone().unwrap_or_default(),
                head: s("head_sha").unwrap_or_default(),
                state: s("state").unwrap_or_default(),
                passed: e.data.get("passed").and_then(|v| v.as_u64()),
                total: e.data.get("total").and_then(|v| v.as_u64()),
                failed: e
                    .data
                    .get("failed")
                    .and_then(|v| v.as_array())
                    .map_or_else(Vec::new, |a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()),
                at: e.ts,
            }
        })
        .collect();
    ci.reverse();
    let deploys = r
        .evidence(id)?
        .into_iter()
        .filter(|x| x.kind.as_str() == "qa_deploy")
        .map(|x| DeployRow { revision: x.revision, reference: x.reference, ok: x.ok, at: x.created_at })
        .collect();
    let verified = crate::domain::project::checked_releases(r, i64::MAX - 1)?;
    let releases: Vec<ReleaseRow> = crate::domain::project::releases_naming(r, id)?
        .into_iter()
        .map(|e| {
            let rel = e.subject.clone().unwrap_or_default();
            ReleaseRow {
                checked: verified.contains(&rel),
                id: rel,
                tags: e.data.get("tags").cloned().unwrap_or_default(),
                at: e.ts,
            }
        })
        .collect();
    let rollback = match &w.repo {
        Some(repo) if !releases.is_empty() => ctx
            .cfg
            .rollback
            .iter()
            .find(|(k, _)| ctx.cfg.gh.resolve(repo).is_some_and(|(key, _)| key == **k) || *k == repo)
            .map(|(_, steps)| steps.clone())
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    let mut prereqs = Vec::new();
    for d in r.deps(id)? {
        if let Some(x) = r.work(&d)? {
            prereqs.push(Prereq { owner: x.accountable_id.clone(), stage: x.stage, work: WorkRef::from(&x) });
        }
    }
    Ok(ItemFacts {
        stage_set_by,
        ci,
        deploys,
        releases,
        rollback,
        no_qa_proof: super::standing::unverified(r, &w)?,
        prereqs,
        commits,
        files,
        areas,
        overlaps,
        mistakes,
        room,
        jira,
        last_fact_at,
        stale_hours: truth.stale.get(id).copied(),
    })
}
