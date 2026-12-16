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

/// loom's words for approving gate `d` now, and its PR's head: from the decision's own facts only. A merge gate whose
/// PR has no head loom has seen is refused: a proof for no head would pass every later one.
pub fn gate_prompt(r: &dyn Reader, d: &Decision) -> Result<(String, Option<String>)> {
    let (text, head) = gate_facts(r, d)?;
    let text = format!("approve {text}");
    if d.gate_for == Some(GateFor::Merge) && head.is_none() {
        return Err(Error::refused(format!(
            "{} gates a merge whose PR head loom hasn't synced, so a confirmation couldn't name the commit it \
             approves: the owner passes it on the board, or run `loom sync` and ask again",
            d.id
        )));
    }
    Ok((text, head))
}

/// What the owner's own terminal act on gate `d` (`verb`: answer, drop) shows: its facts, with or without a head.
pub fn gate_words(r: &dyn Reader, d: &Decision, verb: &str) -> Result<String> {
    Ok(format!("{verb} {}", gate_facts(r, d)?.0))
}

/// The gate as loom names it ("the merge gate D-12 for acme/app#5 at 1a2b3c4 on CER-12 (risk high)"), and its head.
fn gate_facts(r: &dyn Reader, d: &Decision) -> Result<(String, Option<String>)> {
    let Some(gate) = d.gate_for else {
        return Err(Error::usage(format!("{} is not a gate", d.id)));
    };
    let pr = super::gate::pr_of(&d.unblocks).map(|u| r.pr(u)).transpose()?.flatten();
    let head = pr.as_ref().and_then(|p| p.head_sha.clone());
    let mut text = format!("the {gate} gate {}", d.id);
    if let Some(p) = &pr {
        let at = head.as_deref().map(|h| format!(" at {}", super::gate::short(h))).unwrap_or_default();
        text.push_str(&format!(" for {}#{}{at}", shown(&p.repo), p.number));
    }
    if let Some(w) = d.work_id.as_deref().map(|w| r.work(w)).transpose()?.flatten() {
        text.push_str(&format!(" on {} (risk {})", shown(&w.id), w.risk.as_str()));
    }
    Ok((text, head))
}

/// Text as a dialog may show it: controls, bidi overrides and other invisible format characters written out as
/// `\u{..}`, so what the owner reads is what loom means (CER-745 review S7).
pub fn shown(text: &str) -> String {
    text.chars()
        .map(|c| match invisible(c) {
            true => format!("\\u{{{:x}}}", c as u32),
            false => c.to_string(),
        })
        .collect()
}

fn invisible(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{00ad}'
                | '\u{061c}'
                | '\u{180e}'
                | '\u{200b}'..='\u{200f}'
                | '\u{202a}'..='\u{202e}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{2060}'..='\u{206f}'
                | '\u{feff}'
                | '\u{fff9}'..='\u{fffb}'
                | '\u{e0000}'..='\u{e007f}'
        )
}

/// Whether an agent's answer to gate `d` takes the owner's proof: every agent's yes to a gate does, grant or not;
/// a relayed one is refused instead (`decide::guard_agent_gate`).
pub fn needed(ctx: &Ctx, d: &Decision, answer: &str, how: &decide::How) -> bool {
    ctx.actor.kind == ActorKind::Agent
        && !how.relayed
        && d.gate_for.is_some()
        && decide::gate_approves(d.kind, &d.options, answer)
}

/// The owner's answer to gate `id`, given by the proof the agent's command asked for. Refused when the gate or its
/// PR's head changed since the owner confirmed. A merge gate the owner approved at an older head is approved again.
pub fn answer(tx: &mut dyn Tx, ctx: &Ctx, id: &str, answer: &str, proven: &Proven) -> Result<super::Outcome<Decision>> {
    let (d, owner, how) = checked(tx, ctx, id, answer, proven)?;
    if matches!(d.state, DecisionState::Answered | DecisionState::Done) && head_moved(&*tx, &d)? {
        let reason = "a new head needs a new owner proof";
        return Ok(Ok(decide::supersede(tx, &owner, id, answer, reason, &how)?));
    }
    decide::answer_with(tx, &owner, id, answer, &how)
}

/// An owner's later approval replacing a gate's standing answer (a Reject turned to Approve): bound to the PR head the
/// owner confirmed, like a first approval, and refused when the gate, its head or its standing answer (`seen`, as the
/// owner was shown it) changed since.
pub fn supersede(
    tx: &mut dyn Tx,
    ctx: &Ctx,
    seen: &Decision,
    answer: &str,
    reason: &str,
    proven: &Proven,
) -> Result<Decision> {
    if need_decision(&*tx, &seen.id)? != *seen {
        return Err(Error::refused(format!("{} changed while the owner confirmed: nothing was recorded", seen.id)));
    }
    let (_, owner, how) = checked(tx, ctx, &seen.id, answer, proven)?;
    decide::supersede(tx, &owner, &seen.id, answer, reason, &how)
}

/// The gate an owner proof approves, checked in the write against what the owner confirmed: its words and its head.
fn checked<'a>(tx: &mut dyn Tx, ctx: &Ctx<'a>, id: &str, answer: &str, proven: &Proven) -> Result<(Decision, Ctx<'a>, decide::How)> {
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
    let owner = Ctx { actor: self_actor(ctx.cfg), grant: None, on_behalf_of: None, ..ctx.clone() };
    let how = decide::How {
        relayed: false,
        context: Some(format!("the owner's proof at {handle}'s command: {}", proven.prompt)),
        head: proven.head.clone(),
    };
    Ok((d, owner, how))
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

#[cfg(test)]
mod tests {
    use super::*;

    /// CER-745 review S7: bidi overrides and invisible characters are written out, never shown as they act.
    #[test]
    fn invisible_characters_are_written_out() {
        assert_eq!(shown("main\u{202e}txt.exe"), "main\\u{202e}txt.exe");
        let change = vec![("agent.ancestors".to_string(), "[\"claude\u{200b}\"]".to_string())];
        assert_eq!(
            config_prompt(&change).as_deref(),
            Some("change loom's owner config: agent.ancestors = [\"claude\\u{200b}\"]")
        );
        assert_eq!(shown("acme/acme-app"), "acme/acme-app");
        assert_eq!(shown("a\u{2028}b\u{2029}c"), "a\\u{2028}b\\u{2029}c", "line and paragraph separators too");
    }

    /// The desktop's Touch ID words for a setting name it a setting and show the value as stored.
    #[test]
    fn a_setting_prompt_shows_the_stored_value() {
        let value = crate::domain::ops::settings::normalized("team.asks", "  off ").unwrap();
        assert_eq!(setting_prompt("team.asks", &value).as_deref(), Some("change the loom setting team.asks = off"));
        assert!(crate::domain::ops::settings::normalized("team.asks", "maybe").is_err());
    }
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
    let each: Vec<String> = changes.iter().map(|(k, v)| format!("{} = {}", shown(k), shown(v))).collect();
    Some(format!("change loom's owner config: {}", each.join(", ")))
}

/// loom's words for one setting as it will be stored (`settings::normalized`): `key = value`. None when the value
/// is too long to show whole in one dialog.
pub fn setting_prompt(key: &str, value: &str) -> Option<String> {
    if value.chars().count() > CONFIG_VALUE_CHARS || value.contains('\n') {
        return None;
    }
    Some(format!("change the loom setting {} = {}", shown(key), shown(value)))
}

/// What the owner's own terminal change shows when it is too large for `config_prompt`: how many keys, and which.
pub fn config_summary(changes: &[(String, String)]) -> String {
    let keys: Vec<String> = changes.iter().take(CONFIG_KEYS_MAX).map(|(k, _)| shown(k)).collect();
    let more = changes.len().saturating_sub(CONFIG_KEYS_MAX);
    let more = if more > 0 { format!(" and {more} more") } else { String::new() };
    format!("change {} owner config keys in loom: {}{more}", changes.len(), keys.join(", "))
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
    for d in tx.decisions(&q)?.into_iter().filter(|d| d.kind == DecisionKind::Command && d.gate_for.is_none()) {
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
