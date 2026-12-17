//! CER-585: an agent's word against loom's facts. A report that says the tests pass is checked against the test runs
//! loom recorded for that run; with none passing after its last edit, the claim is recorded as "claimed, not proven"
//! (`claim.unproven`), and the item's card says so. A change that deletes assertions or skips tests in a test file is
//! flagged (`tests.weakened`) when it is committed.
//!
//! CER-856: the claim needs its proof before the hand-back. A subagent whose report says the tests pass with no
//! passing run after its last edit is sent back once to run them (`unproven`, read by the hand-back hooks).

use serde_json::json;

use super::{Ctx, emit};
use crate::domain::event::ty;
use crate::domain::model::*;
use crate::error::Result;
use crate::store::{EventQuery, Reader, Tx};

pub const CLAIM_UNPROVEN: &str = "claim.unproven";
pub const TESTS_WEAKENED: &str = "tests.weakened";

/// The claims about tests a report makes, in its own words ("all tests pass", "tests are green", "cargo test
/// passed"). A sentence that says a test failed or did not run claims nothing.
pub fn test_claims(report: &str) -> Vec<String> {
    let mut out = Vec::new();
    for sentence in report.split(['\n', '.', ';']) {
        let s = sentence.trim().to_lowercase();
        // Final review F-N3: the words test or tests, not letters inside another word ("latest", "contest").
        let names_tests = s.split(|c: char| !c.is_alphanumeric()).any(|w| w == "test" || w == "tests");
        if s.is_empty() || !names_tests {
            continue;
        }
        let negative = ["fail", "not run", "didn't run", "did not run", "skipped", "red", "broken", "todo"];
        if negative.iter().any(|n| s.contains(n)) {
            continue;
        }
        let positive = ["pass", "green", "all ok", "succeed", "success"];
        if positive.iter().any(|p| s.contains(p)) {
            out.push(excerpt(sentence.trim()));
        }
    }
    out
}

/// What stands for a claim whose sentence looks like it holds a credential.
pub const WITHHELD_CLAIM: &str = "a test claim (its words are withheld: they look like they hold a credential)";

/// A claim's sentence as loom repeats it (in the hook's reason, in `claim.unproven`): clipped to 160 characters,
/// unless anything in the whole sentence looks like a credential (`mask::credential_in`: a token's shape, or a
/// secret-named word given a value such as `API_TOKEN=…` or `password: …`); then `WITHHELD_CLAIM`. Checked before
/// clipping, so a cut never hides what gave it away (review of #9 round 2, S6).
fn excerpt(sentence: &str) -> String {
    if crate::domain::mask::credential_in(sentence).is_some() {
        return WITHHELD_CLAIM.to_string();
    }
    sentence.chars().take(160).collect()
}

/// The newest run of each command (its subject) among `runs`.
fn newest_per_command(runs: &[Event]) -> Vec<&Event> {
    let mut newest: std::collections::BTreeMap<Option<&str>, &Event> = std::collections::BTreeMap::new();
    for e in runs {
        let slot = newest.entry(e.subject.as_deref()).or_insert(e);
        if e.seq > slot.seq {
            *slot = e;
        }
    }
    newest.into_values().collect()
}

/// Whether test runs pass now: at least one, and the newest run of each command passed. A failing run after a pass
/// of the same tests means they don't pass.
fn pass_now(runs: &[Event]) -> bool {
    let newest = newest_per_command(runs);
    !newest.is_empty() && newest.iter().all(|e| e.outcome.as_deref() != Some("fail"))
}

/// Folders whose files are notes, reports and logs, never what the tests test: temporary folders (a session's
/// scratchpad among them) and the agent runtime's own.
const NOT_SOURCE: &[&str] =
    &["/tmp/", "/private/tmp/", "/var/folders/", "/private/var/folders/", "/scratchpad/", "/.claude/", "/AppData/Local/Temp/"];

/// An edit that can change what the tests test: a commit, a file in the run's own checkout (`checkout`, which may
/// itself sit in a temporary folder), or a file written outside `NOT_SOURCE`. Both paths are compared in one spelling
/// (`one_spelling`), so a run recorded under `/tmp` and an edit under `/private/tmp` are the same checkout.
fn is_source_edit(e: &Event, checkout: Option<&str>) -> bool {
    let path = one_spelling(e.subject.as_deref().unwrap_or(""));
    let mine = checkout.is_some_and(|c| path.starts_with(&format!("{}/", one_spelling(c).trim_end_matches('/'))));
    e.kind != ty::FILE_CHANGED || mine || !NOT_SOURCE.iter().any(|d| path.starts_with(d) || path.contains(d))
}

/// `path` in one spelling: `/` separators, followed through links as far as it exists on disk, and macOS's
/// `/private/tmp`, `/private/var` and `/private/etc` read as `/tmp`, `/var` and `/etc`, which link to them.
fn one_spelling(path: &str) -> String {
    let path = std::path::Path::new(path);
    let mut resolved = None;
    for base in path.ancestors().filter(|a| !a.as_os_str().is_empty()) {
        if let Ok(real) = std::fs::canonicalize(base) {
            resolved = path.strip_prefix(base).ok().map(|rest| if rest.as_os_str().is_empty() { real.clone() } else { real.join(rest) });
            break;
        }
    }
    let text = resolved.as_deref().unwrap_or(path).to_string_lossy().replace('\\', "/");
    // Windows' canonical form leads with `\\?\`, which the recorded paths don't.
    let text = text.strip_prefix("//?/").map(str::to_string).unwrap_or(text);
    for dir in ["/tmp", "/var", "/etc"] {
        if let Some(rest) = text.strip_prefix("/private")
            && (rest == dir || rest.starts_with(&format!("{dir}/")))
        {
            return rest.to_string();
        }
    }
    text
}

/// The run's last edit to source (a commit, or a file outside temporary folders) and the test runs that started
/// after it: a background run counts from its launch (`launched`), not from when it was read back.
struct Proof {
    last_edit: Option<Event>,
    runs: Vec<Event>,
}

fn proof(r: &dyn Reader, run_id: &str) -> Result<Proof> {
    let edits = EventQuery {
        run_id: Some(run_id.to_string()),
        kinds: vec![ty::FILE_CHANGED.into(), ty::GIT_COMMIT.into()],
        newest_first: true,
        ..Default::default()
    };
    let checkout = r.run(run_id)?.and_then(|run| run.cwd);
    let last_edit = r.events(&edits)?.into_iter().find(|e| is_source_edit(e, checkout.as_deref()));
    let since = last_edit.as_ref().map_or(0, |e| e.seq);
    let runs = r
        .events(&EventQuery {
            run_id: Some(run_id.to_string()),
            kinds: vec![ty::TEST_RAN.into()],
            after_seq: Some(since),
            ..Default::default()
        })?
        .into_iter()
        .filter(|e| e.data.get("launched").and_then(serde_json::Value::as_i64).is_none_or(|at| at > since))
        .collect();
    Ok(Proof { last_edit, runs })
}

/// Whether the run's tests pass after its last edit to source, as loom recorded them: the newest run of each command
/// started since the edit passed.
pub fn tests_proven(r: &dyn Reader, run_id: &str) -> Result<bool> {
    Ok(pass_now(&proof(r, run_id)?.runs))
}

/// Why a hand-back can't say its tests pass yet: the claim it makes, the run's last edit, and its newest test runs
/// since then. None when the report claims nothing about tests, or loom recorded a passing run after the last edit.
pub fn unproven(r: &dyn Reader, run_id: &str, report: &str) -> Result<Option<String>> {
    let claims = test_claims(report);
    let Some(claim) = claims.first() else { return Ok(None) };
    let Proof { last_edit, runs } = proof(r, run_id)?;
    if pass_now(&runs) {
        return Ok(None);
    }
    let edit = match &last_edit {
        Some(e) if e.kind == ty::GIT_COMMIT => format!("your last commit, {}", e.subject.as_deref().unwrap_or("")),
        Some(e) => format!("your last edit, {}", e.subject.as_deref().unwrap_or("")),
        None => "the start of this run".to_string(),
    };
    let failing: Vec<&str> = newest_per_command(&runs)
        .into_iter()
        .filter(|e| e.outcome.as_deref() == Some("fail"))
        .filter_map(|e| e.subject.as_deref())
        .collect();
    let seen = if failing.is_empty() {
        format!("loom recorded no test run after {edit}")
    } else {
        format!("since {edit}, the newest run of `{}` failed", failing.join("`, `"))
    };
    Ok(Some(format!(
        "loom: your report says \"{claim}\", but {seen}. Run the tests now, in the foreground or read back to the \
         end (cargo test, go test, pnpm test, swift test, dotnet test, or a script that runs them), then hand back \
         again; or say which tests you did not run. loom asks this once per run."
    )))
}

/// The meta key that marks a run as sent back once for an unproven test claim.
fn gate_key(run_id: &str) -> String {
    format!("claim.gate.{run_id}")
}

/// The hand-back gate: the refusal text for a report whose test claim has no passing run after the run's last edit,
/// once per run. The first unproven hand-back is refused and marked; any later one goes through, and `check_report`
/// records the claim as unproven if it still is. None lets the hand-back go through.
pub fn gate(tx: &mut dyn Tx, run_id: &str, report: &str) -> Result<Option<String>> {
    let key = gate_key(run_id);
    if tx.meta(&key)?.is_some() {
        return Ok(None);
    }
    let Some(reason) = unproven(&*tx, run_id, report)? else { return Ok(None) };
    tx.set_meta(&key, "asked")?;
    Ok(Some(reason))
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

/// Records what a commit does to its item's tests, when it weakens them. Review PR #106 r2: `sha` is the commit's,
/// taken after it succeeded (the post-tool hook); a review must come after it to clear the flag. A commit already
/// flagged is not recorded again (false).
pub fn record_weakened(
    tx: &mut dyn Tx,
    ctx: &Ctx,
    work: Option<&str>,
    sha: Option<&str>,
    findings: &[String],
) -> Result<bool> {
    if findings.is_empty() {
        return Ok(false);
    }
    if let Some(sha) = sha {
        let q = EventQuery { kinds: vec![TESTS_WEAKENED.into()], ..Default::default() };
        if tx.events(&q)?.iter().any(|e| e.data.get("commit").and_then(|c| c.as_str()) == Some(sha)) {
            return Ok(false);
        }
    }
    let ev = ctx.event(TESTS_WEAKENED).work(work).data(json!({"findings": findings, "commit": sha}));
    emit(tx, ctx, ev).map(|_| true)
}

/// The items with a test claim or a test weakening on record, read once through the kind index.
pub fn flagged_items(r: &dyn Reader) -> Result<std::collections::BTreeSet<String>> {
    let q = EventQuery { kinds: vec![CLAIM_UNPROVEN.into(), TESTS_WEAKENED.into()], ..Default::default() };
    Ok(r.events(&q)?.into_iter().filter_map(|e| e.work_id).collect())
}

/// An item's open flags for its card. Review PR #106 r2/r3: one rule each, shared with the checks that raise them.
/// - A test claim stands while its run's tests don't pass now (`tests_proven`: the newest run of each command since
///   the run's last edit passed), the same rule the report check used.
/// - A test weakening stands until a review passes for a revision that has the weakening commit as a proper
///   ancestor, read in the repo's clone (`gh::heads::follows`). When that can't be told (no clone, an unknown
///   commit, no SHA recorded) it stands: no ordering by time.
pub fn flags(r: &dyn Reader, cfg: &crate::config::Config, work_id: &str) -> Result<(Option<String>, Option<String>)> {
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
    let unproven = match newest(&[CLAIM_UNPROVEN])? {
        Some(c) if !c.run_id.as_deref().map(|run| tests_proven(r, run)).transpose()?.unwrap_or(false) => Some(
            c.data.get("claims").and_then(|v| v.get(0)).and_then(|v| v.as_str()).unwrap_or("tests pass").to_string(),
        ),
        _ => None,
    };
    let weakened = match newest(&[TESTS_WEAKENED])? {
        Some(e) if !reviewed_after(r, cfg, work_id, &e)? => {
            e.data.get("findings").and_then(|v| v.get(0)).and_then(|v| v.as_str()).map(str::to_string)
        }
        _ => None,
    };
    Ok((unproven, weakened))
}

/// Whether a passing review covers a revision on top of the weakening commit `e` records.
fn reviewed_after(r: &dyn Reader, cfg: &crate::config::Config, work_id: &str, e: &Event) -> Result<bool> {
    let weak = e.data.get("commit").and_then(|v| v.as_str()).unwrap_or_default();
    let Some(repo) = r.work(work_id)?.and_then(|w| w.repo) else { return Ok(false) };
    Ok(r.evidence(work_id)?.iter().any(|x| {
        x.kind == EvidenceKind::Review
            && x.ok
            && x.revision.as_deref().is_some_and(|rev| crate::gh::heads::follows(&cfg.gh, &repo, weak, rev))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Review of #8 round 2, S9: a checkout recorded under `/tmp` and an edit under `/private/tmp` (macOS links one
    /// to the other) are one checkout, so the edit is source and unproves an earlier pass.
    #[test]
    fn an_edit_in_the_checkout_counts_whichever_spelling_of_tmp_names_it() {
        let edit = |path: &str| Event {
            seq: 1,
            id: "e".into(),
            ts: "2026-11-03T10:00:00Z".parse().unwrap(),
            kind: ty::FILE_CHANGED.into(),
            actor_id: "agent:main".into(),
            session_id: None,
            run_id: None,
            work_id: None,
            decision_id: None,
            subject: Some(path.into()),
            outcome: None,
            data: serde_json::Value::Null,
            source: Source::Hook,
            notify: false,
            to_session: None,
            delivered_at: None,
            dedupe: None,
        };
        assert!(is_source_edit(&edit("/private/tmp/loom-co-s9/src/lib.rs"), Some("/tmp/loom-co-s9")));
        assert!(is_source_edit(&edit("/tmp/loom-co-s9/src/lib.rs"), Some("/private/tmp/loom-co-s9/")));
        assert!(is_source_edit(&edit("/private/var/folders/ab/T/co/a.rs"), Some("/var/folders/ab/T/co")));
        assert!(!is_source_edit(&edit("/private/tmp/notes-s9.md"), Some("/tmp/loom-co-s9")), "a note beside it is not");
    }

    #[test]
    fn a_report_claims_tests_pass_in_its_own_words_and_a_failure_claims_nothing() {
        let r = "Done. All tests pass.\nI ran cargo test and it was green; the e2e test failed once on a flake.";
        assert_eq!(test_claims(r), vec!["All tests pass".to_string(), "I ran cargo test and it was green".to_string()]);
        assert!(test_claims("Tests were not run: no Docker.").is_empty());
        assert!(test_claims("Shipped the copy change.").is_empty());
        // Final review F-N3: whole words only.
        assert!(test_claims("The latest build passed the contest review.").is_empty());
        assert_eq!(test_claims("Unit-tests pass."), vec!["Unit-tests pass".to_string()]);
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
