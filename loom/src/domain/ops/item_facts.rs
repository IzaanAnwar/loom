//! Everything else an item's page shows (CER-493: "quiet view does not mean we hide important details"): every commit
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
    /// The newest fact or act on it, and how many hours past its stage's normal time it is, when stale.
    pub last_fact_at: Option<Ts>,
    pub stale_hours: Option<u64>,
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
}

pub fn for_work(r: &dyn Reader, ctx: &Ctx, id: &str) -> Result<ItemFacts> {
    let w = super::need_work(r, id)?;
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
        if !commits.iter().any(|c| !sha.is_empty() && c.sha.starts_with(&sha[..sha.len().min(7)])) {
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
    let jira =
        crate::jira::map::links(r)?.remove(id).map(|l| JiraCard { url: ctx.cfg.jira.browse_url(&l.key), key: l.key });
    let truth = super::truth::Truth::read(r)?;
    Ok(ItemFacts {
        commits,
        files,
        areas,
        overlaps,
        mistakes,
        room,
        jira,
        last_fact_at: super::truth::last_fact(r, id)?,
        stale_hours: truth.stale.get(id).copied(),
    })
}
