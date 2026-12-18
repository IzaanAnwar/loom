//! The owner's own merge without green CI: `--no-ci` where no checks ran, or his "Merge now" (`skip_ci`) over checks
//! still running and the failed checks his question named. A failed check is named by its identity, its name and its
//! own link (`check_identity`): GitHub lets two checks share a name, never a link.

use crate::domain::model::*;

/// What a merge pins: the head and base it merges, and the owner's choice to merge without green CI.
#[derive(Clone, Debug, Default)]
pub struct Pin {
    pub head: Option<String>,
    pub base: Option<String>,
    /// The owner merges a PR on which no checks ran.
    pub no_ci: bool,
    /// The owner said "Merge now" before CI finished: checks still running don't hold it, and of failed checks only
    /// those in `accepted_failed` (`check_identity`), the ones his question named.
    pub early: bool,
    pub accepted_failed: Vec<String>,
}

/// A check conclusion that counts as failed.
const FAILED: [&str; 6] = ["failure", "error", "cancelled", "timed_out", "action_required", "startup_failure"];

/// A check as the owner's question names it: `name (link)`, the same text `merge-when-green.sh` gives. None for a
/// check without a link, which no question can tell apart from another of its name.
fn check_identity(check: &serde_json::Value) -> Option<String> {
    let name = check.get("name")?.as_str()?;
    let link = check.get("url")?.as_str().filter(|u| !u.is_empty())?;
    Some(format!("{name} ({link})"))
}

/// Whether the owner's waiver in `pin` covers the PR's CI as the latest sync read it, just before the merge: Ok(false)
/// when the pin waives nothing, Err(why) when it asks a waiver this CI doesn't allow. An early merge needs the whole
/// check list, and covers a failed check only when his question named that very check.
pub(super) fn ci_waiver(pr: &Pr, pin: &Pin) -> std::result::Result<bool, String> {
    if !pin.no_ci && !pin.early {
        return Ok(false);
    }
    match pr.ci {
        CiState::Success => Ok(false),
        CiState::None => Ok(pin.no_ci),
        _ if !pin.early => Err("--no-ci is for a PR on which no checks ran; this one's ran".into()),
        _ if !pr.detail.checks_complete => Err(
            "GitHub lists more checks on this head than loom read, so an early merge can't tell which failed: wait for CI"
                .into(),
        ),
        ci => {
            let failing = failing(pr);
            if ci == CiState::Failure && failing.is_empty() {
                return Err("CI failed on this head but no failed check is listed: wait for CI".into());
            }
            let unnamed: Vec<String> = failing
                .into_iter()
                .filter(|f| !f.as_ref().is_some_and(|id| pin.accepted_failed.contains(id)))
                .map(|f| f.unwrap_or_else(|| "a failed check without a link".into()))
                .collect();
            match unnamed.is_empty() {
                true => Ok(true),
                false => Err(format!(
                    "failed checks the owner's \"Merge now\" didn't name: {}; ask him again on this head",
                    unnamed.join(", ")
                )),
            }
        }
    }
}

/// Each check that failed on the PR's head as the latest sync read it, by `check_identity`.
fn failing(pr: &Pr) -> Vec<Option<String>> {
    let checks = pr.checks.as_array().into_iter().flatten();
    let failed = checks.filter(|c| c.get("conclusion").and_then(|v| v.as_str()).is_some_and(|x| FAILED.contains(&x)));
    failed.map(check_identity).collect()
}
