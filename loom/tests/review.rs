//! CER-233: the review profile per repo from its layers, the risk tier from a PR's files, and the brief cut to them.

mod common;

use common::*;
use loom::domain::model::*;
use loom::domain::ops::review::{self, Layer, Tier};
use loom::error::ErrorCode;
use loom::store::Store;
use serde_json::json;

const CM: &str = "acme-cert-manager";

fn pr(env: &mut Env, repo: &str, n: i64, files: &[&str], changed: Option<u32>) -> Pr {
    let row = Pr {
        url: format!("https://github.com/acme/{repo}/pull/{n}"),
        repo: format!("acme/{repo}"),
        number: n,
        author_id: None,
        branch: Some("cer-1-x".into()),
        base: Some("release".into()),
        work_id: None,
        also_work: vec![],
        title: Some("x".into()),
        state: PrState::Open,
        review: PrReview::None,
        awaiting: PrAwaiting::None,
        review_rounds: 0,
        ci: CiState::Success,
        checks: json!([]),
        head_sha: Some("abcdef1234567890".into()),
        merge_sha: None,
        opened_at: None,
        merged_at: None,
        synced_at: env.now(),
        detail: PrDetail {
            files: files.iter().map(|f| f.to_string()).collect(),
            changed_files: changed.or(Some(files.len() as u32)),
            ..Default::default()
        },
    };
    let gh = loom::cli::app::Caller { actor_id: Some("service:gh".into()), ..Default::default() };
    env.as_(&gh, |tx, _| tx.upsert_pr(&row));
    row
}

fn clone(env: &Env, repo: &str, files: &[(&str, &str)]) {
    let dir = env.dir.join("clones").join(repo);
    for (path, text) in files {
        let p = dir.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
}

#[test]
fn the_tier_comes_from_the_files() {
    let env = Env::new("review-tier");
    let t = |files: &[&str]| {
        let files: Vec<String> = files.iter().map(|f| f.to_string()).collect();
        review::tier(&env.cfg, &files, Some(files.len() as u32))
    };
    assert_eq!(t(&["README.md", "docs/a.md"]).tier, Tier::Low);
    assert_eq!(t(&["README.md", "src/App.svelte"]).tier, Tier::Medium, "UI state logic");
    assert_eq!(t(&["src/routes/pricing/terms.md"]).tier, Tier::Medium, "copy that states a price");
    let high = t(&["README.md", "src/main/resources/db/migration/V9__x.sql"]);
    assert_eq!(high.tier, Tier::High);
    assert_eq!(high.why, vec!["high: src/main/resources/db/migration/V9__x.sql (schema domain)"]);
    assert_eq!(t(&[".github/workflows/ci.yml"]).tier, Tier::High, "CI");
    let files = vec!["README.md".to_string()];
    assert_eq!(review::tier(&env.cfg, &files, Some(140)).tier, Tier::High, "files cut short");
    assert_eq!(review::tier(&env.cfg, &[], None).tier, Tier::High, "files unknown");
}

#[test]
fn a_brief_keeps_only_what_applies_and_names_each_source() {
    let mut env = Env::new("review-brief");
    clone(
        &env,
        CM,
        &[
            (
                "REVIEW.md",
                "# Guide\n\n## What failure looks like here\n- A quote that differs from the charge.\n\n\
                 ## Always full review\n- `db/migration/**`\n- `service/payment/**`\n",
            ),
            ("AGENTS.md", "# Rules\n## Build\nmvn\n## Migrations\nNumbers under `db/migration/` are unique.\n"),
            (".claude/skills/money/SKILL.md", "x"),
        ],
    );
    pr(&mut env, CM, 7, &["src/main/resources/db/migration/V9__x.sql"], None);
    let b = env.db.read(|r| review::brief(r, &env.cfg, "cm#7")).unwrap();
    assert_eq!(b.tier.tier, Tier::High);
    let text = review::brief_text(&b);
    assert!(text.contains("- `db/migration/**`"), "{text}");
    assert!(!text.contains("service/payment"), "a path line for files the PR doesn't change: {text}");
    assert!(text.contains("- A quote that differs from the charge."), "{text}");
    assert!(text.contains("high: the full loop"), "{text}");
    assert!(!text.contains("medium: one review round"), "{text}");
    assert!(text.contains("## Always full review (REVIEW.md)"), "{text}");
    assert!(text.contains("`AGENTS.md` § Migrations (lines 4-5) names `db/migration/`."), "{text}");
    assert!(text.contains("Project skills in `.claude/skills`: money."), "{text}");
    assert!(b.lines < b.profile_lines);

    let low = pr(&mut env, CM, 8, &["README.md"], None);
    let b = env.db.read(|r| review::brief(r, &env.cfg, &low.url)).unwrap();
    assert_eq!(b.tier.tier, Tier::Low);
    assert!(review::brief_text(&b).contains("low: no AI review rounds"));
    assert!(!review::brief_text(&b).contains("db/migration/**"));

    let err = env.db.read(|r| review::brief(r, &env.cfg, "cm#99")).unwrap_err();
    assert_eq!(err.code, ErrorCode::NotFound);
    assert!(err.message.contains("loom sync gh --pr"), "{}", err.message);
}

#[test]
fn the_board_layer_is_the_owners_versioned_and_only_without_review_md() {
    let mut env = Env::new("review-board");
    clone(&env, CM, &[("REVIEW.md", "## X\n- y\n")]);
    let agent = agent("s-1", "a-1");
    let err = env.try_as(&agent, Source::Cli, |tx, ctx| review::set(tx, ctx, "app", "## M\n- m\n", None)).unwrap_err();
    assert_eq!(err.code, ErrorCode::Refused, "agents don't edit the owner's profile");

    let e = env.as_(&human(), |tx, ctx| review::set(tx, ctx, "app", "## Money\n- A wrong price.\n", Some("first")));
    assert_eq!((e.version, e.by.as_str(), e.why.as_deref()), (1, "owner", Some("first")));
    env.advance(1);
    let e = env.as_(&human(), |tx, ctx| review::set(tx, ctx, "acme-app", "## Money\n- A wrong charge.\n", None));
    assert_eq!(e.version, 2);
    let same = env.as_(&human(), |tx, ctx| review::set(tx, ctx, "app", "## Money\n- A wrong charge.\n", None));
    assert_eq!(same.version, 2, "an unchanged body is no new version");

    let edits = env.db.read(review::all_edits).unwrap();
    let all = review::profiles(&env.cfg, edits);
    let app = all.iter().find(|p| p.repo == "app").unwrap();
    assert_eq!(app.layer, Some(Layer::Board));
    assert!(app.no_clone && app.editable);
    let board = app.sections.iter().find(|s| s.layer == Layer::Board).unwrap();
    assert_eq!((board.heading.as_str(), board.source.as_str()), ("Money", "board v2 by owner"));
    assert_eq!(app.edits.len(), 2);
    let cm = all.iter().find(|p| p.repo == "cm").unwrap();
    assert_eq!(cm.layer, Some(Layer::Repo));
    assert!(!cm.editable);

    let err = env.try_as(&human(), Source::Cli, |tx, ctx| review::set(tx, ctx, "cm", "## M\n- m\n", None)).unwrap_err();
    assert_eq!(err.code, ErrorCode::Refused);
    assert!(err.message.contains("REVIEW.md"), "{}", err.message);
    let err = env.try_as(&human(), Source::Cli, |tx, ctx| review::set(tx, ctx, "nope", "x", None)).unwrap_err();
    assert_eq!(err.code, ErrorCode::Usage);
}
