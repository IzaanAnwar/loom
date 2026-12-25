//! The server syncs GitHub on its own: on `[sync] interval`, and within seconds of a hook asking (a push, a PR
//! created, a merge). `gh` runs off the database thread; each step's result is written as `service:gh`.

use std::time::{Duration, Instant};

use super::worker::DbHandle;
use crate::clock::Ts;
use crate::domain::model::Source;
use crate::domain::ops;
use crate::gh::{cmd, mirror, pipeline, sync::ACTOR, writeback};

const ESCALATE_EVERY: Duration = Duration::from_secs(60);
/// The truth check runs after every sync and at least this often.
const TRUTH_EVERY: Duration = Duration::from_secs(10 * 60);
const POLL: Duration = Duration::from_secs(5);
const FIRST_AFTER: Duration = Duration::from_secs(3);

pub async fn sync_github(db: DbHandle, interval: Duration) {
    tokio::time::sleep(FIRST_AFTER).await;
    let mut last: Option<Instant> = None;
    let mut escalated: Option<Instant> = None;
    let mut checked: Option<Instant> = None;
    loop {
        let due = last.is_none_or(|t| t.elapsed() >= interval) || requested(&db).await;
        if due {
            last = Some(Instant::now());
            if let Err(e) = sync_once(&db).await {
                crate::errln!("loom serve: GitHub sync: {e}");
            }
        }
        if let Err(e) = post_mirrors(&db).await {
            crate::errln!("loom serve: posting comments to GitHub: {e}");
        }
        if due || checked.is_none_or(|t: Instant| t.elapsed() >= TRUTH_EVERY) {
            checked = Some(Instant::now());
            if let Err(e) = db.write_as(ACTOR, Source::Sync, |tx, ctx| ops::truth::sweep(tx, ctx, true)).await {
                crate::errln!("loom serve: keeping the board true: {}", e.message);
            }
        }
        if escalated.is_none_or(|t| t.elapsed() >= ESCALATE_EVERY) {
            escalated = Some(Instant::now());
            if let Err(e) = db.write_as(ACTOR, Source::Sync, |tx, ctx| ops::reach::sweep(tx, ctx)).await {
                crate::errln!("loom serve: chasing unanswered requests and unreachable sessions: {}", e.message);
            }
        }
        tokio::time::sleep(POLL).await;
    }
}

/// Comments asked to go to GitHub too: posted within one poll, each once.
async fn post_mirrors(db: &DbHandle) -> Result<(), String> {
    let (jobs, t) = db
        .read(|r, ctx| Ok((ops::comment::pending_mirrors(r)?, cmd::timeout(r, ctx.cfg))))
        .await
        .map_err(|e| e.message)?;
    for job in jobs {
        let result = {
            let job = job.clone();
            tokio::task::spawn_blocking(move || mirror::perform(&job, t)).await.map_err(|e| e.to_string())?
        };
        db.write_as(ACTOR, Source::Sync, move |tx, ctx| ops::comment::record_mirror(tx, ctx, &job, &result))
            .await
            .map_err(|e| e.message)?;
    }
    Ok(())
}

/// A hook's request newer than the last attempt.
async fn requested(db: &DbHandle) -> bool {
    db.read(|r, _| {
        let asked: Option<Ts> = r.meta(pipeline::REQUESTED_KEY)?.and_then(|v| v.parse().ok());
        let tried = pipeline::SyncHealth::read(r)?.attempt_at;
        Ok(asked.is_some_and(|a| tried.is_none_or(|t| a > t)))
    })
    .await
    .unwrap_or(false)
}

async fn sync_once(db: &DbHandle) -> Result<(), String> {
    let planned = db.read(|r, ctx| Ok((pipeline::plan(r, ctx.cfg, ctx.now)?, ctx.now))).await;
    let (plan, at) = match planned {
        Ok(p) => p,
        Err(e) => {
            let msg = e.message.clone();
            let _ = db.write_as(ACTOR, Source::Sync, move |tx, ctx| pipeline::record_failure(tx, ctx, &msg)).await;
            return Err(e.message);
        }
    };
    let plan_timeout = plan.gh_timeout;
    let fetched = {
        let plan = plan.clone();
        tokio::task::spawn_blocking(move || pipeline::fetch(&plan, at)).await.map_err(|e| e.to_string())?
    };
    let all = apply_stepped(db, plan, fetched).await?;
    // What the writes asked of GitHub's commits and couldn't fetch under the lock, off the database thread.
    if let Ok(cfg) = db.read(|_, ctx| Ok(ctx.cfg.clone())).await {
        let _ = tokio::task::spawn_blocking(move || crate::gh::heads::answer_pending(&cfg)).await;
        if crate::gh::heads::unsaved() {
            let _ = db.write(|tx, _| crate::gh::heads::save(tx)).await;
        }
    }
    if let Some(e) = all.health.error.filter(|_| all.prs.is_none()) {
        return Err(e);
    }
    let t = plan_timeout;
    let writes = db.read(|r, _| writeback::plan(r)).await.map_err(|e| e.message)?;
    for w in writes {
        let result = {
            let w = w.clone();
            tokio::task::spawn_blocking(move || writeback::perform(&w, t)).await.map_err(|e| e.to_string())?
        };
        db.write_as(ACTOR, Source::Sync, move |tx, ctx| writeback::record(tx, ctx, &w, &result))
            .await
            .map_err(|e| e.message)?;
    }
    let notes = db.read(|r, _| crate::gh::jira_note::plan(r)).await.map_err(|e| e.message)?;
    for n in notes {
        let result = {
            let n = n.clone();
            tokio::task::spawn_blocking(move || crate::gh::jira_note::perform(&n, t))
                .await
                .map_err(|e| e.to_string())?
        };
        db.write_as(ACTOR, Source::Sync, move |tx, ctx| crate::gh::jira_note::record(tx, ctx, &n, &result))
            .await
            .map_err(|e| e.message)?;
    }
    Ok(())
}

/// Writes a fetched sync in steps on the sync's own connection. A failure there, its connection's open included, is
/// recorded in the sync's health as a failed plan is.
async fn apply_stepped(
    db: &DbHandle,
    plan: pipeline::Plan,
    fetched: pipeline::Fetched,
) -> Result<pipeline::SyncAll, String> {
    let stepped = db
        .steps_as(ACTOR, Source::Sync, move |steps| {
            // The clones are read before the writes, on this thread, so no step runs git under the lock.
            let _memo = crate::gh::cmd::git_memo();
            if let Ok(got) = &fetched.prs {
                let _ = steps.read(|r, cfg, now| crate::gh::sync::warm(r, cfg, &got.resp, now));
            }
            pipeline::apply_steps(&mut |step: pipeline::Step| steps.write(step), &plan, fetched)
        })
        .await;
    match stepped {
        Ok(all) => Ok(all),
        Err(e) => {
            let msg = e.message.clone();
            let _ = db.write_as(ACTOR, Source::Sync, move |tx, ctx| pipeline::record_failure(tx, ctx, &msg)).await;
            Err(e.message)
        }
    }
}

/// Jira on `[jira] interval`, while `[jira] project` is set. `acli` runs off the database thread; writes go
/// out as the user running `loom serve`, through their own acli login.
pub async fn sync_jira(db: DbHandle, interval: Duration) {
    tokio::time::sleep(FIRST_AFTER).await;
    loop {
        if let Err(e) = jira_once(&db).await {
            crate::errln!("loom serve: Jira sync: {e}");
        }
        tokio::time::sleep(interval).await;
    }
}

async fn jira_once(db: &DbHandle) -> Result<(), String> {
    use crate::jira::{ACTOR as JIRA, sync};
    let holder = sync::holder();
    let h = holder.clone();
    if !db.write_as(JIRA, Source::Sync, move |tx, ctx| sync::begin(tx, ctx.now, &h)).await.map_err(|e| e.message)? {
        return Ok(());
    }
    let out = jira_leased(db).await;
    let _ = db.write_as(JIRA, Source::Sync, move |tx, _| sync::end(tx, &holder)).await;
    out
}

async fn jira_leased(db: &DbHandle) -> Result<(), String> {
    use crate::jira::{ACTOR as JIRA, sync};
    let planned = db.read(|r, ctx| Ok((sync::plan(r, ctx), ctx.now))).await.map_err(|e| e.message)?;
    let (plan, at) = match planned {
        (Ok(p), at) => (p, at),
        (Err(e), _) => {
            let msg = e.message.clone();
            let _ = db.write_as(JIRA, Source::Sync, move |tx, ctx| sync::record_failure(tx, ctx, &msg)).await;
            return Err(e.message);
        }
    };
    let (plan, fetched, done) = tokio::task::spawn_blocking(move || {
        let fetched = sync::fetch(&plan, at);
        let done = match &fetched.ours {
            Ok(ours) => sync::perform(&sync::decide(&plan, ours).0, plan.deadline),
            Err(_) => Vec::new(),
        };
        (plan, fetched, done)
    })
    .await
    .map_err(|e| e.to_string())?;
    let report = db
        .write_as(JIRA, Source::Sync, move |tx, ctx| sync::apply(tx, ctx, &plan, &fetched, &done, true))
        .await
        .map_err(|e| e.message)?;
    report.error.map_or(Ok(()), Err)
}

/// Settles every unsettled wait: the PRs they watch are fetched from GitHub and their processes and ports probed,
/// all off the database thread, each stamped with the time it was made, and only then are their ends recorded.
pub async fn settle_waits(db: &DbHandle) -> Result<(), String> {
    let read = db.read(|r, ctx| {
        let triggers: Vec<_> = ops::wait::unsettled(r, None)?.into_iter().map(|w| w.trigger).collect();
        let have = crate::gh::required::Required::load(r)?;
        Ok((ops::wait::pr_targets(r)?, triggers, ctx.cfg.clone(), cmd::timeout(r, ctx.cfg), have))
    });
    let (prs, triggers, cfg, timeout, mut have) = read.await.map_err(|e| e.message)?;
    for pr in prs {
        let (cfg, known, at) = (cfg.clone(), have.clone(), now(db).await?);
        let fetched = tokio::task::spawn_blocking(move || crate::gh::sync::fetch_pr(&cfg, &pr, &known, timeout, at))
            .await
            .map_err(|e| e.to_string())?;
        match fetched {
            Ok(f) => {
                // A branch read for this PR stands for the next one on it.
                have = have.with(f.required(), at);
                let apply = move |tx: &mut dyn crate::store::Tx, ctx: &ops::Ctx| crate::gh::sync::apply_pr(tx, ctx, &f);
                db.write_as(ACTOR, Source::Sync, apply).await.map_err(|e| e.message)?;
            }
            Err(e) => crate::errln!("loom serve: a wait's PR: {}", e.message),
        }
    }
    let at = now(db).await?;
    let probes = tokio::task::spawn_blocking(move || ops::wait::Probes::take(&triggers, &ops::wait::ThisMachine, at))
        .await
        .map_err(|e| e.to_string())?;
    db.write_as(super::SWEEPER, Source::Sync, move |tx, ctx| ops::wait::sweep(tx, ctx, &probes))
        .await
        .map_err(|e| e.message)
}

/// The app's clock now (a test's pinned clock included).
async fn now(db: &DbHandle) -> Result<Ts, String> {
    db.read(|_, ctx| Ok(ctx.now)).await.map_err(|e| e.message)
}

#[cfg(all(test, feature = "test-fault"))]
mod tests {
    use super::*;
    use crate::server::worker::{
        channel, run_one,
        tests::{app_at, on_runtime},
    };
    use crate::store::Store;

    /// A stepped sync whose own connection can't open (another loom moved the schema) is recorded in the sync's
    /// health, as a failed plan is.
    #[test]
    fn a_stepped_sync_that_cannot_open_its_connection_is_recorded() {
        let (dir, mut app) = app_at("sync-open");
        // A sync plans only with a repo to read.
        (app.cfg.gh.owner, app.cfg.gh.repos) = ("acme".into(), [("app".into(), "acme-app".into())].into());
        let (cfg, now) = (app.cfg.clone(), app.clock.now());
        let plan = app.db.read(|r| pipeline::plan(r, &cfg, now)).unwrap();
        let fetched = pipeline::Fetched {
            at: now,
            prs: Err("not read".into()),
            renames: Default::default(),
            lineage: None,
            tags: vec![],
            threads: vec![],
            contained: vec![],
            releases: vec![],
            required: vec![],
        };
        crate::store::fault::set_schema_version(app.db.path(), 999).unwrap();
        let (handle, jobs) = channel(&app, 0).unwrap();
        let sync = on_runtime(move || Box::pin(async move { apply_stepped(&handle, plan, fetched).await.map(|_| ()) }));
        let until = Instant::now() + Duration::from_secs(30);
        while !sync.is_finished() {
            assert!(Instant::now() < until, "the stepped sync never finished");
            if let Ok(job) = jobs.recv_timeout(Duration::from_millis(50)) {
                run_one(&mut app, job);
            }
        }
        let err = sync.join().unwrap().expect_err("the connection was refused");
        assert!(err.contains("v999"), "{err}");
        let health = app.db.read(pipeline::SyncHealth::read).unwrap();
        assert!(health.error.as_deref().is_some_and(|e| e.contains("v999")), "{:?}", health.error);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
