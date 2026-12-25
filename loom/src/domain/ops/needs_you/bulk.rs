//! Approve in bulk: "Merge 8 ready PRs", "Approve Kai's 4 gates", "Approve all 9 gates". One Touch ID covers exactly
//! the listed rows at the heads shown; if any of them moved since, nothing is done and the owner looks again. A gate
//! that is no longer ready is left out, and the words say so.

use serde::{Deserialize, Serialize};

use super::{ANSWER_OP, MERGE_OP, Row, RowKind, RowState};
use crate::clock::Ts;
use crate::config::Config;
use crate::domain::model::DecisionState;
use crate::domain::ops::{Ctx, decide, emit, proven};
use crate::error::{Error, Result};
use crate::owner::Act;
use crate::store::{Reader, Tx};

/// The operation a bulk button calls (`{kind, items: [{id, head}]}`).
pub const BATCH_OP: &str = "needs_you.batch";
/// The most rows one Touch ID covers.
pub const BATCH_MAX: usize = 20;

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

/// A row a bulk act covers: a PR url or a gate's id, at the head the owner was shown, with the PR or tag it is about
/// and its full title so the expanded bar shows exactly what one Touch ID covers.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BulkItem {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub what: String,
}

/// The bulk buttons for `rows`: every ready PR to merge, each asker's gates to approve, and every ready gate when
/// they come from more than one asker; two or more at a time and at most `BATCH_MAX` a button.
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
    let mut merges = Vec::new();
    for row in all.iter().filter(ready) {
        let Some(merge) = row.actions.iter().find(|a| a.op == MERGE_OP) else { continue };
        let Some(id) = merge.args["pr"].as_str() else { continue };
        let title = r.pr(id)?.and_then(|p| p.title).unwrap_or_else(|| row.what.clone());
        let subject = Some(short_pr(id));
        merges.push(BulkItem {
            id: id.into(),
            head: merge.args["head"].as_str().map(str::to_string),
            subject,
            what: title,
        });
    }
    push_split(&mut out, BulkKind::Merge, |n| format!("Merge {n} ready PRs"), merges);
    let mut by_asker: Vec<(Option<String>, Vec<BulkItem>)> = Vec::new();
    for row in all.iter().filter(ready).filter(|row| row.kind == RowKind::Gate) {
        let Some(d) = r.decision(&row.id)? else { continue };
        if approve_option(&d).is_none() || !row.actions.iter().any(|a| a.op == ANSWER_OP) {
            continue;
        }
        let (_, head) = proven::gate_prompt(r, &d)?;
        let subject = row.pr_url.as_deref().map(short_pr).or_else(|| row.subjects.first().cloned());
        let what = d.what.lines().next().unwrap_or_default().trim().to_string();
        let item = BulkItem { id: d.id.clone(), head, subject, what };
        let asker = row.asker.clone();
        match by_asker.iter_mut().find(|(a, _)| *a == asker) {
            Some((_, items)) => items.push(item),
            None => by_asker.push((asker, vec![item])),
        }
    }
    let every: Vec<BulkItem> = by_asker.iter().flat_map(|(_, items)| items.clone()).collect();
    let askers = by_asker.len();
    for (asker, items) in by_asker {
        let label = |n: usize| match &asker {
            Some(name) => format!("Approve {name}'s {n} gates"),
            None => format!("Approve {n} gates"),
        };
        push_split(&mut out, BulkKind::Approve, label, items);
    }
    if askers > 1 {
        let total = every.len();
        let label = |n: usize| match n == total {
            true => format!("Approve all {total} gates"),
            false => format!("Approve {n} of all {total} gates"),
        };
        push_split(&mut out, BulkKind::Approve, label, every);
    }
    Ok(out)
}

/// Adds `items` as buttons of at most `BATCH_MAX` rows each ("… (1 of 2)" when split); fewer than two make none.
fn push_split(out: &mut Vec<Bulk>, kind: BulkKind, label: impl Fn(usize) -> String, items: Vec<BulkItem>) {
    if items.len() < 2 {
        return;
    }
    let parts = items.len().div_ceil(BATCH_MAX);
    for (i, chunk) in items.chunks(BATCH_MAX).enumerate() {
        let label = match parts {
            1 => label(chunk.len()),
            _ => format!("{} ({} of {parts})", label(chunk.len()), i + 1),
        };
        out.push(Bulk { label, kind, items: chunk.to_vec() });
    }
}

/// "repo#12" for a PR url, else the url.
fn short_pr(url: &str) -> String {
    match crate::gh::parse_pr_url(url) {
        Ok((_, name, number)) => format!("{name}#{number}"),
        Err(_) => url.to_string(),
    }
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

/// Checks a batch the owner pressed: every PR is still ready and at the head he was shown, else nothing is done. A
/// gate that is no longer ready (answered, held, stale or waiting) is left out and named in the words; a gate that
/// moved stops the batch.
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
            let list = super::list(r, cfg, now)?;
            for item in items {
                let head = item.head.as_deref().unwrap_or_default();
                let (label, title, base, at) = super::button::merge_checked(r, cfg, &list, &item.id, head)?;
                lines.push(line(&format!("{label} into {base}"), &at, &title));
            }
            Ok(Batch { words: listed("Merge", "PRs", &lines), act: Act::Merge, gates: Vec::new() })
        }
        BulkKind::Approve => {
            let list = super::list(r, cfg, now)?;
            let mut gates = Vec::new();
            let mut left_out = Vec::new();
            let mut act = Act::Batch;
            for item in items {
                let (d, answer) = match still_ready(r, &list, &item.id)? {
                    Ok(ready) => ready,
                    Err(why) => {
                        left_out.push(format!("{} ({why})", super::proven_words(&item.id)));
                        continue;
                    }
                };
                let (prompt, head) = proven::gate_prompt(r, &d)?;
                if head != item.head {
                    return Err(Error::refused(format!("{} moved since Needs you showed it: look at it again", d.id)));
                }
                if Act::of_gate(d.gate_for).critical() {
                    act = Act::of_gate(d.gate_for);
                }
                let gate = d.gate_for.map(|g| g.to_string()).unwrap_or_default();
                let on = gate_on(r, &d)?.map(|s| format!(" {s}")).unwrap_or_default();
                let title = d.what.lines().next().unwrap_or_default();
                lines.push(line(&format!("{} {gate} gate{on}", d.id), head.as_deref().unwrap_or_default(), title));
                gates.push(CheckedGate { id: d.id.clone(), answer, prompt, head });
            }
            if gates.is_empty() {
                return Err(Error::refused(format!(
                    "none of these gates is still ready: {}; look at Needs you again",
                    left_out.join(", ")
                )));
            }
            let mut words = listed("Approve", "gates", &lines);
            if !left_out.is_empty() {
                words.push_str(&format!("\nLeft out, no longer ready: {}", left_out.join(", ")));
            }
            Ok(Batch { words, act, gates })
        }
    }
}

/// Gate `id` as a batch may approve it, with the answer that approves it; else why it is left out.
fn still_ready(
    r: &dyn Reader,
    list: &super::NeedsYou,
    id: &str,
) -> Result<std::result::Result<(crate::domain::model::Decision, String), String>> {
    let Some(d) = r.decision(id)? else { return Ok(Err("gone".into())) };
    if d.state != DecisionState::Open {
        return Ok(Err(d.state.to_string()));
    }
    if d.gate_for.is_none() {
        return Ok(Err("not a gate".into()));
    }
    if super::held(r, id)?.is_some() {
        return Ok(Err("on hold".into()));
    }
    if list.stale.iter().any(|row| row.id == id) || list.flat().any(|row| row.id == id && row.stale) {
        return Ok(Err("stale".into()));
    }
    if !list.flat().any(|row| row.id == id && row.state == RowState::Ready) {
        return Ok(Err("not ready".into()));
    }
    match approve_option(&d) {
        Some(answer) => Ok(Ok((d, answer))),
        None => Ok(Err("no Approve".into())),
    }
}

/// The PR a gate is for, as "repo#12".
fn gate_on(r: &dyn Reader, d: &crate::domain::model::Decision) -> Result<Option<String>> {
    let pr = crate::domain::ops::gate::pr_of(&d.unblocks).map(|u| r.pr(u)).transpose()?.flatten();
    Ok(pr.map(|p| short_pr(&p.url)))
}

/// One row of a batch's words, short enough that twenty fit one system check: what it is, its head, its title.
fn line(what: &str, head: &str, title: &str) -> String {
    let at = match head.is_empty() {
        true => String::new(),
        false => format!(" at {}", crate::domain::ops::gate::short(head)),
    };
    super::proven_words(&format!("{what}{at}: {}", super::rows::one_line(title, 48)))
}

/// "Approve 3 gates:" and one line per row, so the system check names every row it covers.
fn listed(verb: &str, what: &str, lines: &[String]) -> String {
    let rows: Vec<String> = lines.iter().map(|l| format!("- {l}")).collect();
    format!("{verb} {} {what}:\n{}", lines.len(), rows.join("\n"))
}

/// The owner confirmed a batch (`{kind, words, ids}`): the exact words his one system check showed.
pub const BATCH_EVENT: &str = "needs_you.batched";

/// Records the words the owner confirmed for a batch and the rows it covers.
pub fn batched(tx: &mut dyn Tx, ctx: &Ctx, kind: BulkKind, words: &str, ids: &[String]) -> Result<()> {
    emit(tx, ctx, ctx.event(BATCH_EVENT).data(serde_json::json!({"kind": kind, "words": words, "ids": ids})))
        .map(|_| ())
}
