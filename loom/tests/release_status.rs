//! `release status`: per service, the tag in prod and what merged into each branch since.

use loom::clock::Ts;
use loom::config::Config;
/// Every value set, for a made-up company (the built-in defaults are neutral).
const TEST_CONFIG: &str = include_str!("../fixtures/test-loom.toml");

use loom::domain::model::{CiState, Pr, PrAwaiting, PrReview, PrState, Release};
use loom::gh::release::status;
use loom::store::{Db, Store};

fn ts(s: &str) -> Ts {
    s.parse().unwrap()
}

fn pr(repo: &str, number: i64, base: Option<&str>, state: PrState, merged_at: Option<&str>) -> Pr {
    Pr {
        also_work: vec![],
        url: format!("https://github.com/acme/{repo}/pull/{number}"),
        repo: format!("acme/{repo}"),
        number,
        author_id: Some("owner".into()),
        branch: Some(format!("cer-{number}-x")),
        base: base.map(str::to_string),
        work_id: None,
        title: Some(format!("PR {number}")),
        state,
        review: PrReview::Approved,
        awaiting: PrAwaiting::None,
        review_rounds: 1,
        ci: CiState::Success,
        checks: serde_json::json!([]),
        head_sha: None,
        merge_sha: None,
        opened_at: Some(ts("2026-11-01T09:00:00Z")),
        merged_at: merged_at.map(ts),
        synced_at: ts("2026-11-03T12:00:00Z"),
        detail: Default::default(),
    }
}

fn temp_db(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("loom-release-status-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("loom.db")
}

#[test]
fn each_service_lists_what_merged_into_each_branch_since_its_prod_release() {
    let mut cfg = Config::parse(TEST_CONFIG, "test").unwrap();
    let path = temp_db("status");
    cfg.gh.clones = Some(path.with_file_name("clones").to_string_lossy().into_owned());
    let mut db = Db::open(&path).unwrap();
    db.write(|tx| {
        let release = |id: &str, tag: &str, at: &str| Release {
            id: id.into(),
            tags: [("app".to_string(), tag.to_string())].into(),
            recorded_at: ts(at),
            verified_at: None,
            work_ids: vec![],
            merged_into: None,
            rollback: Default::default(),
        };
        tx.insert_release(&release("REL-1", "rel-v0.3.15", "2026-10-29T12:00:00Z"), 1)?;
        tx.insert_release(&release("REL-2", "rel-v0.3.16", "2026-11-02T12:00:00Z"), 2)?;
        tx.insert_release(&release("REL-3", "rel-v0.3.9", "2026-11-03T12:00:00Z"), 3)?;
        let app = "acme-app";
        tx.upsert_pr(&pr(app, 600, Some("release"), PrState::Merged, Some("2026-11-01T10:00:00Z")))?;
        tx.upsert_pr(&pr(app, 640, Some("release"), PrState::Merged, Some("2026-11-03T09:00:00Z")))?;
        tx.upsert_pr(&pr(app, 641, Some("release"), PrState::Merged, Some("2026-11-03T10:00:00Z")))?;
        tx.upsert_pr(&pr(app, 650, Some("patch-release"), PrState::Merged, Some("2026-11-03T11:00:00Z")))?;
        tx.upsert_pr(&pr(app, 660, Some("release"), PrState::Open, None))?;
        tx.upsert_pr(&pr(app, 670, None, PrState::Merged, Some("2026-11-03T11:30:00Z")))?;
        tx.upsert_pr(&pr("acme-cert-manager", 90, Some("release"), PrState::Merged, Some("2026-11-03T08:00:00Z")))
    })
    .unwrap();

    let rows = db.read(|r| status(r, &cfg.gh)).unwrap();
    let app = rows.iter().find(|s| s.key == "app").unwrap();
    assert_eq!((app.tag.as_deref(), app.before.as_deref()), (Some("rel-v0.3.16"), Some("rel-v0.3.15")));
    let nums = |base: &str| -> Vec<i64> { app.merged_since[base].iter().map(|p| p.number).collect() };
    assert_eq!(nums("release"), [641, 640], "newest first; #600 shipped in REL-2, #660 is open");
    assert_eq!(nums("patch-release"), [650]);
    assert_eq!(nums("unknown"), [670]);

    let cm = rows.iter().find(|s| s.key == "cm").unwrap();
    assert_eq!(cm.tag, None);
    assert_eq!(cm.merged_since["release"].len(), 1, "never released: everything merged counts");
    assert!(rows.windows(2).all(|w| w[0].key < w[1].key));
}

fn pr_in(full: &str, number: i64, title: &str, merged_at: &str) -> Pr {
    let mut p = pr("x", number, Some("main"), PrState::Merged, Some(merged_at));
    p.repo = full.to_string();
    p.url = format!("https://github.com/{full}/pull/{number}");
    p.title = Some(title.to_string());
    p
}

/// CER-784: the merged-PR filter matches the full slug, so a same-named repo of another owner never counts.
#[test]
fn status_counts_only_the_configured_owners_prs() {
    let mut cfg = Config::parse(TEST_CONFIG, "test").unwrap();
    cfg.gh.repos.insert("desktop".into(), "otherowner/loom".into());
    let path = temp_db("second-owner");
    let mut db = Db::open(&path).unwrap();
    db.write(|tx| {
        tx.upsert_pr(&pr_in("otherowner/loom", 1, "Ours", "2026-11-03T09:00:00Z"))?;
        tx.upsert_pr(&pr_in("OtherOwner/loom", 2, "Ours, other case", "2026-11-03T09:30:00Z"))?;
        tx.upsert_pr(&pr_in("stranger/loom", 3, "A stranger's loom", "2026-11-03T10:00:00Z"))
    })
    .unwrap();
    let rows = db.read(|r| status(r, &cfg.gh)).unwrap();
    let desktop = rows.iter().find(|s| s.key == "desktop").unwrap();
    let mut nums: Vec<i64> = desktop.merged_since["main"].iter().map(|p| p.number).collect();
    nums.sort();
    assert_eq!(nums, [1, 2]);
}

/// CER-784: a revert counts against a release of `desktop` only in the configured owner's repo.
#[test]
fn a_revert_counts_only_in_the_configured_owners_repo() {
    let mut cfg = Config::parse(TEST_CONFIG, "test").unwrap();
    cfg.gh.repos.insert("desktop".into(), "otherowner/loom".into());
    let release = |n: u32| Release {
        id: format!("REL-{n}"),
        tags: [("desktop".to_string(), format!("v{n}"))].into(),
        recorded_at: ts(&format!("2026-11-0{n}T12:00:00Z")),
        verified_at: None,
        work_ids: vec![],
        merged_into: None,
        rollback: Default::default(),
    };
    let data = loom::kpi::Dataset {
        releases: (1..=5).map(release).collect(),
        prs: vec![
            pr_in("otherowner/loom", 10, "Revert \"CER-1: a change\"", "2026-11-01T15:00:00Z"),
            pr_in("stranger/loom", 11, "Revert \"CER-2: a change\"", "2026-11-03T15:00:00Z"),
        ],
        ..Default::default()
    };
    let now = ts("2026-11-06T12:00:00Z");
    let r = loom::kpi::compute(&data, &cfg, now, "30d", std::time::Duration::from_secs(30 * 86_400), None);
    let k = r.kpis.iter().find(|k| k.id == "change_failure_rate").unwrap();
    assert_eq!(k.total.value, Some(0.2), "REL-1 was reverted; the stranger's revert after REL-3 is not ours");
}
