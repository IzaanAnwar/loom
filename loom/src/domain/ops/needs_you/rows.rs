//! The rows themselves: one per open decision the owner answers, and one per ready PR he merges. What waits on each
//! row (items, PRs, sessions) is read here too, from the items' blocks, the PRs and the sessions' waits.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::json;

use super::section::{self, Section};
use super::{ANSWER_OP, Action, MERGE_OP, Row, RowKind, RowState, Stakes, Waiting, run, still, subject};
use crate::clock::Ts;
use crate::config::Config;
use crate::domain::event::ty;
use crate::domain::item_key::ItemKeys;
use crate::domain::model::*;
use crate::domain::ops::{ask_card, claim, decide, merge, proof, question, throttle, wait};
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
    /// The item keys, to read the item ids a row names.
    pub keys: ItemKeys,
    now: Ts,
}

impl Facts {
    pub fn read(r: &dyn Reader, cfg: &Config, now: Ts) -> Result<Facts> {
        let open = [WorkState::Backlog, WorkState::Todo, WorkState::InProgress, WorkState::InReview];
        let q = WorkQuery { states: open.to_vec(), ..Default::default() };
        let works = r.works(&q)?.into_iter().map(|w| (w.id.clone(), w)).collect();
        let mut asks_waited: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for w in wait::unsettled(r, None)? {
            if let (wait::Trigger::Ask { decision }, Some(s)) = (&w.trigger, w.session) {
                asks_waited.entry(decision.clone()).or_default().push(s);
            }
        }
        Ok(Facts { works, asks_waited, keys: ItemKeys::load(cfg, r)?, now })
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
    /// The PR it asks to merge or look at (`--pr`).
    pub pr: Option<String>,
    /// The asking session's name.
    pub handle: Option<String>,
    /// The kind of change a law could answer.
    pub law_kind: Option<String>,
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
        pr: text("pr").map(str::to_string),
        handle: text("handle").map(str::to_string),
        law_kind: text("law_kind").map(str::to_string),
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

/// One row per open decision the owner answers. loom's own "Ready to merge" lines give way to the merge rows, and an
/// ask recorded (`--pr`) about a PR that has a merge row is folded into that row: one row per PR. A chore the owner
/// put off is left out until its time (the last count says how many).
pub(super) fn decision_rows(
    r: &dyn Reader,
    cfg: &Config,
    facts: &Facts,
    merges: Vec<Row>,
) -> Result<(Vec<Row>, Vec<String>, usize)> {
    let mut merges = merges;
    let q = DecisionQuery { states: vec![DecisionState::Open], ..Default::default() };
    let (mut out, mut hidden, mut later) = (Vec::new(), Vec::new(), 0);
    for d in r.decisions(&q)?.into_iter().filter(|d| d.kind != DecisionKind::Note) {
        let mark = merge::line_mark(r, &d)?;
        if mark.as_ref().is_some_and(|m| m.line == merge::Line::Ready) {
            hidden.push(d.id.clone());
            continue;
        }
        if section::reminded_until(r, &d.id, facts.now)?.is_some() {
            hidden.push(d.id.clone());
            later += 1;
            continue;
        }
        let extras = extras(r, &d.id)?;
        let asked = mark.as_ref().map(|m| m.pr.clone()).or_else(|| extras.pr.clone());
        // A gate keeps its own row: it outlives the merge, and its buttons are the owner's.
        let folds = asked.is_some() && d.gate_for.is_none();
        if let Some(row) = merges.iter_mut().find(|m| folds && m.pr_url == asked) {
            hidden.push(d.id.clone());
            row.folded.push(format!("{}: {}", d.id, one_line(&question::named(r, &d.what)?, LINE_CHARS)));
            for s in waiting_sessions(r, facts, &d)? {
                push(&mut row.waiting.sessions, &s);
            }
            continue;
        }
        out.push(decision_row(r, cfg, facts, &d, extras, asked, mark.is_some())?);
    }
    out.extend(merges);
    Ok((out, hidden, later))
}

/// The hold on any of `subjects`, first found: what is held and why.
fn hold_of(r: &dyn Reader, subjects: &[Option<&str>]) -> Result<Option<(String, String)>> {
    for subject in subjects.iter().flatten() {
        if let Some(why) = super::held(r, subject)? {
            return Ok(Some((subject.to_string(), why)));
        }
    }
    Ok(None)
}

/// The one button a held row has: the owner takes the hold off.
fn off_hold(subject: &str) -> Action {
    Action { label: "Off hold".into(), op: super::HOLD_OP.into(), args: json!({"subject": subject}), touch_id: false }
}

fn decision_row(
    r: &dyn Reader,
    cfg: &Config,
    facts: &Facts,
    d: &Decision,
    extras: Extras,
    pr_url: Option<String>,
    look: bool,
) -> Result<Row> {
    let mut unblocks = question::named(r, &d.unblocks)?;
    if look && let Some(facts) = ask_card::merge_facts(r, cfg, d)? {
        unblocks = facts.summary.first().cloned().unwrap_or(unblocks);
    }
    let hold = hold_of(r, &[Some(&d.id), pr_url.as_deref()])?;
    let chat = match d.gate_for {
        Some(_) => chat_answer(r, d)?,
        None => None,
    };
    // The owner's look is itself what an agent's merge waits for: only a recorded ask shows the PR's readiness.
    let missing = match (&pr_url, look) {
        (Some(url), false) => pr_missing(r, cfg, facts, url)?,
        _ => Vec::new(),
    };
    let state = match (&hold, &chat) {
        (Some(_), _) => RowState::OnHold,
        _ if !missing.is_empty() => RowState::NotReady,
        (None, Some(_)) => RowState::Confirm,
        _ => RowState::Ready,
    };
    let kind = kind_of(d, look);
    let section = match (kind, d.kind) {
        (RowKind::Decision, DecisionKind::Approval) => Section::Approve,
        _ => section::of(kind),
    };
    let (run, apply) = run::asked(r, &d.id)?;
    let mut script = run.as_ref().map(run::shown_script);
    // A script the owner already ran never offers Run again, even after a restart.
    if let (Some(s), Some(at)) = (script.as_mut(), run::started_at(r, &d.id)?) {
        s["started"] = at.to_string().into();
    }
    let apply = match apply {
        Some(a) => {
            let key = a["key"].as_str().unwrap_or_default();
            let current = crate::domain::ops::settings::get(r, cfg, key).unwrap_or_default();
            Some(json!({"key": key, "value": a["value"], "current": current}))
        }
        None => None,
    };
    let mut subjects = subject::refs(cfg, &facts.keys, &format!("{}\n{}\n{}", d.what, d.ask, d.unblocks));
    if let Some(url) = pr_url.as_ref().filter(|u| !subjects.contains(u)) {
        subjects.insert(0, url.clone());
    }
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
        kind,
        section,
        what: one_line(&question::named(r, &d.what)?, LINE_CHARS),
        unblocks: one_line(&unblocks, LINE_CHARS),
        if_waits: extras.if_waits.map(|w| one_line(&w, LINE_CHARS)).unwrap_or_default(),
        minutes: extras.minutes,
        actions: match (&hold, state) {
            (Some((subject, _)), _) => vec![off_hold(subject)],
            (None, RowState::NotReady) => Vec::new(),
            _ if section == Section::Do => chore_actions(d, script.as_ref(), apply.as_ref()),
            _ => answer_actions(d, chat.as_deref()),
        },
        state,
        hold: hold.map(|(_, why)| why),
        missing,
        chat_answer: chat,
        stakes: Stakes::Normal,
        waiting,
        after: None,
        under: Vec::new(),
        folded: Vec::new(),
        progress: None,
        work_id: d.work_id.clone(),
        pr_url,
        opened_at: Some(d.opened_at),
        asked_by_session: d.asked_by_session.clone(),
        law_kind: extras.law_kind,
        asker: match extras.handle {
            Some(h) => Some(h),
            None => crate::domain::ops::reask::handle_of(r, d.asked_by_session.as_deref())?,
        },
        same: Vec::new(),
        subjects,
        stale: still::is_stale(r, d, facts.now)?,
        script,
        apply,
        plan: crate::domain::ops::proposal::stored(r, &d.id)?.is_some(),
    })
}

/// A chore's buttons: its Run (Touch ID, while the script still holds what was asked) or its Apply first when it
/// asks one, then Done, Remind me and Can't.
fn chore_actions(d: &Decision, script: Option<&serde_json::Value>, apply: Option<&serde_json::Value>) -> Vec<Action> {
    let mut out = section::chore_actions(&d.id);
    let first = match (script, apply) {
        (Some(s), _) if s.get("changed").is_none() && s.get("started").is_none() => Some(Action {
            label: "Run".into(),
            op: super::RUN_OP.into(),
            args: json!({"id": d.id, "sha256": s["sha256"]}),
            touch_id: true,
        }),
        (None, Some(a)) => {
            let text = |k: &str| a[k].as_str().unwrap_or_default().to_string();
            Some(Action {
                label: format!("Apply {} = {}", text("key"), text("value")),
                op: super::APPLY_OP.into(),
                args: json!({"id": d.id}),
                touch_id: run::apply_act(&text("key")).critical(),
            })
        }
        _ => None,
    };
    if let Some(first) = first {
        out.insert(0, first);
    }
    out
}

/// What open PR `url` still lacks for its merge, each led by who clears it; empty when it is ready or has ended.
fn pr_missing(r: &dyn Reader, cfg: &Config, facts: &Facts, url: &str) -> Result<Vec<String>> {
    let Some(pr) = r.pr(url)?.filter(|p| matches!(p.state, PrState::Open | PrState::Draft)) else {
        return Ok(Vec::new());
    };
    let merger = merge::line_merger(r, cfg, &pr, facts.now)?;
    let throttled = throttle::covers(r, cfg, &pr, facts.now)?;
    let ready = merge::readiness(r, cfg, &pr, merger, false, throttled)?;
    let label = proof::label(cfg, &pr);
    let lacks = if ready.stuck.is_empty() { ready.missing } else { ready.stuck };
    Ok(lacks.into_iter().map(|m| format!("{label}: {}", one_line(&m, LINE_CHARS))).collect())
}

/// The PR body's first plain line that says what it does: not its `Needs:` or `Depends on:` lines.
fn pr_summary(r: &dyn Reader, pr: &Pr) -> Result<Option<String>> {
    let Some(body) = pr_body(r, pr)? else { return Ok(None) };
    let says = |l: &String| {
        let lower = l.to_lowercase();
        !proof::NEEDS.iter().any(|n| lower.starts_with(n))
    };
    Ok(ask_card::summary_of(&body).into_iter().find(says))
}

fn pr_body(r: &dyn Reader, pr: &Pr) -> Result<Option<String>> {
    let Some(w) = pr.work_id.as_deref() else { return Ok(None) };
    let body = r.thread(w)?.into_iter().find(|t| t.kind == ThreadKind::PrBody && t.parent == pr.url);
    Ok(body.map(|b| b.body_md))
}

/// What must merge or finish before `pr`: the open PR its branch is stacked on, the open PRs and unfinished items its
/// body's `Needs:` lines name, and the unfinished items its own item is blocked by or ordered after.
fn prerequisites(r: &dyn Reader, cfg: &Config, keys: &ItemKeys, facts: &Facts, pr: &Pr) -> Result<Vec<String>> {
    let mut out = Vec::new();
    let open = [PrState::Open, PrState::Draft];
    if let Some(base) = pr.base.as_deref() {
        let q = PrQuery { states: open.to_vec(), branch: Some(base.to_string()), ..Default::default() };
        let below: Vec<Pr> = r.prs(&q)?.into_iter().filter(|p| p.repo == pr.repo && p.url != pr.url).collect();
        if !below.is_empty() && !long_lived(r, pr, base)? {
            for p in below {
                push(&mut out, &format!("after {}: it is stacked on it", proof::label(cfg, &p)));
            }
        }
    }
    let needs = pr_body(r, pr)?.map(|b| proof::needs_in(&b, keys, &proof::MERGE_NEEDS)).unwrap_or_default();
    let mut items: Vec<String> = needs.iter().filter(|n| unfinished(facts, n)).cloned().collect();
    for n in needs.iter().filter_map(|n| proof::pr_url(cfg, n)) {
        if let Some(p) = r.pr(&n)?.filter(|p| open.contains(&p.state)) {
            push(&mut out, &format!("after {}: its body needs it merged first", proof::label(cfg, &p)));
        }
    }
    if let Some(w) = pr.work_id.as_deref().and_then(|w| facts.works.get(w)) {
        for b in &w.blocked_reasons {
            if let BlockReason::Dep { work_id, .. } | BlockReason::After { work_id, .. } = b
                && unfinished(facts, work_id)
            {
                items.push(work_id.clone());
            }
        }
    }
    for id in items {
        let title = facts.works.get(&id).map(|w| one_line(&w.title, 60)).unwrap_or_default();
        push(&mut out, &format!("after {id} ({title}): it isn't done yet"));
    }
    Ok(out)
}

/// Whether item `id` is open and not merged yet: a merged item no longer holds a merge back.
fn unfinished(facts: &Facts, id: &str) -> bool {
    facts.works.get(id).is_some_and(|w| w.stage < Stage::Merged)
}

/// Whether `base` is a branch work merges into, not a PR's branch to stack on: a shared branch (`main`, `release`,
/// `patch-release`, ...), a `release/` or `hotfix/` branch, or one another PR of the repo has merged into.
fn long_lived(r: &dyn Reader, pr: &Pr, base: &str) -> Result<bool> {
    if claim::SHARED_BRANCHES.contains(&base) || ["release/", "hotfix/"].iter().any(|p| base.starts_with(p)) {
        return Ok(true);
    }
    let merged = r.prs(&PrQuery { states: vec![PrState::Merged], ..Default::default() })?;
    Ok(merged.iter().any(|p| p.repo == pr.repo && p.base.as_deref() == Some(base)))
}

/// One row per open PR of the owner's that he merges (`merge.agent_repos` doesn't give it to agents and no agent was
/// handed it) and whose merge checks all pass on its head. No agent asks for it. A PR that must go after another
/// still open shows what it waits for and no Merge button.
pub(super) fn merge_rows(r: &dyn Reader, cfg: &Config, facts: &Facts) -> Result<Vec<Row>> {
    let keys = &facts.keys;
    let q = PrQuery { states: vec![PrState::Open], author_id: Some(cfg.me.id.clone()), ..Default::default() };
    let mut out = Vec::new();
    for pr in r.prs(&q)? {
        if merge::line_merger(r, cfg, &pr, facts.now)? != merge::Merger::Owner {
            continue;
        }
        let throttled = throttle::covers(r, cfg, &pr, facts.now)?;
        if !merge::readiness(r, cfg, &pr, merge::Merger::Owner, false, throttled)?.ready {
            continue;
        }
        let first = prerequisites(r, cfg, keys, facts, &pr)?;
        out.push(merge_row(r, cfg, facts, &pr, first)?);
    }
    Ok(out)
}

fn merge_row(r: &dyn Reader, cfg: &Config, facts: &Facts, pr: &Pr, missing: Vec<String>) -> Result<Row> {
    let label = proof::label(cfg, pr);
    let title = pr.title.clone().unwrap_or_default();
    let work = pr.work_id.as_deref().and_then(|w| facts.works.get(w));
    let unblocks = match (pr_summary(r, pr)?, work) {
        (Some(line), _) => line,
        (None, Some(w)) => format!("{} ({}) can ship", w.title, w.id),
        (None, None) => format!("{title} lands"),
    };
    let hold = hold_of(r, &[Some(&pr.url)])?;
    let mut waiting = Waiting::default();
    let mut items: Vec<String> = pr.work_id.iter().cloned().collect();
    items.extend(pr.also_work.iter().cloned());
    facts.waiting_on_items(r, &items, &mut waiting)?;
    waiting.prs.retain(|u| *u != pr.url);
    if let Some(o) = claim::owner(r, facts.now, ClaimKind::Pr, &pr.url)? {
        push(&mut waiting.sessions, &o.claim.session_id);
    }
    let state = match (&hold, missing.is_empty()) {
        (Some(_), _) => RowState::OnHold,
        (None, false) => RowState::NotReady,
        (None, true) => RowState::Ready,
    };
    let actions = match (&hold, state) {
        (Some((subject, _)), _) => vec![off_hold(subject)],
        (None, RowState::Ready) => vec![Action {
            label: "Merge".into(),
            op: MERGE_OP.into(),
            args: json!({"pr": pr.url, "head": pr.head_sha}),
            touch_id: true,
        }],
        _ => Vec::new(),
    };
    Ok(Row {
        id: label.clone(),
        kind: RowKind::Merge,
        section: Section::Approve,
        what: one_line(&format!("Merge {label}: {title}"), LINE_CHARS),
        unblocks: one_line(&unblocks, LINE_CHARS),
        if_waits: String::new(),
        minutes: Some(1),
        state,
        actions,
        hold: hold.map(|(_, why)| why),
        missing,
        chat_answer: None,
        stakes: Stakes::Normal,
        waiting,
        after: None,
        under: Vec::new(),
        folded: Vec::new(),
        progress: None,
        work_id: pr.work_id.clone(),
        pr_url: Some(pr.url.clone()),
        opened_at: pr.opened_at,
        asked_by_session: None,
        asker: None,
        law_kind: None,
        same: Vec::new(),
        subjects: vec![pr.url.clone()],
        stale: false,
        script: None,
        apply: None,
        plan: false,
    })
}
