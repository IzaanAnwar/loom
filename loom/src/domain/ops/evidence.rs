use serde_json::json;

use crate::domain::event::ty;
use crate::domain::input::EvidenceAdd;
use crate::domain::model::*;
use crate::error::{Error, Result};
use crate::store::{Reader, Tx};

use super::{Ctx, emit, need_work, new_id};

const FIELDS: [&str; 6] = ["Revision", "Environment", "Checks", "Result", "Evidence", "Accepted by"];
const AUDIT_FIELDS: [&str; 7] = ["Revision", "Change", "Data read", "First minute", "Rollback", "Result", "Audited by"];
const E2E_FIELDS: [&str; 6] = ["Revision", "PR", "Image", "Specs", "Result", "Run"];

/// A qa_verified body must be a filled-in templates/verification.md (exit 3 with the reasons);
/// `ok: false` records verified QA that failed, which sends the item back to in_progress.
/// The merged PRs on `work_id` that must reach QA (`needs_qa_deploy`) and whose merge commit has no passing
/// qa_deploy evidence: QA can't be verified on a revision that never reached QA.
fn undeployed_merges(r: &dyn crate::store::Reader, ctx: &Ctx, work_id: &str) -> Result<Vec<String>> {
    let evidence = r.evidence(work_id)?;
    let mut out = Vec::new();
    let q = crate::store::PrQuery {
        work_id: Some(work_id.to_string()),
        states: vec![PrState::Merged],
        ..Default::default()
    };
    for pr in r.prs(&q)? {
        let Some(sha) = pr.merge_sha.as_deref() else { continue };
        if needs_qa_deploy(ctx.cfg, &pr) && !has_qa_deploy(&evidence, sha) && !super::proof::carrier(r, ctx.cfg, &pr)? {
            out.push(format!("{}#{}", pr.repo.rsplit('/').next().unwrap_or(&pr.repo), pr.number));
        }
    }
    Ok(out)
}

/// Whether a merged `pr` must reach QA before QA verified: its repo deploys to QA (`[deploy.repos]`) and it
/// changes more than the repo's `[deploy.no_qa]` paths.
pub fn needs_qa_deploy(cfg: &crate::config::Config, pr: &Pr) -> bool {
    let key = cfg.gh.resolve(pr.repo.rsplit('/').next().unwrap_or(&pr.repo)).map(|(k, _)| k);
    cfg.deploy.needs_qa(key.as_deref(), &pr.detail.files, pr.detail.changed_files)
}

/// Whether `evidence` has a passing qa_deploy for the merge commit `sha`.
pub fn has_qa_deploy(evidence: &[Evidence], sha: &str) -> bool {
    evidence.iter().any(|e| {
        e.kind == EvidenceKind::QaDeploy
            && e.ok
            && e.revision.as_deref().is_some_and(|rev| rev.len() >= 7 && (sha.starts_with(rev) || rev.starts_with(sha)))
    })
}

/// A merged PR newly linked to `to` brings the QA deploys its merge commit already has on the PR's other items
/// (CER-170): the deploy shipped every item the PR delivers, whichever was linked first.
pub fn share_qa_deploys(tx: &mut dyn Tx, ctx: &Ctx, pr: &Pr, to: &str) -> Result<Vec<String>> {
    let Some(merge) = pr.merge_sha.as_deref() else { return Ok(Vec::new()) };
    let mine = tx.evidence(to)?;
    let mut out = Vec::new();
    for other in pr.work_id.iter().chain(&pr.also_work).filter(|w| w.as_str() != to) {
        for e in tx.evidence(other)? {
            let rev = e.revision.clone().unwrap_or_default();
            let same = e.kind == EvidenceKind::QaDeploy && e.ok && has_qa_deploy(std::slice::from_ref(&e), merge);
            let held = mine.iter().any(|m| {
                m.kind == EvidenceKind::QaDeploy && m.reference == e.reference && m.revision.as_deref() == Some(&rev)
            });
            if !same || held || out.iter().any(|(r, f): &(Option<String>, String)| *r == e.reference && *f == rev) {
                continue;
            }
            let input = EvidenceAdd {
                work_id: to.to_string(),
                kind: EvidenceKind::QaDeploy,
                proof_n: None,
                revision: Some(rev.clone()),
                reference: e.reference.clone(),
                body_md: format!("{} (the QA deploy of {} on {other}, which {to} shares)", e.body_md.trim(), pr.url),
                ok: true,
                flags: vec![],
            };
            add(tx, ctx, &input)?;
            out.push((e.reference.clone(), rev));
        }
    }
    Ok(out.into_iter().map(|(_, r)| r).collect())
}

pub fn add(tx: &mut dyn Tx, ctx: &Ctx, input: &EvidenceAdd) -> Result<Evidence> {
    need_work(tx, &input.work_id)?;
    if let Some(n) = input.proof_n
        && !tx.proofs(&input.work_id)?.iter().any(|p| p.n == n)
    {
        return Err(Error::usage(format!("{} has no proof {n}", input.work_id)));
    }
    let flags = flags(&input.flags)?;
    let mut revision = input.revision.clone();
    if input.kind == EvidenceKind::DeployAudit {
        let problems = audit_problems(&input.body_md);
        if !problems.is_empty() {
            let msg = format!("Deploy audit refused: {}", problems.join("; "));
            return Err(Error::refused(msg).with_details(json!({"problems": problems})));
        }
        revision = revision.or_else(|| field(&input.body_md, "Revision"));
    }
    if input.kind == EvidenceKind::PreMergeE2e {
        let problems = e2e_problems(&input.body_md);
        if !problems.is_empty() {
            let msg = format!("Pre-merge E2E refused: {}", problems.join("; "));
            return Err(Error::refused(msg).with_details(json!({"problems": problems})));
        }
        revision = revision.or_else(|| field(&input.body_md, "Revision"));
    }
    if input.kind == EvidenceKind::Review && revision.is_none() {
        revision = reviewed_head(tx, ctx, &input.work_id, input.reference.as_deref())?;
    }
    if input.kind == EvidenceKind::QaVerified {
        let problems = verification_problems(&input.body_md);
        if !problems.is_empty() {
            let msg = format!("Done refused: {}", problems.join("; "));
            return Err(Error::refused(msg).with_details(json!({"problems": problems})));
        }
        revision = revision.or_else(|| field(&input.body_md, "Revision"));
        if input.ok {
            let undeployed = undeployed_merges(tx, ctx, &input.work_id)?;
            if !undeployed.is_empty() {
                let msg = format!(
                    "Done refused: no passing QA deploy yet for {} (loom records it from the deploy workflow on the \
                     merge commit; run `loom sync gh` once it has passed)",
                    undeployed.join(", ")
                );
                return Err(Error::refused(msg).with_details(json!({"undeployed": undeployed})));
            }
        }
    }
    if let Some(rev) = revision.as_deref()
        && !matches!(
            input.kind,
            EvidenceKind::QaDeploy | EvidenceKind::QaVerified | EvidenceKind::Release | EvidenceKind::DeployAudit
        )
    {
        check_revision(&*tx, &input.work_id, rev)?;
    }
    let e = Evidence {
        id: new_id(ctx.now),
        work_id: input.work_id.clone(),
        run_id: ctx.run_id.clone(),
        proof_n: input.proof_n,
        kind: input.kind,
        revision,
        reference: input.reference.clone(),
        body_md: input.body_md.clone(),
        ok: input.ok,
        created_by: ctx.actor.id.clone(),
        created_at: ctx.now,
        flags,
    };
    tx.insert_evidence(&e)?;
    let ev = ctx.event(ty::EVIDENCE_ADDED).work(Some(&e.work_id)).subject(e.id.clone());
    let mut data = json!({"kind": e.kind, "proof_n": e.proof_n});
    if !e.flags.is_empty() {
        data["flags"] = json!(e.flags);
    }
    let ev = ev.outcome(if e.ok { "ok" } else { "fail" }).data(data);
    emit(tx, ctx, ev)?;
    if e.kind == EvidenceKind::Review {
        let data = json!({"via": "evidence", "evidence": e.id});
        let (pr, head) = (e.reference.as_deref(), e.revision.as_deref());
        super::gate::record_review(tx, ctx, &e.work_id, pr, e.ok, head, data)?;
    } else if !e.flags.is_empty() {
        super::gate::restage(tx, ctx, &e.work_id, None)?;
    }
    Ok(e)
}

/// Flags are snake_case words: `fails-without-fix` is `fails_without_fix`.
fn flags(given: &[String]) -> Result<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    for f in given {
        let f = f.trim().to_ascii_lowercase().replace('-', "_");
        if f.is_empty() || f.len() > 40 || !f.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        {
            return Err(Error::usage(format!("a flag is a word such as fails_without_fix, not {f:?}")));
        }
        if !out.contains(&f) {
            out.push(f);
        }
    }
    if out.len() > 8 {
        return Err(Error::usage("at most 8 flags"));
    }
    Ok(out)
}

/// A review recorded without `--revision` is for the head it names (`--ref`), else the item's only open PR's
/// head, as synced when it was recorded: the proof matrix and the council read it against the current head.
fn reviewed_head(
    tx: &dyn crate::store::Reader,
    ctx: &Ctx,
    work_id: &str,
    reference: Option<&str>,
) -> Result<Option<String>> {
    if let Some(url) = reference.and_then(|r| super::proof::pr_url(ctx.cfg, r)) {
        return Ok(tx.pr(&url)?.and_then(|p| p.head_sha));
    }
    if reference.is_some_and(|r| !r.trim().is_empty()) {
        return Ok(None);
    }
    let q = crate::store::PrQuery {
        work_id: Some(work_id.to_string()),
        states: vec![PrState::Open, PrState::Draft],
        ..Default::default()
    };
    let open = tx.prs(&q)?;
    Ok(match open.as_slice() {
        [only] => only.head_sha.clone(),
        _ => None,
    })
}

/// The deploy audit template's rules (templates/deploy-audit.md): every field filled, Revision a SHA, and what was
/// read, what happens at deploy and the result described, not only linked.
pub fn audit_problems(body_md: &str) -> Vec<String> {
    let mut problems = Vec::new();
    for name in AUDIT_FIELDS {
        match field(body_md, name) {
            Some(v) if !v.is_empty() && !is_placeholder(&v) => {}
            _ => problems.push(format!("'{name}:' is missing or still a template placeholder")),
        }
    }
    problems.extend(sha_problem(body_md, "the audited commit SHA"));
    problems.extend(described(body_md, &["Data read", "First minute", "Result"]));
    problems
}

/// The pre-merge E2E template's rules (templates/pre-merge-e2e.md): every field filled, Revision the PR head SHA, and
/// the specs and result described, not only linked.
pub fn e2e_problems(body_md: &str) -> Vec<String> {
    let mut problems = Vec::new();
    for name in E2E_FIELDS {
        match field(body_md, name) {
            Some(v) if !v.is_empty() && !is_placeholder(&v) => {}
            _ => problems.push(format!("'{name}:' is missing or still a template placeholder")),
        }
    }
    problems.extend(sha_problem(body_md, "the PR head SHA that ran on QA"));
    problems.extend(described(body_md, &["Specs", "Result"]));
    problems
}

fn sha_problem(body_md: &str, what: &str) -> Option<String> {
    let v = field(body_md, "Revision").filter(|v| !v.is_empty() && !is_placeholder(v))?;
    let sha = (7..=40).contains(&v.len()) && v.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f'));
    (!sha).then(|| format!("'Revision:' must be {what}"))
}

fn described(body_md: &str, names: &[&str]) -> Vec<String> {
    let mut problems = Vec::new();
    for name in names {
        let v = field(body_md, name).unwrap_or_default();
        let words: String =
            v.split_whitespace().map(without_url).flat_map(str::chars).filter(|c| !c.is_ascii_punctuation()).collect();
        if words.is_empty() {
            problems.push(format!("'{name}:' must describe what was checked and observed, not only link to it"));
        }
    }
    problems
}

/// The first line starting with `<name>:`, trimmed.
fn field(body: &str, name: &str) -> Option<String> {
    let key = format!("{name}:");
    body.lines().find_map(|l| l.strip_prefix(key.as_str())).map(|v| v.trim().to_string())
}

/// A URL runs to the next space.
fn without_url(word: &str) -> &str {
    let cut = [word.find("http://"), word.find("https://")].into_iter().flatten().min();
    &word[..cut.unwrap_or(word.len())]
}

fn is_placeholder(v: &str) -> bool {
    v.starts_with('<') && v.ends_with('>')
}

/// The verification template's format rules: every field filled, no placeholder, Revision a commit SHA,
/// Checks and Result more than links. The problems, empty when the body passes.
pub fn verification_problems(body_md: &str) -> Vec<String> {
    let mut problems = Vec::new();
    for name in FIELDS {
        match field(body_md, name) {
            Some(v) if !v.is_empty() && !is_placeholder(&v) => {}
            _ => problems.push(format!("'{name}:' is missing or still a template placeholder")),
        }
    }
    problems.extend(sha_problem(body_md, "the deployed commit SHA"));
    problems.extend(described(body_md, &["Checks", "Result"]));
    problems
}

/// The commits loom knows for an item: its PRs' heads and merges, the commits sync read on them, and the commits
/// its sessions made on its branch. Newest last.
fn known_commits(r: &dyn Reader, work_id: &str) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for p in r.prs(&crate::store::PrQuery { work_id: Some(work_id.into()), ..Default::default() })? {
        out.extend(p.merge_sha);
        out.extend(p.head_sha);
    }
    let q = crate::store::EventQuery {
        work_id: Some(work_id.into()),
        kinds: vec![ty::COMMIT_SEEN.into(), ty::GIT_COMMIT.into()],
        limit: Some(500),
        newest_first: true,
        ..Default::default()
    };
    for e in r.events(&q)? {
        let sha = e
            .data
            .get("sha")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string)
            .or_else(|| (e.kind == ty::GIT_COMMIT).then(|| e.subject.clone()).flatten());
        out.extend(sha.filter(|s| s.len() >= 7 && s.chars().all(|c| c.is_ascii_hexdigit())));
    }
    Ok(out)
}

fn same_commit(a: &str, b: &str) -> bool {
    let (a, b) = (a.to_lowercase(), b.to_lowercase());
    a == b || (a.len().min(b.len()) >= 7 && (a.starts_with(&b) || b.starts_with(&a)))
}

/// A revision must be a commit of the item's PR or branch, when loom knows any; refused with the nearest match.
pub fn check_revision(r: &dyn Reader, work_id: &str, rev: &str) -> Result<()> {
    let rev = rev.trim();
    let known = known_commits(r, work_id)?;
    if known.is_empty() || known.iter().any(|k| same_commit(k, rev)) {
        return Ok(());
    }
    let common =
        |k: &String| k.to_lowercase().chars().zip(rev.to_lowercase().chars()).take_while(|(a, b)| a == b).count();
    let nearest = known.iter().max_by_key(|k| common(k)).cloned().unwrap_or_default();
    Err(Error::refused(format!(
        "{rev} is not a commit of {work_id}'s PRs or branch as loom knows them; the nearest is {}. Record the head you \
         checked (`gh pr view <n> --json headRefOid`), or `loom sync gh` first if it was just pushed",
        &nearest[..nearest.len().min(12)]
    )))
}

/// Records new evidence in place of a wrong entry on the same item: the old row stays, marked superseded, and reads
/// skip it. Evidence is never deleted.
pub fn supersede(tx: &mut dyn Tx, ctx: &Ctx, old: &str, input: &EvidenceAdd) -> Result<Evidence> {
    let prev = tx.evidence_item(old)?.ok_or_else(|| Error::not_found("evidence", old))?;
    if prev.work_id != input.work_id {
        return Err(Error::usage(format!("{old} is evidence on {}, not {}", prev.work_id, input.work_id)));
    }
    let e = add(tx, ctx, input)?;
    if !tx.supersede_evidence(&prev.id, &e.id)? {
        return Err(Error::refused(format!("{old} was already superseded")));
    }
    let ev = ctx.event(ty::EVIDENCE_SUPERSEDED).work(Some(&e.work_id)).subject(prev.id.clone());
    emit(tx, ctx, ev.data(json!({"by": e.id, "kind": prev.kind, "revision": prev.revision})))?;
    Ok(e)
}

#[cfg(test)]
mod tests {
    use super::{audit_problems, e2e_problems, verification_problems};

    #[test]
    fn pre_merge_e2e_template() {
        let template = include_str!("../../../../templates/pre-merge-e2e.md");
        assert_eq!(e2e_problems(template).len(), 6);
        let good = "Revision: 5195192bbbb\nPR: app#519\nImage: app:5195192\nSpecs: email-security specs on rel-chromium\n\
                    Result: 14 passed\nRun: https://github.com/o/app/actions/runs/1\n";
        assert!(e2e_problems(good).is_empty(), "{:?}", e2e_problems(good));
        let linked = good.replace("Result: 14 passed", "Result: https://x/y");
        assert_eq!(
            e2e_problems(&linked),
            vec!["'Result:' must describe what was checked and observed, not only link to it"]
        );
    }

    #[test]
    fn deploy_audit_template() {
        let template = include_str!("../../../../templates/deploy-audit.md");
        assert_eq!(audit_problems(template).len(), 7);
        let good = "Revision: 9f8e7d6\nChange: V140 adds a column\nData read: 0 rows in pending_orders\n\
                    First minute: the backfill job reads 0 rows\nRollback: drop the column\nResult: safe\nAudited by: owner\n";
        assert!(audit_problems(good).is_empty());
        let linked = good.replace("0 rows in pending_orders", "https://example.test/q");
        assert_eq!(audit_problems(&linked).len(), 1);
    }

    const GOOD: &str = "Revision: 3f9a2c1\nEnvironment: QA\nChecks: ran the alert job\nResult: one email arrived\n\
                        Evidence: https://example.test/run/1\nAccepted by: owner\n";

    #[test]
    fn a_filled_template_passes() {
        assert!(verification_problems(GOOD).is_empty());
    }

    #[test]
    fn template_refusals() {
        let template = include_str!("../../../../templates/verification.md");
        assert_eq!(verification_problems(template).len(), 6);
        let bad_sha = GOOD.replace("3f9a2c1", "main");
        assert_eq!(verification_problems(&bad_sha), vec!["'Revision:' must be the deployed commit SHA"]);
        let links_only = GOOD.replace("ran the alert job", "https://example.test/x");
        assert_eq!(
            verification_problems(&links_only),
            vec!["'Checks:' must describe what was checked and observed, not only link to it"]
        );
        let missing = GOOD.replace("Accepted by: owner\n", "");
        assert_eq!(verification_problems(&missing), vec!["'Accepted by:' is missing or still a template placeholder"]);
        let wrapped = GOOD.replace("one email arrived", "(https://example.test/x)");
        assert_eq!(verification_problems(&wrapped).len(), 1);
        let upper = GOOD.replace("3f9a2c1", "3F9A2C1");
        assert_eq!(verification_problems(&upper).len(), 1);
    }
}
