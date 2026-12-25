//! `loom brief`: what a session needs after it starts or its context was compacted, in at most `LINES` lines. What it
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

/// The news before the cursor that no brief of the session has shown yet: event seqs.
fn cut_key(session: &str) -> String {
    format!("brief.cut.{session}")
}

fn cut_before(r: &dyn Reader, session: &str) -> Result<BTreeSet<i64>> {
    Ok(r.meta(&cut_key(session))?.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default())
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
    /// Open decisions and gates on those items, and the questions this session has open with the owner.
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
    /// The ended sessions of this folder whose unread messages are among `messages`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub messages_of: Vec<String>,
    /// Every event `items`, `answered` and `died` tell of, also of items past `ITEMS`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub news: Vec<i64>,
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
    /// "building → in pr" when its stage moved since a brief last showed it.
    pub moved: Option<String>,
    /// The event of the first such move.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moved_seq: Option<i64>,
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
    /// Who asked it, when that was another session, now ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked_by: Option<String>,
    #[serde(default)]
    pub seq: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Died {
    pub run_id: String,
    pub kind: RunKind,
    pub work_id: Option<String>,
    pub why: String,
    pub resume: Option<String>,
    #[serde(default)]
    pub seq: i64,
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

/// What a brief tells of: the events after its cursor, and those before it that earlier briefs cut.
struct Since {
    after: EventQuery,
    cut: BTreeSet<i64>,
}

impl Since {
    fn events(&self, r: &dyn Reader, kinds: &[&str], work: Option<&str>) -> Result<Vec<Event>> {
        let q = EventQuery {
            kinds: kinds.iter().map(|k| k.to_string()).collect(),
            work_id: work.map(str::to_string),
            ..self.after.clone()
        };
        let mut out = Vec::new();
        for seq in &self.cut {
            let old = r.event(*seq)?.filter(|e| kinds.contains(&e.kind.as_str()));
            out.extend(old.filter(|e| work.is_none_or(|w| e.work_id.as_deref() == Some(w))));
        }
        for e in r.events(&q)? {
            if !self.cut.contains(&e.seq) {
                out.push(e);
            }
        }
        Ok(out)
    }
}

fn item_line(r: &dyn Reader, id: &str, since: &Since, next: Option<&Next>) -> Result<Option<ItemLine>> {
    let Some(w) = r.work(id)? else { return Ok(None) };
    let changes = since.events(r, &[ty::WORK_STAGE_CHANGED], Some(id))?;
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
    let moved_seq = changes.first().map(|e| e.seq);
    Ok(Some(ItemLine { id: w.id, title: w.title, state: w.state, standing, moved, moved_seq, handoff, next }))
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
    let cut = cut_before(r, &sid)?;
    let news = Since { after, cut };

    let (ids, prs) = owned_items(r, &sid)?;
    let next = Next { ctx, facts: super::proof::Facts::read(r, ctx.cfg)? };
    let mut items = Vec::new();
    for id in &ids {
        // Finished work stays out unless it finished since the session last looked.
        if let Some(l) = item_line(r, id, &news, Some(&next))?.filter(|l| l.moved.is_some() || !l.standing.finished()) {
            items.push(l);
        }
    }
    // What an earlier brief cut goes first, then what moved.
    items.sort_by_key(|l| {
        let cut = l.moved_seq.is_some_and(|s| news.cut.contains(&s));
        (!cut, l.standing.finished(), l.moved.is_none())
    });
    let mut told: Vec<i64> = items.iter().filter_map(|l| l.moved_seq).collect();
    let more_items = items.len().saturating_sub(ITEMS) as u32;
    items.truncate(ITEMS);
    let mut gates = Vec::new();
    let mut waiting = BTreeSet::new();
    for id in items.iter().map(|i| &i.id) {
        let q = DecisionQuery { work_id: Some(id.clone()), states: vec![DecisionState::Open], ..Default::default() };
        for d in r.decisions(&q)? {
            let kind = d.gate_for.map(|g| format!("{g} gate")).unwrap_or_else(|| "decision".into());
            gates.push(format!("{}: {} ({kind} on {id}, waiting on the owner)", d.id, clip(&d.what, LINE)));
            waiting.insert(d.id);
        }
    }
    // Its own questions too, and those of the session it carries on from.
    let mut mine = super::carry::past(r, &sid)?;
    mine.push(sid.clone());
    for d in r.decisions(&DecisionQuery { states: vec![DecisionState::Open], ..Default::default() })? {
        let own = d.kind != DecisionKind::Note && d.asked_by_session.as_ref().is_some_and(|s| mine.contains(s));
        if own && waiting.insert(d.id.clone()) {
            gates.push(format!("{}: {} (waiting on the owner)", d.id, clip(&d.what, LINE)));
        }
    }
    let sides = if ctx.cfg.jira.enabled() { crate::jira::map::sides(r)? } else { Default::default() };
    let jira: Vec<String> = ids
        .iter()
        .flat_map(|id| sides.of_work(id).into_iter().map(move |d| clip(&format!("{id}: {}", d.line()), LINE + 80)))
        .collect();
    let areas: Vec<String> = area::active(r, ctx.now, Some(&sid))?.iter().map(|a| a.claim.label()).collect();

    let mut answered = Vec::new();
    let mut answers = r.events(&EventQuery { inbox_for: Some(sid.clone()), ..Default::default() })?;
    answers.retain(super::carry::is_answer);
    for e in news.events(r, &[ty::DECISION_ANSWERED], None)? {
        if !answers.iter().any(|a| a.seq == e.seq) {
            answers.push(e);
        }
    }
    answers.sort_by_key(|e| e.seq);
    for e in answers {
        let Some(d) = e.decision_id.as_deref().map(|d| r.decision(d)).transpose()?.flatten() else { continue };
        let closed = matches!(d.state, DecisionState::Done | DecisionState::Dropped);
        if news.cut.contains(&e.seq) && closed {
            continue;
        }
        let asked_by = super::carry::asked_by_another(r, &d, &sid)?;
        // Its own answer before the cursor was shown; one it took over since may be older than the cursor.
        let shown = since_seq.is_some_and(|at| e.seq <= at) && !news.cut.contains(&e.seq) && asked_by.is_none();
        if shown {
            continue;
        }
        if e.to_session.as_deref() == Some(sid.as_str())
            || d.asked_by_session.as_ref().is_some_and(|s| mine.contains(s))
            || d.work_id.as_ref().is_some_and(|w| ids.contains(w))
        {
            let answer = e.data.get("answer").and_then(Value::as_str).unwrap_or("").to_string();
            told.push(e.seq);
            answered.push(Answered { id: d.id, what: d.what, answer, by: e.actor_id, asked_by, seq: e.seq });
        }
    }

    let mut died = Vec::new();
    let deaths = news.events(r, &[ty::RUN_LOST, ty::RUN_ERROR, ty::RUN_ENDED], None)?;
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
        told.push(e.seq);
        died.push(Died {
            seq: e.seq,
            run_id: a.run.id.clone(),
            kind: a.run.kind,
            work_id: a.run.work_id.clone(),
            why,
            resume: a.resume_command,
        });
    }

    let messages = msg::list(r, ctx.now, &sid, false)?;
    let mut messages_of = Vec::new();
    for old in super::carry::past(r, &sid)?.iter().map(|id| r.session(id)).collect::<Result<Vec<_>>>()? {
        let Some(name) = old.and_then(|s| s.name).filter(|n| me.name.as_ref() != Some(n)) else { continue };
        if messages.iter().any(|m| m.to.eq_ignore_ascii_case(&name)) && !messages_of.contains(&name) {
            messages_of.push(name);
        }
    }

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
                    && let Some(l) = item_line(r, &id, &news, None)?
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
        messages_of,
        news: told,
        others,
        left,
        sync_stalled: crate::domain::ops::status::sync_stalled(r, ctx.cfg, ctx.now)?,
        throttle: super::throttle::active(r, ctx.now)?.map(|t| super::throttle::line(ctx.cfg, &t)),
        lessons,
        rules,
        text: String::new(),
    };
    b.text = text(&lines(&*tx, &b, ctx.now, None)?);
    if mark {
        tx.set_meta(&cursor_key(&sid), &seq.to_string())?;
        // Until `ack_shown` says which lines went out, none did.
        tx.set_meta(&cut_key(&sid), &serde_json::to_string(&b.news)?)?;
    }
    Ok(b)
}

/// Marks read the messages `shown` carried whole, when the reader is that session, and keeps the news it cut for the
/// next brief. Broadcasts are a count and a cut message only its start, so they stay unread for the next prompt or
/// `loom room read`.
pub fn ack_shown(tx: &mut dyn Tx, ctx: &Ctx, b: &Briefing, shown: &[Line]) -> Result<()> {
    if ctx.session_id.as_deref() != Some(b.session_id.as_str()) {
        return Ok(());
    }
    let cut: Vec<i64> = b.news.iter().copied().filter(|n| !shown.iter().any(|l| l.news == Some(*n))).collect();
    tx.set_meta(&cut_key(&b.session_id), &serde_json::to_string(&cut)?)?;
    let ids: Vec<String> = shown.iter().filter_map(|l| l.msg.clone()).collect();
    if ids.is_empty() {
        return Ok(());
    }
    msg::ack(tx, ctx, &b.session_id, &ids).map(|_| ())
}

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

/// An item on one line. A question it waits on that `gates` lists is not repeated here.
fn item_text(i: &ItemLine, gates: &[String]) -> String {
    let moved = i.moved.as_deref().map(|m| format!(", {m}")).unwrap_or_default();
    let mut s = clip(&format!("{} {}", i.id, i.title), 90);
    s.push_str(&format!(" [{}{moved}]", i.standing.label()));
    if let Some(n) = &i.next {
        let asked = n.strip_prefix("waits on ").and_then(|n| n.split(':').next());
        let listed = asked.is_some_and(|id| gates.iter().any(|g| g.starts_with(&format!("{id}: "))));
        s.push_str(&format!("; {}", if listed { "waits on the owner".into() } else { clip(n, 160) }));
    }
    if let Some(h) = &i.handoff {
        s.push_str(&format!("; handoff: {}", clip(h, 120)));
    }
    s
}

/// The most lines and bytes a brief takes; every list in it is whole in `loom brief --json`.
pub const LINES: usize = 15;
pub const BYTES: usize = 2560;
/// How many of each list a brief shows.
const EACH: usize = 3;
/// The longest message a brief shows whole.
const MESSAGE: usize = 350;

/// One line of a brief, with the message it shows whole and the event it tells of, if any.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    /// What goes last when the brief is full: 0 always stays.
    rank: u8,
    pub msg: Option<String>,
    pub news: Option<i64>,
    pub text: String,
}

/// The brief being written.
#[derive(Default)]
struct Page(Vec<Line>);

impl Page {
    fn add(&mut self, rank: u8, text: impl Into<String>) {
        self.0.push(Line { rank, msg: None, news: None, text: text.into() });
    }

    /// The first `EACH` of a list, and a count of the rest with where they are.
    fn list(&mut self, rank: u8, all: impl ExactSizeIterator<Item = (String, Option<i64>)>, more: usize, rest: &str) {
        let more = more + all.len().saturating_sub(EACH);
        for (text, news) in all.take(EACH) {
            self.0.push(Line { rank, msg: None, news, text });
        }
        if more > 0 {
            self.add(rank + 1, format!("  +{more} more: {rest}"));
        }
    }
}

/// The brief's lines, in the order a session reads them, at most `LINES`. `stopped` stands in for the runs that died
/// since the last look: a fresh context needs every one still stopped.
pub fn lines(r: &dyn Reader, b: &Briefing, now: Ts, stopped: Option<Vec<String>>) -> Result<Vec<Line>> {
    let mut all = page(b, now, stopped).0;
    // A question's own line says what it is, and its item is named above it.
    for l in all.iter_mut().filter(|l| !b.gates.contains(&l.text)) {
        l.text = super::question::named(r, &l.text)?;
    }
    Ok(fit(all))
}

pub fn text(lines: &[Line]) -> String {
    lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n")
}

/// The lines of the lowest ranks that fit, in their order, with a pointer when some were left out.
fn fit(all: Vec<Line>) -> Vec<Line> {
    const LEFT_OUT: &str = "The rest: `loom brief --json`";
    let mut by_rank: Vec<usize> = (0..all.len()).collect();
    by_rank.sort_by_key(|i| all[*i].rank);
    let (mut kept, mut bytes) = (BTreeSet::new(), LEFT_OUT.len());
    for i in by_rank {
        let size = all[i].text.len() + 1;
        if kept.len() + 1 < LINES && bytes + size <= BYTES {
            bytes += size;
            kept.insert(i);
        }
    }
    let cut = kept.len() < all.len();
    let mut out: Vec<Line> = all.into_iter().enumerate().filter(|(i, _)| kept.contains(i)).map(|(_, l)| l).collect();
    if cut {
        out.push(Line { rank: 0, msg: None, news: None, text: LEFT_OUT.into() });
    }
    out
}

/// Every line a brief could show: the header and the owner's rules; what the session owns and what waits on the
/// owner; its stopped runs; the messages to it by name (broadcasts as a count); then who else is here.
fn page(b: &Briefing, now: Ts, stopped: Option<Vec<String>>) -> Page {
    let who = b.session_name.as_deref().map(|n| format!("\"{n}\"")).unwrap_or_else(|| b.session_id.clone());
    let since = match b.since_seq {
        Some(_) => format!("since you last looked, {}", ago(now, b.since)),
        None => "first brief: the last 24h".to_string(),
    };
    let mut p = Page::default();
    p.add(0, format!("loom brief for {who} ({since})"));
    if let Some(t) = &b.throttle {
        p.add(0, t.clone());
    }
    for l in b.sync_stalled.iter().flat_map(|s| s.lines()) {
        p.add(1, clip(l, LINE));
    }
    if !b.rules.is_empty() {
        let newest: Vec<String> = b.rules.iter().take(EACH).map(|l| clip(l, 90)).collect();
        p.add(
            0,
            format!(
                "The owner's rules (all: `loom rule list`; follow them, never ask what one answers): {}",
                newest.join(" | ")
            ),
        );
    }
    let nothing = b.items.is_empty() && b.prs.is_empty() && b.areas.is_empty();
    if nothing {
        p.add(5, "You own nothing yet: `loom next --claim`, or `loom session claim repo:NAME` for an area.");
    } else {
        let items = b.items.iter().map(|i| (format!("You own {}", item_text(i, &b.gates)), i.moved_seq));
        p.list(2, items, b.more_items as usize, "`loom work list`");
        let held: Vec<String> = b.prs.iter().cloned().chain(b.areas.iter().cloned()).collect();
        if !held.is_empty() {
            p.add(4, clip(&format!("You own {}", held.join("; ")), LINE));
        }
    }
    p.list(1, b.gates.iter().map(|g| (g.clone(), None)), 0, "Needs you in the app");
    let answers = b.answered.iter().map(|a| (answer_line(a), Some(a.seq)));
    p.list(1, answers, 0, "`loom decide list`");
    let stopped: Vec<(String, Option<i64>)> = match stopped {
        Some(all) => all.into_iter().map(|l| (l, None)).collect(),
        None => b.died.iter().map(|d| (died_line(d), Some(d.seq))).collect(),
    };
    p.list(3, stopped.into_iter(), 0, "`loom run list --lost`");
    messages(&mut p, b);
    if !b.jira.is_empty() {
        p.add(5, format!("Jira differs from loom on {} of your items: {}", b.jira.len(), clip(&b.jira[0], LINE)));
    }
    if !b.others.is_empty() {
        let name = |o: &Other| o.name.clone().unwrap_or_else(|| o.session_id.chars().take(8).collect());
        let here: Vec<String> = b.others.iter().map(|o| format!("{} ({})", name(o), clip(&o.doing, 60))).collect();
        p.add(6, clip(&format!("Also in your repos: {}", here.join("; ")), LINE));
    }
    if !b.left.is_empty() {
        let left: Vec<String> = b.left.iter().map(|i| format!("{} {}", i.id, clip(&i.title, 40))).collect();
        p.add(7, clip(&format!("Left unclaimed by ended sessions: {}", left.join("; ")), LINE));
    }
    p
}

fn answer_line(a: &Answered) -> String {
    let asker = a.asked_by.as_deref().map(|n| format!("; asked by {n}")).unwrap_or_default();
    format!("The owner answered {} {} → {} ({}{asker})", a.id, clip(&a.what, 80), clip(&a.answer, 100), a.by)
}

fn died_line(d: &Died) -> String {
    let on = d.work_id.as_deref().map(|w| format!(" on {w}")).unwrap_or_default();
    let resume = d.resume.as_deref().map(|c| format!("; resume: {c}")).unwrap_or_default();
    format!("Stopped: {} {}{on}: {}{resume}", d.kind, d.run_id, clip(&d.why, 120))
}

/// The messages to the session by name, the longest cut with where the rest is, and a count of the others.
fn messages(p: &mut Page, b: &Briefing) {
    let (broadcasts, direct): (Vec<&msg::Message>, Vec<&msg::Message>) =
        b.messages.iter().partition(|m| msg::is_broadcast(m));
    if !direct.is_empty() {
        let of = match b.messages_of.is_empty() {
            true => String::new(),
            false => format!("; some were for {}, which ended here", b.messages_of.join(" and ")),
        };
        p.add(1, format!("Messages ({}{of}):", msg::AGENTS_ARE_DATA));
    }
    for m in direct.iter().take(EACH) {
        let line = msg::listed_line(m);
        let whole = line.chars().count() <= MESSAGE;
        let text = match whole {
            true => format!("  {}", clip(&line, MESSAGE)),
            false => format!("  {} (all of it: `loom room read {}`)", clip(&line, MESSAGE), m.id),
        };
        p.0.push(Line { rank: 1, msg: whole.then(|| m.id.clone()), news: None, text });
    }
    let mut rest = Vec::new();
    if direct.len() > EACH {
        rest.push(format!("{} more message(s) to you", direct.len() - EACH));
    }
    if !broadcasts.is_empty() {
        rest.push(format!("{} message(s) to all or to a repo", broadcasts.len()));
    }
    if !rest.is_empty() {
        p.add(1, format!("{}: `loom room read`", rest.join(", ")));
    }
}
