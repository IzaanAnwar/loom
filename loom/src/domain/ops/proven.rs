//! CER-745, CER-730 (D-1392, "chat and one Touch ID"): an agent's command passes a gate only with a fresh owner proof.
//! The system's dialog shows loom's own words for the act, built from the decision's facts (the gate, its PR and head,
//! its item and risk), never from text an agent wrote. One proof is one answer: for that decision, and for a merge gate
//! at that head. A new head holds the merge again until the next proof.

use super::{Ctx, decide, need_decision, self_actor};
use crate::domain::event::ty;
use crate::domain::model::*;
use crate::error::{Error, Result};
use crate::store::{Reader, Tx};

/// The owner confirmed `prompt`; only `Proven::by` makes one, after the proof ran.
#[derive(Debug)]
pub struct Proven {
    prompt: String,
    head: Option<String>,
}

impl Proven {
    /// Runs `prove` (the system's owner proof in the CLI, `owner::prove_fresh`) with `prompt`.
    pub fn by(prompt: String, head: Option<String>, prove: &dyn Fn(&str) -> Result<()>) -> Result<Proven> {
        prove(&prompt)?;
        Ok(Proven { prompt, head })
    }

    pub fn prompt(&self) -> &str {
        &self.prompt
    }
}

/// loom's words for approving gate `d` now, and its PR's head: from the decision's own facts only.
pub fn gate_prompt(r: &dyn Reader, d: &Decision) -> Result<(String, Option<String>)> {
    let Some(gate) = d.gate_for else {
        return Err(Error::usage(format!("{} is not a gate", d.id)));
    };
    let pr = super::gate::pr_of(&d.unblocks).map(|u| r.pr(u)).transpose()?.flatten();
    let head = pr.as_ref().and_then(|p| p.head_sha.clone());
    let mut text = format!("approve the {gate} gate {}", d.id);
    if let Some(p) = &pr {
        let at = head.as_deref().map(|h| format!(" at {}", super::gate::short(h))).unwrap_or_default();
        text.push_str(&format!(" for {}#{}{at}", p.repo, p.number));
    }
    if let Some(w) = d.work_id.as_deref().map(|w| r.work(w)).transpose()?.flatten() {
        text.push_str(&format!(" on {} (risk {})", w.id, w.risk.as_str()));
    }
    Ok((text, head))
}

/// Whether an agent's approving answer to gate `d` needs the owner's proof: the answer passes it, and without the
/// proof loom would refuse it (no grant, a merge gate that is the owner's alone, a gate whose council needs the owner).
pub fn needed(r: &dyn Reader, ctx: &Ctx, d: &Decision, answer: &str, how: &decide::How) -> bool {
    ctx.actor.kind == ActorKind::Agent
        && !how.relayed
        && d.gate_for.is_some()
        && decide::gate_approves(d.kind, &d.options, answer)
        && decide::agent_gate_refusal(r, ctx, d, how).is_some()
}

/// The owner's answer to gate `id`, given by the proof the agent's command asked for. Refused when the gate or its
/// PR's head changed since the owner confirmed. A merge gate the owner approved at an older head is approved again.
pub fn answer(tx: &mut dyn Tx, ctx: &Ctx, id: &str, answer: &str, proven: &Proven) -> Result<super::Outcome<Decision>> {
    let d = need_decision(&*tx, id)?;
    if !decide::gate_approves(d.kind, &d.options, answer) {
        return Err(Error::refused(format!(
            "\"{}\" doesn't approve {id}; an owner proof only approves",
            answer.trim()
        )));
    }
    let (now, head) = gate_prompt(&*tx, &d)?;
    if now != proven.prompt || head != proven.head {
        return Err(Error::refused(format!(
            "{id} changed since the owner confirmed \"{}\" (now: \"{now}\"): nothing was recorded; run the command \
             again for a new proof",
            proven.prompt
        )));
    }
    let handle = match super::msg::me(&*tx, ctx)? {
        Some(m) => super::msg::handle(&*tx, &m)?,
        None => "a session".into(),
    };
    let owner = Ctx { actor: self_actor(ctx.cfg), source: Source::Cli, grant: None, on_behalf_of: None, ..ctx.clone() };
    let how = decide::How {
        relayed: false,
        context: Some(format!("the owner's proof at {handle}'s command: {}", proven.prompt)),
        head: proven.head.clone(),
    };
    if matches!(d.state, DecisionState::Answered | DecisionState::Done) && head_moved(&*tx, &d)? {
        let reason = "a new head needs a new owner proof";
        return Ok(Ok(decide::supersede(tx, &owner, id, answer, reason, &how)?));
    }
    decide::answer_with(tx, &owner, id, answer, &how)
}

/// A merge gate answered with an owner proof for a head its PR no longer has: it holds the merge again.
pub fn head_moved(r: &dyn Reader, d: &Decision) -> Result<bool> {
    let Some(proved) = d.answer_from.as_ref().filter(|f| f.via != AnswerVia::Council).and_then(|f| f.head.as_deref())
    else {
        return Ok(false);
    };
    if d.gate_for != Some(GateFor::Merge) {
        return Ok(false);
    }
    let now = super::gate::pr_of(&d.unblocks).map(|u| r.pr(u)).transpose()?.flatten().and_then(|p| p.head_sha);
    Ok(!now.as_deref().is_some_and(|h| super::gate::same_sha(h, proved)))
}

const CONFIG_KEYS_MAX: usize = 8;
const CONFIG_VALUE_CHARS: usize = 120;

/// loom's words for an agent's change to owner config keys: each exact `key = value`. None when the change is too
/// large to show whole in one dialog; the owner then runs it in their terminal.
pub fn config_prompt(changes: &[(String, String)]) -> Option<String> {
    if changes.is_empty()
        || changes.len() > CONFIG_KEYS_MAX
        || changes.iter().any(|(k, v)| v.chars().count() > CONFIG_VALUE_CHARS || v.contains('\n') || k.contains('\n'))
    {
        return None;
    }
    let shown: Vec<String> = changes.iter().map(|(k, v)| format!("{k} = {v}")).collect();
    Some(format!("change loom's owner config: {}", shown.join(", ")))
}

/// After the owner's proof for an agent's config `command`: each open or answered config decision recorded for exactly
/// that command (`command` in its ask's data) is closed as applied. Returns their ids.
pub fn config_applied(tx: &mut dyn Tx, ctx: &Ctx, command: &str) -> Result<Vec<String>> {
    let q = crate::store::DecisionQuery {
        states: vec![DecisionState::Open, DecisionState::Answered],
        ..Default::default()
    };
    let owner = Ctx { actor: self_actor(ctx.cfg), source: Source::Cli, grant: None, on_behalf_of: None, ..ctx.clone() };
    let mut out = Vec::new();
    for d in tx.decisions(&q)?.into_iter().filter(|d| d.kind == DecisionKind::Command) {
        if recorded_command(&*tx, &d.id)?.as_deref() != Some(command) {
            continue;
        }
        let ev = owner.event(ty::DECISION_DONE).decision(&d.id).data(serde_json::json!({"applied": command}));
        super::emit(tx, &owner, ev)?;
        out.push(d.id);
    }
    Ok(out)
}

/// The exact command a config decision was asked for.
pub fn recorded_command(r: &dyn Reader, decision: &str) -> Result<Option<String>> {
    let q = crate::store::EventQuery {
        kinds: vec![ty::DECISION_ASKED.into()],
        decision_id: Some(decision.to_string()),
        limit: Some(1),
        ..Default::default()
    };
    Ok(r.events(&q)?.into_iter().next().and_then(|e| e.data.get("command")?.as_str().map(str::to_string)))
}
