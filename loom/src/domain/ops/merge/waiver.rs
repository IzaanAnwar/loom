//! A merge without green CI, always the owner's own: `--no-ci` for a PR on which no checks ran, or his early merge
//! (`merge-when-green.sh --owner-skip-ci`, run by him) over the checks still running or failed on the head as the
//! latest sync read them. An agent never merges before CI is green.

use crate::domain::model::*;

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
