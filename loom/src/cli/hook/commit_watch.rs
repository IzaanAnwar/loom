//! The hooks' side of judging commits after the command that made them (`file_claim::made`): each Bash call opens a
//! watch on the worktrees it may write (PreToolUse, file reads only); the hooks that end calls, jobs and turns check
//! those worktrees and close what ended; the reports reach the member that ran the command, now or at its next call.
//! The one source of "this command's commits": the weakened-test scan reads the commits the checks judged.

use serde_json::Value;

use super::claims::{Hooked, budget};
use super::{Input, coord, system};
use crate::cli::app::App;
use crate::domain::model::Source;
use crate::domain::ops::file_claim::late;
use crate::domain::ops::file_claim::made::{self, Call, Checker, How, Watch};
use crate::domain::ops::msg::Member;
use crate::domain::ops::{self};
use crate::store::Tx;

/// The watches a Bash call opens, to write with its call record.
pub(super) fn open(input: &Input, id: &str, command: &str, cwd: &str) -> Vec<(String, Watch)> {
    let Some(session) = input.session_id.as_deref() else { return Vec::new() };
    let heads = coord::heads(command, cwd);
    let timeout = input
        .tool_input
        .get("timeout")
        .and_then(Value::as_i64)
        .or_else(|| std::env::var("BASH_MAX_TIMEOUT_MS").ok().and_then(|v| v.parse().ok()));
    let call =
        Call { session, agent: input.agent_id.as_deref(), id, writes_git: heads.writes_git, timeout_ms: timeout };
    made::open(&call, &heads.dirs, &heads.planned)
}

pub(super) fn write_open(tx: &mut dyn Tx, watches: &[(String, Watch)]) -> crate::error::Result<()> {
    for (key, w) in watches {
        tx.set_meta(key, &serde_json::to_string(w)?)?;
    }
    Ok(())
}

/// The member a hook input is from.
pub(super) fn member(input: &Input) -> Option<Member> {
    Some(Member { session: input.session_id.clone()?, agent: input.agent_id.clone() })
}

/// What the checks of one hook found: the reports for the checker's own context, the commits judged, and the writes
/// left for a transaction the hook makes anyway (`made::After`).
pub(super) struct Checked {
    pub text: Vec<String>,
    pub commits: Vec<(String, String, Option<String>)>,
    pub after: made::After,
}

/// Checks the worktrees `how` concerns and runs the store's sweep when it is due. What ended is closed, and the
/// notices waiting for the checker are delivered, by `after` (K10: no transaction of their own on the hot path).
pub(super) fn check(app: &mut App, how: &How, who: &Checker) -> Checked {
    let b = budget(app);
    let session = match how {
        How::Session(s) => Some(s.clone()),
        How::Turn(m) => Some(m.session.clone()),
        How::Job { session, .. } => Some(session.clone()),
        _ => who.me.as_ref().map(|m| m.session.clone()),
    };
    let mut out = Checked { text: Vec::new(), commits: Vec::new(), after: made::After::default() };
    let read = app.read(|r, _| {
        let (trees, orphans) = made::worktrees(r, how, session.as_deref())?;
        let mut after = made::After::default();
        after.orphans(orphans);
        if let Some(me) = &who.me {
            after.notices_for(r, me)?;
        }
        Ok((trees, after))
    });
    let trees = match read {
        Ok((trees, after)) => {
            out.after = after;
            trees
        }
        Err(e) => {
            crate::errln!("loom hook: commit check: {}", e.message);
            Vec::new()
        }
    };
    for files in &trees {
        match made::check(&mut Hooked(app), files, how, who, &b) {
            Ok(o) => {
                out.text.extend(o.text);
                out.commits.extend(o.commits);
                out.after.extend(o.after);
            }
            Err(e) => crate::errln!("loom hook: commit check: {}", e.message),
        }
    }
    if let Err(e) = late::sweep(&mut Hooked(app), &b, false) {
        crate::errln!("loom hook: late sweep: {}", e.message);
    }
    out
}

/// `check`, its writes made now in one transaction when there are any (hooks with no transaction of their own after
/// it). The reports, with the notices delivered, and the commits judged.
pub(super) fn check_now(
    app: &mut App,
    how: &How,
    who: &Checker,
) -> (Vec<String>, Vec<(String, String, Option<String>)>) {
    let Checked { mut text, commits, after } = check(app, how, who);
    if !after.is_empty() {
        match app.write(Source::Hook, |tx, _| after.apply(tx)) {
            Ok(notices) => text.extend(notices),
            Err(e) => crate::errln!("loom hook: claim watches: {}", e.message),
        }
    }
    (text, commits)
}

/// Flags each judged commit that weakens tests (once per commit) and returns a note for each new flag.
pub(super) fn scan(app: &mut App, commits: Vec<(String, String, Option<String>)>) -> Vec<String> {
    let mut notes = Vec::new();
    let mut diffs: std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>> = Default::default();
    for dir in commits.iter().map(|(d, _, _)| d.clone()).collect::<std::collections::BTreeSet<_>>() {
        let shas: Vec<String> = commits.iter().filter(|(d, _, _)| *d == dir).map(|(_, s, _)| s.clone()).collect();
        diffs.insert(dir.clone(), system::commit_test_diffs(&dir, &shas));
    }
    for (dir, sha, branch) in commits {
        let diff = diffs.get(&dir).and_then(|d| d.get(&sha)).map(String::as_str).unwrap_or_default();
        let findings = ops::claim_check::weakened_tests(diff);
        if findings.is_empty() {
            continue;
        }
        let recorded = app.write(Source::Hook, |tx, ctx| {
            let work = match branch.as_deref() {
                Some(b) => ops::bind::branch_work(&*tx, ctx.cfg, b)?,
                None => None,
            };
            ops::claim_check::record_weakened(tx, ctx, work.as_deref(), Some(&sha), &findings)
        });
        match recorded {
            Ok(false) => continue,
            Ok(true) => {}
            Err(e) => crate::errln!("loom hook: test check: {}", e.message),
        }
        notes.push(format!(
            "loom: commit {sha} weakens tests ({}); the item's card shows it until a review passes on a later commit",
            findings.join("; ")
        ));
    }
    notes
}
