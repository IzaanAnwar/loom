//! Review evidence from a reviewer run's final report. Each PR it reviewed gets a pair of lines:
//!
//! ```text
//! Review verdict: pass            (or fail)
//! Reviewed: acme/app#23@<the full 40-character head sha>
//! ```
//!
//! and loom records each pair when the run ends, as the reviewer's run, for that PR only and only while the sha is
//! its head. Quoted lines and code blocks never count. The merge gate's independence check is unchanged.

use sha2::Digest;

use super::{Ctx, actor_for};
use crate::config::Config;
use crate::domain::input::EvidenceAdd;
use crate::domain::model::*;
use crate::error::Result;
use crate::store::Tx;

const PASS: [&str; 6] = ["pass", "passed", "approve", "approved", "ready", "clean"];
const FAIL: [&str; 8] = ["fail", "failed", "blocked", "block", "changes", "reject", "rejected", "blocking"];

/// One verdict on one PR: `ok` (pass), the PR as written (`acme/app#23`) and the head it read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Verdict {
    pub ok: bool,
    pub pr: String,
    pub sha: String,
}

/// The report's lines with markdown emphasis and list marks removed; a line in a code fence or block, an indented
/// block or an HTML quote is blank, so nothing pairs across it. A `>` quote keeps its `>`, so its key never matches.
fn plain_lines(report: &str) -> Vec<String> {
    let (mut fenced, mut quoted) = (false, false);
    let mut out = Vec::new();
    for raw in report.lines() {
        let line = raw.trim();
        let lower = line.to_ascii_lowercase();
        let fence = line.starts_with("```") || line.starts_with("~~~");
        let opens = lower.contains("<blockquote");
        let indented = raw.starts_with("    ") || raw.starts_with('\t');
        let skip = fenced || quoted || fence || opens || indented;
        fenced ^= fence;
        quoted = (quoted || opens) && !lower.contains("</blockquote>");
        out.push(if skip {
            String::new()
        } else {
            line.trim_start_matches(['-', '*', ' ']).replace(['*', '`', '_'], "")
        });
    }
    out
}

/// The verdict a `Review verdict:` line gives, if it gives exactly one.
fn verdict_of(line: &str) -> Option<bool> {
    let (key, value) = line.split_once(':')?;
    if !matches!(key.trim().to_ascii_lowercase().as_str(), "review verdict" | "verdict") {
        return None;
    }
    let value = value.to_ascii_lowercase();
    let words: Vec<&str> = value.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let pass = words.iter().any(|w| PASS.contains(w));
    let fail = words.iter().any(|w| FAIL.contains(w));
    match (pass, fail) {
        (true, false) => Some(true),
        (false, true) => Some(false),
        _ => None,
    }
}

/// The PR and full head sha a `Reviewed: <pr>@<sha>` line names.
fn reviewed_of(line: &str) -> Option<(String, String)> {
    let (key, value) = line.split_once(':')?;
    if !key.trim().eq_ignore_ascii_case("reviewed") {
        return None;
    }
    let (pr, sha) = value.trim().rsplit_once('@')?;
    let full = sha.len() == 40 && sha.chars().all(|c| c.is_ascii_hexdigit());
    (full && pr.contains('#')).then(|| (pr.trim().to_string(), sha.to_ascii_lowercase()))
}

/// Each verdict the report gives: a `Review verdict:` line immediately followed by its `Reviewed:` line.
pub fn parse(report: &str) -> Vec<Verdict> {
    let lines = plain_lines(report);
    lines
        .windows(2)
        .filter_map(|pair| {
            let ok = verdict_of(&pair[0])?;
            let (pr, sha) = reviewed_of(&pair[1])?;
            Some(Verdict { ok, pr, sha })
        })
        .collect()
}

/// What a report's verdicts came to: the evidence recorded, and each passing verdict refused for what its review
/// lacks, in loom's words.
#[derive(Debug, Default)]
pub struct Recorded {
    pub ids: Vec<String>,
    pub refused: Vec<String>,
}

/// Records each verdict in `report` for the reviewer run `run`, once: nothing for another kind of run, or for a PR
/// loom doesn't know or whose head is not the sha reviewed. The whole report is the evidence's body. A pass whose
/// report lacks a part the merge gate requires is refused here, not recorded to fail at the merge.
pub fn record(tx: &mut dyn Tx, ctx: &Ctx, run: &Run, report: &str) -> Result<Recorded> {
    let mut out = Recorded::default();
    if run.kind != RunKind::Reviewer {
        return Ok(out);
    }
    let reviewer = Ctx {
        actor: actor_for(&*tx, &run.actor_id)?,
        run_id: Some(run.id.clone()),
        session_id: run.session_id.clone(),
        grant: None,
        on_behalf_of: None,
        ..ctx.clone()
    };
    let body = report.trim();
    for v in parse(report) {
        let Some(pr) = head_pr(&*tx, ctx.cfg, &v)? else { continue };
        let Some(work) = pr.work_id.clone().or_else(|| run.work_id.clone()) else { continue };
        let key = format!("review_report.{}.{}", run.id, digest(&format!("{}@{}:{}", pr.url, v.sha, v.ok)));
        if tx.meta(&key)?.is_some() {
            continue;
        }
        let input = EvidenceAdd {
            work_id: work,
            kind: EvidenceKind::Review,
            proof_n: None,
            revision: Some(v.sha.clone()),
            reference: Some(pr.url.clone()),
            body_md: format!("The reviewer's final report (recorded by loom when its run ended):\n\n{body}"),
            ok: v.ok,
            flags: Vec::new(),
        };
        let lacks = super::evidence::review_lacks(&*tx, ctx.cfg, &super::need_work(&*tx, &input.work_id)?, &input)?;
        if !lacks.is_empty() {
            let lacks = lacks.join("; and ");
            out.refused.push(format!("the pass on {}@{} is not recorded: it lacks {lacks}", v.pr, v.sha));
            continue;
        }
        tx.set_meta(&key, "recorded")?;
        out.ids.push(super::evidence::add(tx, &reviewer, &input)?.id);
    }
    Ok(out)
}

/// The PR a verdict names, when loom knows it and its head is the sha reviewed.
fn head_pr(tx: &dyn Tx, cfg: &Config, v: &Verdict) -> Result<Option<Pr>> {
    let Some(url) = super::proof::pr_url(cfg, &v.pr) else { return Ok(None) };
    let pr = tx.pr(&url)?;
    Ok(pr.filter(|p| p.head_sha.as_deref().is_some_and(|h| h.eq_ignore_ascii_case(&v.sha))))
}

fn digest(s: &str) -> String {
    sha2::Sha256::digest(s.as_bytes()).iter().take(8).map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "1234567abcdef0123456789abcdef0123456789a";
    const B: &str = "abcdef0123456789abcdef0123456789abcdef01";

    #[test]
    fn each_verdict_pairs_with_the_line_after_it() {
        let report =
            format!("Review verdict: fail\nReviewed: app#25@{A}\n\nReview verdict: pass\nReviewed: app#27@{B}\n");
        let found = parse(&report);
        let pairs: Vec<(bool, &str)> = found.iter().map(|v| (v.ok, v.pr.as_str())).collect();
        assert_eq!(pairs, [(false, "app#25"), (true, "app#27")], "each PR keeps its own verdict");
    }

    #[test]
    fn quoted_fenced_short_and_mixed_verdicts_never_count() {
        assert!(parse(&format!("> Review verdict: pass\n> Reviewed: app#25@{A}")).is_empty(), "quoted");
        assert!(parse(&format!("```\nReview verdict: pass\nReviewed: app#25@{A}\n```")).is_empty(), "fenced");
        assert!(parse("Review verdict: pass\nReviewed: app#25@1234567").is_empty(), "a short sha");
        assert!(parse(&format!("Review verdict: pass|fail\nReviewed: app#25@{A}")).is_empty(), "a template");
        assert!(parse(&format!("Review verdict: pass\n\nReviewed: app#25@{A}")).is_empty(), "not adjacent");
        let indented = format!("    Review verdict: pass\n    Reviewed: app#25@{A}");
        assert!(parse(&indented).is_empty(), "an indented block");
        let html = format!("<blockquote>\nReview verdict: pass\nReviewed: app#25@{A}\n</blockquote>");
        assert!(parse(&html).is_empty(), "an HTML quote");
        let across = format!("Review verdict: pass\n```\nx\n```\nReviewed: app#25@{A}");
        assert!(parse(&across).is_empty(), "nothing pairs across a fence");
        let marked = format!("**Review verdict:** pass\n- Reviewed: `app#25@{A}`");
        assert_eq!(parse(&marked), [Verdict { ok: true, pr: "app#25".into(), sha: A.into() }]);
    }
}
