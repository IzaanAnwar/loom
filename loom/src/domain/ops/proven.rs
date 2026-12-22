//! What the owner confirms with his system check, and the proof an agent's command gets from it. The dialog shows
//! loom's own words for the act, built from loom's facts, never from text an agent wrote: a gate (its PR, head, item
//! and risk), an owner config change, or a `Confirmation` (a setting, a handover, a look) whose identity the
//! write checks again. One proof is one act.

use serde::{Deserialize, Serialize};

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
    /// It passed on the owner's unlock window, with no dialog: the agent's act, not the owner's.
    window: bool,
}

/// The `grant` an act on the owner's unlock window is recorded under.
pub const WINDOW_GRANT: &str = "owner-unlock-window";

impl Proven {
    /// Runs `prove` (the system's owner proof in the CLI, `owner::prove_fresh`) with `prompt`.
    pub fn by(prompt: String, head: Option<String>, prove: &dyn Fn(&str) -> Result<()>) -> Result<Proven> {
        prove(&prompt)?;
        Ok(Proven { prompt, head, window: false })
    }

    /// An agent's relayed act: the owner's dialog, or for an ordinary act his open unlock window.
    pub fn relayed(prompt: String, head: Option<String>, act: crate::owner::Act) -> Result<Proven> {
        let pass = crate::owner::prove_relayed(act, &prompt)?;
        Ok(Proven { prompt, head, window: pass == crate::owner::Pass::Window })
    }

    /// Whether it passed on the unlock window rather than a dialog.
    pub fn on_window(&self) -> bool {
        self.window
    }

    pub fn prompt(&self) -> &str {
        &self.prompt
    }
}

/// What the owner confirms: the words his check shows him, and the exact identity they stand for, which the words
/// shorten or leave out (a whole session id, GitHub's ids for a repo or a PR). A write takes his confirmation only
/// while it reads both the same itself: two things the same words could name never share an identity.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Confirmation {
    pub words: String,
    pub identity: String,
}

/// The owner's context for an act he confirmed, checked in its write: `confirmed` must be `now`, the same
/// confirmation as the write reads it, and it is his own act (`ctx` is the owner, at his terminal or board) or an
/// agent's command with his proof of exactly those words. Relayed words never stand in for him.
pub fn owner_confirmed<'a>(
    ctx: &Ctx<'a>,
    confirmed: &Confirmation,
    now: &Confirmation,
    proven: Option<&Proven>,
) -> Result<Ctx<'a>> {
    if confirmed.words != now.words {
        return Err(Error::refused(format!(
            "this changed while the owner confirmed \"{}\" (now: \"{}\"): nothing was recorded; run it again to \
             confirm it as it is now",
            confirmed.words, now.words
        )));
    }
    if confirmed.identity != now.identity {
        return Err(Error::refused(format!(
            "\"{}\" now names another session, repo or PR than the one the owner confirmed: nothing was recorded; run \
             it again to confirm it as it is now",
            now.words
        )));
    }
    if ctx.is_human() {
        return Ok(ctx.clone());
    }
    match proven {
        Some(p) if p.prompt == confirmed.words && p.window => {
            Ok(Ctx { grant: Some(WINDOW_GRANT.into()), on_behalf_of: Some(ctx.cfg.me.id.clone()), ..ctx.clone() })
        }
        Some(p) if p.prompt == confirmed.words => {
            Ok(Ctx { actor: self_actor(ctx.cfg), grant: None, on_behalf_of: None, ..ctx.clone() })
        }
        Some(p) => Err(Error::refused(format!(
            "the owner confirmed \"{}\", not \"{}\": nothing was recorded",
            p.prompt, confirmed.words
        ))),
        None => Err(Error::refused(format!(
            "only the owner's own confirmation counts here, never relayed words: run the command where he can confirm \
             \"{}\" with his system check, or he does it himself on the board",
            confirmed.words
        ))),
    }
}

/// loom's words for approving gate `d` now, and its PR's head: from the decision's own facts only.
pub fn gate_prompt(r: &dyn Reader, d: &Decision) -> Result<(String, Option<String>)> {
    let (text, head) = gate_facts(r, d)?;
    Ok((format!("approve {text}"), head))
}

/// What the owner's own terminal act on gate `d` (`verb`: answer, drop) shows: its facts, with or without a head.
pub fn gate_words(r: &dyn Reader, d: &Decision, verb: &str) -> Result<String> {
    Ok(format!("{verb} {}", gate_facts(r, d)?.0))
}

/// The gate as loom names it ("the release gate D-12 for acme/app#5 at 1a2b3c4 on ITEM-12 (risk high)"), and its head.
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
/// `\u{..}`, so what the owner reads is what loom means.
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
/// PR's head changed since the owner confirmed.
pub fn answer(tx: &mut dyn Tx, ctx: &Ctx, id: &str, answer: &str, proven: &Proven) -> Result<super::Outcome<Decision>> {
    let (_, owner, how) = checked(tx, ctx, id, answer, proven)?;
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Bidi overrides and invisible characters are written out, never shown as they act.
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

    /// An agent's act that passed on the owner's window stays the agent's, marked as under the window.
    #[test]
    fn an_act_on_the_window_is_recorded_as_the_agents() {
        let cfg = crate::config::Config::layered("", "test").unwrap();
        let agent = Actor {
            id: "agent:s1".into(),
            kind: ActorKind::Agent,
            name: Some("s1".into()),
            gh_login: None,
            linear_id: None,
            is_self: false,
        };
        let ctx = Ctx {
            cfg: &cfg,
            now: crate::clock::Ts::from_unix_ms(0),
            actor: agent,
            session_id: Some("s1".into()),
            run_id: None,
            source: Source::Cli,
            grant: None,
            on_behalf_of: None,
        };
        let words = Confirmation { words: "hand over acme/app#8".into(), identity: "pr 8".into() };
        let window = Proven { prompt: words.words.clone(), head: None, window: true };
        let by = owner_confirmed(&ctx, &words, &words, Some(&window)).unwrap();
        assert_eq!((by.actor.id.as_str(), by.grant.as_deref()), ("agent:s1", Some(WINDOW_GRANT)));
        assert_eq!(by.on_behalf_of.as_deref(), Some(cfg.me.id.as_str()));
        let shown = Proven { window: false, ..window };
        assert!(owner_confirmed(&ctx, &words, &words, Some(&shown)).unwrap().is_human(), "a dialog is the owner's own");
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

/// loom's words for one setting as it will be stored (`settings::normalized`): `key = value`, or for who merges what
/// it does (`merge::grant_words`). None when the value is too long to show whole in one dialog.
pub fn setting_prompt(key: &str, value: &str) -> Option<String> {
    if value.chars().count() > CONFIG_VALUE_CHARS || value.contains('\n') {
        return None;
    }
    if key == super::merge::AGENT_REPOS {
        return Some(super::merge::grant_words(value));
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
/// that command (`command` in its ask's data) is closed as applied. Returns their ids. A change that passed on the
/// owner's unlock window (`on_window`) is closed as the agent's, under the window.
pub fn config_applied(tx: &mut dyn Tx, ctx: &Ctx, command: &str, on_window: bool) -> Result<Vec<String>> {
    let q = crate::store::DecisionQuery {
        states: vec![DecisionState::Open, DecisionState::Answered],
        ..Default::default()
    };
    let owner = match on_window {
        true => Ctx { grant: Some(WINDOW_GRANT.into()), on_behalf_of: Some(ctx.cfg.me.id.clone()), ..ctx.clone() },
        false => {
            Ctx { actor: self_actor(ctx.cfg), source: Source::Cli, grant: None, on_behalf_of: None, ..ctx.clone() }
        }
    };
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
