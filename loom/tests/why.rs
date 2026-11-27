//! CER-583: `loom work why` names the facts behind an item's stage and says which are not its own; `loom where`
//! answers merged / QA image / prod tag from commit containment.

mod common;

use std::collections::BTreeMap;

use common::*;
use loom::clock::Ts;
use loom::domain::model::*;
use loom::domain::ops;
use loom::store::Store;

fn pr(work: &str, also: &[&str], n: i64, sha: &str, at: Ts) -> Pr {
    Pr {
        also_work: also.iter().map(|s| s.to_string()).collect(),
        url: format!("https://github.com/acme/acme-app/pull/{n}"),
        repo: "acme/acme-app".into(),
        number: n,
        author_id: Some("owner".into()),
        branch: Some(format!("{}-x", work.to_lowercase())),
        base: Some("release".into()),
        work_id: Some(work.into()),
        title: Some(format!("Change {n}")),
        state: PrState::Merged,
        review: PrReview::Approved,
        awaiting: PrAwaiting::None,
        review_rounds: 1,
        ci: CiState::Success,
        checks: serde_json::json!([]),
        head_sha: Some(format!("h{n}")),
        merge_sha: Some(sha.into()),
        opened_at: Some(at),
        merged_at: Some(at),
        synced_at: at,
        detail: Default::default(),
    }
}

fn why(env: &mut Env, id: &str) -> ops::why::Why {
    let (cfg, now) = (env.cfg.clone(), env.now());
    let id = id.to_string();
    env.db
        .read(|r| {
            ops::why::why(
                r,
                &ops::Ctx {
                    cfg: &cfg,
                    now,
                    actor: ops::self_actor(&cfg),
                    session_id: None,
                    run_id: None,
                    source: Source::Cli,
                    grant: None,
                    on_behalf_of: None,
                },
                &id,
            )
        })
        .unwrap()
}

#[test]
fn an_item_merged_only_through_another_items_pr_says_so() {
    let mut env = Env::new("why-linked");
    let mine = env.work("Front door rules");
    let other = env.work("Front door origin");
    let now = env.now();
    env.as_(&human(), |tx, _| tx.upsert_pr(&pr(&other, &[&mine], 5, "aaaa111122223333", now)));
    // The sync's merge fact reaches both items the PR is linked to, as it does for a PR naming two items.
    for w in [&mine, &other] {
        let w = w.clone();
        env.emit(&human(), Source::Sync, move |ctx| {
            loom::domain::event::NewEvent::new(loom::domain::event::ty::PR_MERGED, &ctx.actor.id, Source::Sync)
                .subject("https://github.com/acme/acme-app/pull/5")
                .work(Some(&w))
        });
    }
    let w = why(&mut env, &mine);
    let linked = w.facts.iter().find(|f| f.kind == "pr").expect("the PR is a fact");
    assert!(!linked.own, "{w:?}");
    assert_eq!(linked.note.as_deref(), Some(format!("{other}'s PR; {mine} is only linked to it").as_str()));
    assert_eq!(w.stage, Stage::Merged, "the linked PR moves it: {w:?}");
    assert!(w.warnings.iter().any(|x| x.contains("no merged PR of its own")), "{w:?}");
    let theirs = why(&mut env, &other);
    assert!(theirs.facts.iter().all(|f| f.own), "{theirs:?}");
    assert!(theirs.warnings.iter().all(|x| !x.contains("no merged PR of its own")), "{theirs:?}");
}

#[test]
fn where_reports_merged_qa_image_and_prod_tag_from_commit_containment() {
    let mut env = Env::new("why-where");
    let mine = env.work("Expiry alerts");
    let other = env.work("Something else");
    let now = env.now();
    let sha = "bbbb444455556666";
    env.as_(&human(), |tx, _| {
        tx.upsert_pr(&pr(&mine, &[], 7, sha, now))?;
        tx.upsert_pr(&pr(&other, &[&mine], 8, "cccc777788889999", now))?;
        tx.upsert_deploy(&Deploy {
            id: "d1".into(),
            repo: "acme/acme-app".into(),
            sha: sha.into(),
            workflow: "Build and Deploy".into(),
            event: Some("push".into()),
            branch: Some("release".into()),
            status: "completed".into(),
            conclusion: Some("success".into()),
            url: Some("https://example.test/run/1".into()),
            created_at: Some(now),
            updated_at: Some(now),
            synced_at: now,
        })
    });
    let (cfg, t) = (env.cfg.clone(), env.now());
    let ask = |env: &mut Env| {
        env.db
            .read(|r| {
                ops::why::where_(
                    r,
                    &ops::Ctx {
                        cfg: &cfg,
                        now: t,
                        actor: ops::self_actor(&cfg),
                        session_id: None,
                        run_id: None,
                        source: Source::Cli,
                        grant: None,
                        on_behalf_of: None,
                    },
                    &mine,
                )
            })
            .unwrap()
    };
    let w = ask(&mut env);
    assert_eq!(w.places.len(), 1, "only its own PR: {w:?}");
    assert_eq!(w.linked, vec!["https://github.com/acme/acme-app/pull/8".to_string()]);
    let p = &w.places[0];
    assert_eq!(p.merged.as_deref(), Some("bbbb44445555"));
    assert!(p.qa.as_deref().is_some_and(|q| q.contains("Build and Deploy on release")), "{p:?}");
    assert_eq!(p.prod, None, "no prod tag contains the commit yet");

    // A prod tag that contains the merge commit puts it in prod.
    env.as_(&human(), |tx, _| {
        tx.insert_release(
            &Release {
                id: "REL-1".into(),
                tags: BTreeMap::from([("app".to_string(), "rel-v0.3.30".to_string())]),
                recorded_at: now,
                verified_at: None,
                work_ids: vec![],
                merged_into: None,
                rollback: Default::default(),
            },
            1,
        )?;
        tx.put_commit_tags(&CommitTags {
            repo: "acme/acme-app".into(),
            sha: sha.into(),
            tags: vec!["rel-v0.3.30".into()],
            checked_at: now,
        })
    });
    assert_eq!(ask(&mut env).places[0].prod.as_deref(), Some("app=rel-v0.3.30"));
}

// CER-583: a PR closed without merging drops its open gates, so no next step points at a review of a PR that is gone.
#[test]
fn closing_a_pr_without_merging_drops_its_open_gate() {
    let mut env = Env::new("why-closed-gate");
    let w = env.work("Expiry alerts");
    let url = "https://github.com/acme/acme-app/pull/11";
    let now = env.now();
    let mut open = pr(&w, &[], 11, "dddd000011112222", now);
    open.state = PrState::Open;
    open.merge_sha = None;
    open.merged_at = None;
    env.as_(&human(), |tx, _| tx.upsert_pr(&open));
    let d = env.as_(&session("s9"), |tx, ctx| {
        ops::decide::ask(
            tx,
            ctx,
            &loom::domain::input::DecisionAsk {
                kind: DecisionKind::Approval,
                what: "Merge gate: acme-app#11 changes billing".into(),
                ask: "Approve the merge?".into(),
                unblocks: format!("{w} merge ({url})"),
                options: vec![],
                gate_for: Some(GateFor::Merge),
                work_id: Some(w.clone()),
            },
        )
    });
    let mut closed = open.clone();
    closed.state = PrState::Closed;
    env.as_(&human(), |tx, _| tx.upsert_pr(&closed));
    let wid = w.clone();
    env.emit(&human(), Source::Sync, move |ctx| {
        loom::domain::event::NewEvent::new(loom::domain::event::ty::PR_CLOSED, &ctx.actor.id, Source::Sync)
            .subject(url)
            .work(Some(&wid))
    });
    let after = env.db.read(|r| r.decision(&d.id)).unwrap().unwrap();
    assert_eq!(after.state, DecisionState::Dropped, "{after:?}");
}
