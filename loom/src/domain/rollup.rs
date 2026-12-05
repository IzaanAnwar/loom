//! CER-574: what one event adds to the rollups (`schema.sql` v22). The store applies these facts in the same write
//! that appends the event, and again for every event when the rollups are rebuilt from the log, so both give the same
//! rows. Only the rules live here; the SQL is the store's.

use serde_json::Value;

use crate::domain::event::ty;
use crate::domain::model::{Event, Source};

/// Event kinds that are a run's own action: what tells a finished command from a running one.
pub const ACTION_KINDS: [&str; 5] = [ty::TOOL_BASH, ty::FILE_CHANGED, ty::GIT_COMMIT, ty::GIT_PUSH, ty::WORKTREE_ADDED];

/// Kind prefixes that say nothing about the work a run does ("last: run.usage" was a usage sample, CER-503), or
/// whose subject is room text (final review F-S3: a desk file's name, a teammate's envelope).
pub const BOOKKEEPING: [&str; 8] = ["msg.", "session.", "claim.", "area.", "run.", "usage.", "artefact.", "team."];

/// Final review F-S3: an event its data marks as a desk's or private never shows as what a run is doing.
fn private(e: &Event) -> bool {
    e.data.get("desk").is_some_and(|d| !d.is_null()) || e.data.get("private").and_then(|p| p.as_bool()) == Some(true)
}

/// Kinds that are no act on an item: bookkeeping and the states and stages loom derives itself.
const NOT_ACTS: [&str; 7] = [
    ty::RUN_USAGE,
    ty::WORK_STATE_CHANGED,
    ty::WORK_STAGE_CHANGED,
    "claim.set",
    "claim.released",
    "hold.set",
    "hold.released",
];

/// Event kinds whose words are searchable as room messages or item history.
const TEXT_KINDS: [&str; 10] = [
    ty::MSG_SENT,
    ty::WORK_CREATED,
    ty::WORK_EDITED,
    ty::WORK_COMMENTED,
    ty::COMMENT_EDITED,
    ty::WORK_HANDOFF,
    ty::DECISION_ASKED,
    ty::DECISION_ANSWERED,
    ty::EVIDENCE_ADDED,
    ty::REPORT_RECORDED,
];

/// The data fields that hold words a person or an agent wrote.
const TEXT_FIELDS: [&str; 12] =
    ["title", "text", "body", "body_md", "what", "ask", "unblocks", "answer", "summary", "note", "reason", "why"];

/// What one event adds to the rollups.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts {
    /// An act on its item by an agent or a person.
    pub acted: bool,
    /// CER-572: a fact on its item as the board's "last fact" counts one (`truth::FACT_KINDS` less `ECHOES`).
    pub fact: bool,
    /// A run's own action (`ACTION_KINDS`).
    pub action: bool,
    /// About the work, not bookkeeping: what a run is doing.
    pub doing: bool,
    /// A tool call, and whether it succeeded.
    pub tool: Option<bool>,
    /// A test run, and whether it passed.
    pub test: Option<bool>,
    pub commit: bool,
    pub message: bool,
    /// The stage an item reached (`work.stage_changed`).
    pub stage: Option<String>,
    /// The stage it left, when the change names one.
    pub from_stage: Option<String>,
    /// The words the search index keeps for it.
    pub text: Option<String>,
}

fn ok(e: &Event) -> bool {
    !matches!(e.outcome.as_deref(), Some("fail" | "failed" | "error"))
}

pub fn facts(e: &Event) -> Facts {
    let kind = e.kind.as_str();
    Facts {
        acted: !matches!(e.source, Source::Sync | Source::Import) && !NOT_ACTS.contains(&kind),
        fact: crate::domain::ops::truth::FACT_KINDS.contains(&kind) && !crate::domain::ops::truth::ECHOES.contains(&kind),
        action: ACTION_KINDS.contains(&kind),
        doing: !BOOKKEEPING.iter().any(|p| kind.starts_with(p)) && !private(e),
        tool: (kind == ty::TOOL_BASH).then(|| ok(e)),
        test: (kind == ty::TEST_RAN).then(|| ok(e)),
        commit: kind == ty::GIT_COMMIT,
        message: kind == ty::MSG_SENT,
        stage: (kind == ty::WORK_STAGE_CHANGED)
            .then(|| e.data.get("to").and_then(Value::as_str).map(str::to_string))
            .flatten(),
        from_stage: (kind == ty::WORK_STAGE_CHANGED)
            .then(|| e.data.get("from").and_then(Value::as_str).map(str::to_string))
            .flatten(),
        text: text(e),
    }
}

/// The words of a message or a piece of item history: its subject and every written field, one per line.
pub fn text(e: &Event) -> Option<String> {
    if !TEXT_KINDS.contains(&e.kind.as_str()) {
        return None;
    }
    let mut parts: Vec<&str> = Vec::new();
    if e.kind != ty::MSG_SENT
        && e.kind != ty::COMMENT_EDITED
        && let Some(s) = e.subject.as_deref()
    {
        parts.push(s);
    }
    for f in TEXT_FIELDS {
        if let Some(s) = e.data.get(f).and_then(Value::as_str) {
            parts.push(s);
        }
    }
    let words = parts.into_iter().map(str::trim).filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n");
    (!words.is_empty()).then_some(words)
}

/// Review PR #106 r2 D-S5: an event that carries a comment's words. A rebuild indexes comments from their stored
/// bodies instead (edits applied, deletes left out), so events written before the text was in the payload count too.
pub fn comment_text(e: &Event) -> bool {
    e.kind == ty::WORK_COMMENTED || e.kind == ty::COMMENT_EDITED
}

/// Review PR #106 r1 D-S5: the comment whose earlier words an event retires from the index: an edit (its new words
/// are indexed in their place) or a delete.
pub fn retires(e: &Event) -> Option<&str> {
    if e.kind != ty::COMMENT_EDITED && e.kind != ty::COMMENT_DELETED {
        return None;
    }
    e.data.get("comment_id").and_then(Value::as_str)
}

/// The inbox row a room message waiting for a session counts in: (session, addressed agent or "", sent by the
/// session itself). None for anything that is no undelivered message.
pub fn inbox_key(e: &Event) -> Option<(String, String, bool)> {
    if e.kind != ty::MSG_RECEIVED || !e.notify || e.delivered_at.is_some() {
        return None;
    }
    let session = e.to_session.clone()?;
    let agent = e.data.get("to_agent").and_then(Value::as_str).unwrap_or_default().to_string();
    let from_self = e.data.get("from_session").and_then(Value::as_str) == Some(session.as_str())
        && e.data.get("from_agent").is_none_or(Value::is_null);
    Some((session, agent, from_self))
}

/// A prefix-safe FTS5 query for what a person typed: each word quoted, the last one a prefix, every word required.
pub fn match_query(words: &str) -> Option<String> {
    let terms: Vec<String> = words
        .split(|c: char| !c.is_alphanumeric() && c != '-' && c != '_')
        .filter(|w| !w.is_empty())
        .map(|w| format!("\"{}\"", w.replace('"', "")))
        .collect();
    let last = terms.len().checked_sub(1)?;
    Some(
        terms
            .iter()
            .enumerate()
            .map(|(i, t)| if i == last { format!("{t}*") } else { t.clone() })
            .collect::<Vec<_>>()
            .join(" "),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ev(kind: &str, data: Value) -> Event {
        Event {
            seq: 1,
            id: "e".into(),
            ts: "2026-11-03T12:00:00Z".parse().unwrap(),
            kind: kind.into(),
            actor_id: "a".into(),
            session_id: None,
            run_id: None,
            work_id: None,
            decision_id: None,
            subject: None,
            outcome: None,
            data,
            source: Source::Hook,
            notify: false,
            to_session: None,
            delivered_at: None,
            dedupe: None,
        }
    }

    #[test]
    fn a_failed_tool_call_is_an_action_about_the_work() {
        let mut e = ev(ty::TOOL_BASH, json!({}));
        e.outcome = Some("fail".into());
        let f = facts(&e);
        assert_eq!((f.action, f.doing, f.acted, f.tool), (true, true, true, Some(false)));
    }

    /// Final review F-S3: a desk file, a team envelope or anything marked private is never a run's "doing".
    #[test]
    fn f_s3_desk_and_private_events_are_never_what_a_run_is_doing() {
        assert!(!facts(&ev(ty::ARTEFACT_ADDED, json!({"name": "plan.md", "desk": "s-1"}))).doing);
        assert!(!facts(&ev("team.held", json!({}))).doing);
        assert!(!facts(&ev(ty::TOOL_BASH, json!({"desk": "s-1"}))).doing);
        assert!(!facts(&ev(ty::TOOL_BASH, json!({"private": true}))).doing);
        assert!(facts(&ev(ty::TOOL_BASH, json!({"desk": null}))).doing);
    }

    #[test]
    fn usage_and_derived_stages_are_no_act_and_sync_never_acts() {
        assert!(!facts(&ev(ty::RUN_USAGE, json!({}))).acted);
        assert!(!facts(&ev(ty::RUN_USAGE, json!({}))).doing);
        let stage = facts(&ev(ty::WORK_STAGE_CHANGED, json!({"to": "in_prod"})));
        assert_eq!((stage.acted, stage.stage.as_deref()), (false, Some("in_prod")));
        let mut synced = ev(ty::PR_OPENED, json!({}));
        synced.source = Source::Sync;
        assert!(!facts(&synced).acted);
    }

    #[test]
    fn messages_and_item_history_keep_their_words() {
        assert_eq!(
            text(&ev(ty::MSG_SENT, json!({"text": " the export is green "}))).as_deref(),
            Some("the export is green")
        );
        let mut c = ev(ty::DECISION_ASKED, json!({"what": "Ship it?", "ask": "yes or no"}));
        c.subject = Some("D-4".into());
        assert_eq!(text(&c).as_deref(), Some("D-4\nShip it?\nyes or no"));
        assert_eq!(text(&ev(ty::TOOL_BASH, json!({"text": "ls"}))), None);
    }

    #[test]
    fn an_undelivered_message_counts_for_its_session_and_agent() {
        let mut e = ev(ty::MSG_RECEIVED, json!({"to_agent": "a1", "from_session": "s1"}));
        e.notify = true;
        assert_eq!(inbox_key(&e), None, "no session yet: held in a mailbox");
        e.to_session = Some("s1".into());
        assert_eq!(inbox_key(&e), Some(("s1".into(), "a1".into(), true)));
        e.delivered_at = Some("2026-11-03T12:01:00Z".parse().unwrap());
        assert_eq!(inbox_key(&e), None);
    }

    #[test]
    fn a_search_quotes_every_word_and_completes_the_last() {
        assert_eq!(match_query("export \"green").as_deref(), Some("\"export\" \"green\"*"));
        assert_eq!(match_query("  "), None);
    }
}
