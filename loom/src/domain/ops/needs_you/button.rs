//! The Merge button: what the owner confirms before a merge from Needs you, and how a merge in flight shows on its
//! row.

use std::collections::BTreeMap;

use super::{NeedsYou, RowKind, RowState};
use crate::clock::Ts;
use crate::config::Config;
use crate::domain::ops::{gate, proof};
use crate::error::{Error, Result};
use crate::store::Reader;

/// The words the owner's system check shows for merging `url` from Needs you: only a ready Merge row, at exactly the
/// `head` it showed. Anything else is refused, so the owner looks again.
pub fn merge_words(r: &dyn Reader, cfg: &Config, now: Ts, url: &str, head: &str) -> Result<String> {
    let list = super::list(r, cfg, now)?;
    let (label, title, base, now_head) = merge_checked(r, cfg, &list, url, head)?;
    Ok(format!("Merge {label} ({}) at {} into {base}", super::rows::one_line(&title, 100), gate::short(&now_head)))
}

/// A PR Needs you shows ready to merge at exactly `head`: its label, title, base and head; refused otherwise.
pub(super) fn merge_checked(
    r: &dyn Reader,
    cfg: &Config,
    list: &super::NeedsYou,
    url: &str,
    head: &str,
) -> Result<(String, String, String, String)> {
    let pr = r.pr(url)?.ok_or_else(|| Error::not_found("PR", url))?;
    let label = proof::label(cfg, &pr);
    let row = list.flat().find(|row| row.kind == RowKind::Merge && row.pr_url.as_deref() == Some(url));
    let Some(row) = row else {
        return Err(Error::refused(format!("{label} isn't ready to merge: Needs you has no Merge row for it")));
    };
    match row.state {
        RowState::Ready => {}
        RowState::OnHold => {
            return Err(Error::refused(format!("{label} is on hold: {}", row.hold.as_deref().unwrap_or(""))));
        }
        _ => return Err(Error::refused(format!("{label} isn't ready: {}", row.missing.join("; ")))),
    }
    let now_head = pr.head_sha.as_deref().unwrap_or_default();
    if head.trim().is_empty() || !gate::same_sha(head, now_head) {
        return Err(Error::refused(format!("{label} moved since Needs you showed it: look at it again")));
    }
    let title = pr.title.as_deref().unwrap_or_default().lines().next().unwrap_or_default().to_string();
    let base = pr.base.as_deref().unwrap_or("its base").to_string();
    Ok((label, title, base, now_head.to_string()))
}

/// A merge started from Needs you, by PR url.
#[derive(Clone, Debug, PartialEq)]
pub struct MergeRun {
    /// Still running: its row shows no Merge button meanwhile.
    pub running: bool,
    /// What its row says: "merging…", "merged", or why it stopped.
    pub said: String,
}

impl NeedsYou {
    /// Shows each merge in flight or just ended on its PR's row.
    pub fn show_merges(&mut self, runs: &BTreeMap<String, MergeRun>) {
        fn mark(row: &mut super::Row, runs: &BTreeMap<String, MergeRun>) {
            if let Some(run) = row.pr_url.as_ref().and_then(|u| runs.get(u)) {
                row.progress = Some(run.said.clone());
                if run.running {
                    row.actions.retain(|a| a.op != super::MERGE_OP);
                }
            }
            row.under.iter_mut().chain(row.same.iter_mut()).for_each(|child| mark(child, runs));
        }
        self.rows.iter_mut().for_each(|row| mark(row, runs));
    }

    /// Shows each script started from Needs you and still running on its ask's row, with no Run button meanwhile.
    pub fn show_scripts(&mut self, running: &[String]) {
        fn mark(row: &mut super::Row, running: &[String]) {
            if running.contains(&row.id) {
                row.progress = Some("running…".into());
                row.actions.retain(|a| a.op != super::RUN_OP);
            }
            row.under.iter_mut().chain(row.same.iter_mut()).for_each(|child| mark(child, running));
        }
        self.rows.iter_mut().for_each(|row| mark(row, running));
    }
}
