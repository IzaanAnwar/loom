//! CER-587: a tag line claims only the items whose paths it deploys, and an item a release claimed but does not carry
//! can be taken off it.

mod common;

use common::*;
use loom::clock::Ts;
use loom::domain::model::*;
use loom::gh::release::{self, Range, Shipped};

fn pr(work: &str, n: i64, sha: &str, files: &[&str], at: Ts) -> Pr {
    let mut detail: loom::domain::model::PrDetail = Default::default();
    detail.files = files.iter().map(|f| f.to_string()).collect();
    detail.changed_files = Some(files.len() as u32);
    Pr {
        also_work: vec![],
        url: format!("https://github.com/acme/acme-infra/pull/{n}"),
        repo: "acme/acme-infra".into(),
        number: n,
        author_id: Some("owner".into()),
        branch: Some(format!("{}-x", work.to_lowercase())),
        base: Some("main".into()),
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
        detail,
    }
}

#[test]
fn an_observability_tag_line_does_not_claim_an_infra_item_and_unlink_takes_one_off() {
    let mut env = Env::new("releases-lines");
    env.cfg.gh.repos.insert("infra".into(), "acme-infra".into());
    env.cfg.deploy.tag_paths.insert("infra:obs.*".into(), vec!["observability/**".into()]);
    let dashboards = env.work("Renewal dashboards");
    let front_door = env.work("Front door rules");
    let now = env.now();
    env.as_(&human(), |tx, _| {
        tx.upsert_pr(&pr(&dashboards, 1, "aaaa1111", &["observability/grafana/renewals.json"], now))?;
        tx.upsert_pr(&pr(&front_door, 2, "bbbb2222", &["frontdoor/rules.tf"], now))
    });
    let shipped = Shipped {
        key: "infra".into(),
        repo: "acme-infra".into(),
        tag: "obs.v0.9.68".into(),
        prev: "obs.v0.9.67".into(),
        commits: 2,
        prs: vec![1, 2],
        work_ids: vec![],
    };
    let rec = env.as_(&human(), |tx, ctx| {
        release::record(tx, ctx, vec![shipped], &[Range { commits: 2, prs: vec![1, 2], ..Default::default() }])
    });
    assert_eq!(rec.release.work_ids, vec![dashboards.clone()], "the obs line deploys observability/** only");

    // Without a line for its tag, the range's PRs are claimed as before; a wrong claim is taken off with a reason.
    let shipped = Shipped {
        key: "infra".into(),
        repo: "acme-infra".into(),
        tag: "edge.v0.8.50".into(),
        prev: "edge.v0.8.49".into(),
        commits: 2,
        prs: vec![1, 2],
        work_ids: vec![],
    };
    let rec = env.as_(&human(), |tx, ctx| {
        release::record(tx, ctx, vec![shipped.clone()], &[Range { commits: 2, prs: vec![1, 2], ..Default::default() }])
    });
    assert!(rec.release.work_ids.contains(&front_door));
    assert_eq!(env.state(&front_door).released_in.as_deref(), Some(rec.release.id.as_str()));
    assert_eq!(env.state(&front_door).stage, Stage::InProd, "the release put it in prod");
    let rid = rec.release.id.clone();
    let fd = front_door.clone();
    let err = env.try_as(&human(), Source::Cli, |tx, ctx| release::unlink(tx, ctx, &rid, &fd, " ")).unwrap_err();
    assert_eq!(err.exit, 2, "a reason is required");
    let rel =
        env.as_(&human(), |tx, ctx| release::unlink(tx, ctx, &rid, &fd, "this tag line deploys no Front Door rules"));
    assert!(!rel.work_ids.contains(&front_door));
    let w = env.state(&front_door);
    assert_eq!(w.released_in, None, "the item is off the release");
    assert_ne!(w.stage, Stage::InProd, "and its stage is derived without it: {:?}", w.stage);
    env.as_(&human(), |tx, ctx| release::verify(tx, ctx, &rid, "Prod checks passed"));
    assert_eq!(env.state(&fd).released_in, None);
    let stored = env.db_read(|r| r.release(&rid)).unwrap();
    assert!(!stored.work_ids.contains(&fd), "the unlink is stored, not only returned: {stored:?}");
    let rerecorded = env.as_(&human(), |tx, ctx| {
        release::record(tx, ctx, vec![shipped], &[Range { commits: 2, prs: vec![1, 2], ..Default::default() }])
    });
    assert!(!rerecorded.release.work_ids.contains(&fd));
}

/// Review PR #106 r1 A-S5: the tag line's paths decide every source of shipped ids: a PR it does not deploy can't
/// come back through its merge subject's branch or a "fixes" line in the range.
#[test]
fn r1_a_s5_an_excluded_pr_does_not_return_through_its_branch_or_commit_text() {
    let mut env = Env::new("releases-lines-branch");
    env.cfg.gh.repos.insert("infra".into(), "acme-infra".into());
    env.cfg.deploy.tag_paths.insert("infra:obs.*".into(), vec!["observability/**".into()]);
    let dashboards = env.work("Renewal dashboards");
    let front_door = env.work("Front door rules");
    let other = env.work("Edge cache");
    let now = env.now();
    env.as_(&human(), |tx, _| {
        tx.upsert_pr(&pr(&dashboards, 1, "aaaa1111", &["observability/grafana/renewals.json"], now))?;
        tx.upsert_pr(&pr(&front_door, 2, "bbbb2222", &["frontdoor/rules.tf"], now))
    });
    let log = format!(
        "aaaa1111\x1fMerge pull request #1 from acme/{}-x\x1f\x1ebbbb2222\x1fMerge pull request #2 from acme/{}-x\x1f\
         \x1ecccc3333\x1fTune edge cache\x1fFixes {}\x1e",
        dashboards.to_lowercase(),
        front_door.to_lowercase(),
        other
    );
    let range = release::parse_log(&log);
    assert!(range.branches.iter().any(|b| b.starts_with(&front_door.to_lowercase())), "{range:?}");
    let shipped = Shipped {
        key: "infra".into(),
        repo: "acme-infra".into(),
        tag: "obs.v0.9.70".into(),
        prev: "obs.v0.9.69".into(),
        commits: 3,
        prs: vec![1, 2],
        work_ids: vec![],
    };
    let rec = env.as_(&human(), |tx, ctx| release::record(tx, ctx, vec![shipped], &[range.clone()]));
    assert_eq!(rec.release.work_ids, vec![dashboards.clone()], "only what the obs line deploys");
}

#[test]
fn a_foreign_prs_copied_work_id_does_not_attach_its_release_to_local_work() {
    let mut env = Env::new("releases-foreign-id");
    let id = env.work("Local DNS work");
    let mut foreign = pr(&id, 1, "aaaa1111", &["src/mail.rs"], env.now());
    foreign.work_id = None;
    foreign.detail.named = vec![id.clone()];
    env.as_(&human(), |tx, _| tx.upsert_pr(&foreign));
    let range = Range {
        branches: vec![format!("{}-foreign-mail-work", id.to_lowercase())],
        text: format!("Work: {id}"),
        ..Default::default()
    };
    let shipped = env.db_read(|r| release::shipped_work(r, "CER", &[foreign.url.clone()], &range));
    assert!(shipped.is_empty());
}

/// Folding a duplicate release into the one holding its tags never brings back an item unlinked
/// from the survivor: neither onto its work list nor as the item's release.
#[test]
fn merging_a_duplicate_keeps_the_survivors_unlink() {
    let mut env = Env::new("releases-merge-unlink");
    let carried = env.work("Carried");
    let wrong = env.work("Claimed wrongly");
    let both = vec![carried.clone(), wrong.clone()];
    for num in [1, 2] {
        let id = format!("REL-{num}");
        let rel = Release {
            id: id.clone(),
            tags: [("app".to_string(), "rel-v0.3.9".to_string())].into(),
            recorded_at: env.now(),
            verified_at: None,
            work_ids: both.clone(),
            merged_into: None,
            rollback: Default::default(),
        };
        env.as_(&human(), |tx, ctx| {
            tx.insert_release(&rel, num)?;
            let ev = ctx.event(loom::domain::event::ty::RELEASE_RECORDED).subject(id.as_str());
            loom::domain::ops::emit(tx, ctx, ev.data(serde_json::json!({"tags": rel.tags, "work_ids": both})))
        });
    }
    assert_eq!(env.state(&wrong).released_in.as_deref(), Some("REL-2"), "recorded last into the duplicate");
    env.as_(&human(), |tx, ctx| release::unlink(tx, ctx, "REL-1", &wrong, "this tag does not carry it"));

    let keep = env.as_(&human(), |tx, ctx| release::merge(tx, ctx, "REL-2", "REL-1"));
    assert_eq!(keep.work_ids, vec![carried.clone()], "the unlink holds on the survivor");
    let stored = env.db_read(|r| r.release("REL-1")).unwrap();
    assert_eq!(stored.work_ids, vec![carried.clone()]);
    assert_ne!(env.state(&wrong).released_in.as_deref(), Some("REL-1"), "the merge does not move it there");
    assert_eq!(env.state(&carried).released_in.as_deref(), Some("REL-1"));
}

/// CER-790: each unlink sticks: a second one reports only what the release still claims, the stored release and its
/// listing agree, and unlinking the first item again is refused as nothing to unlink.
#[test]
fn unlinks_one_after_another_each_stay_off_the_release() {
    let mut env = Env::new("releases-unlink-twice");
    env.cfg.gh.repos.insert("infra".into(), "acme-infra".into());
    let registry = env.work("Delete the unused registry");
    let first = env.work("Unrelated dashboards");
    let second = env.work("Unrelated rules");
    let now = env.now();
    env.as_(&human(), |tx, _| {
        tx.upsert_pr(&pr(&registry, 1, "aaaa1111", &["ent-prod/registry.tf"], now))?;
        tx.upsert_pr(&pr(&first, 2, "bbbb2222", &["observability/x.json"], now))?;
        tx.upsert_pr(&pr(&second, 3, "cccc3333", &["frontdoor/rules.tf"], now))
    });
    let shipped = Shipped {
        key: "infra".into(),
        repo: "acme-infra".into(),
        tag: "ent.v0.2.18".into(),
        prev: "ent.v0.2.17".into(),
        commits: 3,
        prs: vec![1, 2, 3],
        work_ids: vec![],
    };
    let rec = env.as_(&human(), |tx, ctx| {
        release::record(tx, ctx, vec![shipped], &[Range { commits: 3, prs: vec![1, 2, 3], ..Default::default() }])
    });
    let rid = rec.release.id.clone();
    assert_eq!(rec.release.work_ids.len(), 3);
    let (r, f, s) = (rid.clone(), first.clone(), second.clone());
    env.as_(&human(), |tx, ctx| release::unlink(tx, ctx, &r, &f, "it ships nothing here"));
    let after = env.as_(&human(), |tx, ctx| release::unlink(tx, ctx, &r, &s, "it ships nothing here"));
    assert_eq!(after.work_ids, vec![registry.clone()], "the second unlink sees the first one");
    let stored = env.db_read(|rd| rd.release(&rid)).unwrap();
    assert_eq!(stored.work_ids, vec![registry.clone()]);
    let listed = env.db_read(|rd| rd.releases()).into_iter().find(|x| x.id == rid).unwrap();
    assert_eq!(listed.work_ids, vec![registry.clone()]);
    let again = env.try_as(&human(), Source::Cli, |tx, ctx| release::unlink(tx, ctx, &r, &f, "again")).unwrap_err();
    assert_eq!(again.exit, 3, "{}", again.message);
    // `work show --full` agrees with the stage: an unlinked release is not the item's.
    for (id, listed) in [(&first, false), (&registry, true)] {
        let facts = env.try_as(&human(), Source::Cli, |tx, ctx| loom::domain::ops::item_facts::for_work(&*tx, ctx, id)).unwrap();
        assert_eq!(facts.releases.iter().any(|x| x.id == rid), listed, "{id}");
        assert_eq!(env.state(id).released_in.as_deref() == Some(rid.as_str()), listed, "{id}");
    }
}

/// CER-784: a `[gh.repos]` key renamed in the config carries its releases and their rollback steps.
#[test]
fn a_renamed_key_carries_its_releases() {
    let mut env = Env::new("releases-rename");
    let now = env.now();
    let release = |id: &str, key: &str, tag: &str| Release {
        id: id.into(),
        tags: [(key.to_string(), tag.to_string())].into(),
        recorded_at: now,
        verified_at: None,
        work_ids: vec![],
        merged_into: None,
        rollback: [(key.to_string(), Rollback { prev: "v0".into(), steps: vec!["roll back".into()] })].into(),
    };
    env.as_(&human(), |tx, _| {
        tx.insert_release(&release("REL-1", "app", "v1"), 1)?;
        tx.insert_release(&release("REL-2", "app", "v2"), 2)?;
        tx.insert_release(&release("REL-3", "web", "w1"), 3)
    });
    let moved = env.as_(&human(), |tx, ctx| release::rename_key(tx, ctx, "app", "frontend"));
    assert_eq!(moved, ["REL-1", "REL-2"]);
    let rels = env.db_read(|r| r.releases());
    assert_eq!(rels[0].tags.get("frontend").map(String::as_str), Some("v1"));
    assert!(!rels[1].tags.contains_key("app") && rels[1].rollback.contains_key("frontend"));
    assert_eq!(rels[2].tags.get("web").map(String::as_str), Some("w1"), "other keys stay");
    let again = env.as_(&human(), |tx, ctx| release::rename_key(tx, ctx, "app", "frontend"));
    assert!(again.is_empty(), "nothing left under the old key");
}

/// CER-784: key renames run one at a time, and a rename after one that stopped puts that exact
/// move back first: `app` → `frontend` stopped after moving the releases, so `app` → `web` finds them under `app`.
#[test]
fn a_rename_after_a_stopped_one_puts_that_move_back_first() {
    let mut env = Env::new("releases-rename-serial");
    let key = env.cfg.gh.repos.keys().next().unwrap().clone();
    let now = env.now();
    let release = Release {
        id: "REL-1".into(),
        tags: [(key.clone(), "v1".to_string())].into(),
        recorded_at: now,
        verified_at: None,
        work_ids: vec![],
        merged_into: None,
        rollback: Default::default(),
    };
    env.as_(&human(), |tx, _| tx.insert_release(&release, 1));
    env.as_(&human(), |tx, ctx| release::begin_renames(tx, ctx, &[(key.clone(), "frontend".into())]));
    let refused = env.try_as(&human(), Source::Cli, |tx, ctx| release::begin_renames(tx, ctx, &[(key.clone(), "web".into())]));
    assert!(refused.is_err(), "one rename at a time");
    env.advance(2);
    let moved = env.as_(&human(), |tx, ctx| release::begin_renames(tx, ctx, &[(key.clone(), "web".into())]));
    assert_eq!(moved, ["REL-1"]);
    let rels = env.db_read(|r| r.releases());
    assert_eq!(rels[0].tags.get("web").map(String::as_str), Some("v1"));
    assert!(!rels[0].tags.contains_key("frontend"), "{:?}", rels[0].tags);
}

/// CER-784: a rename that moved the releases but never wrote the config is put back on load: a release
/// key the config doesn't name goes back to the key it was renamed from; a fresh mark (a write in progress) waits.
#[test]
fn a_rename_that_stopped_before_the_config_is_put_back() {
    let mut env = Env::new("releases-rename-stopped");
    let key = env.cfg.gh.repos.keys().next().unwrap().clone();
    let now = env.now();
    let release = Release {
        id: "REL-1".into(),
        tags: [(key.clone(), "v1".to_string())].into(),
        recorded_at: now,
        verified_at: None,
        work_ids: vec![],
        merged_into: None,
        rollback: Default::default(),
    };
    env.as_(&human(), |tx, ctx| {
        tx.insert_release(&release, 1)?;
        tx.set_meta(release::KEYS_MOVING, &ctx.now.to_string())?;
        release::rename_key(tx, ctx, &key, "renamed-key")
    });
    assert!(env.as_(&human(), |tx, ctx| release::reconcile_keys(tx, ctx)).is_empty(), "a write may still be going");
    env.advance(5);
    assert_eq!(env.as_(&human(), |tx, ctx| release::reconcile_keys(tx, ctx)), ["REL-1"]);
    let rels = env.db_read(|r| r.releases());
    assert_eq!(rels[0].tags.get(&key).map(String::as_str), Some("v1"));
    assert!(env.db_read(|r| r.meta(release::KEYS_MOVING)).is_none());
}

/// Two keys of one repo renamed into one key, stopped before the config was written: each release goes back to the
/// key it left, not every release to the first key.
#[test]
fn two_keys_renamed_into_one_each_get_their_releases_back() {
    let mut env = Env::new("releases-rename-two");
    let repo = env.cfg.gh.repos.values().next().unwrap().clone();
    env.cfg.gh.repos = [("alpha".to_string(), repo.clone()), ("beta".to_string(), repo)].into();
    let now = env.now();
    let release = |id: &str, key: &str| Release {
        id: id.into(),
        tags: [(key.to_string(), format!("{key}-v1"))].into(),
        recorded_at: now,
        verified_at: None,
        work_ids: vec![],
        merged_into: None,
        rollback: Default::default(),
    };
    env.as_(&human(), |tx, _| {
        tx.insert_release(&release("REL-1", "alpha"), 1)?;
        tx.insert_release(&release("REL-2", "beta"), 2)
    });
    let renames = [("alpha".to_string(), "gamma".to_string()), ("beta".to_string(), "gamma".to_string())];
    let moved = env.as_(&human(), |tx, ctx| release::begin_renames(tx, ctx, &renames));
    assert_eq!(moved, ["REL-1", "REL-2"]);
    env.advance(5);
    let back = env.as_(&human(), |tx, ctx| release::reconcile_keys(tx, ctx));
    assert_eq!(back.len(), 2, "{back:?}");
    let rels = env.db_read(|r| r.releases());
    assert_eq!(rels[0].tags.get("alpha").map(String::as_str), Some("alpha-v1"), "{:?}", rels[0].tags);
    assert_eq!(rels[1].tags.get("beta").map(String::as_str), Some("beta-v1"), "{:?}", rels[1].tags);
    assert!(env.db_read(|r| r.meta(release::KEYS_MOVING)).is_none());
}
