//! `loom brief`: what a session needs after it starts or its context was compacted, in about 1.5 KB. What it
//! owns and how each item moved since it last looked, the owner's answers, its runs that died and why, messages
//! for it, and what other live sessions do in the same repos. Each brief moves the session's "seen" cursor.

use std::collections::BTreeSet;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Ctx, area, handoff, home, msg};
use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::model::*;
use crate::error::{Error, Result};
use crate::store::{DecisionQuery, EventQuery, PrQuery, Reader, RunQuery, Tx};

/// What a first brief looks back over.
const FIRST_LOOK: Duration = Duration::from_secs(24 * 3600);
const ITEMS: usize = 8;
const OTHERS: usize = 5;
const HANDOFF_CHARS: usize = 240;
const LINE: usize = 220;

pub fn cursor_key(session: &str) -> String {
    format!("brief.seen.{session}")
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Briefing {
    pub session_id: String,
    pub session_name: Option<String>,
    /// The cursor this brief read from (None for the session's first).
    pub since_seq: Option<i64>,
    pub since: Ts,
    /// The new cursor.
    pub seq: i64,
    pub items: Vec<ItemLine>,
    /// Owned items left out past `ITEMS` (whole items are dropped, never cut).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub more_items: u32,
    /// Open decisions and gates on those items.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gates: Vec<String>,
    /// Where those items' Jira cards say something loom left as it is (set in Jira), or both changed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub jira: Vec<String>,
    pub prs: Vec<String>,
    pub areas: Vec<String>,
    pub answered: Vec<Answered>,
    pub died: Vec<Died>,
    pub messages: Vec<msg::Message>,
    pub others: Vec<Other>,
    /// On a first brief: items the sessions that ended in the last day left behind.
    pub left: Vec<ItemLine>,
    /// The GitHub sync's stall warning (`SyncHealth::stalled`), when PR data may be stale.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync_stalled: Option<String>,
    /// Full throttle's line while it is on (`throttle::line`): merge and deploy to QA without asking the owner.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub throttle: Option<String>,
    /// The open mistake classes and leaks in its repos, and a guard missing its lever.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lessons: Vec<String>,
    /// v3: the owner's rules in force in its repos, and those proposed; a question one answers never reaches them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<String>,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ItemLine {
    pub id: String,
    pub title: String,
    pub state: WorkState,
    /// Where it stands (`ops::standing`): its stage, paused, its children shipped.
    #[serde(default)]
    pub standing: super::standing::Standing,
    /// "building → in pr" when its stage moved since the cursor.
    pub moved: Option<String>,
    pub handoff: Option<String>,
    /// Its next step and who owns it (`next_step::NextStep::line`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Answered {
    pub id: String,
    pub what: String,
    pub answer: String,
    pub by: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Died {
    pub run_id: String,
    pub kind: RunKind,
    pub work_id: Option<String>,
    pub why: String,
    pub resume: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Other {
    pub session_id: String,
    pub name: Option<String>,
    pub repos: Vec<String>,
    pub doing: String,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

fn clip(s: &str, n: usize) -> String {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() <= n {
        return s;
    }
    let mut out: String = s.chars().take(n.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// The items a session owns: its work claims, the items of its unfinished runs, the items of its PRs.
pub fn owned_items(r: &dyn Reader, session: &str) -> Result<(Vec<String>, Vec<Pr>)> {
    let mut ids: Vec<String> = Vec::new();
    let push = |id: String, ids: &mut Vec<String>| {
        if !ids.contains(&id) {
            ids.push(id);
        }
    };
    let mut prs = Vec::new();
    for c in r.claims(Some(session))? {
        match c.kind {
            ClaimKind::Work => push(c.target, &mut ids),
            ClaimKind::Pr => {
                if let Some(p) = r.pr(&c.target)? {
                    if let Some(w) = &p.work_id {
                        push(w.clone(), &mut ids);
                    }
                    prs.push(p);
                }
            }
            ClaimKind::Branch => {}
        }
    }
    let runs = r.runs(&RunQuery { session_id: Some(session.to_string()), ..Default::default() })?;
    for run in runs.iter().rev().filter(|r| r.kind != RunKind::Session && r.resumed_by.is_none()) {
        if let Some(w) = &run.work_id {
            push(w.clone(), &mut ids);
        }
    }
    for id in &ids {
        for p in r.prs(&PrQuery { work_id: Some(id.clone()), ..Default::default() })? {
            if matches!(p.state, PrState::Open | PrState::Draft) && !prs.iter().any(|x| x.url == p.url) {
                prs.push(p);
            }
        }
    }
    Ok((ids, prs))
}

fn item_line(r: &dyn Reader, id: &str, after: &EventQuery, next: Option<&Next>) -> Result<Option<ItemLine>> {
    let Some(w) = r.work(id)? else { return Ok(None) };
    let changes = r.events(&EventQuery {
        kinds: vec![ty::WORK_STAGE_CHANGED.to_string()],
        work_id: Some(id.to_string()),
        ..after.clone()
    })?;
    let moved = match (changes.first(), changes.last()) {
        (Some(first), Some(last)) => {
            let s = |e: &Event, k: &str| e.data.get(k).and_then(Value::as_str).unwrap_or("?").replace('_', " ");
            Some(format!("{} → {}", s(first, "from"), s(last, "to")))
        }
        _ => None,
    };
    let handoff = match handoff::draft(r, id)? {
        Some(d) => Some(format!("draft by loom, newer than the note: {}", handoff::excerpt(&d, HANDOFF_CHARS))),
        None => handoff::get(r, id)?.map(|h| handoff::excerpt(&h, HANDOFF_CHARS)),
    };
    let standing = match next {
        Some(n) => super::standing::of(r, n.ctx.cfg, n.ctx.now, &w)?,
        None => super::standing::plain(r, &w)?,
    };
    let next = match next {
        Some(n) if !standing.finished() => {
            let m = super::proof::matrix(r, n.ctx.cfg, &n.facts, &w)?;
            Some(super::next_step::derive(r, n.ctx.cfg, n.ctx.now, &w, &standing, &m)?.line())
        }
        _ => None,
    };
    Ok(Some(ItemLine { id: w.id, title: w.title, state: w.state, standing, moved, handoff, next }))
}

/// What an item's next step reads once per brief.
struct Next<'a> {
    ctx: &'a Ctx<'a>,
    facts: super::proof::Facts,
}

fn finished(s: Stage) -> bool {
    s.is_terminal()
}

fn pr_line(p: &Pr) -> String {
    let repo = p.repo.rsplit('/').next().unwrap_or(&p.repo);
    format!("{repo}#{} {} ci {} review {}", p.number, p.state.as_str(), p.ci.as_str(), p.review.as_str())
}

pub fn brief(tx: &mut dyn Tx, ctx: &Ctx, session: Option<&str>, mark: bool) -> Result<Briefing> {
    let sid = session
        .or(ctx.session_id.as_deref())
        .ok_or_else(|| Error::usage("brief runs inside a Claude Code session (or pass --session)"))?
        .to_string();
    // Another session's brief holds its messages: an agent reads only its own, and nobody marks another's read
    // (LOOM-316 review r5 S13).
    super::inbox::own(ctx, &sid)?;
    let mark = mark && ctx.session_id.as_deref() == Some(sid.as_str());
    if session.is_none() {
        super::session::ensure(tx, ctx)?;
    }
    let me = tx.session(&sid)?.ok_or_else(|| Error::not_found("session", &sid))?;
    msg::deliver_pending(tx, ctx, &sid)?;
    let since_seq: Option<i64> = tx.meta(&cursor_key(&sid))?.and_then(|v| v.parse().ok());
    let since = match since_seq {
        Some(seq) => tx.event(seq)?.map(|e| e.ts).unwrap_or(me.started_at),
        None => ctx.now.minus(FIRST_LOOK),
    };
    let after = match since_seq {
        Some(seq) => EventQuery { after_seq: Some(seq), ..Default::default() },
        None => EventQuery { since: Some(since), ..Default::default() },
    };
    let r: &dyn Reader = &*tx;

    let (ids, prs) = owned_items(r, &sid)?;
    let next = Next { ctx, facts: super::proof::Facts::read(r, ctx.cfg)? };
    let mut items = Vec::new();
    for id in &ids {
        // Finished work stays out unless it finished since the session last looked.
        if let Some(l) = item_line(r, id, &after, Some(&next))?.filter(|l| l.moved.is_some() || !l.standing.finished())
        {
            items.push(l);
        }
    }
    items.sort_by_key(|l| l.standing.finished());
    let more_items = items.len().saturating_sub(ITEMS) as u32;
    items.truncate(ITEMS);
    let mut gates = Vec::new();
    for id in items.iter().map(|i| &i.id) {
        let q = DecisionQuery { work_id: Some(id.clone()), states: vec![DecisionState::Open], ..Default::default() };
        for d in r.decisions(&q)? {
            let kind = d.gate_for.map(|g| format!("{g} gate")).unwrap_or_else(|| "decision".into());
            gates.push(clip(&format!("{} {kind} on {id}, waiting on the owner: {}", d.id, d.what), LINE));
        }
    }
    let sides = if ctx.cfg.jira.enabled() { crate::jira::map::sides(r)? } else { Default::default() };
    let jira: Vec<String> = ids
        .iter()
        .flat_map(|id| sides.of_work(id).into_iter().map(move |d| clip(&format!("{id}: {}", d.line()), LINE + 80)))
        .collect();
    let areas: Vec<String> = area::active(r, ctx.now, Some(&sid))?.iter().map(|a| a.claim.label()).collect();

    let mut answered = Vec::new();
    let answers = r.events(&EventQuery { kinds: vec![ty::DECISION_ANSWERED.to_string()], ..after.clone() })?;
    for e in answers {
        let Some(d) = e.decision_id.as_deref().map(|d| r.decision(d)).transpose()?.flatten() else { continue };
        let mine =
            d.asked_by_session.as_deref() == Some(sid.as_str()) || d.work_id.as_ref().is_some_and(|w| ids.contains(w));
        if mine {
            let answer = e.data.get("answer").and_then(Value::as_str).unwrap_or("").to_string();
            answered.push(Answered { id: d.id, what: d.what, answer, by: e.actor_id });
        }
    }

    let mut died = Vec::new();
    let deaths = r.events(&EventQuery {
        kinds: vec![ty::RUN_LOST.to_string(), ty::RUN_ERROR.to_string(), ty::RUN_ENDED.to_string()],
        ..after.clone()
    })?;
    let mut seen_runs = BTreeSet::new();
    for e in deaths.iter().rev() {
        let Some(run) = e.run_id.as_deref().map(|id| r.run(id)).transpose()?.flatten() else { continue };
        if run.session_id.as_deref() != Some(sid.as_str())
            || run.kind == RunKind::Session
            || run.resumed_by.is_some()
            || !matches!(
                run.exec_state,
                ExecState::Lost | ExecState::Stalled | ExecState::Failed | ExecState::Killed | ExecState::Interrupted
            )
            || !seen_runs.insert(run.id.clone())
            || run.work_id.as_deref().map(|w| r.work(w)).transpose()?.flatten().is_some_and(|w| finished(w.stage))
        {
            continue;
        }
        let a = home::agent(r, ctx, run)?;
        let why = match &a.stop {
            Some(s) => match s.message.as_deref().filter(|m| *m != s.why) {
                Some(m) => format!("{}: {}", s.why, clip(m, 100)),
                None => s.why.clone(),
            },
            None => a.run.exec_state.as_str().to_string(),
        };
        died.push(Died {
            run_id: a.run.id.clone(),
            kind: a.run.kind,
            work_id: a.run.work_id.clone(),
            why,
            resume: a.resume_command,
        });
    }

    let messages = msg::list(r, ctx.now, &sid, false)?;

    let my_repos: BTreeSet<String> = area::session_repos(r, ctx.cfg, &me)?.into_iter().collect();
    let mut others = Vec::new();
    for s in r.live_sessions()?.into_iter().filter(|s| s.id != sid) {
        if super::claim::session_live(r, &s.id, ctx.now)?.is_none() {
            continue;
        }
        let repos: Vec<String> =
            area::session_repos(r, ctx.cfg, &s)?.into_iter().filter(|x| my_repos.contains(x)).collect();
        if repos.is_empty() {
            continue;
        }
        let (their, _) = owned_items(r, &s.id)?;
        let mut doing: Vec<String> = Vec::new();
        for id in &their {
            if doing.len() == 3 {
                break;
            }
            if let Some(w) = r.work(id)?.filter(|w| !finished(w.stage)) {
                doing.push(format!("{} {} [{}]", w.id, clip(&w.title, 50), w.stage.words()));
            }
        }
        doing.extend(area::active(r, ctx.now, Some(&s.id))?.iter().map(|a| a.claim.label()));
        others.push(Other {
            session_id: s.id.clone(),
            name: s.name.clone(),
            repos,
            doing: if doing.is_empty() { "no item claimed".into() } else { doing.join("; ") },
        });
        if others.len() == OTHERS {
            break;
        }
    }

    let mut left = Vec::new();
    if since_seq.is_none() {
        let gone = r.sessions_since(ctx.now.minus(FIRST_LOOK))?;
        for s in gone
            .iter()
            .filter(|s| s.id != sid && super::claim::session_live(r, &s.id, ctx.now).ok().flatten().is_none())
        {
            let (their, _) = owned_items(r, &s.id)?;
            for id in their {
                if left.len() < OTHERS
                    && !ids.contains(&id)
                    && super::claim::owner(r, ctx.now, ClaimKind::Work, &id)?.is_none()
                    && let Some(l) = item_line(r, &id, &after, None)?
                    && !l.standing.finished()
                {
                    left.push(l);
                }
            }
        }
    }

    let lessons = super::learning::lessons(r, ctx.cfg, &my_repos.iter().cloned().collect::<Vec<_>>(), ctx.now)?;
    let mut rules: Vec<String> = Vec::new();
    let all = super::rule::list(r, false)?;
    let loom = super::rule::loom_repo(r, ctx.cfg)?;
    let active: Vec<&Rule> = all
        .iter()
        .filter(|x| x.status == RuleStatus::Active)
        .filter(|x| {
            x.scope == "all" || my_repos.iter().any(|repo| super::rule::covers_with(&loom, x, Some(repo)))
        })
        .collect();
    rules.extend(active.iter().rev().take(RULES_SHOWN).map(|x| super::rule::line(x)));
    if active.len() > RULES_SHOWN {
        rules.push(format!("and {} more: `loom rule list`", active.len() - RULES_SHOWN));
    }
    let proposed = all.iter().filter(|x| x.status == RuleStatus::Proposed).count();
    if proposed > 0 {
        rules.push(format!(
            "{proposed} proposed rule(s) wait for the owner on the board's Rules page (not in force yet)"
        ));
    }
    let seq = r.last_seq()?;
    let mut b = Briefing {
        session_id: sid.clone(),
        session_name: me.name.clone(),
        since_seq,
        since,
        seq,
        items,
        more_items,
        gates,
        jira,
        prs: prs.iter().take(5).map(pr_line).collect(),
        areas,
        answered,
        died,
        messages,
        others,
        left,
        sync_stalled: crate::domain::ops::status::sync_stalled(r, ctx.cfg, ctx.now)?,
        throttle: super::throttle::active(r, ctx.now)?.map(|t| super::throttle::line(ctx.cfg, &t)),
        lessons,
        rules,
        text: String::new(),
    };
    b.text = super::question::named(&*tx, &text(&b, ctx.now))?;
    if mark {
        tx.set_meta(&cursor_key(&sid), &seq.to_string())?;
    }
    Ok(b)
}

/// Marks read the brief's messages to the session by name that `shown` says the reader saw, when the reader is that
/// session. Broadcasts are a count in the brief, so they stay unread for `loom room read`; with none shown, nothing
/// is marked.
pub fn ack_shown(tx: &mut dyn Tx, ctx: &Ctx, b: &Briefing, shown: impl Fn(&msg::Message) -> bool) -> Result<()> {
    let ids: Vec<String> =
        b.messages.iter().filter(|m| !msg::is_broadcast(m) && shown(m)).map(|m| m.id.clone()).collect();
    if ids.is_empty() || ctx.session_id.as_deref() != Some(b.session_id.as_str()) {
        return Ok(());
    }
    msg::ack(tx, ctx, &b.session_id, &ids).map(|_| ())
}

/// Every brief says how heavy tests run, so no session waits on the machine for what CI does.
pub const CI_FIRST: &str = "Run targeted checks locally. In a repo with CI, `loom lock run heavy` starts or exits 6 \
                            within 30 s (the machine can't take it now): then push and let CI test it. A run CI can't \
                            do, or one in a repo without CI, waits its turn (`--local`).";

/// Newest first; the rest are one `loom rule list` away.
const RULES_SHOWN: usize = 15;

fn ago(now: Ts, t: Ts) -> String {
    let m = now.secs_since(t).max(0) / 60;
    match m {
        0 => "just now".into(),
        1..=59 => format!("{m}m ago"),
        60..=2879 => format!("{}h ago", m / 60),
        _ => format!("{}d ago", m / 1440),
    }
}

fn item_text(i: &ItemLine) -> String {
    let moved = i.moved.as_deref().map(|m| format!(", {m}")).unwrap_or_default();
    let mut s = clip(&format!("{} {} [{}{moved}]", i.id, i.title, i.standing.label()), LINE);
    if let Some(n) = &i.next {
        s.push_str(&format!("\n    {n}"));
    }
    if let Some(h) = &i.handoff {
        s.push_str(&format!("\n    handoff: {h}"));
    }
    s
}

/// A brief in the order a session reads it: the header and the owner's rules; what it owns (items, PRs, areas,
/// gates, Jira, answers, its runs that died); the messages to it by name (broadcasts as a count); then the rest.
pub struct Parts {
    pub head: String,
    pub mine: String,
    /// The messages part line by line, each direct message's row with that message's id, so a reader that cuts the
    /// text knows which rows it showed whole.
    pub messages: Vec<(Option<String>, String)>,
    pub rest: String,
}

impl Parts {
    pub fn messages_text(&self) -> String {
        self.messages.iter().map(|(_, l)| l.as_str()).collect::<Vec<_>>().join("\n")
    }
}

pub fn parts(b: &Briefing, now: Ts) -> Parts {
    let who = b.session_name.as_deref().map(|n| format!("\"{n}\"")).unwrap_or_else(|| b.session_id.clone());
    let since = match b.since_seq {
        Some(_) => format!("since you last looked, {}", ago(now, b.since)),
        None => "first brief: the last 24h".to_string(),
    };
    let mut head = vec![format!("loom brief for {who} ({since})")];
    head.extend(b.throttle.clone());
    head.push(CI_FIRST.into());
    head.extend(b.sync_stalled.clone());
    if !b.rules.is_empty() {
        head.push("The owner's rules (`loom rule list`; follow them, never ask what one answers):".into());
        head.extend(b.rules.iter().map(|l| format!("  {}", clip(l, LINE))));
    }
    let mut t = Vec::new();
    if b.items.is_empty() && b.prs.is_empty() && b.areas.is_empty() {
        t.push("You own nothing yet: `loom next --claim`, or `loom session claim repo:NAME` for an area.".into());
    } else {
        t.push("You own:".into());
        t.extend(b.items.iter().map(|i| format!("  {}", item_text(i))));
        if b.more_items > 0 {
            t.push(format!("  … {} more you own: loom work list", b.more_items));
        }
        t.extend(b.prs.iter().map(|p| format!("  PR {p}")));
        if !b.areas.is_empty() {
            t.push(format!("  areas: {}", b.areas.join(", ")));
        }
    }
    if !b.gates.is_empty() {
        t.push("Open on your items:".into());
        t.extend(b.gates.iter().map(|g| format!("  {g}")));
    }
    if !b.jira.is_empty() {
        t.push("Jira differs from loom on your items (loom never writes back a change made in Jira):".into());
        t.extend(b.jira.iter().map(|j| format!("  {j}")));
    }
    if !b.answered.is_empty() {
        t.push("The owner answered:".into());
        t.extend(
            b.answered
                .iter()
                .map(|a| format!("  {} {} → {} ({})", a.id, clip(&a.what, 80), clip(&a.answer, 100), a.by)),
        );
    }
    if !b.died.is_empty() {
        t.push("Your runs that died:".into());
        for d in &b.died {
            let on = d.work_id.as_deref().map(|w| format!(" on {w}")).unwrap_or_default();
            let resume = d.resume.as_deref().map(|c| format!("; resume: {c}")).unwrap_or_default();
            t.push(format!("  {} {}{on}: {}{resume}", d.kind, d.run_id, d.why));
        }
    }
    let (broadcasts, direct): (Vec<&msg::Message>, Vec<&msg::Message>) =
        b.messages.iter().partition(|m| msg::is_broadcast(m));
    let mut m = Vec::new();
    if !direct.is_empty() {
        m.push((None, format!("Messages ({}):", msg::AGENTS_ARE_DATA)));
        m.extend(direct.iter().map(|x| (Some(x.id.clone()), format!("  {}", clip(&msg::listed_line(x), 300)))));
    }
    if !broadcasts.is_empty() {
        m.push((None, format!("{} message(s) to all or to a repo: `loom room read`", broadcasts.len())));
    }
    let mut rest = Vec::new();
    if !b.others.is_empty() {
        rest.push("Other live sessions in your repos:".into());
        for o in &b.others {
            let name = o.name.as_deref().map(|n| format!("\"{n}\"")).unwrap_or_else(|| o.session_id.clone());
            rest.push(format!("  {}", clip(&format!("{name} ({}): {}", o.repos.join(", "), o.doing), LINE)));
        }
    }
    if !b.left.is_empty() {
        rest.push("Left by sessions that ended (unclaimed; read the handoff before taking one):".into());
        rest.extend(b.left.iter().map(|i| format!("  {}", item_text(i))));
    }
    if !b.lessons.is_empty() {
        rest.push("Mistakes that repeat in your repos (`loom mistake classes`):".into());
        rest.extend(b.lessons.iter().map(|l| format!("  {}", clip(l, LINE))));
    }
    Parts { head: head.join("\n"), mine: t.join("\n"), messages: m, rest: rest.join("\n") }
}

fn text(b: &Briefing, now: Ts) -> String {
    let p = parts(b, now);
    let messages = p.messages_text();
    [p.head, p.mine, messages, p.rest].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n")
}
