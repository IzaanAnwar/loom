//! What each selected item's Jira card should say, derived from events and the projections over them. Only the
//! outcome title, the mapped status, the accountable person, labels, a few counted facts and links, and a new card's
//! human section (its outcome, why and proof, `about`) leave loom: never the rest of an item's body, evidence,
//! handoffs, decisions' text, room messages or mistakes. Every string passes the export mask.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::map::{self, Link};
use super::progress::{self, Outlook};
use super::{adf, as_label};
use crate::domain::mask::for_export;
use crate::domain::model::*;
use crate::domain::ops::Ctx;
use crate::domain::ops::standing::Parts;
use crate::error::Result;
use crate::store::{DecisionQuery, PrQuery, Reader, RunQuery, WorkQuery};

/// Jira's summary limit.
const SUMMARY_MAX: usize = 250;
const OPEN_PRS_SHOWN: usize = 10;
const MERGED_PRS_SHOWN: usize = 5;
/// A teammate with a PR on the item merged this recently is still "on it".
const TEAMMATE_WINDOW: std::time::Duration = std::time::Duration::from_secs(14 * 86_400);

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
    /// The human section a card gets once, above the block, while its description has no text of its own.
    pub about: Vec<String>,
    /// The bare section an earlier loom wrote for the item (`about::from_template`), which `about` may replace once.
    pub about_first: Vec<String>,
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
    let mut outlook = Outlook::read(r)?;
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
        // A new card only for work under way or on now; a partly live epic is still under way.
        let fresh_ok = |w: &Work| -> Result<bool> {
            let parts = crate::domain::ops::standing::parts(r, cfg, ctx.now, w)?;
            let stage = parts.map_or(w.stage, |p| p.board_stage(w.stage));
            Ok(!matches!(stage, Stage::InProd | Stage::Cancelled) && (stage != Stage::Planned || w.horizon == Horizon::Now))
        };
        if link.is_none() && (!selected || unlinked.contains(&w.id) || !fresh_ok(w)?) {
            continue;
        }
        let kids = children.get(w.id.as_str()).map(Vec::as_slice).unwrap_or_default();
        let mut c = card(r, ctx, w, kids, link, marked.get(&w.id).cloned().flatten(), outlook.of(r, ctx, w)?)?;
        if let Some(ours) = c.link.as_ref().and_then(|l| loom_labels.get(&l.key)) {
            c.loom_labels = ours.iter().filter(|l| progress::is_status_label(l)).cloned().collect();
        }
        out.push(c);
    }
    Ok(out)
}

fn card(
    r: &dyn Reader,
    ctx: &Ctx,
    w: &Work,
    kids: &[&Work],
    link: Option<Link>,
    parent: Option<String>,
    progress: progress::Progress,
) -> Result<Card> {
    let (cfg, now) = (ctx.cfg, ctx.now);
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

    // Who works on it: the live sessions with a run on it or a claim on it, and teammates with a PR on it.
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
        if let Some(name) =
            crate::domain::ops::claim::owner(r, now, ClaimKind::Work, &x.id)?.and_then(|o| o.session_name)
        {
            sessions.insert(name);
        }
        let open =
            DecisionQuery { states: vec![DecisionState::Open], work_id: Some(x.id.clone()), ..Default::default() };
        waiting |= r.decisions(&open)?.iter().any(|d| !d.waits_on_review());
    }
    let people = crate::domain::ops::people::people(cfg);
    let name_of = |id: &str| people.iter().find(|p| p.id == id).map_or_else(|| id.to_string(), |p| p.name.clone());
    let accountable = w.accountable_id.as_deref().map(name_of);
    let recent = now.minus(TEAMMATE_WINDOW);
    let teammates: BTreeSet<String> = prs
        .iter()
        .filter(|p| matches!(p.state, PrState::Open | PrState::Draft) || p.merged_at.is_some_and(|t| t >= recent))
        .filter_map(|p| p.author_id.as_deref())
        .filter(|a| *a != cfg.me.id && Some(*a) != w.accountable_id.as_deref())
        .filter(|a| people.iter().any(|p| p.id == *a))
        .map(name_of)
        .collect();

    let parts = crate::domain::ops::standing::parts(r, cfg, now, w)?;
    let live = parts.map_or(w.stage == Stage::InProd, |p| p.total > 0 && p.live == p.total);
    let started = parts.is_some_and(|p| p.live + p.tested + p.started > 0)
        || !matches!(w.stage, Stage::Planned | Stage::Cancelled);
    let mut lines = vec![where_it_is(w, parts.as_ref())];
    // Parts are counted only where there are some: a single item's "0 of 1 part" says nothing.
    let parts_shown = parts.filter(|_| !kids.is_empty());
    if let Some(p) = &parts_shown {
        lines.push(format!("Progress: {}", p.words()));
    }
    match (&progress.eta, live) {
        (Some(eta), false) => lines.push(eta.clone()),
        (None, false) if parts_shown.is_some() && w.stage != Stage::Cancelled => {
            lines.push("No target date yet".into())
        }
        _ => {}
    }
    if !progress.risks.is_empty() {
        lines.push(format!("At risk: {}", progress.risks.join("; ")));
    } else if waiting {
        lines.push(format!("Waits on {}: a decision or sign-off is open", name_of(&cfg.me.id)));
    } else if started && !live && w.stage != Stage::Cancelled {
        lines.push("On track: nothing blocks it and work on it is recent".into());
    }
    lines.push(on_it(accountable.as_deref(), &sessions, &teammates));
    lines.extend(progress.phase);

    // Detail a manager doesn't need, last.
    lines.push(String::new());
    lines.push("For engineers:".into());
    lines.push(format!("Stage: {} · board {}", w.stage.words(), jira.board(cfg)));
    if !repos.is_empty() {
        lines.push(format!("Repos: {}", repos.iter().cloned().collect::<Vec<_>>().join(", ")));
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
    if let Some(rel) = releases.iter().filter_map(|id| r.release(id).ok().flatten()).max_by_key(|rel| rel.recorded_at) {
        let tags = rel.tags.iter().map(|(k, t)| format!("{k} {t}")).collect::<Vec<_>>().join(", ");
        lines.push(format!("Last release naming it: {}: {tags}", rel.id));
    }
    let lines: Vec<String> = lines.iter().map(|l| for_export(l)).collect();

    let summary = crate::domain::ops::epic_rows::short_title(&for_export(&w.title), SUMMARY_MAX);
    // Lists carry no bodies; only a card's own item is read whole.
    let body = r.work(&w.id)?.map(|x| x.body_md).unwrap_or_default();
    let about = super::about::about(&w.title, &body);
    let about_first = super::about::from_template(&w.title, &body);
    Ok(Card {
        work_id: w.id.clone(),
        stage: w.stage,
        summary,
        status: jira.status_for(parts.map_or(w.stage, |p| p.board_stage(w.stage))).map(str::to_string),
        assignee: w.accountable_id.as_ref().and_then(|a| jira.accounts.get(a)).cloned(),
        labels,
        loom_labels: Vec::new(),
        block: adf::lines_with_markers(&w.id, &lines),
        about,
        about_first,
        parent,
        link,
    })
}

/// "On it: Ana and Bo, with agent sessions a0 and b2": the accountable person and teammates with a PR on it lately,
/// then the live agent sessions running or claiming the item or its children.
fn on_it(accountable: Option<&str>, sessions: &BTreeSet<String>, teammates: &BTreeSet<String>) -> String {
    let people: Vec<String> = accountable.map(str::to_string).into_iter().chain(teammates.iter().cloned()).collect();
    let mut s =
        format!("On it: {}", if people.is_empty() { "no one accountable yet".into() } else { and_list(&people) });
    if !sessions.is_empty() {
        let list: Vec<String> = sessions.iter().cloned().collect();
        s.push_str(&format!(", with agent session{} {}", if list.len() == 1 { "" } else { "s" }, and_list(&list)));
    }
    s
}

/// "a", "a and b", "a, b and c".
fn and_list(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [head @ .., last] => format!("{} and {last}", head.join(", ")),
    }
}

/// Where the work is, in a manager's words (CER-503): "Live since Tue 24 Nov", "Partly live", "Tested, waiting to
/// go live", "Being built", "Not started"; the counts follow on the Progress line, never twice.
fn where_it_is(w: &Work, parts: Option<&Parts>) -> String {
    let since = w.stage_since.filter(|_| w.stage == Stage::InProd);
    match parts {
        Some(p) if p.total > 0 && p.live == p.total => crate::domain::ops::standing::plain_words(Stage::InProd, since),
        Some(p) if p.live > 0 => "Partly live".into(),
        Some(p) if p.total > 0 && p.tested == p.total => "Tested, waiting to go live".into(),
        Some(p) if p.tested + p.started > 0 || !matches!(w.stage, Stage::Planned | Stage::Cancelled) => {
            "Being built".into()
        }
        Some(_) => "Not started".into(),
        None => crate::domain::ops::standing::plain_words(w.stage, since),
    }
}
