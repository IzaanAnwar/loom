//! CER-585: an agent's word against loom's facts. A report that says the tests pass is checked against the test runs
//! loom recorded for that run; with none passing after its last edit, the claim is recorded as "claimed, not proven"
//! (`claim.unproven`), and the item's card says so. A change that deletes assertions or skips tests in a test file is
//! flagged (`tests.weakened`) when it is committed.

use serde_json::json;

use super::{Ctx, emit};
use crate::domain::event::ty;
use crate::domain::model::*;
use crate::error::Result;
use crate::store::{EventQuery, Reader, Tx};

pub const CLAIM_UNPROVEN: &str = "claim.unproven";
pub const TESTS_WEAKENED: &str = "tests.weakened";
/// Review PR #106 r1 A-S11: a later commit put back assertions on an item with an open weakening.
pub const TESTS_RESTORED: &str = "tests.restored";

/// The claims about tests a report makes, in its own words ("all tests pass", "tests are green", "cargo test
/// passed"). A sentence that says a test failed or did not run claims nothing.
pub fn test_claims(report: &str) -> Vec<String> {
    let mut out = Vec::new();
    for sentence in report.split(['\n', '.', ';']) {
        let s = sentence.trim().to_lowercase();
        if s.is_empty() || !s.contains("test") {
            continue;
        }
        let negative = ["fail", "not run", "didn't run", "did not run", "skipped", "red", "broken", "todo"];
        if negative.iter().any(|n| s.contains(n)) {
            continue;
        }
        let positive = ["pass", "green", "all ok", "succeed", "success"];
        if positive.iter().any(|p| s.contains(p)) {
            out.push(sentence.trim().chars().take(160).collect());
        }
    }
    out
}

/// Review PR #106 r1 A-S10: whether test runs pass now: at least one, and the newest run of each command (its subject)
/// passed. A failing run after a pass of the same tests means they don't pass.
fn pass_now(runs: &[Event]) -> bool {
    let mut newest: std::collections::BTreeMap<Option<&str>, &Event> = std::collections::BTreeMap::new();
    for e in runs {
        let slot = newest.entry(e.subject.as_deref()).or_insert(e);
        if e.seq > slot.seq {
            *slot = e;
        }
    }
    !newest.is_empty() && newest.values().all(|e| e.outcome.as_deref() != Some("fail"))
}

/// Whether the run's tests pass after its last edit (a file change or a commit), as loom recorded them: the newest
/// run of each command since the edit passed.
pub fn tests_proven(r: &dyn Reader, run_id: &str) -> Result<bool> {
    let q = |kinds: &[&str]| EventQuery {
        run_id: Some(run_id.to_string()),
        kinds: kinds.iter().map(|k| k.to_string()).collect(),
        newest_first: true,
        limit: Some(1),
        ..Default::default()
    };
    let last_edit = r.events(&q(&[ty::FILE_CHANGED, ty::GIT_COMMIT]))?.first().map(|e| e.seq).unwrap_or(0);
    let after = r.events(&EventQuery {
        run_id: Some(run_id.to_string()),
        kinds: vec![ty::TEST_RAN.into()],
        after_seq: Some(last_edit),
        ..Default::default()
    })?;
    Ok(pass_now(&after))
}

/// Checks a run's final report: each test claim without a passing test run behind it is recorded on the run's item.
/// Returns the claims recorded.
pub fn check_report(tx: &mut dyn Tx, ctx: &Ctx, run_id: &str, report: &str) -> Result<Vec<String>> {
    let claims = test_claims(report);
    if claims.is_empty() || tests_proven(&*tx, run_id)? {
        return Ok(Vec::new());
    }
    let work = tx.run(run_id)?.and_then(|r| r.work_id);
    let ev = ctx
        .event(CLAIM_UNPROVEN)
        .run(Some(run_id))
        .work(work.as_deref())
        .data(json!({"claims": claims, "why": "no passing test run recorded after the last edit"}));
    emit(tx, ctx, ev)?;
    Ok(claims)
}

/// One test file's changes in a diff: assertions removed and added, and skip markers added.
struct FileChange {
    file: String,
    removed: usize,
    added: usize,
    skips: Vec<String>,
}

/// The test files a diff changes, each with its counts. Review PR #106 r1 A-S9: every file boundary (`diff --git`)
/// starts afresh, and a deleted file (`+++ /dev/null`) is read under its old path (`--- a/`).
fn test_changes(diff: &str) -> Vec<FileChange> {
    let mut out: Vec<FileChange> = Vec::new();
    let mut cur: Option<FileChange> = None;
    let mut old = String::new();
    let start = |path: &str| {
        is_test_file(path).then(|| FileChange { file: path.to_string(), removed: 0, added: 0, skips: Vec::new() })
    };
    for line in diff.lines() {
        if line.starts_with("diff --git ") {
            out.extend(cur.take());
            old.clear();
            continue;
        }
        if let Some(path) = line.strip_prefix("--- a/") {
            old = path.to_string();
            continue;
        }
        if let Some(path) = line.strip_prefix("+++ b/") {
            out.extend(cur.take());
            cur = start(path);
            continue;
        }
        if line.starts_with("+++ /dev/null") {
            out.extend(cur.take());
            cur = start(&old);
            continue;
        }
        let Some(c) = cur.as_mut() else { continue };
        if line.starts_with("--- ") || line.starts_with("+++ ") {
            continue;
        }
        let assertion = |l: &str| {
            let l = l.trim();
            l.contains("assert") || l.contains("expect(") || l.starts_with("#[test]") || l.contains(".should")
        };
        if let Some(l) = line.strip_prefix('-') {
            c.removed += usize::from(assertion(l));
        } else if let Some(l) = line.strip_prefix('+') {
            c.added += usize::from(assertion(l));
            let t = l.trim();
            for marker in [
                "#[ignore]",
                ".skip(",
                "test.skip",
                "it.skip",
                "describe.skip",
                "xit(",
                "t.Skip(",
                "@pytest.mark.skip",
                "@Disabled",
            ] {
                if t.contains(marker) {
                    c.skips.push(format!("`{marker}`"));
                }
            }
        }
    }
    out.extend(cur);
    out
}

/// What a diff of test files does to the tests: assertions removed (more removed than added), and tests skipped or
/// ignored by lines it adds. Each finding names the file. Only files that look like tests are read.
pub fn weakened_tests(diff: &str) -> Vec<String> {
    let mut out = Vec::new();
    for c in test_changes(diff) {
        if c.removed > c.added {
            out.push(format!("{}: {} assertion(s) removed", c.file, c.removed - c.added));
        }
        out.extend(c.skips.iter().map(|s| format!("{}: adds {s}", c.file)));
    }
    out
}

/// The test files a diff adds assertions to (more added than removed) and skips nothing in.
pub fn restored_tests(diff: &str) -> Vec<String> {
    test_changes(diff).into_iter().filter(|c| c.added > c.removed && c.skips.is_empty()).map(|c| c.file).collect()
}

fn is_test_file(path: &str) -> bool {
    let p = path.to_lowercase();
    p.contains("/tests/")
        || p.starts_with("tests/")
        || p.contains("_test.")
        || p.contains(".test.")
        || p.contains(".spec.")
        || p.contains("/test/")
        || p.rsplit('/').next().is_some_and(|f| f.starts_with("test_"))
}

/// Records what a commit does to its item's tests, when it weakens them.
pub fn record_weakened(
    tx: &mut dyn Tx,
    ctx: &Ctx,
    work: Option<&str>,
    sha: Option<&str>,
    findings: &[String],
) -> Result<()> {
    if findings.is_empty() {
        return Ok(());
    }
    let ev = ctx.event(TESTS_WEAKENED).work(work).data(json!({"findings": findings, "commit": sha}));
    emit(tx, ctx, ev).map(|_| ())
}

/// Review PR #106 r1 A-S11: records that a commit put assertions back on an item whose tests were weakened, which
/// clears the card's flag. Nothing when the diff restores none or no weakening is open.
pub fn record_restored(tx: &mut dyn Tx, ctx: &Ctx, work: Option<&str>, sha: Option<&str>, diff: &str) -> Result<()> {
    let Some(w) = work else { return Ok(()) };
    let files = restored_tests(diff);
    if files.is_empty() || !weakened_tests(diff).is_empty() || flags(&*tx, w)?.1.is_none() {
        return Ok(());
    }
    let ev = ctx.event(TESTS_RESTORED).work(Some(w)).data(json!({"files": files, "commit": sha}));
    emit(tx, ctx, ev).map(|_| ())
}

/// The items with a test claim or a test weakening on record, read once through the kind index.
pub fn flagged_items(r: &dyn Reader) -> Result<std::collections::BTreeSet<String>> {
    let q = EventQuery { kinds: vec![CLAIM_UNPROVEN.into(), TESTS_WEAKENED.into()], ..Default::default() };
    Ok(r.events(&q)?.into_iter().filter_map(|e| e.work_id).collect())
}

/// An item's open flags for its card: a test claim with no proof since (no passing test run on the item after it),
/// and a test weakening since its last passing review.
pub fn flags(r: &dyn Reader, work_id: &str) -> Result<(Option<String>, Option<String>)> {
    let newest = |kinds: &[&str]| -> Result<Option<Event>> {
        Ok(r.events(&EventQuery {
            work_id: Some(work_id.to_string()),
            kinds: kinds.iter().map(|k| k.to_string()).collect(),
            newest_first: true,
            limit: Some(1),
            ..Default::default()
        })?
        .into_iter()
        .next())
    };
    let claim = newest(&[CLAIM_UNPROVEN])?;
    // A passing test run after the claim, on the item or in the run that made the claim, proves it.
    let proven_after = |c: &Event| -> Result<bool> {
        let mut q = EventQuery { kinds: vec![ty::TEST_RAN.into()], after_seq: Some(c.seq), ..Default::default() };
        let mut found = Vec::new();
        q.work_id = Some(work_id.to_string());
        found.extend(r.events(&q)?);
        if let Some(run) = &c.run_id {
            q.work_id = None;
            q.run_id = Some(run.clone());
            found.extend(r.events(&q)?);
        }
        found.sort_by_key(|e| e.seq);
        found.dedup_by_key(|e| e.seq);
        Ok(pass_now(&found))
    };
    let claim = match claim {
        Some(c) if !proven_after(&c)? => Some(c),
        _ => None,
    };
    let unproven = claim.map(|c| {
        c.data.get("claims").and_then(|v| v.get(0)).and_then(|v| v.as_str()).unwrap_or("tests pass").to_string()
    });
    // Review PR #106 r1 A-S11: a weakening stands until assertions come back in a later commit, or a review passes on
    // a head other than the weakening commit, recorded after it.
    let weakening = newest(&[TESTS_WEAKENED])?;
    let resolved = |e: &Event| -> Result<bool> {
        let restored = r.events(&EventQuery {
            work_id: Some(work_id.to_string()),
            kinds: vec![TESTS_RESTORED.into()],
            after_seq: Some(e.seq),
            limit: Some(1),
            ..Default::default()
        })?;
        if !restored.is_empty() {
            return Ok(true);
        }
        let commit = e.data.get("commit").and_then(|v| v.as_str());
        Ok(r.evidence(work_id)?.iter().any(|x| {
            x.kind == EvidenceKind::Review
                && x.ok
                && x.created_at >= e.ts
                && x.revision
                    .as_deref()
                    .is_some_and(|rev| commit.is_none_or(|c| !rev.starts_with(c) && !c.starts_with(rev)))
        }))
    };
    let weakened = match weakening {
        Some(e) if !resolved(&e)? => {
            e.data.get("findings").and_then(|v| v.get(0)).and_then(|v| v.as_str()).map(str::to_string)
        }
        _ => None,
    };
    Ok((unproven, weakened))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_claims_tests_pass_in_its_own_words_and_a_failure_claims_nothing() {
        let r = "Done. All tests pass.\nI ran cargo test and it was green; the e2e test failed once on a flake.";
        assert_eq!(test_claims(r), vec!["All tests pass".to_string(), "I ran cargo test and it was green".to_string()]);
        assert!(test_claims("Tests were not run: no Docker.").is_empty());
        assert!(test_claims("Shipped the copy change.").is_empty());
    }

    #[test]
    fn deleted_assertions_and_new_skips_in_a_test_file_are_flagged() {
        let diff = "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n-    assert!(x);\n\
                    diff --git a/tests/billing.rs b/tests/billing.rs\n--- a/tests/billing.rs\n+++ b/tests/billing.rs\n\
                    -    assert_eq!(total, 12);\n-    assert!(paid);\n+    let _ = total;\n+#[ignore]\n\
                    diff --git a/web/x.spec.ts b/web/x.spec.ts\n--- a/web/x.spec.ts\n+++ b/web/x.spec.ts\n\
                    -  expect(a).toBe(1);\n+  expect(a).toBe(2);\n";
        assert_eq!(
            weakened_tests(diff),
            vec![
                "tests/billing.rs: 2 assertion(s) removed".to_string(),
                "tests/billing.rs: adds `#[ignore]`".to_string()
            ],
            "a non-test file and a changed (not removed) assertion are not flagged"
        );
    }
}
