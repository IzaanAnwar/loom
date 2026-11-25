//! CER-550: an open PR names its item's Jira card, so the GitHub for Jira app links the PR to the card. The app reads
//! keys in a PR's title, branch, commits and description; loom adds one `Jira: KEY` line next to `Work: CER-n` in
//! the description, once per PR and key, only where the key isn't named yet. Through `gh` as the user running
//! `loom serve`, never a comment, and nothing written to Jira itself.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::json;

use crate::domain::event::ty;
use crate::domain::model::*;
use crate::domain::ops::{self, Ctx};
use crate::error::Result;
use crate::store::{EventQuery, PrQuery, Reader, Tx};

/// PRs edited per cycle at most, so a first run over many open PRs spreads out.
const PER_CYCLE: usize = 10;
/// Parents walked up from an item to find the card it belongs to.
const MAX_DEPTH: usize = 8;

#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub url: String,
    pub work_id: String,
    pub keys: Vec<String>,
}

/// The item's own card, or its nearest parent's.
fn card_of(r: &dyn Reader, links: &BTreeMap<String, String>, id: &str) -> Result<Option<String>> {
    let mut cur = Some(id.to_string());
    for _ in 0..MAX_DEPTH {
        let Some(c) = cur else { return Ok(None) };
        if let Some(k) = links.get(&c) {
            return Ok(Some(k.clone()));
        }
        cur = r.work(&c)?.and_then(|w| w.parent_id);
    }
    Ok(None)
}

/// Open PRs whose items have a card the PR hasn't been checked for yet, oldest PR first.
pub fn plan(r: &dyn Reader) -> Result<Vec<Note>> {
    let links: BTreeMap<String, String> =
        crate::jira::map::links(r)?.into_iter().map(|(w, l)| (w, l.key)).collect();
    if links.is_empty() {
        return Ok(Vec::new());
    }
    let done: BTreeSet<(String, String)> = r
        .events(&EventQuery { kinds: vec![ty::PR_JIRA_NOTED.into()], ..Default::default() })?
        .into_iter()
        .filter_map(|e| Some((e.subject?, e.data.get("key")?.as_str()?.to_string())))
        .collect();
    let mut out = Vec::new();
    for pr in r.prs(&PrQuery { states: vec![PrState::Open, PrState::Draft], ..Default::default() })? {
        let Some(work_id) = pr.work_id.clone() else { continue };
        let mut keys = Vec::new();
        for id in std::iter::once(&work_id).chain(&pr.also_work) {
            if let Some(k) = card_of(r, &links, id)?
                && !keys.contains(&k)
                && !done.contains(&(pr.url.clone(), k.clone()))
            {
                keys.push(k);
            }
        }
        if !keys.is_empty() {
            out.push(Note { url: pr.url, work_id, keys });
        }
        if out.len() == PER_CYCLE {
            break;
        }
    }
    Ok(out)
}

/// The description with a `Jira: …` line for each key it doesn't name yet: after its first `Work:` line, else first.
/// None when every key is already there.
pub fn with_keys(body: &str, keys: &[String]) -> Option<String> {
    let missing: Vec<&str> = keys.iter().map(String::as_str).filter(|k| !names(body, k)).collect();
    if missing.is_empty() {
        return None;
    }
    let line = format!("Jira: {}", missing.join(", "));
    let mut lines: Vec<&str> = body.lines().collect();
    match lines.iter().position(|l| l.trim_start().to_ascii_lowercase().starts_with("work:")) {
        Some(i) => lines.insert(i + 1, &line),
        None if body.trim().is_empty() => return Some(line),
        None => {
            lines.insert(0, "");
            lines.insert(0, &line);
        }
    }
    Some(lines.join("\n"))
}

/// `body` names `key` as a whole word (CPING-17 is not named by CPING-171).
fn names(body: &str, key: &str) -> bool {
    body.match_indices(key).any(|(i, _)| {
        let after = body[i + key.len()..].chars().next();
        let before = body[..i].chars().next_back();
        !after.is_some_and(|c| c.is_ascii_alphanumeric()) && !before.is_some_and(|c| c.is_ascii_alphanumeric() || c == '-')
    })
}

/// Reads the description and adds the line when a key is missing. Ok(true) when it edited, Ok(false) when the
/// description already named every key.
pub fn perform(n: &Note, deadline: std::time::Duration) -> std::result::Result<bool, String> {
    let gh = |args: &[&str], stdin: Option<&[u8]>| -> std::result::Result<String, String> {
        match super::cmd::run(args, stdin, deadline) {
            Ok(o) if o.success => Ok(String::from_utf8_lossy(&o.stdout).to_string()),
            Ok(o) => Err(o.stderr),
            Err(f) => Err(f.text(&format!("gh {}", args[..2.min(args.len())].join(" ")))),
        }
    };
    let body = gh(&["pr", "view", &n.url, "--json", "body", "--jq", ".body"], None)?;
    let Some(next) = with_keys(body.trim_end_matches('\n'), &n.keys) else { return Ok(false) };
    gh(&["pr", "edit", &n.url, "--body-file", "-"], Some(next.as_bytes()))?;
    Ok(true)
}

/// One `pr.jira_noted` per key once it is named (by loom or already by its author); a failure is recorded and
/// tried again next cycle.
pub fn record(tx: &mut dyn Tx, ctx: &Ctx, n: &Note, result: &std::result::Result<bool, String>) -> Result<()> {
    for key in &n.keys {
        let ev = match result {
            Ok(added) => ctx
                .event(ty::PR_JIRA_NOTED)
                .work(Some(&n.work_id))
                .subject(n.url.clone())
                .outcome("ok")
                .data(json!({"key": key, "added": added}))
                .dedupe(format!("{}:{}:{key}", ty::PR_JIRA_NOTED, n.url)),
            Err(e) => ctx
                .event(ty::PR_JIRA_NOTE_FAILED)
                .work(Some(&n.work_id))
                .subject(n.url.clone())
                .outcome("fail")
                .data(json!({"key": key, "error": e.chars().take(200).collect::<String>()}))
                .dedupe(format!("{}:{}:{key}:{}", ty::PR_JIRA_NOTE_FAILED, n.url, e.chars().take(80).collect::<String>())),
        };
        ops::emit(tx, ctx, ev)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(k: &[&str]) -> Vec<String> {
        k.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_line_goes_after_work_once() {
        let body = "Work: CER-1\n\nWhat changed.";
        let next = with_keys(body, &keys(&["ENG-7"])).unwrap();
        assert_eq!(next, "Work: CER-1\nJira: ENG-7\n\nWhat changed.");
        assert_eq!(with_keys(&next, &keys(&["ENG-7"])), None, "a named key is not added twice");
    }

    #[test]
    fn a_body_without_work_gets_the_line_first() {
        assert_eq!(with_keys("Fixes it.", &keys(&["ENG-7"])).unwrap(), "Jira: ENG-7\n\nFixes it.");
        assert_eq!(with_keys("", &keys(&["ENG-7"])).unwrap(), "Jira: ENG-7");
    }

    #[test]
    fn a_key_counts_only_as_a_whole_word() {
        assert!(names("see ENG-7.", "ENG-7"));
        assert!(names("(ENG-7)", "ENG-7"));
        assert!(!names("ENG-71", "ENG-7"));
        assert!(!names("XENG-7", "ENG-7"));
        assert_eq!(with_keys("Jira ENG-71", &keys(&["ENG-7"])).unwrap(), "Jira: ENG-7\n\nJira ENG-71");
    }
}
