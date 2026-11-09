//! `import owner-needs`: the old owner-needs.sh queues into decisions, keeping choices, replies and `since`.
//! An item the owner already answered is history: it comes in answered and done, so it doesn't sit in every
//! session's context.

use std::path::{Path, PathBuf};

use serde::Deserialize;

use super::{ImportReport, at, importer};
use crate::clock::Ts;
use crate::domain::input::DecisionAsk;
use crate::domain::model::{DecisionKind, DecisionState, GateFor};
use crate::domain::ops::{Ctx, decide};
use crate::error::{Error, Result};
use crate::store::{DecisionQuery, Tx};

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub id: String,
    #[serde(default)]
    pub kind: Option<String>,
    pub what: String,
    #[serde(default)]
    pub ask: String,
    #[serde(default)]
    pub unblocks: String,
    pub since: Ts,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default)]
    pub gate: bool,
    #[serde(default)]
    pub choice: Option<String>,
    #[serde(default)]
    pub chosen_at: Option<Ts>,
    #[serde(default)]
    pub reply: Option<String>,
    #[serde(default)]
    pub replied_at: Option<Ts>,
    #[serde(default)]
    pub pr: Option<String>,
}

pub struct Queue {
    pub path: PathBuf,
    pub items: Vec<Item>,
}

/// Each `--file` (must exist), then `<dir>/.claude/owner-needs.json` and `<dir>/*/.claude/owner-needs.json`
/// for each `--scan` dir.
pub fn load(files: &[PathBuf], scan: &[PathBuf]) -> Result<Vec<Queue>> {
    let mut paths: Vec<PathBuf> = files.to_vec();
    for dir in scan {
        let mut found = vec![dir.join(".claude/owner-needs.json")];
        for entry in std::fs::read_dir(dir).map_err(|e| Error::usage(format!("--scan {}: {e}", dir.display())))? {
            found.push(entry?.path().join(".claude/owner-needs.json"));
        }
        found.sort();
        paths.extend(found.into_iter().filter(|p| p.is_file()));
    }
    if paths.is_empty() {
        return Err(Error::usage("name a queue with --file or a directory with --scan"));
    }
    paths.iter().map(|p| read(p)).collect()
}

fn read(path: &Path) -> Result<Queue> {
    let text = std::fs::read_to_string(path).map_err(|e| Error::usage(format!("{}: {e}", path.display())))?;
    let items = if text.trim().is_empty() {
        Vec::new()
    } else {
        serde_json::from_str(&text).map_err(|e| Error::usage(format!("{}: {e}", path.display())))?
    };
    Ok(Queue { path: path.to_path_buf(), items })
}

pub fn map(item: &Item) -> DecisionAsk {
    let note = item.kind.as_deref() == Some("note");
    let kind = if note {
        DecisionKind::Note
    } else if !item.options.is_empty() {
        DecisionKind::Decision
    } else {
        DecisionKind::Command
    };
    let or = |s: &str, fallback: &str| if s.trim().is_empty() { fallback.to_string() } else { s.to_string() };
    DecisionAsk {
        kind,
        what: item.what.clone(),
        ask: if note {
            item.pr.clone().unwrap_or_else(|| "Act on this note, then mark it done".to_string())
        } else {
            or(&item.ask, "(not recorded)")
        },
        unblocks: if note { "the agent the note is for".to_string() } else { or(&item.unblocks, "(not recorded)") },
        options: item.options.clone(),
        gate_for: item.gate.then_some(GateFor::Merge),
        work_id: None,
    }
}

/// The owner's answer: the choice, the reply, or both on two lines.
pub fn answer(item: &Item) -> Option<(String, Option<Ts>)> {
    match (&item.choice, &item.reply) {
        (Some(c), Some(r)) => Some((format!("{c}\n{r}"), item.replied_at.max(item.chosen_at))),
        (Some(c), None) => Some((c.clone(), item.chosen_at)),
        (None, Some(r)) => Some((r.clone(), item.replied_at)),
        (None, None) => None,
    }
}

pub fn apply(tx: &mut dyn Tx, ctx: &Ctx, queues: &[Queue]) -> Result<ImportReport> {
    let mut report = ImportReport::new("owner_needs");
    let me = importer(ctx);
    let all = DecisionQuery { states: DecisionState::ALL.to_vec(), ..Default::default() };
    for q in queues {
        for item in &q.items {
            let ask = map(item);
            let existing = tx.decisions(&all)?.into_iter().find(|d| d.what == ask.what && d.opened_at == item.since);
            if let Some(d) = existing {
                report.unchanged.push(d.id);
                continue;
            }
            if item.gate {
                report.warnings.push(format!("{} ({}): gate imported as a merge gate", item.id, q.path.display()));
            }
            let d = decide::ask(tx, &at(ctx, &me, item.since), &ask)?;
            if let Some((text, when)) = answer(item) {
                let at_answer = at(ctx, &me, when.unwrap_or(ctx.now));
                decide::answer(tx, &at_answer, &d.id, &text)?;
                decide::done(tx, &at_answer, &d.id)?;
            }
            report.created.push(d.id);
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(json: &str) -> Item {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn kinds_and_answers() {
        let q = item(
            r#"{"id":"1","what":"Pick a date","ask":"Which day?","unblocks":"WI-5","since":"2026-11-02T10:00:00Z",
                        "options":["Mon","Tue"],"choice":"Tue","chosenAt":"2026-11-02T11:00:00Z"}"#,
        );
        assert_eq!(map(&q).kind, DecisionKind::Decision);
        assert_eq!(answer(&q).unwrap().0, "Tue");

        let c = item(
            r#"{"id":"2","what":"Restart","ask":"quit and reopen","unblocks":"the band","since":"2026-11-02T10:00:00Z",
                        "reply":"later","repliedAt":"2026-11-02T12:00:00Z","gate":true}"#,
        );
        let a = map(&c);
        assert_eq!((a.kind, a.gate_for), (DecisionKind::Command, Some(GateFor::Merge)));
        assert_eq!(answer(&c).unwrap(), ("later".to_string(), Some("2026-11-02T12:00:00Z".parse().unwrap())));

        let n = item(
            r#"{"id":"3","kind":"note","what":"Rename the button","ask":"","unblocks":"","since":"2026-11-02T10:00:00Z",
                        "pr":"https://github.com/acme/x/pull/1"}"#,
        );
        let a = map(&n);
        assert_eq!(a.kind, DecisionKind::Note);
        assert_eq!(a.ask, "https://github.com/acme/x/pull/1");
        assert!(!a.unblocks.is_empty());
        assert!(answer(&n).is_none());
    }
}
