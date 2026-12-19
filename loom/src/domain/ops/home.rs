//! The home screen's three answers, in order: what needs the owner, who is working right now (sessions, their
//! subagents, teammates), and what starts next and why. Read-only; every row says how old its data is.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::claim::{self, CLAIM_TTL};
use super::{Ctx, live_states, next};
use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::model::*;
use crate::error::Result;
use crate::gh::pipeline::SyncHealth;
use crate::store::{DecisionQuery, EventQuery, IssueQuery, PrQuery, Reader, RunQuery, WorkQuery};

/// Ended runs stay on the home screen this long when nothing resumed them.
const GONE_FOR: std::time::Duration = std::time::Duration::from_secs(24 * 3600);
/// A run quiet for this long while its jobs or subagents run is waiting on them.
const IDLE_SECS: i64 = 60;
const UP_NEXT: usize = 12;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Home {
    pub at: Ts,
    pub seq: i64,
    pub needs_me: NeedsMe,
    pub live: Live,
    pub up_next: UpNext,
    pub sync: SyncHealth,
    /// `SyncHealth::stalled`: the sync's last success is so old that PR data may be stale.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync_stalled: Option<String>,
    /// Sessions loom can't reach and sessions not answering a request, each with the cause and the fix.
    #[serde(default)]
    pub reach: super::reach::Reach,
    /// "54 of 60 open items confirmed by a fact in 72h", from the last truth check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truth: Option<String>,
    /// What shipped since the owner's previous look at Home (`HOME_LOOKED`), newest first.
    #[serde(default)]
    pub shipped: Vec<Shipped>,
    /// Each open epic on now as its progress row (`ops::epic_rows`), at risk first: the view the Roadmap, the
    /// epic's page, `today` and the report share.
    #[serde(default)]
    pub epics: Vec<super::epic_rows::EpicRow>,
    /// Who carries what: open, urgent or blocked items and waiting reviews per person and session.
    #[serde(default)]
    pub load: super::load::Team,
    /// When the truth check last ran; the board says how long ago and turns amber once it is old.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truth_at: Option<Ts>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct NeedsMe {
    /// Open decisions and gates from every session, oldest first; gates still waiting on review are only counted.
    pub decisions: Vec<DecisionRow>,
    #[serde(default)]
    pub waiting_on_review: u32,
    /// Other people's open PRs that asked the owner to review.
    pub reviews: Vec<Pr>,
    /// Answers that disagree (`ops::decide::conflicts`): the owner settles which one stands.
    #[serde(default)]
    pub conflicts: Vec<super::decide::Conflict>,
    /// Messages to the owner nobody answered yet (`ops::msg::for_owner`): the owner's inbox.
    #[serde(default)]
    pub messages: Vec<super::msg::Message>,
    /// Loom's own notices to the owner, shown as one quiet system line, never counted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub system: Vec<super::msg::Message>,
    /// The one "Needs you" count every surface shows: decisions, reviews, conflicts and messages above.
    #[serde(default)]
    pub count: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DecisionRow {
    #[serde(flatten)]
    pub decision: Decision,
    pub work: Option<WorkRef>,
    pub session_name: Option<String>,
    /// A plan approval an agent answered relaying the owner. It never counts (D-1023: only the owner's own
    /// answer does), so it stays in Needs you with the owner's Approve and create until the owner acts.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub owner_confirms: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Live {
    /// Lost, interrupted, killed or stalled runs nothing resumed: first, each with how to resume it.
    pub attention: Vec<Agent>,
    pub sessions: Vec<SessionLane>,
    pub teammates: Vec<Teammate>,
    /// Release leases held now (`loom lock run release:<service>`): who is cutting a prod tag.
    pub leases: Vec<super::lock::Lease>,
}

/// Why a run stopped, as far as loom saw.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stop {
    /// usage_limit, api_error, killed, lost, interrupted, failed or completed.
    pub why: String,
    pub message: Option<String>,
    /// For a usage limit: when the limit resets, from the message or the latest usage sample.
    pub resets_at: Option<Ts>,
    pub at: Option<Ts>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Agent {
    #[serde(flatten)]
    pub run: Run,
    pub work: Option<WorkRef>,
    /// Its newest event (tool call, check, decision): the last real action.
    pub last: Option<Event>,
    pub stop: Option<Stop>,
    /// How many earlier runs this one continues (resumed by message or `run resume`).
    pub resumes: u32,
    /// Background shells it started and hasn't seen end.
    pub jobs_open: u32,
    pub children_live: u32,
    /// Quiet while its own background jobs or subagents run.
    pub waiting_on_background: bool,
    /// Live, but silent past `runs.lost_after`: quiet, as the sidebar and the room say, not at work.
    #[serde(default)]
    pub quiet: bool,
    pub resume_command: Option<String>,
    pub session_name: Option<String>,
    /// `Kaze`, or `Kaze/builder-1` for a subagent (`names::run_name`).
    #[serde(default)]
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionNow {
    pub work: WorkRef,
    /// The item's standing as one phrase ("in pr", "building, paused").
    pub stage: String,
    /// Its handoff's lead, else its latest run's summary: prose, never a command.
    pub summary: Option<String>,
}

const NOW_SUMMARY: usize = 160;

/// The item a session is on: its newest live subagent's, else its newest run's, else its newest work claim's.
fn session_now(r: &dyn Reader, agents: &[Agent], claims: &[Claim], all: &[Run]) -> Result<Option<SessionNow>> {
    let live = agents.iter().rev().find(|a| a.run.kind != RunKind::Session && a.run.exec_state.is_live());
    let id = live
        .and_then(|a| a.run.work_id.clone())
        .or_else(|| all.iter().filter(|x| x.work_id.is_some()).max_by_key(|x| x.started_at)?.work_id.clone())
        .or_else(|| {
            claims.iter().filter(|c| c.kind == ClaimKind::Work).max_by_key(|c| c.claimed_at).map(|c| c.target.clone())
        });
    let Some(w) = id.map(|id| r.work(&id)).transpose()?.flatten() else { return Ok(None) };
    let summary = match super::handoff::get(r, &w.id)? {
        Some(h) => Some(super::handoff::excerpt(&h, NOW_SUMMARY)),
        None => all
            .iter()
            .filter(|x| x.work_id.as_deref() == Some(w.id.as_str()))
            .filter_map(|x| Some((x.ended_at?, x.summary.clone()?)))
            .max_by_key(|(t, _)| *t)
            .map(|(_, text)| super::handoff::excerpt_of(&text, NOW_SUMMARY)),
    };
    let stage = super::standing::plain(r, &w)?;
    Ok(Some(SessionNow { stage: stage.label(), work: WorkRef::from(&w), summary }))
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionLane {
    pub session: Session,
    /// live, idle (quiet past `runs.lost_after`), or gone (no word within the claim window).
    pub status: String,
    /// The session's own run first, then its subagents, each after its parent.
    pub runs: Vec<Agent>,
    pub claims: Vec<Claim>,
    /// Its area claims (`session claim repo:NAME [glob]`).
    pub areas: Vec<super::area::AreaOwner>,
    pub repos: Vec<String>,
    pub branches: Vec<String>,
    /// What it is on: its current item, that item's stage and the latest plain summary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub now: Option<SessionNow>,
    /// Unread messages waiting for it.
    pub unread: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Teammate {
    pub id: String,
    pub name: Option<String>,
    pub gh_login: Option<String>,
    pub prs: Vec<Pr>,
    pub issues: Vec<GhIssue>,
    /// Their open Jira issues that no loom board of ours owns (read back by `loom sync jira`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub jira: Vec<crate::jira::External>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Shipped {
    pub work: WorkRef,
    pub at: Ts,
    /// Shipped without a QA proof (D-642: its release passed its prod checks).
    pub unverified: bool,
}

/// The owner's looks at Home (`{prev, last}`), kept when the board records a Home view: "since you last looked" is
/// since `prev`, the look before this one.
pub const HOME_LOOKED: &str = "home.looked";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Looked {
    pub prev: Option<Ts>,
    pub last: Option<Ts>,
}

/// A Home view: a look more than 30 minutes after the last starts a new "since".
pub fn looked(tx: &mut dyn crate::store::Tx, now: Ts) -> Result<()> {
    let mut l: Looked = tx.meta(HOME_LOOKED)?.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default();
    if l.last.is_none_or(|t| now.secs_since(t) > 30 * 60) {
        l.prev = l.last;
    }
    l.last = Some(now);
    tx.set_meta(HOME_LOOKED, &serde_json::to_string(&l)?)
}

fn shipped(r: &dyn Reader, ctx: &Ctx) -> Result<Vec<Shipped>> {
    let l: Looked = r.meta(HOME_LOOKED)?.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default();
    let since = l.prev.unwrap_or_else(|| ctx.now.minus(std::time::Duration::from_secs(7 * 86_400)));
    let q = crate::store::WorkQuery { states: vec![WorkState::Done, WorkState::InReview], ..Default::default() };
    let mut out: Vec<Shipped> = r
        .works(&q)?
        .into_iter()
        .filter(|w| w.stage.is_shipped() && w.stage_since.is_some_and(|t| t > since))
        .map(|w| Shipped {
            unverified: w.state != WorkState::Done,
            at: w.stage_since.unwrap_or(ctx.now),
            work: WorkRef::from(&w),
        })
        .collect();
    out.sort_by_key(|s| std::cmp::Reverse(s.at));
    out.truncate(12);
    Ok(out)
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UpNext {
    pub items: Vec<UpNextRow>,
    pub free_slots: u32,
    pub held_by: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UpNextRow {
    pub work_id: String,
    pub title: String,
    pub state: WorkState,
    pub priority: Priority,
    /// queued, resume, ready (can start now), waiting (on a limit), blocked, or review (a gate waits on review).
    pub status: String,
    pub why: String,
}

pub fn home(r: &dyn Reader, ctx: &Ctx) -> Result<Home> {
    Ok(assemble(
        ctx,
        home_part(r, ctx, HomePart::Head)?,
        home_part(r, ctx, HomePart::Live)?,
        home_part(r, ctx, HomePart::Rest)?,
    ))
}

/// Home's sections fall into three reads of about the same cost, which `loom serve` runs side by side on
/// read connections of their own (`assemble` puts them together); the CLI reads them one after the other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HomePart {
    /// What needs the owner, who carries what, sync health.
    Head,
    /// The live sessions.
    Live,
    /// Up next, reach, shipped and the epics on now.
    Rest,
}

/// One of Home's three reads (`HomePart`); `assemble` takes one of each.
#[derive(Clone, Debug, Default)]
pub struct Section {
    seq: i64,
    needs_me: Option<NeedsMe>,
    live: Option<Live>,
    up_next: Option<UpNext>,
    sync: Option<SyncHealth>,
    sync_stalled: Option<String>,
    reach: Option<super::reach::Reach>,
    truth: Option<(Option<String>, Option<Ts>)>,
    shipped: Vec<Shipped>,
    epics: Vec<super::epic_rows::EpicRow>,
    load: Option<super::load::Team>,
}

pub fn home_part(r: &dyn Reader, ctx: &Ctx, part: HomePart) -> Result<Section> {
    let mut s = Section { seq: r.last_seq()?, ..Default::default() };
    match part {
        HomePart::Head => {
            let needs = needs_me(r, ctx)?;
            s.sync = Some(SyncHealth::read(r)?);
            s.sync_stalled = crate::domain::ops::status::sync_stalled(r, ctx.cfg, ctx.now)?;
            // The load line reuses Needs you instead of reading it again.
            s.load = Some(super::load::team_with(r, ctx, Some(&needs))?);
            s.needs_me = Some(needs);
            let truth = super::truth::Truth::read(r)?;
            s.truth = Some((truth.line(), truth.at));
        }
        HomePart::Live => s.live = Some(live(r, ctx)?),
        HomePart::Rest => {
            s.up_next = Some(up_next(r, ctx)?);
            s.reach = Some(super::reach::reach(r, ctx)?);
            s.shipped = shipped(r, ctx)?;
            s.epics = super::epic_rows::rows(r, ctx)?.into_iter().filter(|e| e.horizon == Horizon::Now).collect();
        }
    }
    Ok(s)
}

/// Home from its three sections; its seq is the oldest of theirs, so a live client replays anything newer.
pub fn assemble(ctx: &Ctx, head: Section, live: Section, rest: Section) -> Home {
    let (truth, truth_at) = head.truth.unwrap_or_default();
    Home {
        at: ctx.now,
        seq: head.seq.min(live.seq).min(rest.seq),
        needs_me: head.needs_me.unwrap_or_default(),
        live: live.live.unwrap_or_default(),
        up_next: rest.up_next.unwrap_or_default(),
        sync_stalled: head.sync_stalled,
        reach: rest.reach.unwrap_or_default(),
        truth,
        truth_at,
        shipped: rest.shipped,
        epics: rest.epics,
        load: head.load.unwrap_or_default(),
        sync: head.sync.unwrap_or_default(),
    }
}

fn work_ref(r: &dyn Reader, id: Option<&str>) -> Result<Option<WorkRef>> {
    Ok(match id {
        Some(id) => r.work(id)?.map(|w| WorkRef::from(&w)),
        None => None,
    })
}

pub fn needs_me(r: &dyn Reader, ctx: &Ctx) -> Result<NeedsMe> {
    let mut names = BTreeMap::new();
    let mut decisions = Vec::new();
    let mut waiting_on_review = 0;
    let mut asks = r.decisions(&DecisionQuery { states: vec![DecisionState::Open], ..Default::default() })?;
    asks.extend(passed_without_owner(r, ctx)?);
    for d in asks {
        if d.waits_on_review() {
            waiting_on_review += 1;
            continue;
        }
        // A shipped or cancelled item's gates are moot, but a merge gate whose PR is open still holds that merge
        // (re-review NEW-B1): it stays here for the owner.
        if d.gate_for.is_some()
            && super::gate::item_shipped(r, d.work_id.as_deref())?
            && !(d.gate_for == Some(GateFor::Merge) && super::gate::pr_open_for(r, &d)?)
        {
            continue;
        }
        let session_name = match &d.asked_by_session {
            Some(s) => {
                names.entry(s.clone()).or_insert_with(|| r.session(s).ok().flatten().and_then(|s| s.name)).clone()
            }
            None => None,
        };
        decisions.push(DecisionRow {
            work: work_ref(r, d.work_id.as_deref())?,
            decision: d,
            session_name,
            owner_confirms: false,
        });
    }
    // A relayed answer took the plan approval out of the open ones, but it waits on the owner all the same.
    for d in super::proposal::relayed(r, ctx)? {
        let session_name = match &d.asked_by_session {
            Some(s) => {
                names.entry(s.clone()).or_insert_with(|| r.session(s).ok().flatten().and_then(|s| s.name)).clone()
            }
            None => None,
        };
        decisions.push(DecisionRow { work: work_ref(r, d.work_id.as_deref())?, decision: d, session_name, owner_confirms: true });
    }
    decisions.sort_by(|a, b| {
        (a.decision.opened_at, a.decision.id.len(), &a.decision.id).cmp(&(
            b.decision.opened_at,
            b.decision.id.len(),
            &b.decision.id,
        ))
    });
    let reviews = super::capacity::owner_review_prs(r, ctx)?;
    let conflicts = super::decide::conflicts(r, ctx.now)?;
    let messages = super::msg::for_owner(r, ctx.now)?;
    let count = (decisions.len() + reviews.len() + conflicts.len() + messages.len()) as u32;
    let system = super::msg::system_for_owner(r, ctx.now)?;
    Ok(NeedsMe { decisions, waiting_on_review, reviews, conflicts, messages, system, count })
}

/// Merge gates an agent, the council or a rule approved, or anyone dropped, while their PR is still open (an
/// agent-asked gate naming no PR: while its item has an open PR), with merge gates the owner's alone: they hold the
/// merge until the owner's own answer, so they wait on Needs you with the open ones. So does a gate answered with
/// anything but a yes (the owner's own Hold too) while its PR is open: its Approve is on the card, no terminal needed.
pub fn passed_without_owner(r: &dyn Reader, ctx: &Ctx) -> Result<Vec<Decision>> {
    let owner_only = super::settings::gates_owner_only(r, ctx.cfg)?;
    let q = DecisionQuery {
        states: vec![DecisionState::Answered, DecisionState::Done, DecisionState::Dropped],
        gate_for: Some(GateFor::Merge),
        ..Default::default()
    };
    // One read of the open PRs narrows the gates to those whose PR (or, naming none, whose item's
    // PR) is open; each left is then judged in full.
    let open = r.prs(&PrQuery { states: vec![PrState::Open, PrState::Draft], ..Default::default() })?;
    let urls: BTreeSet<&str> = open.iter().map(|p| p.url.as_str()).collect();
    let items: BTreeSet<&str> =
        open.iter().flat_map(|p| p.work_id.iter().chain(&p.also_work)).map(String::as_str).collect();
    let mut out = Vec::new();
    for d in r.decisions(&q)? {
        let maybe_open = match super::gate::pr_of(&d.unblocks) {
            Some(url) => urls.contains(url),
            None => d.work_id.as_deref().is_some_and(|w| items.contains(w)),
        };
        if !maybe_open {
            continue;
        }
        let holds = match d.state {
            DecisionState::Dropped => super::gate::dropped_but_holding(r, ctx, &d)?,
            _ => {
                let approved = d.answer.as_deref().is_some_and(|a| super::decide::gate_approves(d.kind, &d.options, a));
                let owed = !approved || (owner_only && !super::gate::answered_by_owner(&d));
                owed && super::gate::pr_open_for(r, &d)?
            }
        };
        if holds {
            out.push(d);
        }
    }
    Ok(out)
}

/// What `agent` reads about many runs at once: their background jobs of the last `CLAIM_TTL`, their newest
/// error and their live subagents, one read each for a whole page instead of three per run.
#[derive(Default)]
pub struct RunFacts {
    jobs: BTreeMap<String, Vec<Event>>,
    errors: BTreeMap<String, Event>,
    children: BTreeMap<String, u32>,
}

impl RunFacts {
    pub fn read(r: &dyn Reader, ctx: &Ctx) -> Result<RunFacts> {
        let mut f = RunFacts::default();
        // A job open now started within `CLAIM_TTL`, and its end came after its start.
        let jobs = EventQuery {
            kinds: vec![ty::JOB_STARTED.into(), ty::JOB_ENDED.into()],
            since: Some(ctx.now.minus(CLAIM_TTL)),
            ..Default::default()
        };
        for e in r.events(&jobs)? {
            if let Some(run) = e.run_id.clone() {
                f.jobs.entry(run).or_default().push(e);
            }
        }
        for e in r.events(&EventQuery { kinds: vec![ty::RUN_ERROR.into()], ..Default::default() })? {
            if let Some(run) = e.run_id.clone() {
                f.errors.insert(run, e);
            }
        }
        for run in r.runs(&RunQuery { states: live_states(), ..Default::default() })? {
            if let Some(parent) = run.parent_run_id {
                *f.children.entry(parent).or_default() += 1;
            }
        }
        Ok(f)
    }
}

pub fn agent(r: &dyn Reader, ctx: &Ctx, run: Run) -> Result<Agent> {
    agent_with(r, ctx, run, &RunFacts::read(r, ctx)?)
}

/// `agent` with the facts about every run read once (`RunFacts`).
pub fn agent_with(r: &dyn Reader, ctx: &Ctx, run: Run, facts: &RunFacts) -> Result<Agent> {
    // The last real action: the sweep's own marks say nothing about what the run did.
    let last = r
        .events(&EventQuery { run_id: Some(run.id.clone()), newest_first: true, limit: Some(8), ..Default::default() })?
        .into_iter()
        .find(|e| ![ty::RUN_LOST, ty::RUN_REVIVED, ty::RUN_USAGE].contains(&e.kind.as_str()));
    let mut open: Vec<String> = Vec::new();
    let mut ended: Vec<String> = Vec::new();
    for e in facts.jobs.get(&run.id).into_iter().flatten() {
        let Some(s) = e.subject.clone() else { continue };
        if e.kind == ty::JOB_ENDED {
            ended.push(s);
        } else if ctx.now.secs_since(e.ts) < CLAIM_TTL.as_secs() as i64 {
            open.push(s);
        }
    }
    open.retain(|j| !ended.contains(j));
    let children_live = facts.children.get(&run.id).copied().unwrap_or(0);
    let quiet = last.as_ref().is_none_or(|e| ctx.now.secs_since(e.ts) >= IDLE_SECS);
    let stop = stop(r, ctx, &run, facts.errors.get(&run.id).as_slice())?;
    let mut resumes = 0;
    let mut cursor = run.resumes_run_id.clone();
    while let Some(id) = cursor.take() {
        resumes += 1;
        if resumes > 50 {
            break;
        }
        cursor = r.run(&id)?.and_then(|p| p.resumes_run_id);
    }
    let session = run.session_id.as_deref().map(|s| r.session(s)).transpose()?.flatten();
    let resume_command = match (run.kind, &stop) {
        (_, None) => None,
        (RunKind::Session, Some(_)) => run.session_id.as_ref().map(|s| {
            match session.as_ref().and_then(|x| x.cwd.as_deref()).or(run.cwd.as_deref()) {
                Some(cwd) => format!("cd {} && claude --resume {s}", shell_quote(cwd)),
                None => format!("claude --resume {s}"),
            }
        }),
        _ => Some(format!("loom run resume {}", run.id)),
    };
    Ok(Agent {
        name: super::names::run_name(r, &run)?,
        work: work_ref(r, run.work_id.as_deref())?,
        last,
        stop,
        resumes,
        jobs_open: open.len() as u32,
        children_live,
        waiting_on_background: run.exec_state.is_live() && quiet && (!open.is_empty() || children_live > 0),
        quiet: run.exec_state.is_live()
            && ctx.now.secs_since(run.last_seen_at) >= ctx.cfg.lost_after()?.as_secs() as i64,
        resume_command,
        session_name: session.and_then(|s| s.name),
        run,
    })
}

pub(crate) fn shell_quote(s: &str) -> String {
    if s.chars().all(|c| c.is_ascii_alphanumeric() || "/._-~".contains(c)) {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

fn stop(r: &dyn Reader, ctx: &Ctx, run: &Run, errors: &[&Event]) -> Result<Option<Stop>> {
    let err = errors.first().copied();
    let kind = err.and_then(|e| e.data.get("kind")).and_then(|k| k.as_str()).map(str::to_string);
    let message = err.and_then(|e| e.data.get("message")).and_then(|k| k.as_str()).map(str::to_string);
    // A run that hit a limit and then went silent is lost to the sweep, but the limit is why it stopped.
    let errored_last = match err {
        Some(e) => {
            let q = EventQuery {
                run_id: Some(run.id.clone()),
                kinds: [ty::TOOL_BASH, ty::FILE_CHANGED, ty::RUN_REVIVED].iter().map(|k| k.to_string()).collect(),
                newest_first: true,
                limit: Some(1),
                ..Default::default()
            };
            r.events(&q)?.first().is_none_or(|a| a.seq < e.seq)
        }
        None => false,
    };
    let why = match run.exec_state {
        ExecState::Stalled => kind.clone().unwrap_or_else(|| "api_error".into()),
        ExecState::Lost | ExecState::Interrupted | ExecState::Killed if errored_last && kind.is_some() => {
            kind.clone().unwrap_or_default()
        }
        ExecState::Lost => "lost".into(),
        ExecState::Killed => "killed".into(),
        ExecState::Interrupted => "interrupted".into(),
        ExecState::Failed => kind.clone().unwrap_or_else(|| "failed".into()),
        _ => return Ok(None),
    };
    let resets_at = if why == "usage_limit" {
        let mut samples: Vec<UsageSample> =
            ["five_hour", "seven_day"].iter().filter_map(|w| r.latest_usage(w).ok().flatten()).collect();
        samples.retain(|s| s.resets_at.is_some_and(|t| t > ctx.now));
        samples.sort_by(|a, b| b.pct.total_cmp(&a.pct));
        samples.first().and_then(|s| s.resets_at)
    } else {
        None
    };
    let at = if run.exec_state == ExecState::Stalled || errored_last {
        err.map(|e| e.ts)
    } else if run.exec_state == ExecState::Lost {
        Some(run.last_seen_at)
    } else {
        run.ended_at.or(Some(run.last_seen_at))
    };
    Ok(Some(Stop { why, message: message.or_else(|| run.end_reason.clone()), resets_at, at }))
}

/// A stopped run nobody needs to resume: its item is finished (verified, in prod, released or cancelled), or a
/// later run on the item has taken it over.
/// `GET /api/agents`: live and queued runs, then lost or interrupted ones of the last day nobody resumed and that
/// still matter (`moot`), each with why it stopped, its resumes and its background work.
pub fn agents(r: &dyn Reader, ctx: &Ctx) -> Result<Vec<Agent>> {
    let mut active = live_states();
    active.push(ExecState::Queued);
    let mut runs = r.runs(&RunQuery { states: active, ..Default::default() })?;
    let gone = r.runs(&RunQuery {
        states: vec![ExecState::Lost, ExecState::Interrupted],
        started_after: Some(ctx.now.minus(GONE_FOR)),
        ..Default::default()
    })?;
    for g in gone.into_iter().filter(|g| g.resumed_by.is_none()) {
        if !moot(r, &g)? {
            runs.push(g);
        }
    }
    let facts = RunFacts::read(r, ctx)?;
    runs.into_iter().map(|run| agent_with(r, ctx, run, &facts)).collect()
}

pub fn moot(r: &dyn Reader, run: &Run) -> Result<bool> {
    let Some(id) = &run.work_id else { return Ok(false) };
    let Some(w) = r.work(id)? else { return Ok(false) };
    if w.stage.is_terminal() || w.released_in.is_some() || w.state == WorkState::Done {
        return Ok(true);
    }
    let later = r.runs(&RunQuery { work_id: Some(id.clone()), ..Default::default() })?;
    Ok(later.iter().any(|o| o.id != run.id && o.kind != RunKind::Session && o.started_at > run.started_at))
}

/// One session's lane on home, or none for a session quiet for `CLAIM_TTL` (`live`; `/api/sessions/<id>` reads only
/// its own).
fn lane_of(r: &dyn Reader, ctx: &Ctx, s: Session, facts: &RunFacts, lost_after: i64) -> Result<Option<SessionLane>> {
    let quiet = ctx.now.secs_since(s.last_seen_at);
    if quiet >= CLAIM_TTL.as_secs() as i64 {
        return Ok(None);
    }
    let status = if quiet >= lost_after { "idle" } else { "live" };
    let runs = r.runs(&RunQuery { session_id: Some(s.id.clone()), ..Default::default() })?;
    let all = runs.clone();
    let shown: Vec<Run> = runs
        .into_iter()
        .filter(|run| {
            run.exec_state.is_live()
                || run.exec_state == ExecState::Queued
                || (run.resumed_by.is_none()
                    && run.ended_at.is_some_and(|t| ctx.now.secs_since(t) < GONE_FOR.as_secs() as i64)
                    && run.kind != RunKind::Session)
        })
        .collect();
    let mut agents = Vec::new();
    for run in order_tree(shown) {
        agents.push(agent_with(r, ctx, run, facts)?);
    }
    let claims = r.claims(Some(&s.id))?;
    let repos = super::area::session_repos(r, ctx.cfg, &s)?;
    let areas = super::area::active(r, ctx.now, Some(&s.id))?;
    let unread = super::msg::unread_of(r, &super::msg::Member::main(&s.id), &r.inbox_counts(&s.id)?) as u32;
    let mut branches: Vec<String> =
        claims.iter().filter(|c| c.kind == ClaimKind::Branch).map(|c| c.target.clone()).collect();
    branches.extend(agents.iter().filter_map(|a| a.run.branch.clone()));
    branches.sort();
    branches.dedup();
    let now = session_now(r, &agents, &claims, &all)?;
    Ok(Some(SessionLane {
        now,
        session: s,
        status: status.into(),
        runs: agents,
        claims,
        areas,
        repos,
        branches,
        unread,
    }))
}

/// The lane `/api/sessions/<id>` shows: home's lane for that one session.
pub fn lane(r: &dyn Reader, ctx: &Ctx, session: &Session) -> Result<Option<SessionLane>> {
    if session.ended_at.is_some() {
        return Ok(None);
    }
    let lost_after = ctx.cfg.lost_after()?.as_secs() as i64;
    lane_of(r, ctx, session.clone(), &RunFacts::read(r, ctx)?, lost_after)
}

fn live(r: &dyn Reader, ctx: &Ctx) -> Result<Live> {
    let lost_after = ctx.cfg.lost_after()?.as_secs() as i64;
    let mut sessions = Vec::new();
    let mut attention = Vec::new();
    let facts = RunFacts::read(r, ctx)?;
    for s in r.live_sessions()? {
        sessions.extend(lane_of(r, ctx, s, &facts, lost_after)?);
    }
    let gone = r.runs(&RunQuery {
        states: vec![ExecState::Lost, ExecState::Interrupted, ExecState::Killed, ExecState::Stalled],
        started_after: Some(ctx.now.minus(GONE_FOR * 7)),
        ..Default::default()
    })?;
    for run in gone.into_iter().filter(|g| g.resumed_by.is_none()) {
        let recent = run.exec_state == ExecState::Stalled
            || run.ended_at.is_some_and(|t| ctx.now.secs_since(t) < GONE_FOR.as_secs() as i64);
        if recent && !moot(r, &run)? {
            attention.push(agent_with(r, ctx, run, &facts)?);
        }
    }
    attention.sort_by_key(|a| std::cmp::Reverse(a.stop.as_ref().and_then(|s| s.at)));
    Ok(Live { attention, sessions, teammates: teammates(r, ctx)?, leases: super::lock::release_leases(r, ctx.now)? })
}

/// Each run after its parent, depth first, oldest first among siblings.
fn order_tree(runs: Vec<Run>) -> Vec<Run> {
    let ids: Vec<String> = runs.iter().map(|r| r.id.clone()).collect();
    let mut out = Vec::new();
    fn visit(parent: Option<&str>, runs: &[Run], ids: &[String], out: &mut Vec<Run>) {
        for run in runs.iter().filter(|r| match parent {
            None => r.parent_run_id.as_deref().is_none_or(|p| !ids.iter().any(|i| i == p)),
            Some(p) => r.parent_run_id.as_deref() == Some(p),
        }) {
            out.push(run.clone());
            visit(Some(&run.id), runs, ids, out);
        }
    }
    visit(None, &runs, &ids, &mut out);
    out
}

fn teammates(r: &dyn Reader, ctx: &Ctx) -> Result<Vec<Teammate>> {
    let open = r.prs(&PrQuery { states: vec![PrState::Open, PrState::Draft], ..Default::default() })?;
    let issues = r.issues(&IssueQuery { state: Some(IssueState::Open), ..Default::default() })?;
    let jira = crate::jira::external(r)?;
    let mut out = Vec::new();
    for m in &ctx.cfg.team.members {
        let logins = m.logins();
        let same = |s: &str| logins.iter().any(|l| s.eq_ignore_ascii_case(l));
        out.push(Teammate {
            id: m.id.clone(),
            name: m.name.clone(),
            gh_login: m.gh_login.clone(),
            prs: open
                .iter()
                .filter(|p| super::people::pr_author(ctx.cfg, p).as_deref() == Some(m.id.as_str()))
                .cloned()
                .map(Pr::listed)
                .collect(),
            issues: issues
                .iter()
                .filter(|i| i.author.as_deref().is_some_and(same) || i.assignees.iter().any(|a| same(a)))
                .cloned()
                .collect(),
            jira: jira.iter().filter(|j| j.open() && j.person.as_deref() == Some(m.id.as_str())).cloned().collect(),
        });
    }
    Ok(out)
}

fn up_next(r: &dyn Reader, ctx: &Ctx) -> Result<UpNext> {
    let n = next::next(r, ctx, UP_NEXT)?;
    let mut items = Vec::new();
    let mut ready_seen = 0u32;
    for it in &n.items {
        let (status, why) = match it.reason.as_str() {
            "red CI" => ("fix", "CI is red on its PR; fix it before anything new".to_string()),
            "queued" => ("queued", "queued for a builder slot; starts after red CI and urgent work".to_string()),
            "resume" if ready_seen < n.free_slots => ("resume", "a run stopped part way; resume it".to_string()),
            "ready" if ready_seen < n.free_slots => ("ready", "can start now".to_string()),
            _ => ("waiting", n.held_by.clone().unwrap_or_else(|| "waits for a free builder slot".into())),
        };
        if it.reason != "queued" {
            ready_seen += 1;
        }
        items.push(UpNextRow {
            work_id: it.work_id.clone(),
            title: it.title.clone(),
            state: it.state,
            priority: it.priority,
            status: status.into(),
            why,
        });
    }
    let open = r.works(&WorkQuery {
        states: vec![WorkState::Todo, WorkState::InProgress],
        horizons: vec![Horizon::Now],
        ..Default::default()
    })?;
    let busy: Vec<String> = r
        .runs(&RunQuery { states: live_states(), ..Default::default() })?
        .into_iter()
        .filter_map(|r| r.work_id)
        .collect();
    let parents = next::open_parents(r)?;
    // `next` lists nothing while a limit holds every start; the queue still exists, so show it as waiting.
    let mut held: Vec<&Work> = open
        .iter()
        .filter(|w| {
            w.state == WorkState::Todo
                && !w.blocked
                && !busy.contains(&w.id)
                && !parents.contains(&w.id)
                && !items.iter().any(|i| i.work_id == w.id)
        })
        .collect();
    let rank = |w: &Work| w.plan_rank.unwrap_or(f64::INFINITY);
    held.sort_by(|a, b| {
        a.priority
            .cmp(&b.priority)
            .then(rank(a).total_cmp(&rank(b)))
            .then((a.created_at, &a.id).cmp(&(b.created_at, &b.id)))
    });
    for w in held.into_iter().take(UP_NEXT.saturating_sub(items.len())) {
        let why = n.held_by.clone().unwrap_or_else(|| "waits for a free builder slot".into());
        items.push(UpNextRow {
            work_id: w.id.clone(),
            title: w.title.clone(),
            state: w.state,
            priority: w.priority,
            status: "waiting".into(),
            why,
        });
    }
    let waiting: Vec<Decision> = r
        .decisions(&DecisionQuery { states: vec![DecisionState::Open], gates_only: true, ..Default::default() })?
        .into_iter()
        .filter(Decision::waits_on_review)
        .collect();
    let waits = |id: &str| waiting.iter().any(|d| d.id == id);
    for w in open.into_iter().filter(|w| w.blocked) {
        let why: Vec<String> = w
            .blocked_reasons
            .iter()
            .map(|b| match b {
                BlockReason::Dep { .. } | BlockReason::Note { .. } | BlockReason::After { .. } => b.text(),
                BlockReason::Gate { decision_id, gate_for } if waits(decision_id) => {
                    format!("{} gate {decision_id} is waiting on review", gate_for.as_str())
                }
                BlockReason::Gate { decision_id, gate_for } => {
                    format!("{} gate {decision_id} is open", gate_for.as_str())
                }
            })
            .collect();
        items.push(UpNextRow {
            work_id: w.id,
            title: w.title,
            state: w.state,
            priority: w.priority,
            status: "blocked".into(),
            why: why.join("; "),
        });
    }
    let mut in_review: Vec<&str> = waiting.iter().filter_map(|d| d.work_id.as_deref()).collect();
    in_review.sort_unstable();
    in_review.dedup();
    for id in in_review {
        let Some(w) = r.work(id)?.filter(|w| w.state == WorkState::InReview && w.horizon == Horizon::Now) else {
            continue;
        };
        let ids: Vec<&str> =
            waiting.iter().filter(|d| d.work_id.as_deref() == Some(id)).map(|d| d.id.as_str()).collect();
        items.push(UpNextRow {
            work_id: w.id,
            title: w.title,
            state: w.state,
            priority: w.priority,
            status: "review".into(),
            why: format!("waiting on review: {}", ids.join(", ")),
        });
    }
    Ok(UpNext { items, free_slots: n.free_slots, held_by: n.held_by })
}

/// The live session that owns a work item, for its card.
pub fn work_owner(r: &dyn Reader, ctx: &Ctx, work_id: &str) -> Result<Option<claim::Owner>> {
    claim::owner(r, ctx.now, ClaimKind::Work, work_id)
}
