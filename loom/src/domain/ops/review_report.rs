//! Review evidence from a reviewer run's final report. The report ends with
//!
//! ```text
//! Review verdict: pass            (or fail)
//! Reviewed: app#23@1a2b3c4        (each PR read, at the head read)
//! ```
//!
//! and loom records it when the run ends, as the reviewer's run. The merge gate's independence check is unchanged.

use sha2::Digest;

use super::{Ctx, actor_for};
use crate::domain::input::EvidenceAdd;
use crate::domain::model::*;
use crate::error::Result;
use crate::store::Tx;

/// The most of a report kept as the evidence's body.
const MAX_BODY: usize = 6000;

/// A report's verdict (`true`: pass) and what it reviewed (`<pr>@<sha>` each), when it says both.
pub fn parse(report: &str) -> Option<(bool, Vec<String>)> {
    let mut verdict = None;
    let mut reviewed = Vec::new();
    for line in report.lines() {
        let line = line.trim().trim_start_matches(['-', '*', '>', ' ']).replace(['*', '`', '_'], "");
        let Some((key, value)) = line.split_once(':') else { continue };
        let value = value.trim();
        match key.trim().to_ascii_lowercase().as_str() {
            "review verdict" | "verdict" => {
                let value = value.to_ascii_lowercase();
                let first = value.split(|c: char| !c.is_alphanumeric()).next().unwrap_or_default();
                verdict = match first {
                    "pass" | "passed" | "approve" | "approved" | "ready" | "clean" => Some(true),
                    "fail" | "failed" | "blocked" | "block" | "changes" | "reject" | "rejected" => Some(false),
                    _ => verdict,
                };
            }
            "reviewed" => {
                reviewed.extend(value.split([' ', ',']).map(str::trim).filter(|r| r.contains('@')).map(str::to_string))
            }
            _ => {}
        }
    }
    let verdict = verdict?;
    (!reviewed.is_empty()).then_some((verdict, reviewed))
}

/// Records `report`'s verdict for the reviewer run `run` once: nothing for another kind of run, a run with no item,
/// or a report without a verdict and what it reviewed. The evidence's id, when one was recorded.
pub fn record(tx: &mut dyn Tx, ctx: &Ctx, run: &Run, report: &str) -> Result<Option<String>> {
    if run.kind != RunKind::Reviewer {
        return Ok(None);
    }
    let (Some(work), Some((ok, reviewed))) = (run.work_id.clone(), parse(report)) else { return Ok(None) };
    let hash: String =
        sha2::Sha256::digest(report.trim().as_bytes()).iter().take(8).map(|b| format!("{b:02x}")).collect();
    let key = format!("review_report.{}", run.id);
    if tx.meta(&key)?.as_deref() == Some(hash.as_str()) {
        return Ok(None);
    }
    tx.set_meta(&key, &hash)?;
    let reviewer = Ctx {
        actor: actor_for(&*tx, &run.actor_id)?,
        run_id: Some(run.id.clone()),
        session_id: run.session_id.clone(),
        grant: None,
        on_behalf_of: None,
        ..ctx.clone()
    };
    let body: String = report.trim().chars().take(MAX_BODY).collect();
    let input = EvidenceAdd {
        work_id: work,
        kind: EvidenceKind::Review,
        proof_n: None,
        revision: None,
        reference: Some(reviewed.join(" ")),
        body_md: format!("The reviewer's final report (recorded by loom when its run ended):\n\n{body}"),
        ok,
        flags: Vec::new(),
    };
    Ok(Some(super::evidence::add(tx, &reviewer, &input)?.id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_says_its_verdict_and_what_it_read() {
        let report =
            "Findings: none blocking.\n\n**Review verdict:** pass\n- Reviewed: `app#23@1a2b3c4d`, app#24@5e6f7a8b\n";
        assert_eq!(parse(report), Some((true, vec!["app#23@1a2b3c4d".into(), "app#24@5e6f7a8b".into()])));
        assert_eq!(
            parse("Verdict: changes requested\nReviewed: app#23@1a2b3c4d"),
            Some((false, vec!["app#23@1a2b3c4d".into()]))
        );
        assert_eq!(parse("Review verdict: pass"), None, "no head named: nothing to record");
        assert_eq!(parse("Reviewed: app#23@1a2b3c4d"), None, "no verdict");
        assert_eq!(parse("Review verdict: maybe\nReviewed: app#23@1a2b3c4d"), None);
    }
}
