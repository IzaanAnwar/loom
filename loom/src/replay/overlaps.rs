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
                 it. The claim guard's coverage is reported beside it (changes made, and of them those whose own \
                 tool call or commit the guard judged; warnings whose both branches passed the guard); what the rule \
                 leaves is filled only for a window the guard covered whole. A controlled run's arms are compared by `loom replay conflicts`, the same \
                 detector over the branches each arm left, whoever held them.",
};

#[derive(Default)]
pub struct Overlaps {
    both_held: u64,
    one_held: u64,
    /// The overlaps' two branches, by key, to tell those whose both sides passed the claim guard.
    pairs: Vec<(Option<String>, Option<String>)>,
    /// Branches (by key) a change of reached the guard (`claim.take`).
    guarded: BTreeSet<String>,
    /// The tool calls (by key) the guard judged, taken or refused, and the commits (by key) it landed.
    judged_calls: BTreeSet<String>,
    judged_commits: BTreeSet<String>,
    /// Changes made, by the tool call or commit that made them; and changes the log ties to neither, which no
    /// verdict can be shown for.
    made_calls: BTreeSet<String>,
    made_commits: BTreeSet<String>,
    made_untied: u64,
}

impl Overlaps {
    pub fn see(&mut self, e: &Event, counts: bool) {
        if !counts {
            return;
        }
        let key = |k: &str| e.data.get(k).and_then(Value::as_str).map(str::to_string);
        let made = e.outcome.as_deref() != Some("fail");
        match e.kind.as_str() {
            ty::CLAIM_TAKE => {
                self.guarded.extend(key("branch_key"));
                self.judged_calls.extend(key("call"));
                self.judged_commits.extend(key("commit_key"));
            }
            ty::CLAIM_REFUSED => self.judged_calls.extend(key("call")),
            // A commit is judged after the command that made it: reserved (its take names it) or reported.
            ty::CLAIM_HELD | ty::CLAIM_CONFLICT => self.judged_commits.extend(key("commit_key")),
            ty::FILE_CHANGED if made => match key("call") {
                Some(call) => {
                    self.made_calls.insert(call);
                }
                None => self.made_untied += 1,
            },
            ty::GIT_COMMIT if made => match key("commit_key") {
                Some(commit) => {
                    self.made_commits.insert(commit);
                }
                None => self.made_untied += 1,
            },
            ty::OVERLAP_FOUND => {
                match e.data.get("held").and_then(Value::as_u64) {
                    Some(2) => self.both_held += 1,
                    _ => self.one_held += 1,
                }
                self.pairs.push((key("a_key"), key("b_key")));
            }
            _ => {}
        }
    }

    /// The warnings observed, and apart from them how much the guard covered, change by change: a change counts as
    /// judged only when the guard judged the very call or commit that made it. `with_rules` is filled only when every
    /// change made in the window was judged and every warning's two branches passed the guard, since a warning about
    /// a change the guard never saw says nothing of the rule.
    pub fn row(&self) -> Row {
        let seen = self.both_held + self.one_held;
        let guarded = |k: &Option<String>| k.as_ref().is_some_and(|k| self.guarded.contains(k));
        let both_guarded = self.pairs.iter().filter(|(a, b)| guarded(a) && guarded(b)).count() as u64;
        let made = (self.made_calls.len() + self.made_commits.len()) as u64 + self.made_untied;
        let judged = (self.made_calls.intersection(&self.judged_calls).count()
            + self.made_commits.intersection(&self.judged_commits).count()) as u64;
        let mut row = Row::of(M9, seen)
            .part("both_branches_held_by_sessions", self.both_held)
            .part("one_branch_held_by_a_session", self.one_held)
            .part("warnings_with_both_branches_guarded", both_guarded)
            .part("changes_made_and_judged", judged)
            .part("changes_made", made);
        let covered = made > 0 && judged == made && both_guarded == seen;
        row.with_rules = covered.then_some(seen);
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
