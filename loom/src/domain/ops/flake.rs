//! Flaky tests (CER-201): a test that failed and then passed on a rerun of the same commit, one row per repo and test
//! with each such run. Sync records one on its own when a run on a merged commit or tag goes from failure to success
//! (the test is the workflow then, since GitHub's run data doesn't name tests); people add the test by name.

use serde_json::json;

use super::{Ctx, emit};
use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::model::*;
use crate::error::{Error, Result};
use crate::store::{Reader, Tx};

#[derive(Clone, Debug, Default)]
pub struct Seen {
    pub repo: String,
    pub test: String,
    pub run: String,
    pub sha: Option<String>,
    pub at: Option<Ts>,
    pub work: Option<String>,
}

fn provenance(ctx: &Ctx) -> Provenance {
    match ctx.source {
        Source::Sync | Source::Hook => Provenance::Observed,
        _ if ctx.is_human() => Provenance::Human,
        _ => Provenance::AgentClaim,
    }
}

/// Records a failed-then-passed run of `test`, adding its flake the first time. False in `.1` when the run was
/// a hit already.
pub fn seen(tx: &mut dyn Tx, ctx: &Ctx, s: &Seen) -> Result<(Flake, bool)> {
    let repo = s.repo.rsplit('/').next().unwrap_or(&s.repo).trim().to_string();
    let test = s.test.trim().to_string();
    if repo.is_empty() || test.is_empty() || s.run.trim().is_empty() {
        return Err(Error::usage("a flake needs --repo, --test and --run"));
    }
    if let Some(w) = &s.work {
        super::need_work(&*tx, w)?;
    }
    let flake = match tx.flake_by_test(&repo, &test)? {
        Some(f) => f,
        None => tx.put_flake(&Flake {
            id: String::new(),
            repo: repo.clone(),
            test: test.clone(),
            status: FlakeStatus::Open,
            quarantine_ref: None,
            fix_ref: None,
            work_id: s.work.clone(),
            created_at: ctx.now,
            hits: Vec::new(),
        })?,
    };
    let hit = FlakeHit {
        run_ref: s.run.trim().to_string(),
        sha: s.sha.clone(),
        at: s.at.unwrap_or(ctx.now),
        provenance: provenance(ctx),
        recorded_by: ctx.actor.id.clone(),
    };
    let new = tx.add_flake_hit(&flake.id, &hit)?;
    if new {
        let ev = ctx.event(ty::FLAKE_SEEN).work(flake.work_id.as_deref()).subject(flake.id.clone()).data(json!({
            "repo": repo, "test": test, "run": hit.run_ref, "sha": hit.sha, "provenance": hit.provenance,
        }));
        emit(tx, ctx, ev)?;
    }
    let mut flake = tx.flake(&flake.id)?.ok_or_else(|| Error::internal("flake not stored"))?;
    if new && flake.status == FlakeStatus::Fixed {
        flake.status = FlakeStatus::Open;
        flake = tx.put_flake(&flake)?;
    }
    Ok((flake, new))
}

/// Kept out of the blocking run by `reference` until it is fixed; a hit meanwhile leaves it quarantined.
pub fn quarantine(tx: &mut dyn Tx, ctx: &Ctx, id: &str, reference: &str) -> Result<Flake> {
    let mut f = tx.flake(id)?.ok_or_else(|| Error::not_found("flake", id))?;
    f.quarantine_ref = Some(super::mistake::fix_ref(reference)?);
    f.status = FlakeStatus::Quarantined;
    let f = tx.put_flake(&f)?;
    let ev = ctx.event(ty::FLAKE_CHANGED).work(f.work_id.as_deref()).subject(f.id.clone()).data(json!({
        "status": f.status, "ref": f.quarantine_ref,
    }));
    emit(tx, ctx, ev)?;
    Ok(f)
}

pub fn fixed(tx: &mut dyn Tx, ctx: &Ctx, id: &str, fix: &str) -> Result<Flake> {
    let mut f = tx.flake(id)?.ok_or_else(|| Error::not_found("flake", id))?;
    f.fix_ref = Some(super::mistake::fix_ref(fix)?);
    f.status = FlakeStatus::Fixed;
    let f = tx.put_flake(&f)?;
    let ev = ctx.event(ty::FLAKE_CHANGED).work(f.work_id.as_deref()).subject(f.id.clone()).data(json!({
        "status": f.status, "fix": f.fix_ref,
    }));
    emit(tx, ctx, ev)?;
    Ok(f)
}

/// Open ones first, then quarantined, most hits first; fixed ones only with `all`.
pub fn list(r: &dyn Reader, repo: Option<&str>, all: bool) -> Result<Vec<Flake>> {
    let mut out: Vec<Flake> = r
        .flakes()?
        .into_iter()
        .filter(|f| repo.is_none_or(|x| f.repo == x) && (all || f.status != FlakeStatus::Fixed))
        .collect();
    out.sort_by(|a, b| a.status.cmp(&b.status).then(b.hits.len().cmp(&a.hits.len())).then(a.id.cmp(&b.id)));
    Ok(out)
}

/// The red run of `d`'s workflow on its commit, before `d` is stored: `d` itself as it was, or another run.
pub fn failed_run(r: &dyn Reader, d: &Deploy) -> Result<Option<Deploy>> {
    Ok(r.deploys(&d.repo, &d.sha)?
        .into_iter()
        .find(|x| x.workflow == d.workflow && x.conclusion.as_deref() == Some("failure")))
}

/// Sync saw `d` pass on a commit where the same workflow had failed (`before` is the run's previous state, or another
/// run of the workflow on that commit): a flake hit for the workflow, and the code defect recorded for the red run
/// becomes a `flaky_test`.
pub fn rerun_passed(tx: &mut dyn Tx, ctx: &Ctx, d: &Deploy, failed: &Deploy) -> Result<Flake> {
    let run = failed.url.clone().unwrap_or_else(|| failed.id.clone());
    let dedupe = super::mistake::ci_dedupe(&run);
    let seen_as = Seen {
        repo: d.repo.clone(),
        test: d.workflow.clone(),
        run,
        sha: Some(d.sha.clone()),
        at: d.updated_at.or(Some(ctx.now)),
        work: None,
    };
    let (flake, _) = seen(tx, ctx, &seen_as)?;
    if let Some(mut m) = tx.mistake_by_dedupe(&dedupe)?
        && m.kind == MistakeKind::CodeDefect
    {
        m.kind = MistakeKind::FlakyTest;
        m.class_id = None;
        m.leak = false;
        tx.update_mistake(&m)?;
        let ev = ctx.event(ty::MISTAKE_NOTED).work(m.work_id.as_deref()).subject(m.id.clone()).data(json!({
            "kind": m.kind, "flake": flake.id, "provenance": Provenance::Observed,
        }));
        emit(tx, ctx, ev)?;
    }
    Ok(flake)
}
