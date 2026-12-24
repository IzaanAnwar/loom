//! The order: prod and security first, then the rows that hold up the most items, PRs and sessions, then the quickest.
//! A row that waits on another row sits under it, and the row it waits on counts what waits behind it too. Held rows
//! come last: nothing can be done on them now.

use std::cmp::Reverse;
use std::collections::BTreeMap;

use super::rows::Facts;
use super::{NeedsYou, Row, RowKind, RowState, Stakes};
use crate::config::Config;
use crate::domain::item_key::ItemKeys;
use crate::domain::model::*;
use crate::domain::ops::{proof, question};
use crate::error::Result;
use crate::store::{PrQuery, Reader};

/// Words that put prod at stake: whole words, or the start of one with a `*`.
const PROD_WORDS: [&str; 7] = ["prod", "production", "outage", "incident", "hotfix", "downtime", "rollback"];
const SECURITY_WORDS: [&str; 9] =
    ["security", "vulnerab*", "cve*", "exploit*", "advisory", "xss", "csrf", "breach*", "leak*"];

fn names(text: &str, words: &[&str]) -> bool {
    let lower = text.to_lowercase();
    lower.split(|c: char| !(c.is_alphanumeric() || c == '-')).filter(|w| !w.is_empty()).any(|w| {
        words.iter().any(|p| match p.strip_suffix('*') {
            Some(stem) => w.starts_with(stem),
            None => w == *p,
        })
    })
}

/// What is at stake in a text: prod, security, or neither.
pub fn stakes_of(text: &str) -> Stakes {
    if names(text, &PROD_WORDS) {
        Stakes::Prod
    } else if names(text, &SECURITY_WORDS) {
        Stakes::Security
    } else {
        Stakes::Normal
    }
}

/// A row's stakes: its gate (release and prod), its own words, and the titles of the items waiting on it.
fn row_stakes(r: &dyn Reader, facts: &Facts, row: &Row) -> Result<Stakes> {
    if let Some(d) = row.id.starts_with("D-").then(|| r.decision(&row.id)).transpose()?.flatten()
        && matches!(d.gate_for, Some(GateFor::Release | GateFor::Prod))
    {
        return Ok(Stakes::Prod);
    }
    let titles = row.waiting.items.iter().filter_map(|id| facts.works.get(id)).map(|w| w.title.as_str());
    let text: Vec<&str> = [row.what.as_str(), row.unblocks.as_str()].into_iter().chain(titles).collect();
    Ok(stakes_of(&text.join("\n")))
}

fn counted(n: usize, what: &str) -> String {
    match n {
        1 => format!("1 {what} waits"),
        n => format!("{n} {what}s wait"),
    }
}

/// What happens while a row waits, when its asker didn't say: what stays blocked.
fn waits_text(facts: &Facts, row: &Row) -> String {
    let named = |id: &String| match facts.works.get(id) {
        Some(w) => format!("{id} ({})", super::rows::one_line(&w.title, 60)),
        None => id.clone(),
    };
    let w = &row.waiting;
    let mut parts = Vec::new();
    let shown: Vec<String> = w.items.iter().take(2).map(named).collect();
    match w.items.len() {
        0 => {}
        1 => parts.push(format!("{} stays blocked", shown[0])),
        2 => parts.push(format!("{} stay blocked", shown.join(" and "))),
        n => parts.push(format!("{} and {} more items stay blocked", shown.join(", "), n - 2)),
    }
    if !w.prs.is_empty() {
        parts.push(counted(w.prs.len(), "PR"));
    }
    if !w.sessions.is_empty() {
        parts.push(counted(w.sessions.len(), "session"));
    }
    match parts.is_empty() {
        true => "nothing else waits on it".to_string(),
        false => parts.join("; "),
    }
}

/// The open items `row`'s own item is blocked by or ordered after.
fn befores(facts: &Facts, row: &Row) -> Vec<String> {
    let Some(w) = row.work_id.as_deref().and_then(|w| facts.works.get(w)) else { return Vec::new() };
    w.blocked_reasons
        .iter()
        .filter_map(|b| match b {
            BlockReason::Dep { work_id, .. } | BlockReason::After { work_id, .. } => Some(work_id.clone()),
            _ => None,
        })
        .collect()
}

/// The row `row` waits on, if another row stands before it: the decision it follows, the row of an item its own item
/// waits on, the PR its PR is stacked on, or a PR or item its PR body says it needs.
fn parent_of(
    r: &dyn Reader,
    cfg: &Config,
    keys: &ItemKeys,
    facts: &Facts,
    row: &Row,
    all: &[Row],
) -> Result<Option<String>> {
    let other = |pick: &dyn Fn(&Row) -> bool| all.iter().find(|o| o.id != row.id && pick(o)).map(|o| o.id.clone());
    if row.id.starts_with("D-") {
        let follows = question::brief(r, &row.id)?.follows;
        if let Some(p) = other(&|o| follows.contains(&o.id)) {
            return Ok(Some(p));
        }
    }
    let befores = befores(facts, row);
    // A merge row of an item stands for it first; a decision on it next.
    for merge_first in [true, false] {
        let found = other(&|o| {
            (!merge_first || o.kind == RowKind::Merge) && o.work_id.as_ref().is_some_and(|w| befores.contains(w))
        });
        if found.is_some() {
            return Ok(found);
        }
    }
    let pr = match (row.kind, row.pr_url.as_deref()) {
        (RowKind::Merge, Some(url)) => r.pr(url)?,
        _ => None,
    };
    let Some(pr) = pr else { return Ok(None) };
    if let Some(base) = pr.base.as_deref() {
        let q = PrQuery {
            states: vec![PrState::Open, PrState::Draft],
            branch: Some(base.to_string()),
            ..Default::default()
        };
        let below: Vec<String> = r.prs(&q)?.into_iter().filter(|p| p.repo == pr.repo).map(|p| p.url).collect();
        if let Some(p) = other(&|o| o.pr_url.as_ref().is_some_and(|u| below.contains(u))) {
            return Ok(Some(p));
        }
    }
    let body = match pr.work_id.as_deref() {
        Some(w) => r.thread(w)?.into_iter().find(|t| t.kind == ThreadKind::PrBody && t.parent == pr.url),
        None => None,
    };
    let needs: Vec<String> = body.map(|b| proof::needs(&b.body_md, keys)).unwrap_or_default();
    let urls: Vec<String> = needs.iter().filter_map(|n| proof::pr_url(cfg, n)).collect();
    Ok(other(&|o| {
        o.pr_url.as_ref().is_some_and(|u| urls.contains(u)) || o.work_id.as_ref().is_some_and(|w| needs.contains(w))
    }))
}

/// The root a row ends under: its parent's root. None when it stands on its own, or when the chain loops.
fn root_of(id: &str, parents: &BTreeMap<String, String>) -> Option<String> {
    let mut at = parents.get(id)?.clone();
    let mut steps = 0;
    while let Some(next) = parents.get(&at) {
        if next == id || steps > parents.len() {
            return None;
        }
        at = next.clone();
        steps += 1;
    }
    Some(at)
}

/// The sort key: rows the owner can act on before held and not-ready ones, prod then security, most waiting, quickest, oldest.
fn key(row: &Row) -> (bool, Stakes, Reverse<usize>, u32, Option<crate::clock::Ts>, String) {
    (
        matches!(row.state, RowState::OnHold | RowState::NotReady),
        row.stakes,
        Reverse(row.waiting.weight()),
        row.minutes.unwrap_or(u32::MAX),
        row.opened_at,
        row.id.clone(),
    )
}

/// Sorts `rows`, nests those that wait on another under it, and fills each row's stakes and its "if it waits".
pub(super) fn arrange(r: &dyn Reader, cfg: &Config, facts: &Facts, mut rows: Vec<Row>) -> Result<NeedsYou> {
    let keys = ItemKeys::load(cfg, r)?;
    let mut parents = BTreeMap::new();
    for row in &rows {
        if let Some(p) = parent_of(r, cfg, &keys, facts, row, &rows)? {
            parents.insert(row.id.clone(), p);
        }
    }
    for row in &mut rows {
        row.stakes = row_stakes(r, facts, row)?;
        if row.if_waits.trim().is_empty() {
            row.if_waits = waits_text(facts, row);
        }
    }
    let (mut tops, mut nested): (Vec<Row>, Vec<(String, Row)>) = (Vec::new(), Vec::new());
    for mut row in rows {
        match root_of(&row.id, &parents) {
            Some(root) => {
                row.after = parents.get(&row.id).cloned();
                nested.push((root, row));
            }
            None => tops.push(row),
        }
    }
    for (root, child) in nested {
        match tops.iter_mut().find(|t| t.id == root) {
            Some(top) => {
                top.waiting.absorb(&child.waiting);
                top.stakes = top.stakes.min(child.stakes);
                top.under.push(child);
            }
            None => tops.push(child),
        }
    }
    for top in &mut tops {
        top.under.sort_by_key(key);
    }
    tops.sort_by_key(key);
    Ok(NeedsYou::from_rows(tops))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prod_and_security_words_are_whole_words_or_stems() {
        assert_eq!(stakes_of("Ship the prod hotfix"), Stakes::Prod);
        assert_eq!(stakes_of("Patch the CVE-2026-1 vulnerability"), Stakes::Security);
        assert_eq!(stakes_of("Pick the product page colour"), Stakes::Normal, "product is not prod");
    }

    #[test]
    fn a_loop_of_parents_nests_nothing() {
        let parents: BTreeMap<String, String> =
            [("a".to_string(), "b".to_string()), ("b".to_string(), "a".to_string())].into();
        assert_eq!(root_of("a", &parents), None);
        let chain: BTreeMap<String, String> =
            [("c".to_string(), "b".to_string()), ("b".to_string(), "a".to_string())].into();
        assert_eq!(root_of("c", &chain).as_deref(), Some("a"));
    }
}
