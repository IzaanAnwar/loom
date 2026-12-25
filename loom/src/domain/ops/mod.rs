//! The operations the CLI, hooks, server, sync and import call. Each takes the open transaction and a
//! `Ctx`; every write goes through `emit`, which appends the event and applies its projection in that
//! same transaction.

pub mod area;
pub mod artefact;
pub mod ask_card;
pub mod bind;
pub mod brief;
pub mod briefing;
pub mod call;
pub mod capacity;
pub mod card_truth;
pub mod cards;
pub mod channel;
pub mod claim;
pub mod claim_check;
pub mod cockpit;
pub mod comment;
pub mod coord;
pub mod correction;
pub mod council;
pub mod decide;
pub mod desk;
pub mod digest;
pub mod directory;
pub mod doc;
pub mod doing;
pub mod epic_rows;
pub mod evidence;
pub mod feed;
pub mod file_claim;
pub mod finding;
pub mod flake;
pub mod forecast;
pub mod gate;
pub mod grant;
pub mod grant_scope;
pub mod guest;
pub mod handoff;
pub mod heavy;
pub mod hold;
pub mod home;
pub mod improve;
pub mod in_flight;
pub mod inbox;
pub mod issue;
pub mod item_facts;
pub mod item_reach;
pub mod lanes;
pub mod law;
pub mod learning;
pub mod lineage;
pub mod load;
pub mod local_proof;
pub mod lock;
pub mod machine_health;
pub mod merge;
pub mod mistake;
pub mod moved_since;
pub mod moved_today;
pub mod msg;
pub mod names;
pub mod near;
pub mod needs_you;
pub mod next;
pub mod next_step;
pub mod overlap;
pub mod owner_room;
pub mod people;
pub mod pin;
pub mod owner_proof;
pub mod plan;
pub mod plan_facts;
pub mod principles;
pub mod process;
pub mod progress;
pub mod prompt_answer;
pub mod proof;
pub mod proposal;
pub mod proven;
pub mod question;
pub mod queue;
pub mod reach;
pub mod reask;
pub mod rebuild;
pub mod rekey;
pub mod describe;
pub mod resident;
pub mod resume;
pub mod repo_rules;
pub mod report;
pub mod request;
pub mod reserve;
pub mod review;
pub mod review_report;
pub mod reviewer;
pub mod roadmap;
pub mod room;
pub mod room_now;
pub mod rule;
pub mod run;
pub mod session;
pub mod settings;
pub mod standing;
pub mod status;
pub mod supervise;
pub mod team;
pub mod throttle;
pub mod team_chat;
pub mod team_deps;
pub mod team_handoff;
pub mod team_reach;
pub mod team_receipts;
pub mod thread;
pub mod timeline;
pub mod today;
pub mod today_board;
pub mod topic;
pub mod train;
pub mod truth;
pub mod usage;
pub mod views;
pub mod wait;
pub mod why;
pub mod work;
pub mod yard;

use std::collections::BTreeSet;
use std::time::{Duration, UNIX_EPOCH};

use serde_json::json;
use ulid::Ulid;

use crate::clock::Ts;
use crate::config::Config;
use crate::domain::event::{NewEvent, ty};
use crate::domain::mask::mask_command;
use crate::domain::model::*;
use crate::domain::project;
use crate::error::{Error, Result};
use crate::store::{Reader, RunQuery, Tx};

/// Who is acting, when, and through which surface.
#[derive(Clone)]
pub struct Ctx<'a> {
    pub cfg: &'a Config,
    pub now: Ts,
    pub actor: Actor,
    pub session_id: Option<String>,
    pub run_id: Option<String>,
    pub source: Source,
    /// The active full-access grant, resolved only for an agent caller.
    pub grant: Option<String>,
    /// Set by `as_owner` under a grant: every event this context emits carries `on_behalf_of` and `grant`.
    pub on_behalf_of: Option<String>,
}

impl<'a> Ctx<'a> {
    /// A new event attributed to this caller.
    pub fn event(&self, kind: &str) -> NewEvent {
        NewEvent::new(kind, &self.actor.id, self.source).session(self.session_id.as_deref()).run(self.run_id.as_deref())
    }

    pub fn is_human(&self) -> bool {
        self.actor.kind == ActorKind::Human
    }

    /// The context for an owner-only action: a human caller's as it is, an agent caller's under full access
    /// marked as acting on the owner's behalf; any other caller is refused with `refusal`.
    pub fn as_owner(&self, refusal: &str) -> Result<Ctx<'a>> {
        if self.is_human() {
            self.prove_owner()?;
            return Ok(self.clone());
        }
        if self.grant.is_some() && self.actor.kind == ActorKind::Agent {
            return Ok(Ctx { on_behalf_of: Some(self.cfg.me.id.clone()), ..self.clone() });
        }
        Err(Error::refused(format!(
            "{refusal} (or the owner grants agents full access from a terminal: `loom grant full-access`)"
        )))
    }

    /// The context for an owner act (`owner::Act`): a human at the terminal asked with `words`, loom's words for the
    /// act. A critical act is never an agent's, even under full access.
    pub fn as_owner_for(&self, act: crate::owner::Act, words: &str, refusal: &str) -> Result<Ctx<'a>> {
        if self.is_human() {
            self.prove_owner_for(act, words)?;
            return Ok(self.clone());
        }
        if act.critical() {
            return Err(Error::refused(format!(
                "{refusal}: it is a critical act, never an agent's, even with full access"
            )));
        }
        self.as_owner(refusal)
    }

    /// A human caller at the terminal proves they are the owner for an ordinary act (Touch ID or the password, once
    /// per unlock window); the board's requests are proven by its sign-in, and loom's own background work needs no
    /// proof.
    pub fn prove_owner(&self) -> Result<()> {
        if self.is_human() && matches!(self.source, Source::Cli | Source::Import) {
            crate::owner::prove()?;
        }
        Ok(())
    }

    /// As `prove_owner`, for `act` shown as `words`: a critical act asks every time.
    pub fn prove_owner_for(&self, act: crate::owner::Act, words: &str) -> Result<()> {
        if self.is_human() && matches!(self.source, Source::Cli | Source::Import) {
            crate::owner::prove_act(act, words)?;
        }
        Ok(())
    }

    /// An owner action other sessions should hear about (imports replay history, so they don't).
    pub fn notifies(&self) -> bool {
        self.is_human() && self.source != Source::Import
    }
}

/// An operation that commits its records even when it refuses: the outer error rolls back,
/// the inner one is the refusal to report after commit.
pub type Outcome<T> = std::result::Result<T, Error>;

/// The human loom acts as when no agent or session is calling (`[self]` in loom.toml); the server's actor.
pub fn self_actor(cfg: &Config) -> Actor {
    Actor {
        id: cfg.me.id.clone(),
        kind: ActorKind::Human,
        name: cfg.me.name.clone(),
        gh_login: cfg.me.gh_login.clone(),
        linear_id: None,
        is_self: true,
    }
}

/// An actor for an id that may have no row: `agent:*` and `service:*` by prefix, else human.
pub fn actor_for(r: &dyn Reader, id: &str) -> Result<Actor> {
    if let Some(a) = r.actor(id)? {
        return Ok(a);
    }
    let kind = match id.split_once(':').map(|(p, _)| p) {
        Some("agent") => ActorKind::Agent,
        Some("service") => ActorKind::Service,
        _ => ActorKind::Human,
    };
    Ok(Actor { id: id.to_string(), kind, name: None, gh_login: None, linear_id: None, is_self: false })
}

pub fn new_id(at: Ts) -> String {
    Ulid::from_datetime(UNIX_EPOCH + Duration::from_millis(at.unix_ms().max(0) as u64)).to_string()
}

/// Appends `ev`, routes it to an inbox when it notifies, and applies its projection.
/// Returns `None` when the dedupe key was already used.
pub fn emit(tx: &mut dyn Tx, ctx: &Ctx, mut ev: NewEvent) -> Result<Option<Event>> {
    if ev.kind == ty::TOOL_BASH {
        ev.subject = ev.subject.map(|s| mask_command(&s));
    }
    if let Some(cmd) = ev.data.get("command").and_then(serde_json::Value::as_str).map(mask_command) {
        ev.data["command"] = cmd.into();
    }
    if let (Some(owner), Some(grant)) = (&ctx.on_behalf_of, &ctx.grant) {
        if !ev.data.is_object() {
            ev.data = json!({});
        }
        ev.data["on_behalf_of"] = owner.as_str().into();
        ev.data["grant"] = grant.as_str().into();
    }
    if ev.notify && ev.to_session.is_none() {
        ev.to_session = route(tx, &ev)?;
    }
    // A restarted session has a new id: news for the old one goes to the session that carries on from it.
    if ev.notify
        && ev.kind != ty::MSG_RECEIVED
        && let Some(to) = ev.to_session.take()
    {
        ev.to_session = Some(session::current(&*tx, ctx.now, to)?);
    }
    if ev.work_id.is_none() {
        ev.work_id = bind::git_work(tx, ctx.cfg, &ev)?;
    } else if let Some(w) = ev.work_id.as_deref()
        && let Some(created) = tx.resolve_work_id(w)?
    {
        // The log names an item by the id it was created with, whichever label the caller had.
        ev.work_id = Some(created);
    }
    let Some(event) = tx.insert_event(&ev, &new_id(ctx.now), ctx.now)? else { return Ok(None) };
    // Projections read the whole log, whoever wrote the event.
    let was = tx.set_filtered(false);
    let done = project::apply(tx, ctx.cfg, &event).and_then(|applied| after_apply(tx, ctx, &event, applied));
    tx.set_filtered(was);
    done?;
    Ok(Some(event))
}

fn after_apply(tx: &mut dyn Tx, ctx: &Ctx, cause: &Event, applied: project::Applied) -> Result<()> {
    let mut refresh: BTreeSet<String> = applied.touched;
    for c in &applied.changes {
        let changed = NewEvent::new(ty::WORK_STATE_CHANGED, &cause.actor_id, cause.source)
            .session(cause.session_id.as_deref())
            .run(cause.run_id.as_deref())
            .work(Some(&c.work_id))
            .data(json!({"from": c.from, "to": c.to, "cause_seq": cause.seq}));
        tx.insert_event(&changed, &new_id(ctx.now), ctx.now)?;
        refresh.insert(c.work_id.clone());
        refresh.extend(tx.dependents(&c.work_id)?);
    }
    for c in &applied.stages {
        let changed = NewEvent::new(ty::WORK_STAGE_CHANGED, &cause.actor_id, cause.source)
            .session(cause.session_id.as_deref())
            .run(cause.run_id.as_deref())
            .work(Some(&c.work_id))
            .data(json!({"from": c.from, "to": c.to, "cause_seq": cause.seq}));
        if let Some(e) = tx.insert_event(&changed, &new_id(ctx.now), ctx.now)? {
            crate::domain::feed::project(tx, ctx.cfg, &e)?;
        }
        if c.to.is_terminal() {
            claim::retire_work(tx, ctx, &c.work_id, cause.seq)?;
            gate::close_shipped(tx, ctx, &c.work_id)?;
        }
        refresh.extend(tx.dependents(&c.work_id)?);
    }
    if matches!(cause.kind.as_str(), ty::DECISION_ANSWERED | ty::DECISION_DROPPED | ty::DECISION_SUPERSEDED)
        && let Some(d) = cause.decision_id.as_deref().map(|id| tx.decision(id)).transpose()?.flatten()
    {
        if cause.kind == ty::DECISION_ANSWERED {
            cockpit::share_answer(tx, ctx, &d)?;
        } else {
            cockpit::tell_waiters(tx, ctx, &d, cause)?;
        }
    }
    if cause.kind == ty::DEPLOY_FINISHED && cause.outcome.as_deref() == Some("fail") {
        mistake::from_deploy(tx, ctx, cause)?;
    }
    if matches!(cause.kind.as_str(), ty::PR_MERGED | ty::PR_CLOSED)
        && let Some(url) = cause.subject.as_deref()
    {
        claim::retire_pr(tx, ctx, url, cause.seq)?;
        hold::retire_pr(tx, ctx, url)?;
        overlap::retire_pr(tx, url)?;
        if cause.kind == ty::PR_CLOSED {
            gate::retire_closed_pr(tx, ctx, url)?;
        }
        merge::retire(tx, ctx, url, cause.kind == ty::PR_MERGED)?;
    }
    item_reach::on_event(tx, ctx, cause)?;
    for id in &refresh {
        project::refresh_work(tx, id)?;
    }
    if applied.freed_slot {
        queue::reserve_next(tx, ctx, None, format!("freed:{}", cause.seq))?;
    }
    Ok(())
}

/// The decision's asker; else the session of the work item's latest live run; else the orchestrator;
/// else the most recent live session.
fn route(r: &dyn Reader, ev: &NewEvent) -> Result<Option<String>> {
    if let Some(d) = ev.decision_id.as_deref().map(|id| r.decision(id)).transpose()?.flatten()
        && d.asked_by_session.is_some()
    {
        return Ok(d.asked_by_session);
    }
    if let Some(w) = &ev.work_id {
        let live: Vec<ExecState> = ExecState::ALL.iter().copied().filter(|s| s.is_live()).collect();
        let runs = r.runs(&RunQuery { work_id: Some(w.clone()), states: live, ..Default::default() })?;
        if let Some(s) = runs.iter().rev().find_map(|r| r.session_id.clone()) {
            return Ok(Some(s));
        }
    }
    orchestrator_or_latest(r)
}

pub(super) fn orchestrator_or_latest(r: &dyn Reader) -> Result<Option<String>> {
    let live: Vec<Session> = r.live_sessions()?.into_iter().filter(|s| !s.is_guest()).collect();
    Ok(live.iter().find(|s| s.is_orchestrator).or(live.first()).map(|s| s.id.clone()))
}

/// Silent past `runs.lost_after`: a session or run that is quiet, not at work. The room, the lanes, the session list,
/// the agent rows and the inbox (whose mail a quiet session's peers adopt) all ask this one rule, and the apps show its
/// answer rather than keeping a threshold of their own.
#[derive(Clone, Copy)]
pub struct Quiet {
    after_ms: i64,
}

impl Quiet {
    pub fn of(ctx: &Ctx) -> Result<Self> {
        Ok(Self { after_ms: ctx.cfg.lost_after()?.as_millis() as i64 })
    }

    /// Whether something last seen at `last_seen` is quiet at `now`.
    pub fn holds(self, now: Ts, last_seen: Ts) -> bool {
        now.unix_ms() - last_seen.unix_ms() >= self.after_ms
    }
}

/// The live runs, i.e. those holding a capacity slot.
pub fn live_states() -> Vec<ExecState> {
    ExecState::ALL.iter().copied().filter(|s| s.is_live()).collect()
}

pub fn need_work(r: &dyn Reader, id: &str) -> Result<Work> {
    r.work(id)?.ok_or_else(|| Error::not_found("work item", id))
}

pub fn need_run(r: &dyn Reader, id: &str) -> Result<Run> {
    r.run(id)?.ok_or_else(|| Error::not_found("run", id))
}

pub fn need_decision(r: &dyn Reader, id: &str) -> Result<Decision> {
    r.decision(id)?.ok_or_else(|| Error::not_found("decision", id))
}
