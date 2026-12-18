//! An item's Activity in plain words: its facts (PRs, CI, evidence, decisions, messages, deploys), each stage change
//! with the fact that moved it, and every edit a person or an agent made. Local and shared items read the same words,
//! so every app shows the same Activity.

use std::borrow::Cow;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::Ctx;
use super::feed::{self, FeedFilter, FeedLine};
use crate::clock::Ts;
use crate::contract::HistoryEntry;
use crate::domain::event::ty;
use crate::domain::model::{Event, Stage};
use crate::error::Result;
use crate::store::Reader;

/// An item's timeline reads this many of its newest feed lines.
const LINES: usize = 200;

/// One line of Activity.
#[derive(Debug, PartialEq, Serialize)]
pub struct Entry {
    pub at: Ts,
    pub kind: Kind,
    /// The mark beside it.
    pub tone: Tone,
    pub title: String,
    pub detail: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Fact,
    Edit,
    Stage,
    Message,
}

/// The mark beside a line of Activity or of what moved.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tone {
    Ok,
    Bad,
    Merged,
    Ask,
    Stage,
    Plain,
}

/// A comment on a shared item, as the hub keeps it.
#[derive(Debug, Deserialize)]
pub struct SharedComment {
    pub author: String,
    pub body: String,
    pub at: Ts,
}

/// Every change of an item's fields, newest first, from its events.
pub fn history(events: &[Event]) -> Vec<HistoryEntry> {
    let mut before = serde_json::Map::new();
    let mut history = Vec::new();
    let change = |field: &str, old: Value, new: Value, event: &Event| HistoryEntry {
        field: field.to_owned(),
        old,
        new,
        actor: event.actor_id.clone(),
        at: event.ts,
    };
    for event in events {
        if event.kind == ty::WORK_CREATED {
            if let Some(fields) = event.data.as_object() {
                before.extend(fields.clone());
            }
        } else if event.kind == ty::WORK_EDITED {
            let fields =
                event.data.get("fields").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str);
            for field in fields {
                let changed = &event.data["changes"][field];
                if let Some(new) = changed.get("new").or_else(|| event.data.get(field)) {
                    let prior = before.insert(field.to_owned(), new.clone()).unwrap_or_default();
                    history.push(change(field, changed.get("old").cloned().unwrap_or(prior), new.clone(), event));
                }
            }
        } else if event.kind == ty::WORK_PLANNED && event.data["from"] != event.data["to"] {
            history.push(change("plan", event.data["from"].clone(), event.data["to"].clone(), event));
        } else if event.kind == ty::WORK_STAGE_CHANGED {
            history.push(change("stage", event.data["from"].clone(), event.data["to"].clone(), event));
        }
    }
    history.reverse();
    history
}

/// A local item's Activity, newest first: its feed lines, each stage change saying which fact moved it, and its edits.
/// `events` are the item's own, oldest first, as the store reads them.
pub fn of_work(
    r: &dyn Reader,
    ctx: &Ctx,
    work: &str,
    events: &[Event],
    history: &[HistoryEntry],
) -> Result<Vec<Entry>> {
    let filter = FeedFilter { work: Some(work.into()), limit: Some(LINES), ..Default::default() };
    let mut out = Vec::new();
    for line in feed::lines(r, ctx, &filter)? {
        out.push(match line.kind.as_str() {
            "stage" => stage_entry(r, &line, events)?,
            "room" => {
                Entry { at: line.at, kind: Kind::Message, tone: Tone::Plain, title: line.text.clone(), detail: None }
            }
            _ => {
                Entry { at: line.at, kind: Kind::Fact, tone: fact_tone(&line), title: line.text.clone(), detail: None }
            }
        });
    }
    out.extend(history.iter().filter(|c| c.field != "stage").map(|change| edit_entry(change, ctx.cfg.me.id.trim())));
    out.sort_by(|a, b| b.at.cmp(&a.at));
    Ok(out)
}

/// A shared item's Activity, newest first: its edits, its stage as its linked items' facts moved it, and the
/// comments on it. `title_of` names another shared item, for a change of module.
pub fn of_shared(
    history: &[HistoryEntry],
    comments: &[SharedComment],
    me: &str,
    title_of: impl Fn(&str) -> Option<String>,
) -> Vec<Entry> {
    let mut out: Vec<Entry> = history
        .iter()
        .filter(|change| change.field != "rank")
        .map(|change| match change.field.as_str() {
            "stage" => Entry {
                at: change.at,
                kind: Kind::Stage,
                tone: Tone::Stage,
                title: format!("Stage: {} → {}", stage_value(&change.old), stage_value(&change.new)),
                detail: Some("From a linked item’s facts".into()),
            },
            "parent" => {
                let name = |value: &Value| {
                    value
                        .as_str()
                        .map(|id| title_of(id).unwrap_or_else(|| "another item".into()))
                        .unwrap_or_else(|| "None".into())
                };
                Entry {
                    title: format!("Module: {} → {}", name(&change.old), name(&change.new)),
                    ..edit_entry(change, me)
                }
            }
            _ => edit_entry(change, me),
        })
        .collect();
    out.extend(comments.iter().map(|comment| Entry {
        at: comment.at,
        kind: Kind::Message,
        tone: Tone::Plain,
        title: comment.body.clone(),
        detail: Some(by(&comment.author, me)),
    }));
    out.sort_by(|a, b| b.at.cmp(&a.at));
    out
}

/// The fact that moved an item to its stage, as its panel says it: "when PR #418 opened". Nothing for a fact that
/// says nothing to a person.
pub fn moved_by(kind: &str, pr: Option<i64>) -> Option<String> {
    let pr = pr.map_or_else(|| "a PR".to_owned(), |number| format!("PR #{number}"));
    Some(match kind {
        ty::PR_OPENED | ty::PR_LINKED => format!("when {pr} opened"),
        ty::PR_MERGED => format!("when {pr} merged"),
        ty::PR_CI => format!("when CI reported on {pr}"),
        ty::RUN_STARTED => "when a run started".into(),
        ty::DEPLOY_FINISHED => "when a deploy finished".into(),
        ty::EVIDENCE_ADDED => "when evidence was recorded".into(),
        other if other.starts_with("release.") => "when a release took it".into(),
        _ => return None,
    })
}

/// An edit a person or an agent made. A description is only named: both its versions would fill the page.
fn edit_entry(change: &HistoryEntry, me: &str) -> Entry {
    let field = field_name(&change.field);
    let title = match change.field.as_str() {
        "body_md" | "body" => format!("{field} edited"),
        "horizon" | "plan" => {
            format!("{field}: {} → {}", capitalized(&words(&change.old)), capitalized(&words(&change.new)))
        }
        _ => format!("{field}: {} → {}", words(&change.old), words(&change.new)),
    };
    Entry { at: change.at, kind: Kind::Edit, tone: Tone::Plain, title, detail: Some(by(&change.actor, me)) }
}

fn by(actor: &str, me: &str) -> String {
    match actor {
        actor if actor == me => "By you".to_owned(),
        actor if actor.starts_with("agent:") => "By an agent".to_owned(),
        actor => format!("By {actor}"),
    }
}

/// A stage line with the fact that moved it. The line's first change says where the item came from; its last
/// change, where it went and why.
fn stage_entry(r: &dyn Reader, line: &FeedLine, events: &[Event]) -> Result<Entry> {
    let first = event_at(r, events, line.seq)?.filter(|e| e.kind == ty::WORK_STAGE_CHANGED);
    let last = event_at(r, events, line.upd_seq)?.filter(|e| e.kind == ty::WORK_STAGE_CHANGED);
    let from = first.as_ref().and_then(|e| e.data.get("from")).and_then(Value::as_str).map(stage_name);
    let to = stage_name(&line.verb);
    let title = match from {
        Some(from) => format!("Stage: {from} → {to}"),
        None => format!("Stage: {to}"),
    };
    let cause = match last.as_ref().and_then(|e| e.data.get("cause_seq")).and_then(Value::as_i64) {
        Some(seq) => event_at(r, events, seq)?.map(|cause| cause_words(&cause.kind)),
        None => None,
    };
    let detail = match cause {
        Some(cause) => format!("Because {cause}, by {}", line.who),
        None => format!("By {}", line.who),
    };
    Ok(Entry { at: line.at, kind: Kind::Stage, tone: Tone::Stage, title, detail: Some(detail) })
}

/// The event `seq` names: from the item's own events (oldest first) when it is among them, else read from the store.
fn event_at<'e>(r: &dyn Reader, events: &'e [Event], seq: i64) -> Result<Option<Cow<'e, Event>>> {
    if let Ok(at) = events.binary_search_by_key(&seq, |event| event.seq) {
        return Ok(Some(Cow::Borrowed(&events[at])));
    }
    Ok(r.event(seq)?.filter(|event| event.seq == seq).map(Cow::Owned))
}

fn fact_tone(line: &FeedLine) -> Tone {
    match (line.kind.as_str(), line.verb.as_str(), line.outcome.as_deref()) {
        ("ci", "passed", _) => Tone::Ok,
        ("ci", _, _) => Tone::Bad,
        ("pr", "merged", _) => Tone::Merged,
        ("decision", "asked", _) => Tone::Ask,
        (_, _, Some("ok")) => Tone::Ok,
        (_, _, Some(_)) => Tone::Bad,
        _ => Tone::Plain,
    }
}

/// The fact that moved a stage, in words: "a PR opened", "the PR merged".
fn cause_words(kind: &str) -> String {
    match kind {
        ty::PR_OPENED | ty::PR_LINKED => "a PR opened".into(),
        ty::PR_MERGED => "the PR merged".into(),
        ty::PR_CLOSED => "the PR closed".into(),
        ty::PR_CI => "CI reported".into(),
        ty::RUN_STARTED => "a run started".into(),
        ty::DEPLOY_FINISHED => "a deploy finished".into(),
        ty::EVIDENCE_ADDED => "evidence was recorded".into(),
        ty::WORK_CANCELLED => "it was cancelled".into(),
        other if other.starts_with("release.") => "a release has it".into(),
        other => other.replace(['.', '_'], " "),
    }
}

fn stage_value(value: &Value) -> String {
    value.as_str().map_or_else(|| "None".into(), stage_name)
}

fn stage_name(stage: &str) -> String {
    match stage.parse::<Stage>() {
        Ok(Stage::Planned) => "Planned",
        Ok(Stage::Building) => "Building",
        Ok(Stage::InPr) => "In review",
        Ok(Stage::Merged) => "Merged",
        Ok(Stage::OnQa) => "On QA",
        Ok(Stage::QaVerified) => "Verified",
        Ok(Stage::InProd) => "In prod",
        Ok(Stage::Cancelled) => "Cancelled",
        Err(_) => return stage.replace('_', " "),
    }
    .into()
}

fn field_name(field: &str) -> String {
    match field {
        "horizon" | "plan" => "Plan".into(),
        "body_md" | "body" => "Description".into(),
        "accountable_id" | "assignee" => "Assignee".into(),
        "parent_id" | "parent" => "Module".into(),
        "areas" => "Areas".into(),
        other => capitalized(&other.replace('_', " ")),
    }
}

fn capitalized(text: &str) -> String {
    let mut text = text.to_owned();
    if let Some(first) = text.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    text
}

fn words(value: &Value) -> String {
    let text = match value {
        Value::Null => "none".to_owned(),
        Value::String(s) if s.is_empty() => "none".to_owned(),
        Value::String(s) => s.clone(),
        Value::Array(items) => items.iter().map(words).collect::<Vec<_>>().join(", "),
        other => other.to_string(),
    };
    let short: String = text.chars().take(60).collect();
    if short.len() < text.len() { format!("{short}…") } else { short }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn change(field: &str, old: Value, new: Value, actor: &str) -> HistoryEntry {
        HistoryEntry { field: field.into(), old, new, actor: actor.into(), at: "2026-12-16T12:00:00Z".parse().unwrap() }
    }

    fn event(seq: i64, kind: &str, data: Value) -> Event {
        Event {
            seq,
            id: format!("E{seq}"),
            ts: Ts::from_unix_ms(1_800_000_000_000 + seq * 60_000),
            kind: kind.into(),
            actor_id: "sam".into(),
            session_id: None,
            run_id: None,
            work_id: Some("A-1".into()),
            decision_id: None,
            subject: None,
            outcome: None,
            data,
            source: crate::domain::model::Source::Cli,
            notify: false,
            to_session: None,
            delivered_at: None,
            dedupe: None,
        }
    }

    /// An edit's old value is the one it recorded, else what the item had: its value at creation or its last edit,
    /// else none. A plan change that changes nothing is no change. Newest first.
    #[test]
    fn history_reads_each_change_against_what_came_before() {
        let created = || event(1, ty::WORK_CREATED, json!({"title": "Export", "areas": ["api"]}));
        let cases = [
            (
                "a created field is the baseline",
                vec![created(), event(2, ty::WORK_EDITED, json!({"fields": ["title"], "title": "Export CSV"}))],
                vec![("title", json!("Export"), json!("Export CSV"))],
            ),
            (
                "a recorded old value wins",
                vec![
                    created(),
                    event(
                        2,
                        ty::WORK_EDITED,
                        json!({"fields": ["title"], "changes": {"title": {"old": "Exports", "new": "Export CSV"}}}),
                    ),
                ],
                vec![("title", json!("Exports"), json!("Export CSV"))],
            ),
            (
                "the last edit is the next one's baseline",
                vec![
                    created(),
                    event(2, ty::WORK_EDITED, json!({"fields": ["title"], "changes": {"title": {"new": "B"}}})),
                    event(3, ty::WORK_EDITED, json!({"fields": ["title"], "title": "C"})),
                ],
                vec![("title", json!("B"), json!("C")), ("title", json!("Export"), json!("B"))],
            ),
            (
                "a field never set before was none",
                vec![event(2, ty::WORK_EDITED, json!({"fields": ["risk"], "risk": "high"}))],
                vec![("risk", Value::Null, json!("high"))],
            ),
            (
                "a plan change from a lane to itself is skipped",
                vec![
                    event(2, ty::WORK_PLANNED, json!({"from": "now", "to": "now"})),
                    event(3, ty::WORK_PLANNED, json!({"from": "now", "to": "later"})),
                ],
                vec![("plan", json!("now"), json!("later"))],
            ),
        ];
        for (case, events, want) in cases {
            let got: Vec<(String, Value, Value)> =
                history(&events).into_iter().map(|change| (change.field, change.old, change.new)).collect();
            let want: Vec<(String, Value, Value)> =
                want.into_iter().map(|(field, old, new)| (field.to_owned(), old, new)).collect();
            assert_eq!(got, want, "{case}");
        }
    }

    /// An edited description is named, never printed in full, and an edit says whether an agent or a person made it.
    #[test]
    fn edits_read_in_plain_words() {
        let body = edit_entry(&change("body_md", json!("## Why\n| a | b |"), json!("## Why not"), "agent:main"), "sam");
        assert_eq!((body.title.as_str(), body.detail.as_deref()), ("Description edited", Some("By an agent")));
        let plan = edit_entry(&change("plan", json!("later"), json!("now"), "sam"), "sam");
        assert_eq!((plan.title.as_str(), plan.detail.as_deref()), ("Plan: Later → Now", Some("By you")));
        let person = edit_entry(&change("accountable_id", Value::Null, json!("maya"), "maya"), "sam");
        assert_eq!((person.title.as_str(), person.detail.as_deref()), ("Assignee: none → maya", Some("By maya")));
    }

    #[test]
    fn stages_and_causes_read_as_facts() {
        assert_eq!(stage_name("in_pr"), "In review");
        assert_eq!(stage_name("someday"), "someday");
        assert_eq!(cause_words(ty::PR_MERGED), "the PR merged");
        assert_eq!(field_name("horizon"), "Plan");
        assert_eq!(field_name("risk_level"), "Risk level");
        assert_eq!(words(&json!(["a", "b"])), "a, b");
        assert_eq!(words(&Value::Null), "none");
        assert_eq!(moved_by(ty::PR_OPENED, Some(418)).as_deref(), Some("when PR #418 opened"));
        assert_eq!(moved_by("work.edited", None), None);
    }

    /// A shared item reads the same words as a local one: its rank moves stay out, its stage comes from its linked
    /// items, a module is named by its title, and comments are messages, newest first.
    #[test]
    fn a_shared_item_reads_like_a_local_one() {
        let history = [
            change("rank", json!(1), json!(2), "sam"),
            change("stage", json!("building"), json!("in_pr"), "hub"),
            HistoryEntry {
                at: "2026-12-16T13:00:00Z".parse().unwrap(),
                ..change("parent", Value::Null, json!("S-7"), "maya")
            },
        ];
        let comments = [SharedComment {
            author: "sam".into(),
            body: "Looks right".into(),
            at: "2026-12-16T14:00:00Z".parse().unwrap(),
        }];
        let entries = of_shared(&history, &comments, "sam", |id| (id == "S-7").then(|| "Checkout".to_owned()));
        let lines: Vec<(Kind, &str, Option<&str>)> =
            entries.iter().map(|e| (e.kind, e.title.as_str(), e.detail.as_deref())).collect();
        assert_eq!(
            lines,
            [
                (Kind::Message, "Looks right", Some("By you")),
                (Kind::Edit, "Module: None → Checkout", Some("By maya")),
                (Kind::Stage, "Stage: Building → In review", Some("From a linked item’s facts")),
            ]
        );
    }
}
