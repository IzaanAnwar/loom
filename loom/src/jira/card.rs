//! What each selected item's Jira card should say, derived from events and the projections over them. Only the
//! outcome title, the mapped status, the accountable person, labels and a few counted facts and links leave loom:
//! never an item's body, evidence, handoffs, decisions' text, room messages or mistakes. Every string passes the
//! export mask.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::map::{self, Link};
use super::progress::{self, Outlook};
use super::{adf, as_label};
use crate::config::Config;
use crate::domain::mask::for_export;
use crate::domain::model::*;
use crate::domain::ops::Ctx;
use crate::error::Result;
use crate::store::{DecisionQuery, PrQuery, Reader, RunQuery, WorkQuery};

/// Jira's summary limit.
const SUMMARY_MAX: usize = 250;
const OPEN_PRS_SHOWN: usize = 10;
const MERGED_PRS_SHOWN: usize = 5;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Card {
    pub work_id: String,
    pub stage: Stage,
    pub summary: String,
    pub status: Option<String>,
    pub assignee: Option<String>,
    pub labels: Vec<String>,
    /// Status labels (`progress::is_status_label`) loom put on the linked issue itself: the only labels it removes.
    pub loom_labels: Vec<String>,
    /// The loom block's lines, markers included.
    pub block: Vec<String>,
    /// The epic a new card sits under (`work jira mark --parent`).
    pub parent: Option<String>,
    pub link: Option<Link>,
}

impl Card {
    pub fn owns_summary(&self) -> bool {
        self.link.as_ref().is_none_or(Link::owns_summary)
    }
}

/// The cards this board keeps in Jira: items with children and items marked for Jira (never bugs, never items
/// unmarked or unlinked, never a `[jira] skip_repos` repo or `skip_areas` area), plus every item already linked. A new
/// card is made only for work under way or on now, not for work already in prod or cancelled.
pub fn cards(r: &dyn Reader, ctx: &Ctx) -> Result<Vec<Card>> {
    let cfg = ctx.cfg;
    let links = map::links(r)?;
    let loom_labels = map::loom_labels(r)?;
    let mut outlook = Outlook::read(r, ctx)?;
    let marked = map::marked(r)?;
    let excluded = map::excluded(r)?;
    let unlinked = map::unlinked(r)?;
    let all = r.works(&WorkQuery::default())?;
    let mut children: BTreeMap<&str, Vec<&Work>> = BTreeMap::new();
    for w in &all {
        if let Some(p) = &w.parent_id {
            children.entry(p.as_str()).or_default().push(w);
        }
    }
    let mut out = Vec::new();
    for w in &all {
        let link = links.get(&w.id).cloned();
        let selected = (children.contains_key(w.id.as_str()) || marked.contains_key(&w.id))
            && !excluded.contains(&w.id)
            && w.kind != WorkType::Bug
            && !cfg.jira.skips(cfg, w.repo.as_deref(), &w.areas);
        let fresh_ok = !matches!(w.stage, Stage::InProd | Stage::Cancelled)
            && (w.stage != Stage::Planned || w.horizon == Horizon::Now);
        if link.is_none() && (!(selected && fresh_ok) || unlinked.contains(&w.id)) {
            continue;
        }
        let kids = children.get(w.id.as_str()).map(Vec::as_slice).unwrap_or_default();
        let mut c = card(r, cfg, w, kids, link, marked.get(&w.id).cloned().flatten(), outlook.of(r, ctx, w)?)?;
        if let Some(ours) = c.link.as_ref().and_then(|l| loom_labels.get(&l.key)) {
            c.loom_labels = ours.iter().filter(|l| progress::is_status_label(l)).cloned().collect();
        }
        out.push(c);
    }
    Ok(out)
}

fn card(
    r: &dyn Reader,
    cfg: &Config,
    w: &Work,
    kids: &[&Work],
    link: Option<Link>,
    parent: Option<String>,
    progress: progress::Progress,
) -> Result<Card> {
    let jira = &cfg.jira;
    let family: Vec<&Work> = std::iter::once(w).chain(kids.iter().copied()).collect();
    let repo_key =
        |name: &str| cfg.gh.resolve(name).map(|(k, _)| k).unwrap_or_else(|| cfg.gh.short_name(name).to_string());
    let repos: BTreeSet<String> = family.iter().filter_map(|x| x.repo.as_deref()).map(repo_key).collect();
    let releases: BTreeSet<String> = family.iter().filter_map(|x| x.released_in.clone()).collect();

    let mut labels: Vec<String> = jira.labels.clone();
    labels.push(jira.board_label(cfg));
    labels.push(w.id.clone());
    labels.extend(repos.iter().filter_map(|r| as_label(r)));
    labels.extend(w.areas.iter().filter_map(|a| as_label(&for_export(a))));
    labels.extend(releases.iter().cloned());
    labels.extend(progress.labels);
    let mut seen = BTreeSet::new();
    labels.retain(|l| seen.insert(l.to_ascii_lowercase()));

    let mut prs = Vec::new();
    for x in &family {
        prs.extend(r.prs(&PrQuery { work_id: Some(x.id.clone()), ..Default::default() })?);
    }
    prs.sort_by(|a, b| a.url.cmp(&b.url));
    prs.dedup_by(|a, b| a.url == b.url);
    let open: Vec<&str> =
        prs.iter().filter(|p| matches!(p.state, PrState::Open | PrState::Draft)).map(|p| p.url.as_str()).collect();
    let mut merged: Vec<&Pr> = prs.iter().filter(|p| p.state == PrState::Merged).collect();
    merged.sort_by(|a, b| b.merged_at.cmp(&a.merged_at).then(a.url.cmp(&b.url)));

    let mut sessions = BTreeSet::new();
    let mut waiting = false;
    for x in &family {
        for run in r.runs(&RunQuery { work_id: Some(x.id.clone()), ..Default::default() })? {
            if run.exec_state.is_live()
                && let Some(s) = run.session_id.as_deref().and_then(|s| r.session(s).ok().flatten())
            {
                sessions.insert(s.name.unwrap_or_else(|| s.id.chars().take(8).collect()));
            }
        }
        let open =
            DecisionQuery { states: vec![DecisionState::Open], work_id: Some(x.id.clone()), ..Default::default() };
        waiting |= r.decisions(&open)?.iter().any(|d| !d.waits_on_review());
    }

    let mut lines = vec![format!("Stage: {} · board {}", w.stage.words(), jira.board(cfg))];
    let accountable = w.accountable_id.as_ref().map(|a| {
        crate::domain::ops::people::people(cfg).into_iter().find(|p| p.id == *a).map_or_else(|| a.clone(), |p| p.name)
    });
    lines.push(on_it(accountable.as_deref(), &sessions));
    lines.extend(progress.lines);
    if !repos.is_empty() {
        lines.push(format!("Repos: {}", repos.iter().cloned().collect::<Vec<_>>().join(", ")));
    }
    if let Some((shipped, total)) = crate::domain::ops::standing::children(r, &w.id)? {
        lines.push(format!("Progress: {shipped} of {total} children shipped"));
    }
    if !open.is_empty() {
        let more = open.len().saturating_sub(OPEN_PRS_SHOWN);
        let shown = open.iter().take(OPEN_PRS_SHOWN).copied().collect::<Vec<_>>().join(" ");
        lines.push(format!("Open PRs: {shown}{}", if more > 0 { format!(" (+{more} more)") } else { String::new() }));
    }
    if !merged.is_empty() {
        let shown = merged.iter().take(MERGED_PRS_SHOWN).map(|p| p.url.as_str()).collect::<Vec<_>>().join(" ");
        lines.push(format!("Merged PRs ({}): {shown}", merged.len()));
    }
    if waiting {
        lines.push("Waiting on the owner: a decision or gate is open".into());
    }
    if let Some(rel) = releases.iter().filter_map(|id| r.release(id).ok().flatten()).max_by_key(|rel| rel.recorded_at) {
        let tags = rel.tags.iter().map(|(k, t)| format!("{k} {t}")).collect::<Vec<_>>().join(", ");
        lines.push(format!("Released in {}: {tags}", rel.id));
    }
    let lines: Vec<String> = lines.iter().map(|l| for_export(l)).collect();

    let summary: String = for_export(&w.title).chars().take(SUMMARY_MAX).collect();
    Ok(Card {
        work_id: w.id.clone(),
        stage: w.stage,
        summary,
        status: jira.status_for(w.stage).map(str::to_string),
        assignee: w.accountable_id.as_ref().and_then(|a| jira.accounts.get(a)).cloned(),
        labels,
        loom_labels: Vec::new(),
        block: adf::lines_with_markers(&w.id, &lines),
        parent,
        link,
    })
}

/// "On it: ana with sessions a0, b2": the accountable person and the live sessions on the item or its children.
fn on_it(accountable: Option<&str>, sessions: &BTreeSet<String>) -> String {
    let who = accountable.unwrap_or("no one accountable yet");
    if sessions.is_empty() {
        return format!("On it: {who}");
    }
    format!("On it: {who} with sessions {}", sessions.iter().cloned().collect::<Vec<_>>().join(", "))
}
