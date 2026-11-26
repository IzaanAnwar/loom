//! Names the room gives its members: a session that starts unnamed gets a short word from nature, myth and the
//! elements (never a character's name), unique among live sessions; a subagent is `<session>/<role>-<n>`.

use crate::domain::model::{ExecState, Run, RunKind};
use crate::error::Result;
use crate::store::{Reader, RunQuery};

const WORDS: &[&str] = &[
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
    Ok(agent_name_among(run, &all))
}

/// `agent_name` from every run of the run's session, read once for all of its agents (CER-566).
pub fn agent_name_among(run: &Run, session_runs: &[Run]) -> String {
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
