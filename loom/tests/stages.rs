//! An item's stage follows what really happened to it, moves back when reality does, rolls up to its
//! epic, and every surface reads it from complete queries.

mod common;

use common::*;
use loom::clock::Ts;
use loom::domain::event::{NewEvent, ty};
use loom::domain::input::{EvidenceAdd, MoveRequest};
use loom::domain::model::*;
use loom::domain::ops;
use loom::error::ErrorCode;
use loom::store::{PrQuery, Store, WorkQuery};
use serde_json::json;

const APP: &str = "acme/acme-app";
const ENG: &str = "acme/acme-engineering";

fn sync() -> loom::cli::app::Caller {
    loom::cli::app::Caller { actor_id: Some("service:gh".into()), ..Default::default() }
}

fn url(repo: &str, n: i64) -> String {
    format!("https://github.com/{repo}/pull/{n}")
}

fn sha(n: i64) -> String {
    format!("{n:0>10}abcdef")
}

/// A PR row as the sync writes it, and the lifecycle events the sync emits for each item it links.
fn pr(env: &mut Env, repo: &str, n: i64, works: &[&str], state: PrState, title: &str) {
    let at = env.now();
    pr_merged_at(env, repo, n, works, state, title, at);
}

/// `pr`, with GitHub's merge time: a sync that sees a merge late still records when it merged.
fn pr_merged_at(env: &mut Env, repo: &str, n: i64, works: &[&str], state: PrState, title: &str, merged: Ts) {
    let at = env.now();
    let row = Pr {
        url: url(repo, n),
        repo: repo.into(),
        number: n,
        author_id: Some("owner".into()),
        branch: Some(format!("{}-b{n}", works[0].to_lowercase())),
        base: Some("release".into()),
        work_id: Some(works[0].into()),
        also_work: works[1..].iter().map(|w| w.to_string()).collect(),
        title: Some(title.into()),
        state,
        review: PrReview::None,
        awaiting: PrAwaiting::None,
        review_rounds: 0,
        ci: CiState::Success,
        checks: json!([]),
        head_sha: Some("aaaaaaa0001".into()),
        merge_sha: (state == PrState::Merged).then(|| sha(n)),
        opened_at: Some(at),
        merged_at: (state == PrState::Merged).then_some(merged),
        synced_at: at,
        detail: PrDetail { files: vec!["src/x.rs".into()], changed_files: Some(1), ..Default::default() },
    };
    env.as_(&sync(), |tx, _| tx.upsert_pr(&row));
    for w in works {
        let u = row.url.clone();
        let ev = |kind: &str| NewEvent::new(kind, "service:gh", Source::Sync).work(Some(w)).subject(u.as_str());
        env.emit(&sync(), Source::Sync, |_| ev(ty::PR_OPENED).dedupe(format!("o:{u}:{w}")));
        match state {
            PrState::Merged => {
                env.emit(&sync(), Source::Sync, |_| {
                    ev(ty::PR_MERGED).data(json!({"merge_sha": sha(n)})).dedupe(format!("m:{u}:{w}"))
                });
            }
            PrState::Closed => {
                env.emit(&sync(), Source::Sync, |_| ev(ty::PR_CLOSED).dedupe(format!("c:{u}:{w}")));
            }
            _ => {}
        }
    }
}

fn evidence(env: &mut Env, work: &str, kind: EvidenceKind, revision: &str, ok: bool) {
    let body = if kind == EvidenceKind::QaVerified { qa_body(revision) } else { "run".into() };
    let input = EvidenceAdd {
        work_id: work.into(),
        kind,
        proof_n: None,
        revision: Some(revision.into()),
        reference: Some("https://example.test/run/1".into()),
        body_md: body,
        ok,
        flags: vec![],
    };
    env.as_(&sync(), |tx, ctx| ops::evidence::add(tx, ctx, &input));
}

fn release(env: &mut Env, works: &[&str]) {
    env.emit(&human(), Source::Cli, |ctx| {
        ctx.event(ty::RELEASE_RECORDED).subject("REL-1").data(json!({"tags": {"app": "v1"}, "work_ids": works}))
    });
}

fn stage(env: &mut Env, id: &str) -> (Stage, WorkState) {
    let w = env.state(id);
    (w.stage, w.state)
}

fn card(env: &mut Env, id: &str) -> WorkCard {
    let (cfg, now) = (env.cfg.clone(), env.now());
    let board = env
        .db
        .read(|r| {
            let ctx = loom::cli::app::Caller::default().resolve(r, &cfg, now, Source::Cli)?;
            ops::work::board(r, &ctx, None)
        })
        .unwrap();
    board.columns.into_iter().flat_map(|c| c.cards).find(|c| c.work.id == id).expect("on the board")
}

#[test]
fn syncing_second_owner_pr_into_non_default_base_moves_item_to_merged() {
    let mut env = Env::new("stages-desktop-app");
    let repo = "otherowner/loom";
    env.cfg.gh.repos.insert("desktop".into(), repo.into());
    let work = env.work("Desktop app");
    let pr_url = url(repo, 7);
    let mut node = json!({
        "repository": {
            "nameWithOwner": repo,
            "defaultBranchRef": {"name": "main", "target": {"oid": "1111111111"}}
        },
        "number": 7, "title": "Desktop app", "url": pr_url, "state": "OPEN", "isDraft": false,
        "createdAt": "2026-11-03T09:00:00Z", "body": format!("Work: {work}"),
        "headRefName": format!("{}-desktop", work.to_lowercase()), "headRefOid": "aaaaaaa0001",
        "baseRefName": "desktop-app", "author": {"login": "owner-login", "__typename": "User"},
        "reviewDecision": "APPROVED",
        "commits": {"nodes": [{"commit": {"oid": "aaaaaaa0001", "statusCheckRollup": {
            "state": "SUCCESS", "contexts": {"nodes": []}
        }}}]}
    });
    let open = serde_json::from_value(json!({"data": {"open": {"nodes": [node.clone()]}}})).unwrap();
    let at = env.now();
    env.as_(&human(), |tx, ctx| loom::gh::sync::apply(tx, ctx, &open, &Default::default(), at, None));
    assert_eq!(stage(&mut env, &work).0, Stage::InPr);
    let pr = env.db.read(|r| r.pr(&pr_url)).unwrap().unwrap();
    assert_eq!(ops::proof::label(&env.cfg, &pr), "desktop#7");
    assert_eq!(pr.ci, CiState::Success);
    assert_eq!(pr.review, PrReview::Approved);

    env.advance(1);
    let at = env.now();
    node["state"] = json!("MERGED");
    node["mergedAt"] = json!(at.to_string());
    node["mergeCommit"] = json!({"oid": sha(7)});
    let merged = serde_json::from_value(json!({"data": {"done": {"nodes": [node]}}})).unwrap();
    env.as_(&human(), |tx, ctx| loom::gh::sync::apply(tx, ctx, &merged, &Default::default(), at, None));
    assert_eq!(stage(&mut env, &work), (Stage::Merged, WorkState::InReview));
}

#[test]
fn an_item_walks_every_stage_from_its_facts() {
    let mut env = Env::new("stages-walk");
    let w = env.work("Alerts");
    assert_eq!(stage(&mut env, &w), (Stage::Planned, WorkState::Todo));
    env.builder("s1", &w).unwrap();
    assert_eq!(stage(&mut env, &w), (Stage::Building, WorkState::InProgress));
    pr(&mut env, APP, 1, &[&w], PrState::Open, "Alerts");
    assert_eq!(stage(&mut env, &w), (Stage::InPr, WorkState::InReview));
    evidence(&mut env, &w, EvidenceKind::Review, "aaaaaaa0001", true);
    evidence(&mut env, &w, EvidenceKind::Review, "aaaaaaa0001", false);
    assert_eq!(card(&mut env, &w).round, 2, "review rounds on the open PR");
    pr(&mut env, APP, 1, &[&w], PrState::Merged, "Alerts");
    assert_eq!(stage(&mut env, &w), (Stage::Merged, WorkState::InReview));
    evidence(&mut env, &w, EvidenceKind::QaDeploy, &sha(1), true);
    assert_eq!(stage(&mut env, &w), (Stage::OnQa, WorkState::InReview));
    evidence(&mut env, &w, EvidenceKind::QaVerified, &sha(1), true);
    assert_eq!(stage(&mut env, &w), (Stage::QaVerified, WorkState::Done));
    release(&mut env, &[&w]);
    assert_eq!(stage(&mut env, &w), (Stage::InProd, WorkState::Done));
    assert!(!card(&mut env, &w).unverified);

    let detail = env.db.read(|r| ops::work::show(r, &w)).unwrap();
    let stages: Vec<String> = detail
        .events
        .iter()
        .filter(|e| e.kind == ty::WORK_STAGE_CHANGED)
        .map(|e| e.data["to"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(stages, ["building", "in_pr", "merged", "on_qa", "qa_verified", "in_prod"]);
}

#[test]
fn workflow_only_merges_can_be_verified_without_a_qa_deploy() {
    use ops::proof::{CellKey, Mark};

    let mut env = Env::new("workflow-only-qa");
    let defaults = loom::config::Config::parse(loom::config::BUILT_IN, "test").unwrap();
    env.cfg.deploy.no_qa = defaults.deploy.no_qa;
    for (n, files, needs_qa) in
        [(1, vec![".github/workflows/check.yml"], false), (2, vec![".github/workflows/check.yml", "src/x.rs"], true)]
    {
        let w = env.work(&format!("Change {n}"));
        pr(&mut env, APP, n, &[&w], PrState::Merged, "Update checks");
        let mut row = env.db.read(|r| r.pr(&url(APP, n))).unwrap().unwrap();
        row.detail.changed_files = Some(files.len() as u32);
        row.detail.files = files.into_iter().map(str::to_string).collect();
        env.as_(&sync(), |tx, _| tx.upsert_pr(&row));

        let (cfg, now) = (env.cfg.clone(), env.now());
        let deploy = env
            .db
            .read(|r| {
                let mut detail = ops::work::show(r, &w)?;
                ops::proof::fill(r, &cfg, now, &mut detail)?;
                Ok(detail.matrix.unwrap().cells.into_iter().find(|c| c.key == CellKey::QaDeploy).unwrap().mark)
            })
            .unwrap();
        assert_eq!(deploy, if needs_qa { Mark::No } else { Mark::Na });

        let input = EvidenceAdd {
            work_id: w,
            kind: EvidenceKind::QaVerified,
            proof_n: None,
            revision: Some(sha(n)),
            reference: None,
            body_md: qa_body(&sha(n)),
            ok: true,
            flags: vec![],
        };
        let result = env.try_as(&sync(), Source::Cli, |tx, ctx| ops::evidence::add(tx, ctx, &input));
        if needs_qa {
            let message = result.unwrap_err().message;
            assert!(message.contains("qa_verified evidence was not stored"));
            assert!(message.contains("no passing QA deploy"));
        } else {
            assert!(result.unwrap().ok);
            assert_eq!(stage(&mut env, &input.work_id), (Stage::QaVerified, WorkState::Done));
        }
    }
}

/// An item with an app PR and a prod-only infra PR (infra has a QA environment, but this change only goes
/// to prod). The infra merge never reaches QA; once the release that took it to prod passed its prod checks it no
/// longer blocks QA verification, and the matrix says where it is.
#[test]
fn a_prod_only_merge_past_its_prod_checks_lets_qa_be_verified() {
    use ops::proof::{CellKey, Mark};

    const INFRA: &str = "acme/acme-infra";
    let mut env = Env::new("stages-prod-only");
    let w = env.work("Registry cleanup");
    pr(&mut env, APP, 1, &[&w], PrState::Merged, "Registry cleanup in the app");
    pr(&mut env, INFRA, 2, &[&w], PrState::Merged, "Delete the prod registry");
    evidence(&mut env, &w, EvidenceKind::QaDeploy, &sha(1), true);
    env.advance(1);
    env.emit(&human(), Source::Cli, |ctx| {
        ctx.event(ty::RELEASE_RECORDED)
            .subject("REL-1")
            .data(json!({"tags": {"infra": "ent.v0.2.18"}, "work_ids": [&w], "prs": [url(INFRA, 2)]}))
    });
    let verify = EvidenceAdd {
        work_id: w.clone(),
        kind: EvidenceKind::QaVerified,
        proof_n: None,
        revision: Some(sha(1)),
        reference: None,
        body_md: qa_body(&sha(1)),
        ok: true,
        flags: vec![],
    };
    let refused = env.try_as(&sync(), Source::Cli, |tx, ctx| ops::evidence::add(tx, ctx, &verify)).unwrap_err();
    assert!(refused.message.contains("acme-infra#2"), "unchecked in prod, it still waits: {}", refused.message);
    assert_eq!(stage(&mut env, &w).0, Stage::Merged);

    env.emit(&human(), Source::Cli, |ctx| ctx.event(ty::RELEASE_VERIFIED).subject("REL-1"));
    assert_eq!(stage(&mut env, &w).0, Stage::OnQa, "only the app merge on QA waits now");
    let (cfg, now) = (env.cfg.clone(), env.now());
    let cell = env
        .db
        .read(|r| {
            let mut detail = ops::work::show(r, &w)?;
            ops::proof::fill(r, &cfg, now, &mut detail)?;
            Ok(detail.matrix.unwrap().cells.into_iter().find(|c| c.key == CellKey::QaDeploy).unwrap())
        })
        .unwrap();
    assert_eq!(cell.mark, Mark::Yes, "{}", cell.text);
    assert!(env.try_as(&sync(), Source::Cli, |tx, ctx| ops::evidence::add(tx, ctx, &verify)).unwrap().ok);
    assert_eq!(stage(&mut env, &w), (Stage::QaVerified, WorkState::Done));
}

/// A checked release that lists no PRs (recorded before ranges did) may still say what shipped, but it
/// never takes a merge past QA: only a release whose range lists the PR does.
#[test]
fn a_checked_release_without_a_pr_list_takes_no_merge_past_qa() {
    const INFRA: &str = "acme/acme-infra";
    let mut env = Env::new("stages-legacy-release");
    let w = env.work("Registry cleanup");
    pr(&mut env, APP, 1, &[&w], PrState::Merged, "Registry cleanup in the app");
    pr(&mut env, INFRA, 2, &[&w], PrState::Merged, "Delete the prod registry");
    evidence(&mut env, &w, EvidenceKind::QaDeploy, &sha(1), true);
    env.advance(1);
    env.emit(&human(), Source::Cli, |ctx| {
        ctx.event(ty::RELEASE_RECORDED).subject("REL-1").data(json!({"tags": {"app": "v9"}, "work_ids": [&w]}))
    });
    env.emit(&human(), Source::Cli, |ctx| ctx.event(ty::RELEASE_VERIFIED).subject("REL-1"));
    let verify = EvidenceAdd {
        work_id: w.clone(),
        kind: EvidenceKind::QaVerified,
        proof_n: None,
        revision: Some(sha(1)),
        reference: None,
        body_md: qa_body(&sha(1)),
        ok: true,
        flags: vec![],
    };
    let refused = env.try_as(&sync(), Source::Cli, |tx, ctx| ops::evidence::add(tx, ctx, &verify)).unwrap_err();
    assert!(refused.message.contains("acme-infra#2"), "{}", refused.message);
}

#[test]
fn stages_move_back_when_reality_does() {
    let mut env = Env::new("stages-back");
    let w = env.work("Alerts");
    pr(&mut env, APP, 1, &[&w], PrState::Merged, "ITEM-1: alerts");
    evidence(&mut env, &w, EvidenceKind::QaDeploy, &sha(1), true);
    evidence(&mut env, &w, EvidenceKind::QaVerified, &sha(1), true);
    assert_eq!(stage(&mut env, &w), (Stage::QaVerified, WorkState::Done));

    // A new fix PR after the merge: back in PR; closing it unmerged returns to where the merge was.
    pr(&mut env, APP, 2, &[&w], PrState::Open, "ITEM-1: fix");
    assert_eq!(stage(&mut env, &w), (Stage::InPr, WorkState::InReview));
    pr(&mut env, APP, 2, &[&w], PrState::Closed, "ITEM-1: fix");
    assert_eq!(stage(&mut env, &w), (Stage::QaVerified, WorkState::Done));

    // QA fails on what is deployed: building again.
    evidence(&mut env, &w, EvidenceKind::QaVerified, &sha(1), false);
    assert_eq!(stage(&mut env, &w), (Stage::Building, WorkState::InProgress));

    // A revert of the only merge undoes it.
    let r = env.work("Reverted");
    pr(&mut env, APP, 3, &[&r], PrState::Merged, "ITEM-2: thing");
    assert_eq!(stage(&mut env, &r).0, Stage::Merged);
    pr(&mut env, APP, 4, &[&r], PrState::Merged, "Revert \"ITEM-2: thing\"");
    assert_eq!(stage(&mut env, &r), (Stage::Building, WorkState::InProgress));
}

#[test]
fn a_promotion_merge_is_no_new_fact() {
    let mut env = Env::new("stages-promotion");
    let w = env.work("Promoted");
    pr(&mut env, APP, 1, &[&w], PrState::Merged, "x");
    evidence(&mut env, &w, EvidenceKind::QaDeploy, &sha(1), true);
    evidence(&mut env, &w, EvidenceKind::QaVerified, &sha(1), true);
    pr(&mut env, APP, 3, &[&w], PrState::Merged, "Merge release into patch-release");
    let mut row3 = env.db.read(|r| r.pr(&url(APP, 3))).unwrap().unwrap();
    row3.branch = Some("release".into());
    env.as_(&sync(), |tx, _| tx.upsert_pr(&row3));
    // The row says what the PR is; a replay reads it as of every event.
    env.as_(&human(), |tx, ctx| ops::rebuild::rebuild(tx, ctx));
    assert_eq!(
        stage(&mut env, &w),
        (Stage::QaVerified, WorkState::Done),
        "release → patch-release delivers nothing new"
    );
}

#[test]
fn a_closed_pr_with_no_merge_is_building_again() {
    let mut env = Env::new("stages-closed");
    let w = env.work("Try");
    pr(&mut env, APP, 1, &[&w], PrState::Open, "Try");
    pr(&mut env, APP, 1, &[&w], PrState::Closed, "Try");
    assert_eq!(stage(&mut env, &w), (Stage::Building, WorkState::InProgress));
}

#[test]
fn in_prod_without_qa_verification_stays_in_review_and_says_so() {
    let mut env = Env::new("stages-unverified");
    let w = env.work("Shipped blind");
    pr(&mut env, APP, 1, &[&w], PrState::Merged, "x");
    release(&mut env, &[&w]);
    assert_eq!(stage(&mut env, &w), (Stage::InProd, WorkState::InReview));
    assert!(card(&mut env, &w).unverified);
}

/// An item whose release reached prod and passed its prod checks is done, even with no QA proof;
/// the card still says it has none.
#[test]
fn a_release_that_passed_its_prod_checks_closes_its_items_with_a_no_qa_proof_mark() {
    let mut env = Env::new("stages-prod-checked");
    let w = env.work("Shipped blind");
    pr(&mut env, APP, 1, &[&w], PrState::Merged, "x");
    release(&mut env, &[&w]);
    assert_eq!(stage(&mut env, &w), (Stage::InProd, WorkState::InReview), "prod checks not passed yet");
    env.emit(&human(), Source::Cli, |ctx| {
        ctx.event(ty::RELEASE_VERIFIED).subject("REL-1").data(json!({"body_md": "ok"}))
    });
    assert_eq!(stage(&mut env, &w), (Stage::InProd, WorkState::Done), "its release passed its prod checks");
    assert!(card(&mut env, &w).unverified, "it still says it has no QA proof");
}

/// Prod-only infra PRs that shipped in two releases, both of which passed their prod checks, with
/// the dev proof on a sibling PR that never ships, reach Done under D-642 with no qa_verified evidence; an agent that
/// tries to move such an item to Done is pointed at that path.
#[test]
fn prod_only_prs_in_verified_releases_reach_done_without_qa_evidence() {
    let mut env = Env::new("stages-prod-only");
    let w = env.work("DNS records served from the prod cluster");
    pr(&mut env, APP, 109, &[&w], PrState::Merged, "dev cluster records (dnsdev tag)");
    pr(&mut env, APP, 110, &[&w], PrState::Merged, "prod tfvars");
    pr(&mut env, APP, 111, &[&w], PrState::Merged, "prod records");
    for rel in ["REL-46", "REL-47"] {
        env.emit(&human(), Source::Cli, |ctx| {
            ctx.event(ty::RELEASE_RECORDED).subject(rel).data(json!({"tags": {"dns-infra": rel}, "work_ids": [&w]}))
        });
    }
    env.start_session("s1");
    let moved = env.try_as(&session("s1"), Source::Cli, |tx, ctx| {
        let req = MoveRequest { to: WorkState::Done, reason: None, accept: false };
        ops::work::move_with(tx, ctx, &w, &req)
    });
    let why = moved.err().map(|e| e.message).unwrap_or_default();
    assert!(why.contains("release verify") && why.contains("prod checks"), "the refusal names the D-642 path: {why}");
    for rel in ["REL-46", "REL-47"] {
        env.emit(&human(), Source::Cli, |ctx| {
            ctx.event(ty::RELEASE_VERIFIED).subject(rel).data(json!({"body_md": "ok"}))
        });
    }
    assert_eq!(stage(&mut env, &w), (Stage::InProd, WorkState::Done));
    assert!(card(&mut env, &w).unverified, "it says it has no QA proof");
}

/// The items of a release merged into another reach Done when the one it went into passes its checks.
#[test]
fn a_merged_releases_items_follow_the_release_it_went_into() {
    let mut env = Env::new("stages-rel-merged");
    let w = env.work("Shipped twice");
    pr(&mut env, APP, 1, &[&w], PrState::Merged, "x");
    env.emit(&human(), Source::Cli, |ctx| {
        ctx.event(ty::RELEASE_RECORDED).subject("REL-2").data(json!({"tags": {"app": "v2"}, "work_ids": [&w]}))
    });
    env.emit(&human(), Source::Cli, |ctx| {
        ctx.event(ty::RELEASE_RECORDED).subject("REL-3").data(json!({"tags": {"app": "v2"}, "work_ids": []}))
    });
    env.emit(&human(), Source::Cli, |ctx| {
        ctx.event(ty::RELEASE_MERGED).subject("REL-2").data(json!({"into": "REL-3", "work_ids": [&w]}))
    });
    env.emit(&human(), Source::Cli, |ctx| {
        ctx.event(ty::RELEASE_VERIFIED).subject("REL-3").data(json!({"body_md": "ok"}))
    });
    assert_eq!(stage(&mut env, &w), (Stage::InProd, WorkState::Done));
}

/// A release whose own prod checks were never recorded counts as checked once a later release of the same
/// service and tag family passes its checks: those ran against prod with its code still running. Another family's
/// checks do not count.
#[test]
fn a_later_checked_release_closes_the_items_of_earlier_ones() {
    let mut env = Env::new("stages-later-checks");
    let (early, other, later) = (env.work("Shipped first"), env.work("Other stack"), env.work("Shipped next"));
    for (n, w) in [(1, &early), (2, &other), (3, &later)] {
        pr(&mut env, APP, n, &[w], PrState::Merged, "x");
    }
    let rel = |env: &mut Env, id: &str, key: &str, tag: &str, w: &str| {
        env.emit(&human(), Source::Cli, |ctx| {
            ctx.event(ty::RELEASE_RECORDED).subject(id).data(json!({"tags": {key: tag}, "work_ids": [w]}))
        });
    };
    rel(&mut env, "REL-1", "app", "rel-v0.3.9", &early);
    rel(&mut env, "REL-2", "app", "ent-v0.3.9", &other);
    rel(&mut env, "REL-3", "app", "rel-v0.3.10", &later);
    assert_eq!(stage(&mut env, &early), (Stage::InProd, WorkState::InReview));
    env.emit(&human(), Source::Cli, |ctx| {
        ctx.event(ty::RELEASE_VERIFIED).subject("REL-3").data(json!({"body_md": "ok"}))
    });
    assert_eq!(stage(&mut env, &later), (Stage::InProd, WorkState::Done));
    assert_eq!(stage(&mut env, &early), (Stage::InProd, WorkState::Done), "REL-3's checks cover REL-1");
    assert_eq!(stage(&mut env, &other), (Stage::InProd, WorkState::InReview), "another tag family");
    let facts = env.as_(&human(), |tx, ctx| ops::item_facts::for_work(&*tx, ctx, &early));
    assert!(facts.releases.iter().all(|r| r.checked), "{:?}", facts.releases);
    let report = env.as_(&human(), |tx, ctx| ops::rebuild::rebuild(tx, ctx));
    assert_eq!(report.changed, 0);
}

#[test]
fn a_repo_without_qa_is_done_once_merged_and_installed() {
    let mut env = Env::new("stages-install");
    let w = env.work_with(loom::domain::input::WorkCreate {
        title: "loom thing".into(),
        repo: Some("acme-engineering".into()),
        ..Default::default()
    });
    pr(&mut env, ENG, 7, &[&w], PrState::Merged, "loom thing");
    assert_eq!(stage(&mut env, &w), (Stage::Merged, WorkState::InReview));
    let (cfg, now) = (env.cfg.clone(), env.now());
    let candidates = env.db.read(|r| loom::gh::release::not_installed(r, ENG)).unwrap();
    assert_eq!(candidates.len(), 1);
    let ctx_caller = human();
    env.db
        .write(|tx| {
            let ctx = ctx_caller.resolve(&*tx, &cfg, now, Source::Cli)?;
            loom::gh::release::installed(tx, &ctx, ENG, "abc", &candidates)
        })
        .unwrap();
    assert_eq!(stage(&mut env, &w), (Stage::InProd, WorkState::Done));
    assert!(env.db.read(|r| loom::gh::release::not_installed(r, ENG)).unwrap().is_empty(), "installed once");
}

#[test]
fn an_epic_rolls_up_from_its_children() {
    let mut env = Env::new("stages-rollup");
    let epic = env.work("Epic");
    let child = |env: &mut Env, t: &str| {
        env.work_with(loom::domain::input::WorkCreate {
            title: t.into(),
            parent_id: Some(epic.clone()),
            repo: Some("acme-engineering".into()),
            ..Default::default()
        })
    };
    let a = child(&mut env, "A");
    let b = child(&mut env, "B");
    assert_eq!(stage(&mut env, &epic).0, Stage::Planned);
    env.builder("s1", &a).unwrap();
    assert_eq!(stage(&mut env, &epic), (Stage::Building, WorkState::InProgress));
    pr(&mut env, ENG, 1, &[&a], PrState::Merged, "A");
    pr(&mut env, ENG, 2, &[&b], PrState::Merged, "B");
    assert_eq!(stage(&mut env, &epic), (Stage::Merged, WorkState::InReview));
    let (cfg, now) = (env.cfg.clone(), env.now());
    let prs = env.db.read(|r| loom::gh::release::not_installed(r, ENG)).unwrap();
    env.db
        .write(|tx| {
            let ctx = human().resolve(&*tx, &cfg, now, Source::Cli)?;
            loom::gh::release::installed(tx, &ctx, ENG, "abc", &prs)
        })
        .unwrap();
    assert_eq!(stage(&mut env, &epic), (Stage::InProd, WorkState::Done), "both children shipped");
    let progress = env
        .db
        .read(|r| ops::roadmap::progress_of(r, &human().resolve(r, &cfg, now, Source::Cli)?, &epic))
        .unwrap()
        .unwrap();
    assert_eq!((progress.stage, progress.by_stage.get(&Stage::InProd).copied()), (Stage::InProd, Some(2)));

    // A new child that hasn't started holds the epic back to building.
    let _c = child(&mut env, "C");
    assert_eq!(stage(&mut env, &epic), (Stage::Building, WorkState::InProgress));
}

#[test]
fn a_pr_naming_several_items_moves_each() {
    let mut env = Env::new("stages-multi");
    let a = env.work("A");
    let b = env.work("B");
    let c = env.work("C");
    pr(&mut env, APP, 1, &[&a, &b], PrState::Merged, "ITEM-1/2: both");
    assert_eq!(stage(&mut env, &a).0, Stage::Merged);
    assert_eq!(stage(&mut env, &b).0, Stage::Merged);
    let on_b = env.db.read(|r| r.prs(&PrQuery { work_id: Some(b.clone()), ..Default::default() })).unwrap();
    assert_eq!(on_b.len(), 1, "the item sees the PR it shares");
    assert_eq!(on_b[0].also_work, vec![b.clone()]);

    // An explicit link adds a third item with the same facts.
    let (cfg, now) = (env.cfg.clone(), env.now());
    let p = env
        .db
        .write(|tx| {
            let ctx = human().resolve(&*tx, &cfg, now, Source::Cli)?;
            loom::gh::sync::link_pr(tx, &ctx, &c, &url(APP, 1))
        })
        .unwrap();
    assert!(p.also_work.contains(&c));
    assert_eq!(stage(&mut env, &c).0, Stage::Merged);
}

#[test]
fn session_work_binds_through_its_branch() {
    let mut env = Env::new("stages-session");
    let w = env.work("Session work");
    let s = env.start_session("s1");
    let branch = format!("{}-session-fix", w.to_lowercase());
    let ev = env
        .emit(&session("s1"), Source::Hook, |ctx| ctx.event(ty::GIT_PUSH).run(Some(&s.id)).subject(branch.as_str()))
        .unwrap();
    assert_eq!(ev.work_id.as_deref(), Some(w.as_str()), "the push names its item by branch");
    assert_eq!(stage(&mut env, &w), (Stage::Building, WorkState::InProgress));
    let other = env.work("Commit mention");
    let ev = env
        .emit(&session("s1"), Source::Hook, |ctx| {
            ctx.event(ty::GIT_COMMIT)
                .run(Some(&s.id))
                .subject("abc1234")
                .data(json!({"branch": "main", "message": format!("{other}: fix the thing")}))
        })
        .unwrap();
    assert_eq!(ev.work_id.as_deref(), Some(other.as_str()), "a commit subject naming the item");
    assert_eq!(stage(&mut env, &other).0, Stage::Building);
}

#[test]
fn claims_retire_when_their_pr_finishes_or_their_item_is_done() {
    let mut env = Env::new("stages-claims");
    let w = env.work("Claimed");
    env.start_session("s1");
    pr(&mut env, APP, 1, &[&w], PrState::Open, "x");
    let u = url(APP, 1);
    let branch = format!("{}-b1", w.to_lowercase());
    for (kind, target) in
        [(ClaimKind::Pr, u.as_str()), (ClaimKind::Branch, branch.as_str()), (ClaimKind::Work, w.as_str())]
    {
        env.as_(&session("s1"), |tx, ctx| ops::claim::claim(tx, ctx, kind, target, ClaimHow::Explicit, None));
    }
    pr(&mut env, APP, 1, &[&w], PrState::Merged, "x");
    let left: Vec<ClaimKind> = env.db.read(|r| r.claims(Some("s1"))).unwrap().into_iter().map(|c| c.kind).collect();
    assert_eq!(left, vec![ClaimKind::Work], "the merged PR's claims retired");
    evidence(&mut env, &w, EvidenceKind::QaDeploy, &sha(1), true);
    evidence(&mut env, &w, EvidenceKind::QaVerified, &sha(1), true);
    assert!(env.db.read(|r| r.claims(Some("s1"))).unwrap().is_empty(), "the done item's claim retired");
}

#[test]
fn an_imported_state_nothing_backs_needs_a_look() {
    let mut env = Env::new("stages-frozen");
    let w = env.work("Imported");
    let importer = loom::cli::app::Caller { actor_id: Some("owner".into()), ..Default::default() };
    env.emit(&importer, Source::Import, |ctx| {
        ctx.event(ty::WORK_MOVED).work(Some(&w)).data(json!({"from": "todo", "to": "in_progress"}))
    });
    assert_eq!(stage(&mut env, &w), (Stage::Planned, WorkState::Todo), "an imported open state is not a fact");
    assert_eq!(card(&mut env, &w).frozen, Some(WorkState::InProgress));
    env.builder("s1", &w).unwrap();
    assert_eq!(card(&mut env, &w).frozen, None);
    assert_eq!(stage(&mut env, &w).0, Stage::Building);
}

#[test]
fn an_owner_move_says_who_and_why_and_done_needs_evidence_or_acceptance() {
    let mut env = Env::new("stages-override");
    let w = env.work("Override");
    pr(&mut env, APP, 1, &[&w], PrState::Merged, "x");
    let to_done = |accept: bool, reason: Option<&str>| MoveRequest {
        to: WorkState::Done,
        reason: reason.map(str::to_string),
        accept,
    };
    let refused = env.try_as(&human(), Source::Ui, |tx, ctx| ops::work::move_with(tx, ctx, &w, &to_done(false, None)));
    assert_eq!(refused.unwrap_err().code, ErrorCode::Refused, "done without evidence");
    let no_reason = env.try_as(&human(), Source::Ui, |tx, ctx| ops::work::move_with(tx, ctx, &w, &to_done(true, None)));
    assert!(no_reason.is_err(), "accepting needs a reason");
    let agent = env.try_as(&session("s1"), Source::Cli, |tx, ctx| {
        ops::work::move_with(tx, ctx, &w, &to_done(true, Some("trust me")))
    });
    assert_eq!(agent.unwrap_err().code, ErrorCode::Refused, "an agent without full access");

    env.as_(&human(), |tx, ctx| ops::work::move_with(tx, ctx, &w, &to_done(true, Some("checked on prod by hand"))));
    let moved = env.state(&w);
    let cause = moved.stage_cause.clone().unwrap();
    assert_eq!((moved.stage, moved.state, moved.overridden), (Stage::QaVerified, WorkState::Done, true));
    assert_eq!((cause.actor.as_str(), cause.accepted, cause.overrides), ("owner", true, true));
    assert_eq!(cause.reason.as_deref(), Some("checked on prod by hand"));

    // A later fact moves it again: the override lapses.
    pr(&mut env, APP, 2, &[&w], PrState::Open, "follow-up");
    let w2 = env.state(&w);
    assert_eq!((w2.stage, w2.state, w2.overridden), (Stage::InPr, WorkState::InReview, false));

    // A move in agreement with the facts is no override.
    let p = env.work("Agree");
    pr(&mut env, APP, 3, &[&p], PrState::Open, "x");
    env.as_(&human(), |tx, ctx| ops::work::move_to(tx, ctx, &p, WorkState::InReview));
    assert!(!env.state(&p).overridden);
}

#[test]
fn rebuild_lands_on_the_live_stages() {
    let mut env = Env::new("stages-rebuild");
    let epic = env.work("Epic");
    let a = env.work_with(loom::domain::input::WorkCreate {
        title: "A".into(),
        parent_id: Some(epic.clone()),
        ..Default::default()
    });
    env.builder("s1", &a).unwrap();
    pr(&mut env, APP, 1, &[&a], PrState::Merged, "A");
    evidence(&mut env, &a, EvidenceKind::QaDeploy, &sha(1), true);
    let b = env.work("B");
    pr(&mut env, APP, 2, &[&b], PrState::Open, "B");
    pr(&mut env, APP, 2, &[&b], PrState::Closed, "B");
    env.as_(&human(), |tx, ctx| ops::work::move_to(tx, ctx, &b, WorkState::Done));
    let before: Vec<(Stage, WorkState)> = [&epic, &a, &b].iter().map(|id| stage(&mut env, id)).collect();
    let report = env.as_(&human(), |tx, ctx| ops::rebuild::rebuild(tx, ctx));
    assert_eq!(report.changed, 0, "a replay lands where the live projection did");
    let after: Vec<(Stage, WorkState)> = [&epic, &a, &b].iter().map(|id| stage(&mut env, id)).collect();
    assert_eq!(before, after);
    assert_eq!(after[0].0, Stage::OnQa);
}

/// LOOM-506 (the ITEM-399 shape): a PR merged on GitHub before a prod release that carries it, which the sync only saw
/// after the release was recorded, is in prod: by the PR list of the release's git range, and for a release recorded
/// before ranges listed PRs, by GitHub's merge time. A replay lands on the same stage.
#[test]
fn a_merge_synced_after_the_release_that_carries_it_is_in_prod() {
    let mut env = Env::new("stages-late-merge");
    let listed = env.work("Carried by the range");
    let old = env.work("Released before ranges listed PRs");
    let merged_on_github = env.now();
    env.advance(60);
    env.emit(&human(), Source::Cli, |ctx| {
        ctx.event(ty::RELEASE_RECORDED)
            .subject("REL-1")
            .data(json!({"tags": {"app": "v2"}, "work_ids": [&listed], "prs": [url(APP, 1)]}))
    });
    env.emit(&human(), Source::Cli, |ctx| {
        ctx.event(ty::RELEASE_RECORDED).subject("REL-2").data(json!({"tags": {"infra": "v8"}, "work_ids": [&old]}))
    });
    env.advance(3 * 24 * 60);
    pr_merged_at(&mut env, APP, 1, &[&listed], PrState::Merged, "listed", merged_on_github);
    pr_merged_at(&mut env, APP, 2, &[&old], PrState::Merged, "old", merged_on_github);
    assert_eq!(stage(&mut env, &listed), (Stage::InProd, WorkState::InReview));
    assert_eq!(stage(&mut env, &old), (Stage::InProd, WorkState::InReview));
    let report = env.as_(&human(), |tx, ctx| ops::rebuild::rebuild(tx, ctx));
    assert_eq!(report.changed, 0, "a replay lands where the live projection did");
    assert_eq!(stage(&mut env, &listed).0, Stage::InProd);
}

/// An old two-service release with no PR list on its record keeps the merged-at reading for every item
/// after a one-service re-record amends it with that service's PR list; verifying it re-stages nothing back.
#[test]
fn an_amendment_s_pr_list_does_not_override_an_old_release() {
    let mut env = Env::new("stages-amend-old");
    let (app, cm, late) = (env.work("App part"), env.work("Cert part"), env.work("Found by the re-record"));
    pr(&mut env, APP, 1, &[&app], PrState::Merged, "app");
    pr(&mut env, "acme/acme-cert-manager", 2, &[&cm], PrState::Merged, "cm");
    pr(&mut env, APP, 3, &[&late], PrState::Merged, "late");
    env.advance(5);
    env.emit(&human(), Source::Cli, |ctx| {
        ctx.event(ty::RELEASE_RECORDED)
            .subject("REL-5")
            .data(json!({"tags": {"app": "v1", "cm": "v2"}, "work_ids": [&app, &cm]}))
    });
    env.emit(&human(), Source::Cli, |ctx| {
        ctx.event(ty::RELEASE_AMENDED)
            .subject("REL-5")
            .data(json!({"work_ids": [&late], "prs": [url(APP, 1), url(APP, 3)]}))
    });
    env.emit(&human(), Source::Cli, |ctx| {
        ctx.event(ty::RELEASE_VERIFIED).subject("REL-5").data(json!({"body_md": "ok"}))
    });
    for w in [&app, &cm, &late] {
        assert_eq!(stage(&mut env, w).0, Stage::InProd, "{w}");
    }
    let report = env.as_(&human(), |tx, ctx| ops::rebuild::rebuild(tx, ctx));
    assert_eq!(report.changed, 0);
}
/// LOOM-506 (the ITEM-497 shape): a merge after the newest release that names the item, which no release carries,
/// stays merged; so does a merge the release's range does not list, though loom saw it before the release.
#[test]
fn a_merge_no_release_carries_stays_merged() {
    let mut env = Env::new("stages-merge-after");
    let w = env.work("Fixed again after its release");
    pr(&mut env, APP, 1, &[&w], PrState::Merged, "first");
    env.emit(&human(), Source::Cli, |ctx| {
        ctx.event(ty::RELEASE_RECORDED).subject("REL-1").data(json!({"tags": {"dns": "v22"}, "work_ids": [&w]}))
    });
    assert_eq!(stage(&mut env, &w).0, Stage::InProd);
    env.advance(80);
    pr(&mut env, APP, 2, &[&w], PrState::Merged, "fix after the release");
    assert_eq!(stage(&mut env, &w), (Stage::Merged, WorkState::InReview), "the fix is in no tag yet");

    let cut = env.work("Merged after its tag was cut");
    pr(&mut env, APP, 3, &[&cut], PrState::Merged, "in the tag");
    pr(&mut env, APP, 4, &[&cut], PrState::Merged, "after the tag");
    env.advance(5);
    env.emit(&human(), Source::Cli, |ctx| {
        ctx.event(ty::RELEASE_RECORDED)
            .subject("REL-2")
            .data(json!({"tags": {"app": "v3"}, "work_ids": [&cut], "prs": [url(APP, 3)]}))
    });
    assert_eq!(stage(&mut env, &cut).0, Stage::Merged, "the range lists #3 only");
    let report = env.as_(&human(), |tx, ctx| ops::rebuild::rebuild(tx, ctx));
    assert_eq!(report.changed, 0);
}

#[test]
fn the_overview_counts_every_record_not_a_capped_list() {
    let mut env = Env::new("stages-overview");
    let w = env.work("Busy");
    for n in 1..=320 {
        pr(&mut env, APP, n, &[&w], PrState::Merged, "x");
    }
    let (cfg, now) = (env.cfg.clone(), env.now());
    let o = env
        .db
        .read(|r| {
            let ctx = human().resolve(r, &cfg, now, Source::Cli)?;
            ops::roadmap::overview(r, &ctx)
        })
        .unwrap();
    assert_eq!(o.counts.merged, 320);
    assert!(o.moved.len() > 300, "the list isn't capped either");
}

#[test]
fn staleness_counts_acts_not_sync() {
    let mut env = Env::new("stages-acted");
    let w = env.work("Quiet");
    env.builder("s1", &w).unwrap();
    let acted = env.now();
    env.advance(60);
    pr(&mut env, APP, 1, &[&w], PrState::Open, "x");
    env.emit(&sync(), Source::Sync, |_| {
        NewEvent::new(ty::PR_UPDATED, "service:gh", Source::Sync).work(Some(&w)).subject(url(APP, 1))
    });
    let c = card(&mut env, &w);
    assert_eq!(c.acted_at, Some(acted));
    assert!(c.touched_at > Some(acted));
    let _ = env.db.read(|r| r.works(&WorkQuery::default())).unwrap();
}

/// ITEM-179 stayed blocked by ITEM-174 after ITEM-174 reached prod, because the
/// blocker's coarse state (in review until QA verification) was read instead of its stage.
#[test]
fn a_blocker_in_prod_frees_what_waits_on_it() {
    let mut env = Env::new("stages-dep-prod");
    let a = env.work("Shipped first");
    let b = env.work_with(loom::domain::input::WorkCreate {
        title: "Waits on it".into(),
        blocked_by: vec![a.clone()],
        ..Default::default()
    });
    pr(&mut env, APP, 1, &[&a], PrState::Merged, "x");
    assert!(env.state(&b).blocked, "a merged blocker still blocks");
    release(&mut env, &[&a]);
    assert_eq!(stage(&mut env, &a), (Stage::InProd, WorkState::InReview));
    let waiting = env.state(&b);
    assert!(!waiting.blocked, "{:?}", waiting.blocked_reasons);
    let line = loom::cli::core::text::work_line(&env.state(&a));
    assert!(line.contains("in prod, QA unverified"), "{line}");
    assert!(!line.contains("in_review"), "{line}");
}

/// ITEM-150 shipped, yet showed building because its child ITEM-156 was still planned.
#[test]
fn a_shipped_parent_is_not_held_back_by_a_child_nobody_started() {
    let mut env = Env::new("stages-parent-shipped");
    let parent = env.work("Shipped parent");
    pr(&mut env, APP, 1, &[&parent], PrState::Merged, "x");
    release(&mut env, &[&parent]);
    assert_eq!(stage(&mut env, &parent).0, Stage::InProd);
    env.work_with(loom::domain::input::WorkCreate {
        title: "Later follow-up".into(),
        parent_id: Some(parent.clone()),
        ..Default::default()
    });
    assert_eq!(stage(&mut env, &parent).0, Stage::InProd);
    let (cfg, now) = (env.cfg.clone(), env.now());
    let detail = env
        .db
        .read(|r| {
            let mut d = ops::work::show(r, &parent)?;
            ops::proof::fill(r, &cfg, now, &mut d)?;
            Ok(d)
        })
        .unwrap();
    let parts = detail.standing.parts.unwrap();
    assert_eq!(
        (parts.live, parts.total),
        (1, 1),
        "its own shipped work is a part; the follow-up nobody started is later work"
    );
    assert!(detail.standing.label().contains("100% · 1 of 1 part live"), "{}", detail.standing.label());
    let progress = env
        .db
        .read(|r| ops::roadmap::progress_of(r, &human().resolve(r, &cfg, now, Source::Cli)?, &parent))
        .unwrap()
        .unwrap();
    assert_eq!((progress.parts, progress.children), (parts, 1));
}

/// LOOM-201 showed building while its handoff said it was paused.
#[test]
fn a_paused_item_says_paused_until_a_run_picks_it_up() {
    let mut env = Env::new("stages-paused");
    env.start_session("s1");
    let w = env.work("Held for the release");
    let run = env.builder("s1", &w).unwrap();
    let branch = format!("{}-held", w.to_lowercase());
    env.emit(&session("s1"), Source::Hook, |ctx| ctx.event(ty::GIT_PUSH).run(Some(&run.id)).subject(branch.as_str()))
        .unwrap();
    env.as_(&session("s1"), |tx, ctx| ops::run::stop(tx, ctx, &run.id, RunOutcome::Completed, None));
    assert!(!card(&mut env, &w).paused);
    env.as_(&session("s1"), |tx, ctx| {
        ops::handoff::write(tx, ctx, &w, "PAUSED 2026-11-07 on the owner's word; resume from the branch", false)
    });
    assert!(card(&mut env, &w).paused);
    let detail = env.db.read(|r| ops::work::show(r, &w)).unwrap();
    assert_eq!(detail.standing.label(), "building, paused");
    env.builder("s1", &w).unwrap();
    assert!(!card(&mut env, &w).paused, "a live run is building it again");
}

fn next_line(env: &mut Env, id: &str) -> String {
    let (cfg, now) = (env.cfg.clone(), env.now());
    env.db
        .read(|r| {
            let mut d = ops::work::show(r, id)?;
            ops::proof::fill(r, &cfg, now, &mut d)?;
            Ok(d.next.unwrap().line())
        })
        .unwrap()
}

/// An agent read the brief and still had to work out what moves its item.
#[test]
fn every_item_names_its_next_step_and_who_owns_it() {
    let mut env = Env::new("stages-next");
    env.start_session("s1");
    let w = env.work("Alerts");
    assert_eq!(next_line(&mut env, &w), format!("next: start it: `loom run start --work {w}`"));
    pr(&mut env, APP, 1, &[&w], PrState::Merged, "x");
    assert!(next_line(&mut env, &w).starts_with("waits on the QA deploy"), "{}", next_line(&mut env, &w));
    evidence(&mut env, &w, EvidenceKind::QaDeploy, &sha(1), true);
    assert_eq!(
        next_line(&mut env, &w),
        format!("next: QA verify: `loom evidence add --work {w} --kind qa_verified -f verification.md`")
    );

    let after = env.work_with(loom::domain::input::WorkCreate {
        title: "After".into(),
        blocked_by: vec![w.clone()],
        ..Default::default()
    });
    assert_eq!(next_line(&mut env, &after), format!("waits on {w} reaching prod"));

    let ask = loom::domain::input::DecisionAsk {
        kind: DecisionKind::Approval,
        what: "Approve the copy".into(),
        ask: "Approve".into(),
        unblocks: "merge".into(),
        options: vec![],
        gate_for: None,
        work_id: Some(w.clone()),
    };
    let d = env.as_(&session("s1"), |tx, ctx| ops::decide::ask(tx, ctx, &ask));
    assert_eq!(
        next_line(&mut env, &w),
        format!("waits on {}: Approve the copy (owner): `loom decide wait {}`", d.id, d.id)
    );

    env.builder("s1", &w).unwrap();
    let b = env.as_(&session("s1"), |tx, ctx| ops::briefing::brief(tx, ctx, Some("s1"), false));
    let waiting = format!("{}: Approve the copy (decision on {w}, waiting on the owner)", d.id);
    assert!(b.text.contains(&waiting) && b.text.contains("; waits on the owner"), "{}", b.text);
    assert_eq!(b.text.matches("Approve the copy").count(), 1, "said once: {}", b.text);
}

/// "shipped" read 85 on the Overview, 65 on Progress and 45 on Insights, and each
/// merge showed twice under Moved. One definition (`kpi::metrics`) for one window now.
#[test]
fn overview_progress_insights_and_today_count_alike() {
    let mut env = Env::new("stages-metrics");
    let a = env.work("Shipped");
    let b = env.work("Cleaned up");
    let c = env.work("Merged only");
    pr(&mut env, APP, 1, &[&a], PrState::Merged, "a");
    release(&mut env, &[&a]);
    env.as_(&human(), |tx, ctx| ops::work::move_to(tx, ctx, &b, WorkState::Done));
    pr(&mut env, APP, 2, &[&c], PrState::Merged, "c");
    let (cfg, now) = (env.cfg.clone(), env.now());
    let (o, p, i, t) = env
        .db
        .read(|r| {
            let ctx = human().resolve(r, &cfg, now, Source::Cli)?;
            Ok((
                ops::roadmap::overview(r, &ctx)?,
                ops::progress::progress(r, &ctx, Some(2))?,
                loom::kpi::insights::query(r, &cfg, now, Some("30d"))?,
                ops::today::today(r, &ctx)?,
            ))
        })
        .unwrap();
    let (pw, iw) = (p.weeks.last().unwrap(), i.weeks.last().unwrap());
    assert_eq!((o.counts.shipped, pw.shipped, iw.released, t.this_week.shipped), (1, 1, 1, 1));
    assert_eq!((o.counts.merged, pw.merged, iw.merged_prs, t.this_week.merged), (2, 2, 2, 2));
    assert_eq!(o.counts.done, 1, "the backlog-to-done clean-up is not delivered work");
    let merge = |e: &&Event| e.kind == ty::PR_MERGED || e.data.get("to").and_then(|t| t.as_str()) == Some("merged");
    let merges_of_c = o.moved.iter().filter(|e| e.work_id.as_deref() == Some(c.as_str())).filter(merge).count();
    assert_eq!(merges_of_c, 1, "a merge that moved the stage is one move: {:?}", o.moved);
    let shipped = &t.answers.iter().find(|x| x.question == ops::today::Question::Shipped).unwrap().text;
    assert!(
        shipped.starts_with(&format!("1 item reached prod this week (\"Shipped\" ({a})); 2 PRs merged")),
        "{shipped}"
    );
}

/// Team credited every agent PR to the owner and Agents showed "Main agent" four times.
#[test]
fn team_and_agents_are_session_first() {
    let mut env = Env::new("stages-team");
    env.start_session("s1");
    env.as_(&session("s1"), |tx, ctx| ops::claim::name_session(tx, ctx, None, "Kaze"));
    let w = env.work("Alerts");
    let run = env.builder("s1", &w).unwrap();
    env.as_(&session("s1"), |tx, ctx| ops::handoff::write(tx, ctx, &w, "Tests green. Next: open the PR.", false));
    let url = url(APP, 7);
    env.as_(&session("s1"), |tx, ctx| ops::claim::claim(tx, ctx, ClaimKind::Pr, &url, ClaimHow::Auto, None));
    pr(&mut env, APP, 7, &[&w], PrState::Merged, "x");
    let (cfg, now) = (env.cfg.clone(), env.now());
    let (team, home, agent) = env
        .db
        .read(|r| {
            let ctx = human().resolve(r, &cfg, now, Source::Cli)?;
            let run = r.run(&run.id)?.unwrap();
            Ok((ops::progress::team(r, &ctx, None)?, ops::home::home(r, &ctx)?, ops::home::agent(r, &ctx, run)?))
        })
        .unwrap();
    assert_eq!(agent.name, "Kaze/builder-1");
    let kaze = &team.sessions[0];
    assert_eq!((kaze.name.as_str(), kaze.merged_count), ("Kaze", 1));
    let me = team.people.iter().find(|p| p.is_self).unwrap();
    assert_eq!(me.merged_count, 0, "the session's merge is not the owner's");
    let lane = home.live.sessions.iter().find(|s| s.session.id == "s1").unwrap();
    let on = lane.now.as_ref().unwrap();
    assert_eq!((on.work.id.as_str(), on.stage.as_str()), (w.as_str(), "merged"));
    assert_eq!(on.summary.as_deref(), Some("Tests green. Next: open the PR."));
}

/// Pull Requests counted a fixed 14 days and summed the 5 newest PRs each person sent, so its "merged in 30 days"
/// disagreed with Overview's.
#[test]
fn team_counts_the_days_asked_for_and_every_merge_in_them() {
    let mut env = Env::new("stages-team-days");
    let w = env.work("Billing");
    let day = std::time::Duration::from_secs(86_400);
    let now = env.now();
    for n in 1..=7 {
        pr_merged_at(&mut env, APP, n, &[&w], PrState::Merged, "x", now.minus(day * n as u32));
    }
    pr_merged_at(&mut env, APP, 8, &[&w], PrState::Merged, "x", now.minus(day * 20));
    pr_merged_at(&mut env, APP, 9, &[&w], PrState::Merged, "x", now.minus(day * 40));
    // A promotion (one shared branch into another) and a merge by someone outside loom's people list.
    pr_merged_at(&mut env, APP, 10, &[&w], PrState::Merged, "x", now.minus(day * 3));
    pr_merged_at(&mut env, APP, 11, &[&w], PrState::Merged, "x", now.minus(day * 4));
    // And one an agent's session claimed: it counts under the session, not the owner.
    env.start_session("s1");
    let claimed = url(APP, 12);
    env.as_(&session("s1"), |tx, ctx| ops::claim::claim(tx, ctx, ClaimKind::Pr, &claimed, ClaimHow::Auto, None));
    pr_merged_at(&mut env, APP, 12, &[&w], PrState::Merged, "x", now.minus(day * 2));
    for (n, change) in [(10, "promotion"), (11, "outsider")] {
        let mut pr = env.db.read(|r| r.pr(&url(APP, n))).unwrap().unwrap();
        match change {
            "promotion" => pr.branch = Some("release".into()),
            _ => pr.author_id = Some("dependabot[bot]".into()),
        }
        env.as_(&sync(), |tx, _| tx.upsert_pr(&pr));
    }
    let cfg = env.cfg.clone();
    let team = |env: &mut Env, days| {
        env.db.read(|r| ops::progress::team(r, &human().resolve(r, &cfg, now, Source::Cli)?, days)).unwrap()
    };
    let (fortnight, month) = (team(&mut env, None), team(&mut env, Some(30)));
    assert_eq!((fortnight.days, fortnight.merged_count), (14, 9), "the default stays 14 days; the promotion is left out");
    assert_eq!((month.days, month.merged_count), (30, 10), "30 days takes the merge 20 days back, not the one 40 back");
    let me = month.people.iter().find(|p| p.is_self).unwrap();
    assert_eq!((me.merged_count, me.merged.len()), (8, 5), "the count is every merge; the list the newest 5");
    let shares = |t: &ops::progress::Team| {
        t.people.iter().map(|p| p.merged_count).sum::<u32>()
            + t.sessions.iter().map(|s| s.merged_count).sum::<u32>()
            + t.others_count
    };
    assert_eq!(month.sessions.iter().map(|s| s.merged_count).sum::<u32>(), 1, "the claimed merge is the session's");
    assert_eq!((month.others_count, shares(&month)), (1, month.merged_count), "people, sessions and others add up");
    let insights = env.db.read(|r| loom::kpi::insights::query(r, &cfg, now, Some("30d"))).unwrap();
    assert_eq!(
        insights.weeks.iter().map(|w| w.merged_prs).sum::<u32>(),
        month.merged_count,
        "Team's total is the one insights.get counts"
    );
    let err = env.db.read(|r| ops::progress::team(r, &human().resolve(r, &cfg, now, Source::Cli)?, Some(0))).unwrap_err();
    assert_eq!(err.code, ErrorCode::Usage, "{err}");
}

/// Interrupted-run alarms stayed on items already in prod.
#[test]
fn an_interrupted_run_on_a_shipped_item_raises_no_alarm() {
    let mut env = Env::new("stages-moot");
    env.start_session("s1");
    let w = env.work("Shipped anyway");
    let run = env.builder("s1", &w).unwrap();
    env.as_(&session("s1"), |tx, ctx| ops::session::end(tx, ctx, "s1", "logout", None));
    let listed = |env: &mut Env| {
        let (cfg, now) = (env.cfg.clone(), env.now());
        env.db
            .read(|r| ops::home::agents(r, &human().resolve(r, &cfg, now, Source::Cli)?))
            .unwrap()
            .iter()
            .any(|a| a.run.id == run.id)
    };
    assert!(listed(&mut env), "an interrupted run on open work is listed");
    pr(&mut env, APP, 1, &[&w], PrState::Merged, "x");
    release(&mut env, &[&w]);
    assert!(!listed(&mut env), "its item is in prod");
}

/// The truth check sets an item whose stored stage fell behind its facts (a missed edge) to the facts,
/// leaves an owner's overriding move alone, releases claims of ended sessions and marks a quiet item stale.
#[test]
fn the_truth_check_keeps_the_board_true_by_itself() {
    let mut env = Env::new("stages-truth");
    let w = env.work("Merged but shown planned");
    pr(&mut env, APP, 1, &[&w], PrState::Merged, "x");
    let behind = env.state(&w);
    assert_eq!(behind.stage, Stage::Merged);
    env.db
        .write(|tx| {
            let mut x = tx.work(&w)?.unwrap();
            x.stage = Stage::Planned;
            x.state = WorkState::Todo;
            tx.update_work(&x)
        })
        .unwrap();
    env.start_session("s9");
    env.as_(&session("s9"), |tx, ctx| ops::claim::claim(tx, ctx, ClaimKind::Work, &w, ClaimHow::Auto, None));
    env.as_(&session("s9"), |tx, ctx| ops::session::end(tx, ctx, "s9", "exit", None));
    let dry = env.as_(&human(), |tx, ctx| ops::truth::sweep(tx, ctx, false));
    assert_eq!(dry.fixed, vec![w.clone()], "the audit only measures");
    assert_eq!(env.state(&w).stage, Stage::Planned);
    let t = env.as_(&human(), |tx, ctx| ops::truth::sweep(tx, ctx, true));
    assert_eq!(t.fixed, vec![w.clone()]);
    assert_eq!((env.state(&w).stage, env.state(&w).state), (Stage::Merged, WorkState::InReview));
    assert_eq!(t.claims_released, 1, "the ended session's claim goes");
    let again = env.as_(&human(), |tx, ctx| ops::truth::sweep(tx, ctx, true));
    assert!(again.fixed.is_empty() && again.claims_released == 0, "a second pass finds nothing");

    env.advance(5 * 24 * 60);
    let later = env.as_(&human(), |tx, ctx| ops::truth::sweep(tx, ctx, true));
    assert!(later.stale.contains_key(&w), "merged with no fact for 5 days: {:?}", later.stale);
    assert!(later.line().unwrap().contains("quiet 3+ days"), "{:?}", later.line());
}

/// A quiet session's claims go after two days, said as quiet, not ended, unless it still waits
/// on something (an open question it asked); after a week they go whatever it waits on.
#[test]
fn a_quiet_sessions_claims_go_after_two_days_unless_it_waits_on_the_owner() {
    let mut env = Env::new("stages-truth-quiet-claims");
    let (a, b) = (env.work("Asked something"), env.work("Asked nothing"));
    env.start_session("s1");
    env.start_session("s2");
    env.as_(&session("s1"), |tx, ctx| ops::claim::claim(tx, ctx, ClaimKind::Work, &a, ClaimHow::Auto, None));
    env.as_(&session("s2"), |tx, ctx| ops::claim::claim(tx, ctx, ClaimKind::Work, &b, ClaimHow::Auto, None));
    let ask = loom::domain::input::DecisionAsk {
        kind: DecisionKind::Decision,
        what: "Which export format".into(),
        ask: "CSV or JSON?".into(),
        unblocks: "the export".into(),
        options: vec!["CSV".into(), "JSON".into()],
        gate_for: None,
        work_id: Some(a.clone()),
    };
    env.as_(&session("s1"), |tx, ctx| ops::decide::ask(tx, ctx, &ask));
    let claimed = |env: &mut Env, w: &str| {
        let w = w.to_string();
        env.db.read(|r| r.claims(None)).unwrap().iter().any(|c| c.target == w)
    };
    env.advance(47 * 60);
    assert_eq!(env.as_(&human(), |tx, ctx| ops::truth::sweep(tx, ctx, true)).claims_released, 0, "under two days");
    env.advance(2 * 60);
    let t = env.as_(&human(), |tx, ctx| ops::truth::sweep(tx, ctx, true));
    assert_eq!(t.claims_released, 1);
    assert!(claimed(&mut env, &a), "s1 waits on the owner's answer: its claim stays");
    assert!(!claimed(&mut env, &b), "s2 is quiet with nothing waiting: its claim goes");
    let q = loom::store::EventQuery { kinds: vec![ty::CLAIM_RELEASED.into()], ..Default::default() };
    let why: Vec<String> = env
        .db
        .read(|r| r.events(&q))
        .unwrap()
        .iter()
        .filter_map(|e| e.data.get("reason").and_then(|v| v.as_str()).map(str::to_string))
        .collect();
    assert_eq!(why, vec![ops::truth::QUIET_RELEASE.to_string()], "quiet, not ended");
    env.advance(6 * 24 * 60);
    env.as_(&human(), |tx, ctx| ops::truth::sweep(tx, ctx, true));
    assert!(!claimed(&mut env, &a), "a week quiet: it goes whatever it waits on");
}

/// The ask for a line on a stale item wakes the session that last worked on it, once.
#[test]
fn a_stale_items_ask_wakes_its_session() {
    let mut env = Env::new("stages-stale-ask");
    let w = env.work("Merged, then silence");
    env.start_session("s1");
    let run = env.builder("s1", &w).unwrap();
    env.as_(&session("s1"), |tx, ctx| ops::run::stop(tx, ctx, &run.id, RunOutcome::Completed, None));
    pr(&mut env, APP, 1, &[&w], PrState::Merged, "x");
    env.advance(5 * 24 * 60);
    env.as_(&session("s1"), |tx, ctx| ops::session::touch(tx, ctx, "s1"));
    let t = env.as_(&human(), |tx, ctx| ops::truth::sweep(tx, ctx, true));
    assert!(t.stale.contains_key(&w), "{:?}", t.stale);
    let items = env.as_(&session("s1"), |tx, ctx| ops::inbox::list(tx, ctx, "s1"));
    let asked: Vec<bool> = items.iter().filter(|i| i.text.contains("with no fact for")).map(|i| i.quiet).collect();
    assert_eq!(asked, vec![false], "{items:?}");
}

/// No fake "Building": an item building with nothing running and no fact for two days reads as paused.
#[test]
fn a_building_item_quiet_for_two_days_reads_paused() {
    let mut env = Env::new("stages-quiet-building");
    let w = env.work("Pushed then left");
    let id = w.clone();
    env.emit(&human(), Source::Cli, move |ctx| ctx.event(ty::GIT_PUSH).work(Some(&id)).data(json!({"branch": "x"})));
    assert_eq!(env.state(&w).stage, Stage::Building);
    let quiet = |env: &mut Env| {
        let (now, work) = (env.now(), env.state(&w));
        env.db.read(|r| ops::standing::quiet_building(r, now, &work)).unwrap()
    };
    env.advance(47 * 60);
    assert!(!quiet(&mut env), "under two days it is building");
    env.advance(2 * 60);
    assert!(quiet(&mut env), "two days with no fact and nothing running: paused");
    let (cfg, now, work) = (env.cfg.clone(), env.now(), env.state(&w));
    assert!(env.db.read(|r| ops::standing::of(r, &cfg, now, &work)).unwrap().paused);
    env.start_session("s1");
    env.builder("s1", &w).unwrap();
    assert!(!quiet(&mut env), "a live run is building");
}

/// A release row and its record, as `release record` (a session) or the sync's tag detection writes them.
fn recorded(env: &mut Env, who: &loom::cli::app::Caller, source: Source, id: &str, tag: &str, works: &[&str]) {
    let num: i64 = id.trim_start_matches("REL-").parse().unwrap();
    let rel = Release {
        id: id.into(),
        tags: [("app".to_string(), tag.to_string())].into(),
        recorded_at: env.now(),
        verified_at: None,
        work_ids: works.iter().map(|w| w.to_string()).collect(),
        merged_into: None,
        rollback: Default::default(),
    };
    env.as_(&human(), |tx, _| tx.insert_release(&rel, num));
    env.emit(who, source, |ctx| {
        ctx.event(ty::RELEASE_RECORDED).subject(id).data(json!({"tags": {"app": tag}, "work_ids": works}))
    });
}

/// 12 hours after a release with no prod checks, which no later checked release covers, the truth check
/// tells the room once: the session that recorded it, or everyone for one the sync detected. It names the items that
/// wait and the command; it opens no decision; the release is marked on the board.
#[test]
fn missing_prod_checks_are_told_to_the_room_once() {
    let mut env = Env::new("stages-checks-missing");
    let (a, b, c) = (env.work("Shipped by a session"), env.work("Shipped by a teammate"), env.work("Covered"));
    for (n, w) in [(1, &a), (2, &b), (3, &c)] {
        pr(&mut env, APP, n, &[w], PrState::Merged, "x");
    }
    env.start_session("s1");
    env.start_session("s2");
    recorded(&mut env, &session("s1"), Source::Cli, "REL-1", "rel-v0.3.1", &[&c]);
    recorded(&mut env, &session("s1"), Source::Cli, "REL-2", "rel-v0.3.2", &[&a]);
    recorded(&mut env, &sync(), Source::Sync, "REL-3", "ent-v0.3.3", &[&b]);
    env.emit(&human(), Source::Cli, |ctx| {
        ctx.event(ty::RELEASE_VERIFIED).subject("REL-2").data(json!({"body_md": "ok"}))
    });
    env.advance(11 * 60);
    let early = env.as_(&human(), |tx, ctx| ops::truth::sweep(tx, ctx, true));
    assert!(early.checks_missing.is_empty(), "not due before 12 hours");
    env.advance(2 * 60);
    let decisions = env.db.read(|r| r.decisions(&Default::default())).unwrap().len();
    let t = env.as_(&human(), |tx, ctx| ops::truth::sweep(tx, ctx, true));
    assert_eq!(t.checks_missing, vec!["REL-3"], "REL-1 is covered by REL-2's checks");
    let told = |env: &mut Env| -> Vec<(String, String)> {
        let q = loom::store::EventQuery { kinds: vec![ty::MSG_SENT.into()], ..Default::default() };
        env.db
            .read(|r| r.events(&q))
            .unwrap()
            .into_iter()
            .filter(|e| e.data["text"].as_str().is_some_and(|t| t.contains("no prod checks")))
            .map(|e| (e.data["to"].as_str().unwrap_or("").to_string(), e.data["text"].as_str().unwrap().to_string()))
            .collect()
    };
    let msgs = told(&mut env);
    assert_eq!(msgs.len(), 1, "{msgs:?}");
    assert_eq!(msgs[0].0, "all", "a detected release has no session that recorded it");
    assert!(msgs[0].1.contains("REL-3") && msgs[0].1.contains(&b), "{}", msgs[0].1);
    assert!(msgs[0].1.contains("loom release verify REL-3 --file checks.md"), "{}", msgs[0].1);
    assert_eq!(env.db.read(|r| r.decisions(&Default::default())).unwrap().len(), decisions, "the board stays quiet");
    env.as_(&human(), |tx, ctx| ops::truth::sweep(tx, ctx, true));
    assert_eq!(told(&mut env).len(), 1, "once per release");

    let d = env.work("Shipped later by the session");
    pr(&mut env, APP, 4, &[&d], PrState::Merged, "x");
    recorded(&mut env, &session("s1"), Source::Cli, "REL-4", "hot-v0.1.1", &[&d]);
    env.advance(13 * 60);
    env.as_(&human(), |tx, ctx| ops::truth::sweep(tx, ctx, true));
    let msgs = told(&mut env);
    assert_eq!(msgs.len(), 2);
    assert!(msgs[1].1.starts_with("REL-4"), "the recording session hears of its own release: {msgs:?}");
    assert_ne!(msgs[1].0, "all");

    let (e, f) = (env.work("Detected one"), env.work("Detected two"));
    pr(&mut env, APP, 5, &[&e], PrState::Merged, "x");
    pr(&mut env, APP, 6, &[&f], PrState::Merged, "x");
    recorded(&mut env, &sync(), Source::Sync, "REL-5", "core-v0.2.1", &[&e]);
    recorded(&mut env, &sync(), Source::Sync, "REL-6", "edge-v0.4.1", &[&f]);
    env.advance(13 * 60);
    env.as_(&human(), |tx, ctx| ops::truth::sweep(tx, ctx, true));
    let msgs = told(&mut env);
    assert_eq!(msgs.len(), 3, "one message per sweep: {msgs:?}");
    assert!(
        msgs[2].1.starts_with("2 releases") && msgs[2].1.contains("REL-5") && msgs[2].1.contains("REL-6"),
        "{msgs:?}"
    );
}

/// The progress row replaced the hill chart. Each open epic reads as its percent and parts live, its
/// date (the approved plan's forecast, else who owes the plan) and one status: on track, at risk with its
/// reason (blocked from outside, no movement for days), not started, done this week. At risk first, then by date,
/// not started last.
#[test]
fn an_epics_row_says_how_much_is_live_when_and_whether_it_is_at_risk() {
    let mut env = Env::new("stages-rows");
    let epic = |env: &mut Env, title: &str, kids: usize| {
        let e = env.work(title);
        let ids: Vec<String> = (0..kids)
            .map(|n| {
                env.work_with(loom::domain::input::WorkCreate {
                    title: format!("{title} part {n}"),
                    parent_id: Some(e.clone()),
                    ..Default::default()
                })
            })
            .collect();
        (e, ids)
    };
    let (idle, _) = epic(&mut env, "Idle", 2);
    let (going, going_kids) = epic(&mut env, "Going", 3);
    let (stuck, stuck_kids) = epic(&mut env, "Stuck", 2);
    let (shipped, shipped_kids) = epic(&mut env, "Shipped", 1);
    release(&mut env, &[&going_kids[0]]);
    pr(&mut env, APP, 1, &[&going_kids[1]], PrState::Open, "going");
    pr(&mut env, APP, 2, &[&stuck_kids[0]], PrState::Open, "stuck");
    env.as_(&human(), |tx, ctx| ops::work::block(tx, ctx, &stuck_kids[1], "the vendor has not answered"));
    release(&mut env, &[&shipped_kids[0]]);
    let (cfg, now) = (env.cfg.clone(), env.now());
    let rows = env.db.read(|r| ops::epic_rows::rows(r, &human().resolve(r, &cfg, now, Source::Cli)?)).unwrap();
    let order: Vec<&str> = rows.iter().map(|r| r.work.id.as_str()).collect();
    assert_eq!(order, vec![stuck.as_str(), going.as_str(), shipped.as_str(), idle.as_str()], "{rows:#?}");
    let row = |id: &str| rows.iter().find(|r| r.work.id == id).unwrap();
    assert_eq!(row(&going).parts.words(), "33% · 1 of 3 parts live");
    assert_eq!(
        (row(&going).status_words().as_str(), row(&going).when.as_str()),
        ("on track", "no date yet: Owner owes the plan"),
        "ITEM-507: who owes the plan, never a bare \"no plan\""
    );
    let stuck_part = &stuck_kids[1];
    assert_eq!(
        row(&stuck).status_words(),
        format!("at risk: sub-item \"Stuck part 1\" ({stuck_part}) blocked: the vendor has not answered")
    );
    assert_eq!(row(&shipped).status_words(), "done this week");
    assert_eq!((row(&idle).status_words().as_str(), row(&idle).parts.pct()), ("not started", 0));
    assert!(
        row(&going).line().starts_with("Going · 33% · 1 of 3 parts live · no date yet: Owner owes the plan · on track")
    );

    // The truth check's staleness folds in as "no movement for N days".
    env.as_(&human(), |tx, ctx| ops::truth::sweep(tx, ctx, true));
    env.advance(6 * 24 * 60);
    env.as_(&human(), |tx, ctx| ops::truth::sweep(tx, ctx, true));
    let (cfg, now) = (env.cfg.clone(), env.now());
    let later = env.db.read(|r| ops::epic_rows::row(r, &human().resolve(r, &cfg, now, Source::Cli)?, &going)).unwrap();
    let later = later.unwrap();
    assert_eq!(later.status, ops::epic_rows::Status::AtRisk, "{later:?}");
    assert!(later.reasons.iter().any(|r| r.starts_with("no movement for ")), "{later:?}");
}

/// An item's page carries its commits across repos with who made them, its files, mistakes and freshness.
#[test]
fn an_items_full_page_carries_its_commits_files_and_mistakes() {
    let mut env = Env::new("stages-item-facts");
    let w = env.work("Alerts");
    pr(&mut env, APP, 1, &[&w], PrState::Merged, "x");
    let url = url(APP, 1);
    env.emit(&human(), Source::Sync, |ctx| {
        ctx.event(ty::COMMIT_SEEN).subject(format!("{APP}@abc1234")).data(json!({"repo": APP, "sha": "abc1234567",
            "pr": url, "message": "alerts: send once", "person": "ana"}))
    });
    env.as_(&human(), |tx, ctx| {
        let a = ops::mistake::Annotation {
            note: Some("sent twice".into()),
            detected_by: Some(DetectedBy::Owner),
            ..Default::default()
        };
        ops::mistake::add(tx, ctx, MistakeKind::CodeDefect, None, Some(APP.into()), Some(w.clone()), &a)
    });
    let (now, cfg) = (env.now(), env.cfg.clone());
    let f = env
        .db
        .read(|r| {
            let ctx = human().resolve(r, &cfg, now, Source::Cli)?;
            ops::item_facts::for_work(r, &ctx, &w)
        })
        .unwrap();
    assert_eq!(f.commits.len(), 1);
    assert_eq!((f.commits[0].message.as_str(), f.commits[0].by.as_deref()), ("alerts: send once", Some("ana")));
    assert_eq!(f.mistakes.len(), 1);
    assert!(f.last_fact_at.is_some());
}

/// REVIEW repro: a stale item stays marked stale on the next sweep (its own nudge must not count as a fact).
#[test]
fn review_stale_mark_survives_the_next_sweep() {
    let mut env = Env::new("review-stale-flap");
    let w = env.work("Quiet item");
    env.start_session("s9");
    let r = env.builder("s9", &w).unwrap();
    pr(&mut env, APP, 1, &[&w], PrState::Merged, "x");
    env.as_(&session("s9"), |tx, ctx| ops::run::stop(tx, ctx, &r.id, RunOutcome::Completed, None));
    env.advance(5 * 24 * 60);
    env.as_(&human(), |tx, ctx| {
        let now = ctx.now;
        tx.touch_session("s9", now)
    });
    let first = env.as_(&human(), |tx, ctx| ops::truth::sweep(tx, ctx, true));
    assert!(first.stale.contains_key(&w), "first sweep marks it stale: {:?}", first.stale);
    env.advance(10);
    env.as_(&human(), |tx, ctx| {
        let now = ctx.now;
        tx.touch_session("s9", now)
    });
    let second = env.as_(&human(), |tx, ctx| ops::truth::sweep(tx, ctx, true));
    assert!(second.stale.contains_key(&w), "10 minutes later nothing happened, still stale: {:?}", second.stale);
}

/// The sweep keeps the claims of a session paused on a usage limit (it comes back), and releases those of
/// a session that truly ended.
#[test]
fn a_paused_sessions_claims_survive_the_sweep() {
    let mut env = Env::new("stages-claims-paused");
    let w = env.work("Long build");
    env.start_session("s1");
    env.start_session("s2");
    env.as_(&session("s1"), |tx, ctx| ops::claim::claim(tx, ctx, ClaimKind::Branch, "acme-12-x", ClaimHow::Auto, None));
    env.as_(&session("s2"), |tx, ctx| ops::claim::claim(tx, ctx, ClaimKind::Work, &w, ClaimHow::Auto, None));
    env.as_(&session("s1"), |tx, ctx| ops::session::end(tx, ctx, "s1", "usage limit", None));
    env.as_(&session("s2"), |tx, ctx| ops::session::end(tx, ctx, "s2", "exit", None));
    env.advance(2 * 24 * 60);
    let t = env.as_(&human(), |tx, ctx| ops::truth::sweep(tx, ctx, true));
    assert_eq!(t.claims_released, 1, "only the ended session's");
    let claims = env.db.read(|r| r.claims(None)).unwrap();
    assert!(claims.iter().any(|c| c.target == "acme-12-x"), "the paused session keeps its branch: {claims:?}");
    assert!(!claims.iter().any(|c| c.target == w), "{claims:?}");
}

/// The item page names the session that made a commit the sync also saw (not just the login), the fact
/// that set its stage, its CI per head, the releases that carried it with their prod checks, and "no QA proof".
#[test]
fn an_items_page_says_who_committed_what_set_its_stage_and_how_it_shipped() {
    let mut env = Env::new("stages-item-page");
    let w = env.work("Alerts");
    env.start_session("s1");
    env.as_(&session("s1"), |tx, ctx| ops::claim::name_session(tx, ctx, None, "Umi"));
    pr(&mut env, APP, 1, &[&w], PrState::Merged, "x");
    let url = url(APP, 1);
    env.emit(&human(), Source::Sync, |ctx| {
        ctx.event(ty::COMMIT_SEEN).subject(format!("{APP}@abc1234")).data(json!({"repo": APP, "sha": "abc1234567",
            "message": "alerts", "login": "acme-bot", "pr": url}))
    });
    env.emit(&session("s1"), Source::Hook, |ctx| {
        ctx.event(ty::GIT_COMMIT).work(Some(&w)).subject("abc1234").data(json!({"repo": APP, "sha": "abc1234"}))
    });
    env.emit(&human(), Source::Sync, |ctx| {
        ctx.event(ty::PR_CI)
            .work(Some(&w))
            .subject(url.as_str())
            .data(json!({"head_sha": "aaaa1111", "state": "failure",
            "total": 3, "passed": 2, "failed": ["e2e"]}))
    });
    release(&mut env, &[&w]);
    env.emit(&human(), Source::Cli, |ctx| {
        ctx.event(ty::RELEASE_VERIFIED).subject("REL-1").data(json!({"body_md": "ok"}))
    });
    let (cfg, now) = (env.cfg.clone(), env.now());
    let f = env
        .db
        .read(|r| {
            let ctx = human().resolve(r, &cfg, now, Source::Cli)?;
            ops::item_facts::for_work(r, &ctx, &w)
        })
        .unwrap();
    assert_eq!(f.commits.len(), 1, "one commit, not two: {:?}", f.commits);
    assert_eq!(f.commits[0].by.as_deref(), Some("Umi (as acme-bot)"));
    assert!(f.stage_set_by.is_some(), "{f:?}");
    assert_eq!(f.ci.first().map(|c| c.failed.clone()), Some(vec!["e2e".to_string()]));
    assert!(f.releases.iter().any(|x| x.id == "REL-1" && x.checked));
    assert!(f.no_qa_proof);
}

/// One epic, one progress number. ITEM-426 showed "6 of 8 done", "8 of 21 shipped", "43 of 100" and "86% of the
/// way up" at once. Its parts (each child, and its own work once it has a PR) live in prod are the one measure: the
/// item page, the roadmap, the progress rows, Home, `today`, the plan report and the Jira card all say the same,
/// and a note about the plan's own records never makes the status Red.
#[test]
fn an_epics_progress_is_one_number_everywhere() {
    let mut env = Env::new("stages-one-number");
    env.start_session("s1");
    let epic = env.work("Reminders");
    let plan: loom::domain::input::PlanFile = toml::from_str(include_str!("../fixtures/cli/plan.toml")).unwrap();
    let d = env.as_(&session("s1"), |tx, ctx| ops::proposal::propose(tx, ctx, &epic, &plan));
    env.as_(&human(), |tx, ctx| ops::proposal::approve(tx, ctx, &epic, &d.id));
    let kids: Vec<String> = env
        .db
        .read(|r| r.works(&WorkQuery { parent_id: Some(epic.clone()), ..Default::default() }))
        .unwrap()
        .into_iter()
        .map(|w| w.id)
        .collect();
    assert_eq!(kids.len(), 3);
    release(&mut env, &[&kids[0]]);
    evidence(&mut env, &kids[1], EvidenceKind::QaVerified, "abc1234", true);
    pr(&mut env, APP, 9, &[&epic], PrState::Open, "the epic's own change");
    assert_eq!((env.state(&kids[0]).stage, env.state(&kids[1]).stage), (Stage::InProd, Stage::QaVerified));

    let (cfg, now) = (env.cfg.clone(), env.now());
    let read = |env: &mut Env, f: &dyn Fn(&dyn loom::store::Reader, &ops::Ctx) -> loom::error::Result<String>| {
        env.db.read(|r| f(r, &human().resolve(r, &cfg, now, Source::Cli)?)).unwrap()
    };
    let want = ops::standing::Parts { live: 1, tested: 1, started: 1, total: 4 };
    let words = want.words();
    assert_eq!(words, "25% · 1 of 4 parts live");
    let id = epic.clone();
    let surfaces: Vec<(&str, String)> = vec![
        (
            "work show",
            read(&mut env, &|r, ctx| {
                let mut d = ops::work::show(r, &id)?;
                ops::proof::fill(r, ctx.cfg, ctx.now, &mut d)?;
                Ok(d.standing.label())
            }),
        ),
        ("roadmap", read(&mut env, &|r, ctx| Ok(ops::roadmap::progress_of(r, ctx, &id)?.unwrap().parts.words()))),
        (
            "progress rows",
            read(&mut env, &|r, ctx| {
                Ok(ops::epic_rows::rows(r, ctx)?.into_iter().find(|e| e.work.id == id).unwrap().line())
            }),
        ),
        (
            "home",
            read(&mut env, &|r, ctx| {
                let home = ops::home::home(r, ctx)?;
                Ok(home.epics.iter().find(|e| e.work.id == id).unwrap().line())
            }),
        ),
        (
            "today",
            read(&mut env, &|r, ctx| {
                let t = ops::today::today(r, ctx)?;
                Ok(t.answers.into_iter().find(|a| a.question == ops::today::Question::Plans).unwrap().text)
            }),
        ),
        ("report", read(&mut env, &|r, ctx| Ok(ops::report::plan_report(r, ctx, &id)?.markdown))),
        (
            "jira card",
            read(&mut env, &|r, ctx| {
                let card = loom::jira::card::cards(r, ctx)?.into_iter().find(|c| c.work_id == id).unwrap();
                Ok(card.block.join("\n"))
            }),
        ),
    ];
    let lower = |s: &str| s.to_lowercase();
    for (surface, text) in &surfaces {
        assert!(lower(text).contains(&words), "{surface} says another number:\n{text}");
        for other in ["of 100", "% of the way", "children shipped", "items done", "Hill", "Scope:"] {
            assert!(!text.contains(other), "{surface} still says {other:?}:\n{text}");
        }
    }

    // A note about the plan's own records (a child added outside it) is for engineers, never a Red status.
    env.work_with(loom::domain::input::WorkCreate {
        title: "Unplanned follow-up".into(),
        parent_id: Some(epic.clone()),
        ..Default::default()
    });
    let report =
        env.db.read(|r| ops::report::plan_report(r, &human().resolve(r, &cfg, now, Source::Cli)?, &epic)).unwrap();
    assert_ne!(report.status, "Red", "{}", report.markdown);
    assert!(report.markdown.contains("20% · 1 of 5 parts live"), "the new child is a part:\n{}", report.markdown);
    assert!(
        report.markdown.contains("the date may move") && report.markdown.contains("## For engineers"),
        "{}",
        report.markdown
    );
}

/// LOOM-503 (ITEM-469 on 2026-11-24): a verified item whose CI went red on its head after the merge read "nothing:
/// verified; it ships with the next prod tag" above a matrix saying not ready. Red wins the top line, and the QA
/// verified cell names who verified it, at which revision, the check and its run or output.
#[test]
fn red_ci_on_the_head_wins_over_verified_and_the_verification_names_its_run() {
    let mut env = Env::new("stages-red-wins");
    let w = env.work("Saved card pays at once");
    pr(&mut env, APP, 1, &[&w], PrState::Merged, "pay at once");
    evidence(&mut env, &w, EvidenceKind::Review, "aaaaaaa0001", true);
    evidence(&mut env, &w, EvidenceKind::QaDeploy, &sha(1), true);
    evidence(&mut env, &w, EvidenceKind::QaVerified, &sha(1), true);
    assert_eq!(stage(&mut env, &w).0, Stage::QaVerified);
    let (cfg, now) = (env.cfg.clone(), env.now());
    let show = |env: &mut Env| {
        env.db
            .read(|r| {
                let mut d = ops::work::show(r, &w)?;
                ops::proof::fill(r, &cfg, now, &mut d)?;
                Ok(d)
            })
            .unwrap()
    };
    let green = show(&mut env);
    let qa = green.matrix.as_ref().unwrap().cells.iter().find(|c| c.key == ops::proof::CellKey::QaVerified).unwrap();
    assert!(qa.text.contains("at 0000000") && qa.text.contains(": ran the alert job against QA"), "{}", qa.text);
    assert!(qa.links.iter().any(|l| l.url == "https://example.test/run/1"), "its output: {:?}", qa.links);

    let mut row = env.db.read(|r| r.pr(&url(APP, 1))).unwrap().unwrap();
    row.ci = CiState::Failure;
    env.as_(&sync(), |tx, _| tx.upsert_pr(&row));
    let red = show(&mut env);
    let line = red.next.as_ref().unwrap().line();
    assert!(line.starts_with("next: CI is red on the head"), "red wins the top line: {line}");
    assert!(!red.matrix.as_ref().unwrap().ready);
}

/// A Jira card a manager can read. Where the work is comes first in plain words ("Partly live: 1 of 2
/// parts", never "Stage: in prod" or "Released in REL-1"), then the date or who owes the plan for an item with parts,
/// the risk in business words, who is on it; PR links and release ids sit under "For engineers". A partly live epic
/// is in progress, a live one done.
#[test]
fn a_jira_card_reads_for_a_manager_and_sits_in_the_right_column() {
    let mut env = Env::new("stages-jira-card");
    let epic = env.work("MFA for password users");
    pr(&mut env, APP, 1, &[&epic], PrState::Merged, "mfa core");
    release(&mut env, &[&epic]);
    let follow = env.work_with(loom::domain::input::WorkCreate {
        title: "Staff sign-in".into(),
        parent_id: Some(epic.clone()),
        ..Default::default()
    });
    pr(&mut env, APP, 2, &[&follow], PrState::Open, "staff sign-in");
    let (cfg, now) = (env.cfg.clone(), env.now());
    let card = |env: &mut Env| {
        env.db
            .read(|r| {
                let ctx = human().resolve(r, &cfg, now, Source::Cli)?;
                Ok(loom::jira::card::cards(r, &ctx)?.into_iter().find(|c| c.work_id == epic).unwrap())
            })
            .unwrap()
    };
    let c = card(&mut env);
    let text: Vec<&str> = c.block.iter().map(String::as_str).collect();
    let engineers = text.iter().position(|l| *l == "For engineers:").expect("an engineers' section");
    let summary = &text[..engineers];
    assert_eq!(
        &summary[1..4],
        &["Partly live", "Progress: 50% · 1 of 2 parts live", "No date yet: Owner owes the plan"],
        "{text:#?}"
    );
    let inside = &text[1..text.len() - 1];
    assert!(!inside.iter().any(|l| l.contains("loom ") || l.contains('`')), "no commands in Jira: {text:#?}");
    assert!(summary.iter().any(|l| l.starts_with("On track")) && summary.iter().any(|l| l.starts_with("On it: Owner")));
    for jargon in ["Stage:", "REL-", "https://", "qa verified", "Hill", "loom "] {
        assert!(!summary.iter().any(|l| l.contains(jargon)), "{jargon} in the summary: {summary:#?}");
    }
    assert!(text[engineers..].iter().any(|l| l.starts_with("Merged PRs (1): https://")), "{text:#?}");
    assert_eq!(c.status.as_deref(), Some("In Progress"), "partly live is in progress");

    env.as_(&human(), |tx, ctx| ops::work::block(tx, ctx, &follow, "the tenant admin has not consented yet"));
    let blocked = card(&mut env);
    let want =
        format!("At risk: sub-item \"Staff sign-in\" ({follow}) blocked: the tenant admin has not consented yet");
    assert!(blocked.block.contains(&want), "{:#?}", blocked.block);
    env.as_(&human(), |tx, ctx| ops::work::unblock(tx, ctx, &follow, None));
    // Its card exists in Jira by now; a card for work already live is never created, only kept up to date.
    env.as_(&human(), |tx, ctx| loom::jira::map::link(tx, ctx, &epic, "ENG-7"));
    pr(&mut env, APP, 2, &[&follow], PrState::Merged, "staff sign-in");
    release(&mut env, &[&follow]);
    let live = card(&mut env);
    assert_eq!(live.status.as_deref(), Some("Done"), "every part live is done: {:#?}", live.block);
    assert!(live.block.iter().any(|l| l.starts_with("Live since ")), "{:#?}", live.block);
    assert!(!live.block.iter().any(|l| l.starts_with("No date")), "a live card needs no date");
}

/// Its card reads for a manager. No "0 of 1 part"
/// progress, no date line, no commands; people as people; and a human section from the item's outcome, context and
/// proof, without its evidence notes.
#[test]
fn a_single_item_in_a_pr_has_a_card_a_person_can_read() {
    let mut env = Env::new("stages-jira-single");
    let w = env.work_with(loom::domain::input::WorkCreate {
        title: "Readable cards".into(),
        body_md: "# Outcome: every card says what it delivers and when it is done\n\n**Repo:** acme/acme-app\n\n\
                  Managers read the cards; today they open on internal notes. See `docs/cards.md`.\n\n\
                  ## Proof\n- [ ] A new card starts with its outcome (`loom sync jira`)\n\n\
                  ## Evidence / handoff\nreviewed on head abc123\n"
            .into(),
        accountable_id: Some("owner".into()),
        ..Default::default()
    });
    env.as_(&human(), |tx, ctx| loom::jira::map::mark(tx, ctx, &w, None));
    env.start_session("s1");
    env.builder("s1", &w).unwrap();
    pr(&mut env, APP, 7, &[&w], PrState::Open, "readable cards");
    let (cfg, now) = (env.cfg.clone(), env.now());
    let c = env
        .db
        .read(|r| {
            let ctx = human().resolve(r, &cfg, now, Source::Cli)?;
            Ok(loom::jira::card::cards(r, &ctx)?.into_iter().find(|c| c.work_id == w).unwrap())
        })
        .unwrap();
    let text = c.block[1..c.block.len() - 1].join("\n");
    for gone in ["Progress:", "0 of 1", "No date", "No target date", "Plan it", "loom ", "`"] {
        assert!(!text.contains(gone), "{gone} in {text}");
    }
    assert!(c.block.iter().any(|l| l.starts_with("Being built") || l.starts_with("In review")), "{text}");
    assert!(c.block.iter().any(|l| l.starts_with("On it: Owner, with agent session")), "{text}");
    assert!(c.block.iter().any(|l| l.starts_with("Open PRs: https://")), "{text}");
    assert_eq!(
        c.about,
        [
            "## Summary",
            "every card says what it delivers and when it is done",
            "## Problem",
            "Managers read the cards; today they open on internal notes. See docs/cards.md.",
            "## Done when",
            "- A new card starts with its outcome (loom sync jira)",
            "## Who does what",
            "- Owner (person): accountable",
            "## Links",
            "- https://github.com/acme/acme-app/pull/7",
        ],
        "ITEM-507: the item's own words whole, item ids and commands kept, evidence notes left out"
    );
}

// ---- review LOOM-503 repros ----

/// An epic whose own work went live last week with a follow-up nobody started reads the same
/// everywhere: live, Done on the Jira card, and finished in the progress rows (the follow-up is later work, as in
/// `stage::rollup`).
#[test]
fn review_partly_live_epic_from_last_week_is_missing_from_rows() {
    let mut env = Env::new("review-r1");
    let epic = env.work("MFA for password users");
    pr(&mut env, APP, 1, &[&epic], PrState::Merged, "mfa core");
    release(&mut env, &[&epic]);
    let _follow = env.work_with(loom::domain::input::WorkCreate {
        title: "Staff sign-in".into(),
        parent_id: Some(epic.clone()),
        ..Default::default()
    });
    env.advance(9 * 24 * 60);
    env.as_(&human(), |tx, ctx| loom::jira::map::link(tx, ctx, &epic, "ENG-7"));
    let (cfg, now) = (env.cfg.clone(), env.now());
    let (stage, card_status, card_where, rows) = env
        .db
        .read(|r| {
            let ctx = human().resolve(r, &cfg, now, Source::Cli)?;
            let w = ops::need_work(r, &epic)?;
            let c = loom::jira::card::cards(r, &ctx)?.into_iter().find(|c| c.work_id == epic).unwrap();
            Ok((w.stage, c.status.clone(), c.block[1].clone(), ops::epic_rows::rows(r, &ctx)?))
        })
        .unwrap();
    eprintln!("epic stage={stage:?} card status={card_status:?} card first line={card_where:?}");
    eprintln!("rows={:?}", rows.iter().map(|r| r.line()).collect::<Vec<_>>());
    assert_eq!((stage, card_status.as_deref()), (Stage::InProd, Some("Done")));
    assert!(card_where.contains("Live"), "{card_where}");
    assert!(!rows.iter().any(|r| r.work.id == epic), "a finished epic leaves the progress rows");
}

/// Its parts leave the follow-up out, as the
/// stage rollup does, so the card, the parts and the stage agree: live, Done. A parent still being built keeps its
/// planned child as a part, but with nobody working on it the card is To Do; a QA-verified epic with an
/// unstarted follow-up maps to the QA-verified status.
#[test]
fn a_shipped_epic_does_not_count_a_follow_up_nobody_started() {
    let mut env = Env::new("stages-follow-up");
    env.cfg.jira.status.insert("qa_verified".into(), "Release Ready".into());
    let child = |env: &mut Env, parent: &str, title: &str| {
        env.work_with(loom::domain::input::WorkCreate {
            title: title.into(),
            parent_id: Some(parent.to_string()),
            ..Default::default()
        })
    };
    let shipped = env.work("Shipped epic");
    pr(&mut env, APP, 1, &[&shipped], PrState::Merged, "core");
    let (a, b) = (child(&mut env, &shipped, "Part A"), child(&mut env, &shipped, "Part B"));
    pr(&mut env, APP, 2, &[&a], PrState::Merged, "a");
    pr(&mut env, APP, 3, &[&b], PrState::Merged, "b");
    release(&mut env, &[&shipped, &a, &b]);
    let later = child(&mut env, &shipped, "Follow-up nobody started");

    let building = env.work("Epic under way");
    let (c, d) = (child(&mut env, &building, "Part C"), child(&mut env, &building, "Part D"));
    pr(&mut env, APP, 4, &[&c], PrState::Merged, "c");
    env.emit(&human(), Source::Cli, |ctx| {
        ctx.event(ty::RELEASE_RECORDED).subject("REL-2").data(json!({"tags": {"app": "v2"}, "work_ids": [&c]}))
    });

    let verified = env.work("Verified epic");
    pr(&mut env, APP, 5, &[&verified], PrState::Merged, "core");
    evidence(&mut env, &verified, EvidenceKind::QaDeploy, &sha(5), true);
    evidence(&mut env, &verified, EvidenceKind::QaVerified, &sha(5), true);
    child(&mut env, &verified, "Verified epic follow-up");

    let (cfg, now) = (env.cfg.clone(), env.now());
    let look = |env: &mut Env, id: &str| {
        env.db
            .read(|r| {
                let ctx = human().resolve(r, &cfg, now, Source::Cli)?;
                let w = ops::need_work(r, id)?;
                let parts = ops::standing::parts(r, &cfg, now, &w)?;
                let card = loom::jira::card::cards(r, &ctx)?.into_iter().find(|c| c.work_id == id);
                Ok((w.stage, parts, card.and_then(|c| c.status)))
            })
            .unwrap()
    };
    for id in [&shipped, &building, &verified] {
        env.as_(&human(), |tx, ctx| {
            loom::jira::map::link(tx, ctx, id, &format!("ENG-{}", id.trim_start_matches("ITEM-")))
        });
    }
    let (stage, parts, status) = look(&mut env, &shipped);
    assert_eq!(stage, Stage::InProd);
    let parts = parts.unwrap();
    assert_eq!((parts.live, parts.total), (3, 3), "its own work and two parts, not {later}: {parts:?}");
    assert_eq!(status.as_deref(), Some("Done"));

    let (stage, parts, status) = look(&mut env, &building);
    assert_eq!(stage, Stage::Building, "{d} is not started yet");
    assert_eq!(parts.map(|p| (p.live, p.total)), Some((1, 2)), "a planned part still counts while it is built");
    assert_eq!(status.as_deref(), Some("To Do"), "partly live, and nobody works on the rest");

    let (stage, _, status) = look(&mut env, &verified);
    assert_eq!((stage, status.as_deref()), (Stage::QaVerified, Some("Release Ready")));
}

/// A plan whose likely date misses its deadline reads Red in the report, while the progress row printed in the
/// same report (and on Home, today, the Jira card) says "on track".
#[test]
fn review_report_red_but_row_on_track() {
    let mut env = Env::new("review-r2");
    env.start_session("s1");
    let epic = env.work("Reminders");
    let mut plan: loom::domain::input::PlanFile = toml::from_str(include_str!("../fixtures/cli/plan.toml")).unwrap();
    plan.plan.deadline = Some("2026-11-04".into());
    let d = env.as_(&session("s1"), |tx, ctx| ops::proposal::propose(tx, ctx, &epic, &plan));
    env.as_(&human(), |tx, ctx| ops::proposal::approve(tx, ctx, &epic, &d.id));
    let kids: Vec<String> = env
        .db
        .read(|r| r.works(&WorkQuery { parent_id: Some(epic.clone()), ..Default::default() }))
        .unwrap()
        .into_iter()
        .map(|w| w.id)
        .collect();
    pr(&mut env, APP, 3, &[&kids[0]], PrState::Open, "started");
    let (cfg, now) = (env.cfg.clone(), env.now());
    let (report, row) = env
        .db
        .read(|r| {
            let ctx = human().resolve(r, &cfg, now, Source::Cli)?;
            Ok((ops::report::plan_report(r, &ctx, &epic)?, ops::epic_rows::row(r, &ctx, &epic)?.unwrap()))
        })
        .unwrap();
    eprintln!(
        "report status={} why={}\nrow={}",
        report.status,
        report.markdown.lines().nth(1).unwrap_or(""),
        row.line()
    );
    assert!(
        !(report.status == "Red" && row.status_words() == "on track"),
        "Red report, on-track row:\n{}",
        report.markdown
    );
}

/// A QA verification whose revision (unchecked for qa_verified) has a multi-byte character near byte 7 panics
/// the matrix (work show, the item page, next step).
#[test]
fn review_verified_by_non_ascii_revision_panics() {
    let mut env = Env::new("review-r3");
    let w = env.work("Saved card pays at once");
    pr(&mut env, APP, 1, &[&w], PrState::Merged, "pay at once");
    evidence(&mut env, &w, EvidenceKind::Review, "aaaaaaa0001", true);
    evidence(&mut env, &w, EvidenceKind::QaDeploy, &sha(1), true);
    let input = EvidenceAdd {
        work_id: w.clone(),
        kind: EvidenceKind::QaVerified,
        proof_n: None,
        revision: Some("abc123→v0.3.40".into()),
        reference: Some("https://example.test/run/1".into()),
        body_md: qa_body(&sha(1)),
        ok: true,
        flags: vec![],
    };
    env.as_(&sync(), |tx, ctx| ops::evidence::add(tx, ctx, &input));
    let (cfg, now) = (env.cfg.clone(), env.now());
    let d = env
        .db
        .read(|r| {
            let mut d = ops::work::show(r, &w)?;
            ops::proof::fill(r, &cfg, now, &mut d)?;
            Ok(d)
        })
        .unwrap();
    eprintln!("{:?}", d.next);
}

/// An epic being built on its own (a builder run on it, no PR yet) with its parts planned rolls up to Building,
/// but its Jira card goes to To Do and its row says "not started".
#[test]
fn review_epic_building_without_pr_reads_planned() {
    let mut env = Env::new("review-r4");
    env.start_session("s1");
    let epic = env.work("Billing v2");
    for n in 0..2 {
        env.work_with(loom::domain::input::WorkCreate {
            title: format!("part {n}"),
            parent_id: Some(epic.clone()),
            ..Default::default()
        });
    }
    env.builder("s1", &epic).unwrap();
    let (cfg, now) = (env.cfg.clone(), env.now());
    let (stage, status, row) = env
        .db
        .read(|r| {
            let ctx = human().resolve(r, &cfg, now, Source::Cli)?;
            let w = ops::need_work(r, &epic)?;
            let c = loom::jira::card::cards(r, &ctx)?.into_iter().find(|c| c.work_id == epic);
            Ok((w.stage, c.and_then(|c| c.status), ops::epic_rows::row(r, &ctx, &epic)?.unwrap()))
        })
        .unwrap();
    eprintln!("stage={stage:?} jira status={status:?} row={}", row.line());
    assert_eq!(stage, Stage::Building);
    assert_ne!(status.as_deref(), Some("To Do"), "an epic loom says is building goes to To Do");
    assert_ne!(row.status_words(), "not started");
}

#[test]
fn review_question_back_false_positives() {
    let none: Vec<String> = vec![];
    let opts = vec!["Ship now (Recommended)".to_string(), "Wait for QA".to_string()];
    let cases = [
        (&none, "Sectigo, it is cheaper. Any objection?"),
        (&opts, "Second one, but can we add the e2e test first?"),
        (&opts, "Let us hold for Monday, fine?"),
    ];
    let mut wrong = Vec::new();
    for (o, a) in cases {
        if ops::decide::is_question_back(o, a) {
            wrong.push(a);
        }
    }
    assert!(wrong.is_empty(), "answers refused as questions: {wrong:?}");
}

/// LOOM-503 review (R2, UI B1): one status rule. A plan whose likely date misses its deadline is at risk with that
/// reason on the row, and the report's Red, its Progress line, Home, `today` and the Jira card all say so.
#[test]
fn a_missed_deadline_reads_the_same_on_the_report_home_today_and_jira() {
    let mut env = Env::new("stages-one-status");
    env.start_session("s1");
    let epic = env.work("Reminders");
    let mut plan: loom::domain::input::PlanFile = toml::from_str(include_str!("../fixtures/cli/plan.toml")).unwrap();
    plan.plan.deadline = Some("2026-11-04".into());
    let d = env.as_(&session("s1"), |tx, ctx| ops::proposal::propose(tx, ctx, &epic, &plan));
    env.as_(&human(), |tx, ctx| ops::proposal::approve(tx, ctx, &epic, &d.id));
    let kid = env
        .db
        .read(|r| r.works(&WorkQuery { parent_id: Some(epic.clone()), ..Default::default() }))
        .unwrap()
        .remove(0)
        .id;
    pr(&mut env, APP, 3, &[&kid], PrState::Open, "started");
    let (cfg, now) = (env.cfg.clone(), env.now());
    let (report, home, today, card) = env
        .db
        .read(|r| {
            let ctx = human().resolve(r, &cfg, now, Source::Cli)?;
            let home = ops::home::home(r, &ctx)?.epics.into_iter().find(|e| e.work.id == epic).unwrap();
            let today = ops::today::today(r, &ctx)?;
            let plans = today.answers.into_iter().find(|a| a.question == ops::today::Question::Plans).unwrap().text;
            let card = loom::jira::card::cards(r, &ctx)?.into_iter().find(|c| c.work_id == epic).unwrap();
            Ok((ops::report::plan_report(r, &ctx, &epic)?, home, plans, card.block.join("\n")))
        })
        .unwrap();
    assert_eq!(report.status, "Red", "{}", report.markdown);
    let progress = report.markdown.lines().find(|l| l.starts_with("Progress:")).unwrap();
    assert!(
        progress.contains("at risk: likely ready") && progress.contains("after the deadline 2026-11-04"),
        "{progress}"
    );
    assert!(home.late && home.status == ops::epic_rows::Status::AtRisk, "{home:?}");
    assert!(today.contains("at risk: likely ready"), "{today}");
    assert!(card.contains("At risk: likely ready") && !card.contains("On track"), "{card}");
}

#[test]
fn qa_revision_ignores_a_hex_scratchpad_path() {
    let body = qa_body("3f9a2c1 (/0123456789abcdef0123456789abcdef01234567)");
    assert!(ops::evidence::verification_problems(&body).is_empty());
    assert_eq!(ops::evidence::revision_of(&body).as_deref(), Some("3f9a2c1"));
    // Markdown around the SHA still trims away; a path word is skipped whole.
    assert_eq!(ops::evidence::revision_of(&qa_body("**3f9a2c1**")).as_deref(), Some("3f9a2c1"));
    assert_eq!(ops::evidence::revision_of(&qa_body("3f9a2c1 scratch/0123456789abcdef")).as_deref(), Some("3f9a2c1"));
    // A path is dropped before `=` splits a word, so it never supplies a revision.
    assert_eq!(ops::evidence::revision_of(&qa_body("/tmp/run=3f9a2c1")), None);
    assert_eq!(ops::evidence::revision_of(&qa_body("sha=3f9a2c1 /tmp/run=0123456789ab")).as_deref(), Some("3f9a2c1"));
}
