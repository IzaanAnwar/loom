//! CER-222: the reviewer eval sets, a reported run's scores as evidence, and review quality on the progress page.

mod common;

use common::*;
use loom::domain::input::EvidenceAdd;
use loom::domain::model::*;
use loom::domain::ops::{self, mistake, reviewer};
use loom::error::ErrorCode;
use loom::store::{Store, Tx};

use serde_json::json;

const APP: &str = "acme-app";

fn pr_row(env: &mut Env, n: i64, work: &str, head: &str, title: &str) -> Pr {
    let at = env.now();
    let row = Pr {
        url: format!("https://github.com/acme/{APP}/pull/{n}"),
        repo: format!("acme/{APP}"),
        number: n,
        author_id: None,
        branch: Some(format!("{}-x{n}", work.to_lowercase())),
        base: Some("release".into()),
        work_id: Some(work.into()),
        also_work: vec![],
        title: Some(title.into()),
        state: PrState::Merged,
        review: PrReview::None,
        awaiting: PrAwaiting::None,
        review_rounds: 0,
        ci: CiState::Success,
        checks: json!([]),
        head_sha: Some(head.into()),
        merge_sha: Some(format!("{head}ff")),
        opened_at: Some(at),
        merged_at: Some(at),
        synced_at: at,
        detail: Default::default(),
    };
    env.as_(&human(), |tx: &mut dyn Tx, _| tx.upsert_pr(&row));
    row
}

fn review(env: &mut Env, work: &str, pr: &str, head: &str, ok: bool) {
    let input = EvidenceAdd {
        work_id: work.into(),
        kind: EvidenceKind::Review,
        proof_n: None,
        revision: Some(head.into()),
        reference: Some(pr.into()),
        body_md: "reviewed".into(),
        ok,
        flags: vec![],
    };
    env.as_(&human(), |tx, ctx| ops::evidence::add(tx, ctx, &input));
}

#[test]
fn eval_sets_hold_escaped_bugs_with_their_fix_and_clean_prs_after_30_days() {
    let mut env = Env::new("reviewer-sets");
    let w = env.work("Pricing");
    pr_row(&mut env, 1, &w, "1111111aaaa", "old and clean");
    pr_row(&mut env, 2, &w, "2222222aaaa", "old, caused a bug");
    pr_row(&mut env, 3, &w, "3333333aaaa", "Revert \"old and clean\"");
    env.advance(31 * 24 * 60);
    pr_row(&mut env, 4, &w, "4444444aaaa", "too recent to be clean");
    let a = mistake::Annotation {
        note: Some("wrong price on renewals".into()),
        detected_by: Some(DetectedBy::Owner),
        caused_by: Some(format!("{APP}#2")),
        fix: Some(format!("{APP}#9")),
        ..Default::default()
    };
    env.as_(&human(), |tx, ctx| mistake::add(tx, ctx, MistakeKind::CodeDefect, None, Some(APP.into()), None, &a));
    let (cfg, now) = (env.cfg.clone(), env.now());
    let sets = env.db.read(|r| reviewer::eval_sets(r, &cfg, now)).unwrap();
    assert_eq!(sets.escaped.len(), 1);
    let e = &sets.escaped[0];
    assert_eq!((e.label.as_str(), e.head.as_deref()), ("app#2", Some("2222222aaaa")));
    assert!(e.fix.contains("9"), "{}", e.fix);
    let clean: Vec<&str> = sets.clean.iter().map(|c| c.label.as_str()).collect();
    assert_eq!(clean, vec!["app#1"], "not the PR that caused a bug, not a revert, not one merged under 30 days ago");
}

#[test]
fn a_reported_run_is_review_eval_evidence_and_reads_back() {
    let mut env = Env::new("reviewer-score");
    let w = env.work("review-work 0.15");
    let s = reviewer::Score {
        reviewer: "opus · review-work 0.15".into(),
        escaped_caught: 3,
        escaped: 4,
        clean_flagged: 1,
        clean: 20,
        tokens: Some(812_000),
    };
    let e = env.as_(&human(), |tx, ctx| reviewer::record(tx, ctx, &w, &s, None));
    assert_eq!(e.kind, EvidenceKind::ReviewEval);
    let evals = env.db.read(reviewer::evals).unwrap();
    assert_eq!((evals.len(), &evals[0].score), (1, &s));
    let bad = reviewer::Score { escaped_caught: 5, ..s };
    let err = env.try_as(&human(), Source::Cli, |tx, ctx| reviewer::record(tx, ctx, &w, &bad, None)).unwrap_err();
    assert_eq!(err.code, ErrorCode::Usage);
}

#[test]
fn the_progress_page_counts_first_pass_reviews_reverts_escapes_and_owner_time() {
    let mut env = Env::new("reviewer-flow");
    let w = env.work("Pricing");
    let a = pr_row(&mut env, 1, &w, "1111111aaaa", "first pass");
    review(&mut env, &w, "app#1", "1111111aaaa", true);
    let b = pr_row(&mut env, 2, &w, "2222222aaaa", "two rounds");
    review(&mut env, &w, "app#2", "2222222aaaa", false);
    review(&mut env, &w, "app#2", "2222222aaaa", true);
    pr_row(&mut env, 3, &w, "3333333aaaa", "Revert \"two rounds\"");
    let input = loom::domain::input::DecisionAsk {
        kind: DecisionKind::Decision,
        what: "Ship it?".into(),
        ask: "Approve".into(),
        unblocks: "the release".into(),
        options: vec![],
        gate_for: None,
        work_id: Some(w.clone()),
    };
    let d = env.as_(&human(), |tx, ctx| ops::decide::ask(tx, ctx, &input));
    env.advance(120);
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &d.id, "Approve"));
    let (cfg, now) = (env.cfg.clone(), env.now());
    let p = env.db.read(|r| {
        let ctx = human().resolve(r, &cfg, now, Source::Cli)?;
        ops::progress::progress(r, &ctx, Some(1))
    });
    let rv = p.unwrap().review;
    let wk = &rv.weeks[0];
    assert_eq!((wk.reviewed, wk.first_pass, wk.unreviewed, wk.reverts), (2, 1, 1, 1), "{wk:?}");
    assert_eq!(wk.rounds_median, Some(1.5));
    assert_eq!((wk.decisions, wk.wait_median_h), (1, Some(2.0)));
    assert_eq!((rv.owner[0].id.as_str(), rv.owner[0].decisions, rv.owner[0].wait_h), (w.as_str(), 1, 2.0));
    let _ = (a, b);
}
