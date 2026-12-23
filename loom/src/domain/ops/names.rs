//! Names the room gives its members: a session that starts unnamed gets a short word from nature, myth and the
//! elements (never a character's name), unique among live sessions; a subagent is `<session>/<role>-<n>`.

use crate::domain::model::{ExecState, Run, RunKind};
use crate::error::{Error, Result};
use crate::store::{Reader, RunQuery, Tx};

pub const WORDS: &[&str] = &[
    "Kaze", "Hikari", "Raijin", "Sora", "Tsuki", "Hoshi", "Kumo", "Yuki", "Ren", "Akira", "Haru", "Mizu", "Kai",
    "Nami", "Hana", "Rin", "Kiri", "Hotaru", "Taiyo", "Arashi", "Kawa", "Mori", "Iwa", "Hono", "Shizuku", "Kaminari",
    "Fuyu", "Natsu", "Aki", "Yoru", "Asahi", "Umi",
];

/// A word no live session uses, starting at a place `seed` picks so sessions that start together differ; once
/// every word is taken, the first free `<word>-<n>`.
pub fn session_name(taken: &[String], seed: &str) -> String {
    let free = |n: &str| !taken.iter().any(|t| t.eq_ignore_ascii_case(n));
    let start = seed.bytes().fold(0usize, |a, b| a.wrapping_mul(31).wrapping_add(b as usize)) % WORDS.len();
    let order = || (0..WORDS.len()).map(|i| WORDS[(start + i) % WORDS.len()]);
    if let Some(w) = order().find(|w| free(w)) {
        return w.to_string();
    }
    (2..)
        .flat_map(|n| order().map(move |w| format!("{w}-{n}")))
        .find(|w| free(w))
        .unwrap_or_else(|| seed.chars().take(8).collect())
}

/// What a subagent does: its run's kind, or for an untyped one its agent type (`explore`), `agent` for the
/// general-purpose one.
pub fn role(run: &Run) -> String {
    if run.kind != RunKind::Other {
        return run.kind.as_str().to_string();
    }
    match run.actor_id.strip_prefix("agent:") {
        None | Some("main" | "general-purpose" | "subagent") => "agent".into(),
        Some(t) => t.to_ascii_lowercase(),
    }
}

/// `<role>-<n>`: the n-th subagent with that role its session started, from 1.
pub fn agent_name(r: &dyn Reader, run: &Run) -> Result<String> {
    let Some(session) = run.session_id.clone() else { return Ok(format!("{}-1", role(run))) };
    let all = r.runs(&RunQuery { session_id: Some(session), states: ExecState::ALL.to_vec(), ..Default::default() })?;
    agent_name_among(r, run, &all)
}

/// `agent_name` from every run of the run's session, read once for all of its agents: the handle it chose, else
/// its town name, else `<role>-<n>`.
pub fn agent_name_among(r: &dyn Reader, run: &Run, session_runs: &[Run]) -> Result<String> {
    if let Some(name) = r.meta(&format!("run.agent_name.{}", run.id))? {
        return Ok(name);
    }
    if let Some(res) = run.agent_id.as_deref().map(|a| r.resident_by_agent(a)).transpose()?.flatten() {
        return Ok(res.name);
    }
    Ok(default_agent_name(run, session_runs))
}

/// `<role>-<n>` for a subagent: its handle before it had a name, which still addresses it.
pub fn role_name(r: &dyn Reader, run: &Run) -> Result<String> {
    let Some(session) = run.session_id.clone() else { return Ok(format!("{}-1", role(run))) };
    let all = r.runs(&RunQuery { session_id: Some(session), states: ExecState::ALL.to_vec(), ..Default::default() })?;
    Ok(default_agent_name(run, &all))
}

/// `Kaze/builder-1`: a subagent's handle by its role, kept as an alias once it has a name.
pub fn legacy_handle(r: &dyn Reader, run: &Run) -> Result<String> {
    let session = match &run.session_id {
        Some(id) => {
            r.session(id)?.map(|s| super::msg::session_label(&s)).unwrap_or_else(|| id.chars().take(8).collect())
        }
        None => return role_name(r, run),
    };
    Ok(format!("{session}/{}", role_name(r, run)?))
}

pub(crate) fn default_agent_name(run: &Run, session_runs: &[Run]) -> String {
    let role = role(run);
    if run.session_id.is_none() {
        return format!("{role}-1");
    }
    let mut same: Vec<&Run> = session_runs
        .iter()
        .filter(|x| x.kind != RunKind::Session && x.agent_id.is_some() && self::role(x) == role)
        .collect();
    same.sort_by(|a, b| a.started_at.cmp(&b.started_at).then(a.id.cmp(&b.id)));
    let n = same.iter().position(|x| x.id == run.id).map_or(same.len() + 1, |i| i + 1);
    format!("{role}-{n}")
}

/// The caller's subagent run, when the runtime attributed the call to one.
pub fn caller_agent(r: &dyn Reader, ctx: &super::Ctx) -> Result<Option<Run>> {
    let Some(id) = &ctx.run_id else { return Ok(None) };
    Ok(r.run(id)?.filter(|run| run.agent_id.is_some() && run.session_id == ctx.session_id))
}

/// Rename a subagent handle without touching its parent session.
pub fn name_agent(tx: &mut dyn Tx, ctx: &super::Ctx, run: &Run, name: &str) -> Result<String> {
    if caller_agent(tx, ctx)?.as_ref().map(|caller| &caller.id) != Some(&run.id) {
        return Err(Error::refused("a subagent can only rename its own handle"));
    }
    let name = name.trim();
    super::claim::check_session_name(name)?;
    let siblings = tx.runs(&RunQuery {
        session_id: run.session_id.clone(),
        states: ExecState::ALL.to_vec(),
        ..Default::default()
    })?;
    for sibling in siblings.iter().filter(|sibling| sibling.id != run.id && sibling.agent_id.is_some()) {
        if agent_name_among(tx, sibling, &siblings)?.eq_ignore_ascii_case(name)
            || super::msg::agent_part(sibling).eq_ignore_ascii_case(name)
            || role(sibling).eq_ignore_ascii_case(name)
        {
            return Err(Error::refused("another subagent already uses that handle"));
        }
    }
    tx.set_meta(&format!("run.agent_name.{}", run.id), name)?;
    run_name(tx, run)
}

/// How people name a run: its session (`Kaze`) for the session's own run, `Kaze/builder-1` for a subagent.
pub fn run_name(r: &dyn Reader, run: &Run) -> Result<String> {
    let session = match &run.session_id {
        Some(id) => {
            r.session(id)?.map(|s| super::msg::session_label(&s)).unwrap_or_else(|| id.chars().take(8).collect())
        }
        None => return Ok(role(run)),
    };
    if run.kind == RunKind::Session {
        return Ok(session);
    }
    Ok(format!("{session}/{}", agent_name(r, run)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_free_word_then_a_numbered_one() {
        let first = session_name(&[], "5f0c8a2e");
        assert!(WORDS.contains(&first.as_str()));
        assert_ne!(session_name(std::slice::from_ref(&first), "5f0c8a2e"), first, "never a live name");
        let all: Vec<String> = WORDS.iter().map(|w| w.to_string()).collect();
        let next = session_name(&all, "x");
        assert!(next.ends_with("-2"), "{next}");
        assert!(!all.contains(&next));
    }
}
