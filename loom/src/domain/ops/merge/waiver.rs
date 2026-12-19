//! A merge without green CI, always the owner's own: `--no-ci` for a PR on which no checks ran, or his early merge
//! (`merge-when-green.sh --owner-skip-ci`, run by him) over the checks still running or failed on the head as the
//! latest sync read them. An agent never merges before CI is green.

use super::super::{Ctx, evidence};
use crate::domain::input::EvidenceAdd;
use crate::domain::model::*;
use crate::error::Result;
use crate::store::Tx;

/// The flag on the failing CI evidence a merge before CI was green leaves on the PR's items.
pub const MERGED_BEFORE_GREEN: &str = "merged_before_ci_green";

/// What a merge pins: the head and base it merges, and how the owner's own merge may go without green CI.
#[derive(Clone, Debug, Default)]
pub struct Pin {
    pub head: Option<String>,
    pub base: Option<String>,
    /// The owner merges a PR on which no checks ran.
    pub no_ci: bool,
    /// The owner merges before CI finishes, over the checks still running or failed now.
    pub early: bool,
}

impl Pin {
    /// The merge asks to go without green CI.
    pub(super) fn waives_ci(&self) -> bool {
        self.no_ci || self.early
    }
}

/// Whether the owner's `pin` lets his merge go without green CI on `pr` as the latest sync read it: Ok(false) when it
/// asks nothing, Err(why) when it asks what this CI doesn't allow.
pub(super) fn ci_waiver(pr: &Pr, pin: &Pin) -> std::result::Result<bool, String> {
    if !pin.waives_ci() {
        return Ok(false);
    }
    match pr.ci {
        CiState::Success => Ok(false),
        CiState::None => Ok(pin.no_ci),
        CiState::Pending | CiState::Failure if pin.early => Ok(true),
        CiState::Pending | CiState::Failure => Err("--no-ci is for a PR on which no checks ran; this one's ran".into()),
    }
}

/// The PR merged while CI on its head was still running or failed (only the owner's own merge can): one failing CI
/// fact on each of its items, naming that head and those checks (each check's `state`, the sync's one verdict), so
/// nothing later, QA or the train, reads its CI as passed. Once per item and head.
pub(super) fn record_merged_before_green(tx: &mut dyn Tx, ctx: &Ctx, pr: &Pr) -> Result<()> {
    let (true, Some(head)) = (matches!(pr.ci, CiState::Pending | CiState::Failure), pr.head_sha.as_deref()) else {
        return Ok(());
    };
    let (mut running, mut failed) = (Vec::new(), Vec::new());
    for check in pr.checks.as_array().into_iter().flatten() {
        let name = check.get("name").and_then(|n| n.as_str()).unwrap_or("a check").to_string();
        match check.get("state").and_then(|s| s.as_str()) {
            Some("success") => {}
            Some("failure") => failed.push(name),
            _ => running.push(name),
        }
    }
    let mut body = format!("Merged at {} before CI was green: the owner's own merge.", super::super::gate::short(head));
    if !running.is_empty() {
        body.push_str(&format!(" Still running: {}.", running.join(", ")));
    }
    if !failed.is_empty() {
        body.push_str(&format!(" Failed: {}.", failed.join(", ")));
    }
    for work in pr.work_id.iter().chain(&pr.also_work) {
        let recorded = tx
            .evidence(work)?
            .into_iter()
            .any(|e| e.flags.iter().any(|f| f == MERGED_BEFORE_GREEN) && e.revision.as_deref() == Some(head));
        if recorded || tx.work(work)?.is_none() {
            continue;
        }
        let input = EvidenceAdd {
            work_id: work.clone(),
            kind: EvidenceKind::Ci,
            proof_n: None,
            revision: Some(head.to_string()),
            reference: Some(format!("{}/checks", pr.url)),
            body_md: body.clone(),
            ok: false,
            flags: vec![MERGED_BEFORE_GREEN.to_string()],
        };
        evidence::add(tx, ctx, &input)?;
    }
    Ok(())
}
