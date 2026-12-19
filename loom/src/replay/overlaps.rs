//! M9: overlapping edits. On loom's own log it counts loom's warnings, which need a session on a branch; a
//! controlled run's arms (loom and the tools it is compared with) are judged instead by one detector over the
//! branches each arm left (`arm`), so every arm is measured the same way.

use std::collections::BTreeSet;
use std::path::Path;

use serde::Serialize;
use serde_json::Value;

use super::{Basis, Goal, Measure, Row, Unit};
use crate::config::Config;
use crate::domain::event::ty;
use crate::domain::model::Event;
use crate::domain::ops::overlap::{self, Conflict, Side};
use crate::error::{Error, Result};
use crate::gh::cmd::{GIT_DEADLINE, git};

/// M9, overlapping edits loom warned about after they were made.
pub const M9: Measure = Measure {
    id: "M9",
    name: "Overlapping edits found after they were made",
    unit: Unit::Warnings,
    goal: Goal::Zero,
    basis: Basis::Proxy,
    definition: "loom's warnings that two open branches change the same files in a way git cannot merge or that \
                 both add one migration number (overlap.found), one per pair. A stand-in for the overlaps on loom's \
                 own log: edits the detector never saw (no commits read, or no session on either branch) are not in \
                 it. A controlled run's arms are compared by `loom replay conflicts`, the same detector over the \
                 branches each arm left, whoever held them.",
};

#[derive(Default)]
pub struct Overlaps {
    both_held: u64,
    one_held: u64,
    /// The claims rule was in force in the window (a `claim.take` or `claim.refused`): the warnings found anyway
    /// are what it left. Edits are judged on file contents the log never kept, so nothing older replays it.
    claims: bool,
}

impl Overlaps {
    pub fn see(&mut self, e: &Event, counts: bool) {
        if !counts {
            return;
        }
        match e.kind.as_str() {
            ty::CLAIM_TAKE | ty::CLAIM_REFUSED => self.claims = true,
            ty::OVERLAP_FOUND => match e.data.get("held").and_then(Value::as_u64) {
                Some(2) => self.both_held += 1,
                _ => self.one_held += 1,
            },
            _ => {}
        }
    }

    pub fn row(&self) -> Row {
        let seen = self.both_held + self.one_held;
        let mut row = Row::of(M9, seen)
            .part("both_branches_held_by_sessions", self.both_held)
            .part("one_branch_held_by_a_session", self.one_held);
        row.with_rules = self.claims.then_some(seen);
        row
    }
}

/// The overlaps of one arm of a controlled run: its branches, each pair that changes a file in common or adds one
/// migration number, and how many of them really conflict, the count M9 compares across arms.
#[derive(Clone, Debug, Serialize)]
pub struct Arm {
    pub branches: usize,
    pub pairs: Vec<ArmPair>,
    pub conflicting: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct ArmPair {
    pub a: String,
    pub b: String,
    pub files: Vec<String>,
    pub conflict: Conflict,
}

/// Runs loom's overlap detector (`ops::overlap::pairs`) over `branches` of the clone at `clone`, each read as the
/// files it changes since its merge base with `base` and its head commit. Nobody holds them, so who held a branch
/// in the run changes nothing.
pub fn arm(cfg: &Config, clone: &Path, base: &str, branches: &[String]) -> Result<Arm> {
    if let Some(flag) = std::iter::once(base).chain(branches.iter().map(String::as_str)).find(|r| r.starts_with('-')) {
        return Err(Error::usage(format!("{flag} is no branch or ref")));
    }
    if !overlap::is_working_clone(clone) {
        let why = "has no .git: a bare clone or a folder in one, where no merge can be tried";
        return Err(Error::usage(format!("{} {why}; give a clone with a working tree", clone.display())));
    }
    let sides = branches.iter().map(|b| side(clone, base, b)).collect::<Result<Vec<Side>>>()?;
    let repo = clone.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let found = overlap::pairs(cfg, &repo, Some(clone), &sides);
    let conflicting = found.iter().filter(|o| o.conflict.real()).count() as u64;
    let pairs = found
        .into_iter()
        .map(|o| ArmPair { a: o.a.branch, b: o.b.branch, files: o.files, conflict: o.conflict })
        .collect();
    Ok(Arm { branches: sides.len(), pairs, conflicting })
}

fn side(clone: &Path, base: &str, branch: &str) -> Result<Side> {
    let run = |args: &[&str]| -> Result<String> {
        let out =
            git(clone, args, GIT_DEADLINE).map_err(|e| Error::usage(format!("git in {}: {e}", clone.display())))?;
        if !out.status.success() {
            let why = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(Error::usage(format!("git {}: {why}", args.join(" "))));
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    };
    let head = run(&["rev-parse", "--verify", "--end-of-options", &format!("{branch}^{{commit}}")])?;
    let files: BTreeSet<String> =
        run(&["diff", "--name-only", &format!("{base}...{branch}"), "--"])?.lines().map(str::to_string).collect();
    Ok(Side {
        branch: branch.to_string(),
        base: Some(base.to_string()),
        pr: None,
        pr_label: None,
        work_id: None,
        session_id: None,
        holder: None,
        files,
        head: Some(head.trim().to_string()),
    })
}
