//! The rows themselves: one per open decision the owner answers, and one per ready PR he merges. What waits on each
//! row (items, PRs, sessions) is read here too, from the items' blocks, the PRs and the sessions' waits.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::json;

use super::{ANSWER_OP, Action, MERGE_OP, Row, RowKind, RowState, Stakes, Waiting};
use crate::clock::Ts;
use crate::config::Config;
use crate::domain::event::ty;
use crate::domain::model::*;
use crate::domain::ops::{ask_card, claim, decide, gate, merge, proof, question, throttle, wait};
use crate::error::Result;
use crate::store::{DecisionQuery, EventQuery, PrQuery, Reader, WorkQuery};

/// What a row says at most, in characters.
const LINE_CHARS: usize = 160;

/// The facts every row reads, read once.
pub(super) struct Facts {
    /// Open items by id.
    pub works: BTreeMap<String, Work>,
    /// Sessions waiting on each decision (`loom wait --on ask`).
    asks_waited: BTreeMap<String, Vec<String>>,
    now: Ts,
}

impl Facts {
    pub fn read(r: &dyn Reader, now: Ts) -> Result<Facts> {
        let open = [WorkState::Backlog, WorkState::Todo, WorkState::InProgress, WorkState::InReview];
        let q = WorkQuery { states: open.to_vec(), ..Default::default() };
        let works = r.works(&q)?.into_iter().map(|w| (w.id.clone(), w)).collect();
        let mut asks_waited: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for w in wait::unsettled(r, None)? {
            if let (wait::Trigger::Ask { decision }, Some(s)) = (&w.trigger, w.session) {
                asks_waited.entry(decision.clone()).or_default().push(s);
            }
        }
        Ok(Facts { works, asks_waited, now })
    }

    /// The open items that wait on `item`: blocked by it, or ordered after it.
    pub fn dependents(&self, item: &str) -> Vec<&Work> {
        self.works
            .values()
            .filter(|w| {
                w.blocked_reasons.iter().any(|b| match b {
                    BlockReason::Dep { work_id, .. } | BlockReason::After { work_id, .. } => work_id == item,
                    _ => false,
                })
            })
            .collect()
    }

    /// What waits on these items: themselves, their dependents and their open PRs.
    fn waiting_on_items(&self, r: &dyn Reader, items: &[String], w: &mut Waiting) -> Result<()> {
        let mut seen = BTreeSet::new();
        let mut queue: Vec<String> = items.to_vec();
        while let Some(id) = queue.pop() {
            if !seen.insert(id.clone()) {
                continue;
            }
            let Some(work) = self.works.get(&id) else { continue };
            push(&mut w.items, &work.id);
            w.urgent |= work.priority == Priority::Urgent;
            let q = PrQuery {
                states: vec![PrState::Open, PrState::Draft],
                work_id: Some(id.clone()),
                ..Default::default()
            };
            for pr in r.prs(&q)? {
                push(&mut w.prs, &pr.url);
            }
            queue.extend(self.dependents(&id).into_iter().map(|d| d.id.clone()));
        }
        Ok(())
    }
}

fn push(list: &mut Vec<String>, value: &str) {
    if !list.iter().any(|x| x == value) {
        list.push(value.to_string());
    }
}

/// Text on one line, clipped.
pub(super) fn one_line(text: &str, max: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match flat.char_indices().nth(max) {
        Some((at, _)) => format!("{}…", flat[..at].trim_end()),
        None => flat,
    }
}

/// What the asker added for Needs you on its ask: minutes, what happens if it waits, and until when it holds.
#[derive(Default)]
pub(super) struct Extras {
    pub minutes: Option<u32>,
    pub if_waits: Option<String>,
    pub until: Option<Ts>,
}

pub(super) fn extras(r: &dyn Reader, id: &str) -> Result<Extras> {
    let q = EventQuery {
        decision_id: Some(id.to_string()),
        kinds: vec![ty::DECISION_ASKED.into()],
        limit: Some(1),
        ..Default::default()
    };
    let Some(e) = r.events(&q)?.into_iter().next() else { return Ok(Extras::default()) };
    let text = |k: &str| e.data.get(k).and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty());
    Ok(Extras {
        minutes: e.data.get("minutes").and_then(|v| v.as_u64()).map(|m| m as u32),
        if_waits: text("if_waits").map(str::to_string),
        until: text("until").and_then(|t| t.parse().ok()),
    })
}

/// The answer the owner typed in chat for gate `d` since it opened, waiting for his confirmation.
fn chat_answer(r: &dyn Reader, d: &Decision) -> Result<Option<String>> {
    let q = EventQuery {
        decision_id: Some(d.id.clone()),
        kinds: vec![super::CHAT_ANSWER_EVENT.into()],
        newest_first: true,
        limit: Some(1),
        ..Default::default()
    };
    let e = r.events(&q)?.into_iter().next().filter(|e| e.ts >= d.opened_at);
    Ok(e.and_then(|e| e.data.get("answer").and_then(|v| v.as_str()).map(str::to_string)))
}

/// The live sessions that asked, joined or wait on `d`.
fn waiting_sessions(r: &dyn Reader, facts: &Facts, d: &Decision) -> Result<Vec<String>> {
    let q = EventQuery {
        decision_id: Some(d.id.clone()),
        kinds: vec![ty::DECISION_JOINED.into(), ty::DECISION_WAITING.into()],
        ..Default::default()
    };
    let mut all: Vec<String> = d.asked_by_session.clone().into_iter().collect();
    all.extend(r.events(&q)?.into_iter().filter_map(|e| e.session_id));
    all.extend(facts.asks_waited.get(&d.id).cloned().unwrap_or_default());
    let mut out = Vec::new();
    for s in all {
        if claim::session_live(r, &s, facts.now)?.is_some() {
            push(&mut out, &s);
        }
    }
    Ok(out)
}

fn kind_of(d: &Decision, look: bool) -> RowKind {
    if look {
        return RowKind::Look;
    }
    if d.gate_for.is_some() {
        return RowKind::Gate;
    }
    match d.kind {
        DecisionKind::Task => RowKind::Task,
        DecisionKind::Command => RowKind::Command,
        _ => RowKind::Decision,
    }
}

/// The buttons of a decision row: each option, a gate's or an approval's Approve and Reject, a command's Done. A
/// gate's approval in a release or prod gate is the owner's critical act: Touch ID confirms it.
fn answer_actions(d: &Decision, chat: Option<&str>) -> Vec<Action> {
    let options: Vec<String> = match (d.options.is_empty(), d.kind) {
        (false, _) => d.options.clone(),
        (true, _) if d.gate_for.is_some() => vec!["Approve".into(), "Reject".into()],
        (true, DecisionKind::Approval) => vec!["Approve".into(), "Reject".into()],
        (true, DecisionKind::Command) => vec!["Done".into(), "Not now".into()],
        (true, _) => Vec::new(),
    };
    let critical = crate::owner::Act::of_gate(d.gate_for).critical();
    let button = |label: String, answer: &str| Action {
        touch_id: critical && decide::gate_approves(d.kind, &d.options, answer),
        args: json!({"id": d.id, "answer": answer}),
        op: ANSWER_OP.into(),
        label,
    };
    let mut out: Vec<Action> = Vec::new();
    if let Some(answer) = chat {
        out.push(button(format!("Confirm “{answer}”"), answer));
    }
    out.extend(options.iter().filter(|o| Some(o.as_str()) != chat).map(|o| button(o.clone(), o)));
    out
}

/// One row per open decision the owner answers. loom's own "Ready to merge" lines are left to the merge rows, which
/// say more and carry the button.
pub(super) fn decision_rows(r: &dyn Reader, cfg: &Config, facts: &Facts) -> Result<Vec<Row>> {
    let q = DecisionQuery { states: vec![DecisionState::Open], ..Default::default() };
    let mut out = Vec::new();
    for d in r.decisions(&q)?.into_iter().filter(|d| d.kind != DecisionKind::Note) {
        let mark = merge::line_mark(r, &d)?;
        if mark.as_ref().is_some_and(|m| m.line == merge::Line::Ready) {
            continue;
        }
        out.push(decision_row(r, cfg, facts, &d, mark.is_some())?);
    }
    Ok(out)
}

fn decision_row(r: &dyn Reader, cfg: &Config, facts: &Facts, d: &Decision, look: bool) -> Result<Row> {
    let extras = extras(r, &d.id)?;
    let pr_url = gate::pr_of(&d.unblocks).map(str::to_string);
    let mut unblocks = question::named(r, &d.unblocks)?;
    if look && let Some(facts) = ask_card::merge_facts(r, cfg, d)? {
        unblocks = facts.summary.first().cloned().unwrap_or(unblocks);
    }
    let hold = match super::held(r, &d.id)? {
        Some(why) => Some(why),
        None => pr_url.as_deref().map(|u| super::held(r, u)).transpose()?.flatten(),
    };
    let chat = match d.gate_for {
        Some(_) => chat_answer(r, d)?,
        None => None,
    };
    let missing = merge_missing(r, cfg, facts, d)?;
    let state = match (&hold, &chat) {
        (Some(_), _) => RowState::OnHold,
        _ if !missing.is_empty() => RowState::NotReady,
        (None, Some(_)) => RowState::Confirm,
        _ => RowState::Ready,
    };
    let mut waiting = Waiting { sessions: waiting_sessions(r, facts, d)?, ..Default::default() };
    let mut items: Vec<String> = d.work_id.iter().cloned().collect();
    items.extend(
        facts
            .works
            .values()
            .filter(|w| {
                w.blocked_reasons
                    .iter()
                    .any(|b| matches!(b, BlockReason::Gate { decision_id, .. } if *decision_id == d.id))
            })
            .map(|w| w.id.clone()),
    );
    facts.waiting_on_items(r, &items, &mut waiting)?;
    if let Some(u) = &pr_url {
        push(&mut waiting.prs, u);
    }
    Ok(Row {
        id: d.id.clone(),
        kind: kind_of(d, look),
        what: one_line(&question::named(r, &d.what)?, LINE_CHARS),
        unblocks: one_line(&unblocks, LINE_CHARS),
        if_waits: extras.if_waits.unwrap_or_default(),
        minutes: extras.minutes,
        actions: match state {
            RowState::OnHold | RowState::NotReady => Vec::new(),
            _ => answer_actions(d, chat.as_deref()),
        },
        state,
        hold,
        missing,
        chat_answer: chat,
        stakes: Stakes::Normal,
        waiting,
        after: None,
        under: Vec::new(),
        work_id: d.work_id.clone(),
        pr_url,
        opened_at: Some(d.opened_at),
        asked_by_session: d.asked_by_session.clone(),
    })
}

/// What an open PR that `d` asks to merge still lacks, each with who clears it; empty when it asks no merge or the
/// PR is ready. Asking the owner to merge a PR that isn't ready only makes him wait for nothing.
fn merge_missing(r: &dyn Reader, cfg: &Config, facts: &Facts, d: &Decision) -> Result<Vec<String>> {
    if !d.what.to_lowercase().contains("merge") || d.gate_for.is_some() {
        return Ok(Vec::new());
    }
    for url in super::stale::asked_prs(r, cfg, d)? {
        let Some(pr) = r.pr(&url)?.filter(|p| matches!(p.state, PrState::Open | PrState::Draft)) else { continue };
        let merger = merge::line_merger(r, cfg, &pr, facts.now)?;
        let throttled = throttle::covers(r, &pr, facts.now)?;
        let ready = merge::readiness(r, cfg, &pr, merger, false, throttled)?;
        if !ready.ready {
            let label = proof::label(cfg, &pr);
            let lacks = if ready.stuck.is_empty() { ready.missing } else { ready.stuck };
            return Ok(lacks.into_iter().map(|m| format!("{label}: {}", one_line(&m, LINE_CHARS))).collect());
        }
    }
    Ok(Vec::new())
}

/// The PR body's first plain line, which says what it does.
fn pr_summary(r: &dyn Reader, pr: &Pr) -> Result<Option<String>> {
    let Some(w) = pr.work_id.as_deref() else { return Ok(None) };
    let body = r.thread(w)?.into_iter().find(|t| t.kind == ThreadKind::PrBody && t.parent == pr.url);
    Ok(body.and_then(|b| ask_card::summary_of(&b.body_md).into_iter().next()))
}

/// One row per open PR of the owner's that he merges (`merge.agent_repos` doesn't give it to agents and no agent was
/// handed it) and whose merge checks all pass on its head. No agent asks for it.
pub(super) fn merge_rows(r: &dyn Reader, cfg: &Config, facts: &Facts) -> Result<Vec<Row>> {
    let q = PrQuery { states: vec![PrState::Open], author_id: Some(cfg.me.id.clone()), ..Default::default() };
    let mut out = Vec::new();
    for pr in r.prs(&q)? {
        if merge::line_merger(r, cfg, &pr, facts.now)? != merge::Merger::Owner {
            continue;
        }
        let throttled = throttle::covers(r, &pr, facts.now)?;
        if !merge::readiness(r, cfg, &pr, merge::Merger::Owner, false, throttled)?.ready {
            continue;
        }
        out.push(merge_row(r, cfg, facts, &pr)?);
    }
    Ok(out)
}

fn merge_row(r: &dyn Reader, cfg: &Config, facts: &Facts, pr: &Pr) -> Result<Row> {
    let label = proof::label(cfg, pr);
    let title = pr.title.clone().unwrap_or_default();
    let work = pr.work_id.as_deref().and_then(|w| facts.works.get(w));
    let unblocks = match (pr_summary(r, pr)?, work) {
        (Some(line), _) => line,
        (None, Some(w)) => format!("{} ({}) can ship", w.title, w.id),
        (None, None) => format!("{title} lands"),
    };
    let hold = super::held(r, &pr.url)?;
    let mut waiting = Waiting::default();
    let mut items: Vec<String> = pr.work_id.iter().cloned().collect();
    items.extend(pr.also_work.iter().cloned());
    facts.waiting_on_items(r, &items, &mut waiting)?;
    waiting.prs.retain(|u| *u != pr.url);
    if let Some(o) = claim::owner(r, facts.now, ClaimKind::Pr, &pr.url)? {
        push(&mut waiting.sessions, &o.claim.session_id);
    }
    let merge = Action {
        label: "Merge".into(),
        op: MERGE_OP.into(),
        args: json!({"pr": pr.url, "head": pr.head_sha}),
        touch_id: true,
    };
    Ok(Row {
        id: label.clone(),
        kind: RowKind::Merge,
        what: one_line(&format!("Merge {label}: {title}"), LINE_CHARS),
        unblocks: one_line(&unblocks, LINE_CHARS),
        if_waits: String::new(),
        minutes: Some(1),
        state: if hold.is_some() { RowState::OnHold } else { RowState::Ready },
        actions: if hold.is_some() { Vec::new() } else { vec![merge] },
        hold,
        missing: Vec::new(),
        chat_answer: None,
        stakes: Stakes::Normal,
        waiting,
        after: None,
        under: Vec::new(),
        work_id: pr.work_id.clone(),
        pr_url: Some(pr.url.clone()),
        opened_at: pr.opened_at,
        asked_by_session: None,
    })
}
