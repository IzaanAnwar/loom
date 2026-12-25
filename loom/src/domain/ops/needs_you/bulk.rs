//! Approve in bulk: "Merge 8 ready PRs", "Approve Kai's 4 gates". One Touch ID covers exactly the listed rows at
//! the heads shown; if any of them changed since, nothing is done and the owner looks again.

use serde::{Deserialize, Serialize};

use super::{ANSWER_OP, MERGE_OP, Row, RowKind, RowState};
use crate::clock::Ts;
use crate::config::Config;
use crate::domain::model::DecisionState;
use crate::domain::ops::{decide, proven};
use crate::error::{Error, Result};
use crate::owner::Act;
use crate::store::Reader;

/// The operation a bulk button calls (`{kind, items: [{id, head}]}`).
pub const BATCH_OP: &str = "needs_you.batch";
/// The most rows one Touch ID covers.
const BATCH_MAX: usize = 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BulkKind {
    /// Ready PRs, each merged at its head.
    Merge,
    /// Gates, each approved.
    Approve,
}

/// One bulk button and exactly what it covers.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Bulk {
    pub label: String,
    pub kind: BulkKind,
    pub items: Vec<BulkItem>,
}

/// A row a bulk act covers: a PR url or a gate's id, at the head the owner was shown.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BulkItem {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub what: String,
}

/// The bulk buttons for `rows`: every ready PR to merge, and each asker's gates to approve, two or more at a time.
pub(super) fn groups(r: &dyn Reader, rows: &[Row]) -> Result<Vec<Bulk>> {
    let mut all: Vec<&Row> = Vec::new();
    fn walk<'a>(rows: &'a [Row], all: &mut Vec<&'a Row>) {
        for row in rows {
            all.push(row);
            walk(&row.under, all);
            walk(&row.same, all);
        }
    }
    walk(rows, &mut all);
    let ready = |row: &&&Row| row.state == RowState::Ready && !row.stale;
    let mut out = Vec::new();
    let merges: Vec<BulkItem> = all
        .iter()
        .filter(ready)
        .filter_map(|row| {
            let merge = row.actions.iter().find(|a| a.op == MERGE_OP)?;
            let id = merge.args["pr"].as_str()?.to_string();
            Some(BulkItem { id, head: merge.args["head"].as_str().map(str::to_string), what: row.what.clone() })
        })
        .collect();
    if merges.len() >= 2 {
        out.push(Bulk { label: format!("Merge {} ready PRs", merges.len()), kind: BulkKind::Merge, items: merges });
    }
    let mut by_asker: Vec<(Option<String>, Vec<BulkItem>)> = Vec::new();
    for row in all.iter().filter(ready).filter(|row| row.kind == RowKind::Gate) {
        let Some(d) = r.decision(&row.id)? else { continue };
        if approve_option(&d).is_none() || !row.actions.iter().any(|a| a.op == ANSWER_OP) {
            continue;
        }
        let (_, head) = proven::gate_prompt(r, &d)?;
        let item = BulkItem { id: d.id.clone(), head, what: row.what.clone() };
        let asker = row.asker.clone();
        match by_asker.iter_mut().find(|(a, _)| *a == asker) {
            Some((_, items)) => items.push(item),
            None => by_asker.push((asker, vec![item])),
        }
    }
    for (asker, items) in by_asker.into_iter().filter(|(_, items)| items.len() >= 2) {
        let label = match asker {
            Some(name) => format!("Approve {name}'s {} gates", items.len()),
            None => format!("Approve {} gates", items.len()),
        };
        out.push(Bulk { label, kind: BulkKind::Approve, items });
    }
    Ok(out)
}

/// The option that approves gate `d`.
fn approve_option(d: &crate::domain::model::Decision) -> Option<String> {
    let options: Vec<String> = match d.options.is_empty() {
        true => vec!["Approve".into()],
        false => d.options.clone(),
    };
    options.into_iter().find(|o| decide::gate_approves(d.kind, &d.options, o))
}

/// A gate a batch approves, as checked: its id, the answer that approves it, and the words and head its owner
/// proof binds.
#[derive(Clone, Debug)]
pub struct CheckedGate {
    pub id: String,
    pub answer: String,
    pub prompt: String,
    pub head: Option<String>,
}

/// What one Touch ID confirms for a batch: the words listing every row, the act's kind, and each gate as checked.
#[derive(Clone, Debug)]
pub struct Batch {
    pub words: String,
    pub act: Act,
    pub gates: Vec<CheckedGate>,
}

/// Checks a batch the owner pressed: every item is still ready and at the head he was shown, else nothing is done.
pub fn batch_words(r: &dyn Reader, cfg: &Config, now: Ts, kind: BulkKind, items: &[BulkItem]) -> Result<Batch> {
    if items.is_empty() || items.len() > BATCH_MAX {
        return Err(Error::usage(format!("a batch covers 1 to {BATCH_MAX} rows")));
    }
    let mut seen = std::collections::BTreeSet::new();
    if !items.iter().all(|i| seen.insert(i.id.as_str())) {
        return Err(Error::usage("a batch names each row once"));
    }
    let mut lines = Vec::new();
    match kind {
        BulkKind::Merge => {
            for item in items {
                let head = item.head.as_deref().unwrap_or_default();
                lines.push(super::merge_words(r, cfg, now, &item.id, head)?);
            }
            let words = format!("Merge {} PRs: {}", items.len(), lines.join("; "));
            Ok(Batch { words, act: Act::Merge, gates: Vec::new() })
        }
        BulkKind::Approve => {
            let mut gates = Vec::new();
            let mut act = Act::Ordinary;
            for item in items {
                let d = r.decision(&item.id)?.ok_or_else(|| Error::not_found("decision", &item.id))?;
                if d.state != DecisionState::Open || d.gate_for.is_none() {
                    return Err(Error::refused(format!("{} is no open gate: look at Needs you again", d.id)));
                }
                if super::held(r, &d.id)?.is_some() {
                    return Err(Error::refused(format!("{} is on hold", d.id)));
                }
                let answer = approve_option(&d).ok_or_else(|| Error::refused(format!("{} has no Approve", d.id)))?;
                let (prompt, head) = proven::gate_prompt(r, &d)?;
                if head != item.head {
                    return Err(Error::refused(format!("{} moved since Needs you showed it: look at it again", d.id)));
                }
                if Act::of_gate(d.gate_for).critical() {
                    act = Act::of_gate(d.gate_for);
                }
                lines.push(prompt.clone());
                gates.push(CheckedGate { id: d.id.clone(), answer, prompt, head });
            }
            let words = format!("Approve {} gates: {}", items.len(), lines.join("; "));
            Ok(Batch { words, act, gates })
        }
    }
}
