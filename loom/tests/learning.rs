//! CER-201: outcomes from facts, classes and their rules (repeat, leak, exact joins), the guard counter, review
//! findings that block only with a repro, the review metrics, flakes, and the lessons a brief shows.

mod common;

use common::*;
use loom::domain::input::EvidenceAdd;
use loom::domain::model::*;
use loom::domain::ops::{self, Ctx, finding, flake, learning, mistake};
use loom::error::{ErrorCode, Result};
use loom::store::{Store, Tx};
use serde_json::json;

const APP: &str = "acme-app";

fn note(text: &str) -> mistake::Annotation {
    mistake::Annotation { note: Some(text.into()), detected_by: Some(DetectedBy::Owner), ..Default::default() }
}

fn add(env: &mut Env, kind: MistakeKind, a: mistake::Annotation) -> Result<mistake::Recorded> {
    env.try_as(&human(), Source::Cli, |tx, ctx| mistake::add(tx, ctx, kind, None, Some(APP.into()), None, &a))
}

fn guard_hit(tx: &mut dyn Tx, ctx: &Ctx, error: &str, n: usize) -> Result<Mistake> {
    let mut m = mistake::draft(MistakeKind::ToolError, Provenance::Observed, ctx.now);
    m.signal = Some("loom_guard".into());
    m.detected_by = Some(DetectedBy::Hook);
    m.repo = Some("acme-engineering".into());
    m.error_text = Some(error.into());
    Ok(mistake::record(tx, ctx, m, Some(&format!("tool:{n}")))?.unwrap())
}

#[test]
fn outcomes_come_from_the_facts() {
    let base = mistake::draft(MistakeKind::Other, Provenance::Human, T0.parse().unwrap());
    let with = |signal: Option<&str>, by: Option<DetectedBy>| Mistake {
        signal: signal.map(str::to_string),
        detected_by: by,
        provenance: if signal.is_some() { Provenance::Observed } else { Provenance::Human },
        ..base.clone()
    };
    let none = OutcomeFacts::default();
    let merged = OutcomeFacts { merged_before: true, ..none.clone() };
    let ran = OutcomeFacts { ran_after_merge: true, ..none.clone() };
    for s in GUARD_SIGNALS {
        assert_eq!(Outcome::derive(&with(Some(s), Some(DetectedBy::Hook)), &none), Outcome::Prevented, "{s}");
    }
    assert_eq!(
        Outcome::derive(&with(Some("repeated_failure"), Some(DetectedBy::Hook)), &none),
        Outcome::CaughtBeforeMerge
    );
    assert_eq!(Outcome::derive(&with(None, Some(DetectedBy::Owner)), &none), Outcome::Escaped);
    assert_eq!(Outcome::derive(&with(None, Some(DetectedBy::Reviewer)), &none), Outcome::CaughtBeforeMerge);
    assert_eq!(Outcome::derive(&with(None, Some(DetectedBy::Reviewer)), &merged), Outcome::Escaped);
    assert_eq!(Outcome::derive(&with(None, Some(DetectedBy::Ci)), &none), Outcome::CaughtBeforeMerge, "CI on the PR");
    assert_eq!(Outcome::derive(&with(None, Some(DetectedBy::Ci)), &ran), Outcome::Escaped, "CI on release or a tag");
    assert_eq!(Outcome::derive(&with(None, Some(DetectedBy::Agent)), &ran), Outcome::CaughtBeforeMerge);
}

#[test]
fn a_second_weakly_enforced_mistake_opens_one_item_per_class() {
    let mut env = Env::new("learn-repeat");
    let first = add(
        &mut env,
        MistakeKind::CodeDefect,
        mistake::Annotation {
            class: mistake::ClassChoice {
                new_class: Some("a missing import in the app build".into()),
                ..Default::default()
            },
            ..note("tag 0.3.31 failed on a missing React import")
        },
    )
    .unwrap();
    let joined = first.joined.clone().unwrap();
    assert!(joined.opened.is_none() && !joined.leak, "one mistake is no repeat");
    let class = joined.class_id;
    let pick = || mistake::ClassChoice { class: Some(class.clone()), ..Default::default() };
    let second =
        add(&mut env, MistakeKind::CodeDefect, mistake::Annotation { class: pick(), ..note("again") }).unwrap();
    let opened = second.joined.unwrap().opened.expect("the 2nd unenforced mistake opens an item");
    let item = env.state(&opened);
    assert_eq!(item.title, "Make a missing import in the app build in acme-app impossible");
    assert_eq!(item.repo.as_deref(), Some(APP));
    assert!(item.body_md.contains(&first.mistake.id) && item.body_md.contains(&second.mistake.id), "evidence linked");
    let third = add(&mut env, MistakeKind::CodeDefect, mistake::Annotation { class: pick(), ..note("3rd") }).unwrap();
    assert_eq!(third.joined.unwrap().opened, None, "once per class");
    let c = env.db.read(|r| r.mistake_class(&class)).unwrap().unwrap();
    assert_eq!(c.work_id.as_deref(), Some(opened.as_str()));
}

#[test]
fn a_class_enforced_by_a_test_opens_no_item_and_one_that_leaks_needs_a_stronger_check() {
    let mut env = Env::new("learn-leak");
    let first = add(
        &mut env,
        MistakeKind::CodeDefect,
        mistake::Annotation {
            class: mistake::ClassChoice { new_class: Some("migration number reused".into()), ..Default::default() },
            ..note("two PRs took 00179")
        },
    )
    .unwrap();
    let class = first.joined.unwrap().class_id;
    let enforce = |level, r: &str| mistake::Enforcement {
        level: Some(level),
        reference: Some(r.into()),
        proven_by: None,
        ..Default::default()
    };
    let e = enforce(EnforceLevel::Test, "loom/src/domain/ops/reserve.rs");
    let c = env.as_(&human(), |tx, ctx| mistake::set_class(tx, ctx, &class, &e));
    assert_eq!(c.status, ClassStatus::Enforced);
    let pick = mistake::ClassChoice { class: Some(class.clone()), ..Default::default() };
    let leak =
        add(&mut env, MistakeKind::CodeDefect, mistake::Annotation { class: pick, ..note("00180 again") }).unwrap();
    let joined = leak.joined.unwrap();
    assert!(joined.leak && joined.opened.is_none(), "a leak, not a repeat");
    let c = env.db.read(|r| r.mistake_class(&class)).unwrap().unwrap();
    assert_eq!((c.status, c.min_level), (ClassStatus::Open, EnforceLevel::Lint));
    let same = enforce(EnforceLevel::Test, "loom/tests/coord.rs");
    let refused = env.try_as(&human(), Source::Cli, |tx, ctx| mistake::set_class(tx, ctx, &class, &same)).unwrap_err();
    assert_eq!(refused.code, ErrorCode::Refused, "{}", refused.message);
    let up = enforce(EnforceLevel::Lint, "3f9a2c1d00");
    env.as_(&human(), |tx, ctx| mistake::set_class(tx, ctx, &class, &up));
    let rows = env.db.read(|r| mistake::classes(r, None, false)).unwrap();
    assert_eq!(rows[0].leaks, vec![leak.mistake.id.clone()]);

    let proof = mistake::Enforcement { proven_by: Some("MK-404".into()), ..Default::default() };
    assert!(env.try_as(&human(), Source::Cli, |tx, ctx| mistake::set_class(tx, ctx, &class, &proof)).is_err());
    let proof = mistake::Enforcement { proven_by: Some(first.mistake.id.clone()), ..Default::default() };
    let c = env.as_(&human(), |tx, ctx| mistake::set_class(tx, ctx, &class, &proof));
    assert_eq!(c.proven_by.as_deref(), Some(first.mistake.id.as_str()));
}

#[test]
fn guard_hits_join_their_guards_class_by_its_exact_rule_and_never_open_items() {
    let mut env = Env::new("learn-guard");
    let a = env.as_(&human(), |tx, ctx| {
        guard_hit(tx, ctx, "Write to loom only through `loom`; `sqlite3 -readonly` reads.", 1)
    });
    assert_eq!(a.outcome, Outcome::Prevented);
    let c = env.as_(&human(), |tx, ctx| mistake::new_class(tx, ctx, "no supported DB backup", &a, None));
    assert_eq!(c.rule.as_deref(), Some("guard:loom_guard: Write to loom only through …"));
    let b = env.as_(&human(), |tx, ctx| guard_hit(tx, ctx, "Write to loom only through `loom`; other text", 2));
    assert_eq!(b.class_id.as_deref(), Some(c.id.as_str()), "same guard, other detail");
    let other = env.as_(&human(), |tx, ctx| guard_hit(tx, ctx, "`cargo test` is a heavy run: wrap it", 3));
    assert_eq!(other.class_id, None);
    let c = env.db.read(|r| r.mistake_class(&c.id)).unwrap().unwrap();
    assert_eq!(c.work_id, None, "guard hits aren't mistakes");
    let dup = env.try_as(&human(), Source::Cli, |tx, ctx| mistake::new_class(tx, ctx, "again", &b, None));
    assert!(dup.unwrap_err().message.contains(&c.id));
}

#[test]
fn a_guard_tripping_five_times_in_seven_days_without_a_lever_says_so() {
    let mut env = Env::new("learn-lever");
    let text = "That reaches loom's data directory, where the board's token lives (x).";
    env.as_(&human(), |tx, ctx| guard_hit(tx, ctx, text, 0));
    env.advance(8 * 24 * 60);
    for n in 1..=4 {
        env.as_(&human(), |tx, ctx| guard_hit(tx, ctx, text, n));
    }
    let cfg = env.cfg.clone();
    let now = env.now();
    let g = env.db.read(|r| mistake::guards(r, &cfg, &mistake::Filter::default(), now)).unwrap();
    assert_eq!((g[0].hits, g[0].recent, g[0].missing_lever), (5, 4, false), "the old hit is outside the window");
    env.as_(&human(), |tx, ctx| guard_hit(tx, ctx, text, 5));
    let now = env.now();
    let g = env.db.read(|r| mistake::guards(r, &cfg, &mistake::Filter::default(), now)).unwrap();
    assert!(g[0].missing_lever);
    let lessons = env.db.read(|r| learning::lessons(r, &cfg, &["acme-engineering".into()], now)).unwrap();
    assert!(lessons.iter().any(|l| l.contains("build the lever")), "{lessons:?}");
    let stats = env.db.read(|r| mistake::stats(r, &cfg, &mistake::Filter::default(), now)).unwrap();
    assert_eq!((stats.total, stats.prevented), (0, 6), "guard hits are their own section");

    let first = env.db.read(|r| r.mistake_by_dedupe("tool:5")).unwrap().unwrap();
    let c = env.as_(&human(), |tx, ctx| mistake::new_class(tx, ctx, "token reads", &first, None));
    let e = mistake::Enforcement {
        level: Some(EnforceLevel::Architecture),
        reference: Some("loom/src/cli/core/status.rs".into()),
        ..Default::default()
    };
    env.as_(&human(), |tx, ctx| mistake::set_class(tx, ctx, &c.id, &e));
    let g = env.db.read(|r| mistake::guards(r, &cfg, &mistake::Filter::default(), now)).unwrap();
    assert_eq!((g[0].lever.as_deref(), g[0].missing_lever), (Some("loom/src/cli/core/status.rs"), false));
}

/// The harness's refusals (a permission check, the classifier) and repeated failures are recorded but never counted
/// as loom's: no guard, no class, no lever line. A row from before sources counts as loom's.
#[test]
fn only_looms_own_guards_are_counted() {
    let mut env = Env::new("learn-source");
    let text = "Permission to use Bash has been denied. [Destructive or Unwanted Actions]";
    let hit = |env: &mut Env, source: Option<MistakeSource>, n: usize| {
        env.as_(&human(), |tx, ctx| {
            let mut m = mistake::draft(MistakeKind::ToolError, Provenance::Observed, ctx.now);
            m.signal = Some("permission_denied".into());
            m.source = source;
            m.detected_by = Some(DetectedBy::Hook);
            m.repo = Some("acme-engineering".into());
            m.error_text = Some(text.into());
            Ok(mistake::record(tx, ctx, m, Some(&format!("tool:{n}")))?.unwrap())
        })
    };
    let old = hit(&mut env, None, 0);
    let c = env.as_(&human(), |tx, ctx| mistake::new_class(tx, ctx, "classifier refusals", &old, None));
    for n in 1..=6 {
        let m = hit(&mut env, Some(MistakeSource::Harness), n);
        assert_eq!(m.class_id, None, "the harness's refusal joins no class");
    }
    let cfg = env.cfg.clone();
    let now = env.now();
    let g = env.db.read(|r| mistake::guards(r, &cfg, &mistake::Filter::default(), now)).unwrap();
    assert_eq!(g.iter().map(|g| g.hits).sum::<usize>(), 1, "only the row from before sources: {g:?}");
    let lessons = env.db.read(|r| learning::lessons(r, &cfg, &["acme-engineering".into()], now)).unwrap();
    assert!(!lessons.iter().any(|l| l.contains("build the lever")), "{lessons:?}");
    let joined = hit(&mut env, Some(MistakeSource::LoomGuard), 7);
    assert_eq!(joined.class_id.as_deref(), Some(c.id.as_str()), "loom's own joins its class");
}

/// A subagent is shown the classes, never the lever line it can't act on.
#[test]
fn a_subagent_gets_no_lever_line() {
    let mut env = Env::new("learn-subagent-lever");
    let text = "`cargo test` is a heavy run: wrap it";
    for n in 0..6 {
        env.as_(&human(), |tx, ctx| guard_hit(tx, ctx, text, n));
    }
    let cfg = env.cfg.clone();
    let now = env.now();
    let repos = ["acme-engineering".to_string()];
    let main = env.db.read(|r| learning::lessons(r, &cfg, &repos, now)).unwrap();
    assert!(main.iter().any(|l| l.contains("build the lever")), "{main:?}");
    let sub = env.db.read(|r| learning::subagent_lessons(r, &cfg, &repos, now)).unwrap();
    assert!(!sub.iter().any(|l| l.contains("build the lever")), "{sub:?}");
}

#[test]
fn a_record_is_offered_the_class_that_shares_its_words() {
    let mut env = Env::new("learn-suggest");
    add(
        &mut env,
        MistakeKind::CodeDefect,
        mistake::Annotation {
            class: mistake::ClassChoice {
                new_class: Some("missing React import fails the prod build".into()),
                ..Default::default()
            },
            ..note("prod build failed: React is not defined in page.test.tsx")
        },
    )
    .unwrap();
    let m = add(&mut env, MistakeKind::CodeDefect, note("React is not defined again in the prod build")).unwrap();
    let s = env.db.read(|r| mistake::suggest(r, &m.mistake, &[])).unwrap().unwrap();
    assert_eq!((s.class_id.as_str(), s.why.as_str()), ("MC-1", "shares words"));
    let other = add(&mut env, MistakeKind::Hallucination, note("React is not defined in the prod build")).unwrap();
    assert_eq!(env.db.read(|r| mistake::suggest(r, &other.mistake, &[])).unwrap(), None, "same kind only");
}

fn pr_row(env: &mut Env, n: i64, work: &str, merged: bool, head: &str) -> Pr {
    let at = env.now();
    let row = Pr {
        url: format!("https://github.com/acme/{APP}/pull/{n}"),
        repo: format!("acme/{APP}"),
        number: n,
        author_id: None,
        branch: Some(format!("{}-x", work.to_lowercase())),
        base: Some("release".into()),
        work_id: Some(work.into()),
        also_work: vec![],
        title: None,
        state: if merged { PrState::Merged } else { PrState::Open },
        review: PrReview::None,
        awaiting: PrAwaiting::None,
        review_rounds: 0,
        ci: CiState::Success,
        checks: json!([]),
        head_sha: Some(head.into()),
        merge_sha: None,
        opened_at: Some(at),
        merged_at: merged.then_some(at),
        synced_at: at,
        detail: Default::default(),
    };
    env.as_(&human(), |tx, _| tx.upsert_pr(&row));
    row
}

fn rerun(command: &str, exit: i64) -> finding::Rerun {
    let mut call = mistake::draft(MistakeKind::CodeDefect, Provenance::Observed, T0.parse().unwrap());
    call.signal = Some("flagged".into());
    call.tool = Some("Bash".into());
    call.tool_input = Some(json!({"command": command}).to_string());
    call.exit_code = (exit != 0).then_some(exit);
    call.is_error = Some(exit != 0);
    call.transcript_ref = Some("toolu_1 line 4".into());
    finding::Rerun { call }
}

#[test]
fn a_blocker_without_a_repro_is_a_nit_and_one_with_counts_only_once_a_rerun_settles_it() {
    let mut env = Env::new("learn-finding");
    let w = env.work("Alerts");
    pr_row(&mut env, 7, &w, false, "a1b2c3d4e5");
    let new = |repro: Option<&str>| finding::NewFinding {
        pr: format!("{APP}#7"),
        severity: Some(FindingSeverity::Blocker),
        title: "expiry alert fires twice".into(),
        repro: repro.map(str::to_string),
        reviewer: Some("opus".into()),
        ..Default::default()
    };
    let nit = env.as_(&human(), |tx, ctx| finding::add(tx, ctx, &new(None)));
    assert_eq!((nit.severity, nit.asked), (FindingSeverity::Nit, FindingSeverity::Blocker));
    let declined = env.as_(&human(), |tx, ctx| {
        finding::resolve(tx, ctx, &nit.id, FindingOutcome::Declined, None, &Default::default())
    });
    assert_eq!(declined.finding.outcome, FindingOutcome::Declined);

    let repro = "$ npx jest alerts.test.ts\nExpected 1 call, got 2\nwant: 1 call";
    let f = env.as_(&human(), |tx, ctx| finding::add(tx, ctx, &new(Some(repro))));
    assert_eq!(f.severity, FindingSeverity::Blocker);
    assert_eq!(f.head.as_deref(), Some("a1b2c3d4e5"), "the PR's head");
    let none = Default::default();
    let bare = env
        .try_as(&human(), Source::Cli, |tx, ctx| finding::resolve(tx, ctx, &f.id, FindingOutcome::Fixed, None, &none));
    assert_eq!(bare.unwrap_err().exit, 2, "fixed needs the rerun");
    let passed = env.try_as(&human(), Source::Cli, |tx, ctx| {
        finding::resolve(tx, ctx, &f.id, FindingOutcome::Fixed, Some(rerun("npx jest alerts.test.ts", 0)), &none)
    });
    assert_eq!(passed.unwrap_err().code, ErrorCode::Refused, "a rerun that passes can't be fixed");
    let other = env.try_as(&human(), Source::Cli, |tx, ctx| {
        finding::resolve(tx, ctx, &f.id, FindingOutcome::Fixed, Some(rerun("false", 1)), &none)
    });
    assert_eq!(other.unwrap_err().exit, 2, "the rerun must run the repro's command");
    let done = env.as_(&human(), |tx, ctx| {
        finding::resolve(tx, ctx, &f.id, FindingOutcome::Fixed, Some(rerun("npx jest alerts.test.ts", 1)), &none)
    });
    let m = done.mistake.unwrap().mistake;
    assert_eq!(
        (m.kind, m.outcome, m.detected_by),
        (MistakeKind::CodeDefect, Outcome::CaughtBeforeMerge, Some(DetectedBy::Reviewer))
    );
    assert_eq!(m.work_id.as_deref(), Some(w.as_str()));

    let g = env.as_(&human(), |tx, ctx| finding::add(tx, ctx, &new(Some(repro))));
    env.as_(&human(), |tx, ctx| {
        finding::resolve(tx, ctx, &g.id, FindingOutcome::Unproven, Some(rerun("npx jest alerts.test.ts", 0)), &none)
    });
    let cfg = env.cfg.clone();
    let rv = env.db.read(|r| learning::reviews(r, &cfg)).unwrap();
    assert_eq!(rv.by_reviewer.len(), 1);
    let rate = &rv.by_reviewer[0];
    assert_eq!(
        (rate.reviewer.as_str(), rate.blockers, rate.unproven, rate.false_blocker_rate),
        ("opus", 2, 1, Some(0.5))
    );
    assert_eq!(rv.downgraded, 1);
}

#[test]
fn an_escaped_defect_on_a_pr_reviewed_at_its_head_is_a_review_that_missed_it() {
    let mut env = Env::new("learn-missed");
    let w = env.work("Pricing");
    let pr = pr_row(&mut env, 8, &w, true, "feedc0ffee");
    let input = EvidenceAdd {
        work_id: w.clone(),
        kind: EvidenceKind::Review,
        proof_n: None,
        revision: Some("feedc0ffee".into()),
        reference: None,
        body_md: "reviewed".into(),
        ok: true,
        flags: vec![],
    };
    env.as_(&human(), |tx, ctx| ops::evidence::add(tx, ctx, &input));
    env.advance(60);
    let m = add(
        &mut env,
        MistakeKind::CodeDefect,
        mistake::Annotation {
            caused_by: Some(format!("{APP}#8")),
            detected_by: Some(DetectedBy::Agent),
            ..note("rollout bug the review missed")
        },
    )
    .unwrap();
    assert_eq!(m.mistake.outcome, Outcome::Escaped, "its PR had merged");
    let cfg = env.cfg.clone();
    let rv = env.db.read(|r| learning::reviews(r, &cfg)).unwrap();
    assert_eq!(rv.missed.len(), 1);
    assert_eq!((rv.missed[0].pr_url.as_str(), rv.escaped_with_pr), (pr.url.as_str(), 1));
}

#[test]
fn flakes_count_each_run_once_and_a_fix_closes_them() {
    let mut env = Env::new("learn-flake");
    let seen = |run: &str| flake::Seen {
        repo: "acme/acme-domains".into(),
        test: "internal/claim TestARowClaimedByACrashedWorkerIsClaimedAgainAfterTheLease".into(),
        run: run.into(),
        sha: Some("8f3a06b4".into()),
        ..Default::default()
    };
    let (f, new) = env.as_(&human(), |tx, ctx| flake::seen(tx, ctx, &seen("42309440416")));
    assert!(new && f.id == "FL-1" && f.repo == "acme-domains");
    let (_, again) = env.as_(&human(), |tx, ctx| flake::seen(tx, ctx, &seen("42309440416")));
    assert!(!again);
    let (f, _) = env.as_(&human(), |tx, ctx| flake::seen(tx, ctx, &seen("42309440999")));
    assert_eq!((f.hits.len(), f.hits[0].provenance), (2, Provenance::Human));
    let bad = env.try_as(&human(), Source::Cli, |tx, ctx| flake::quarantine(tx, ctx, "FL-1", "skip it for now"));
    assert_eq!(bad.unwrap_err().exit, 2, "a quarantine names what does it");
    let q = env.as_(&human(), |tx, ctx| flake::quarantine(tx, ctx, "FL-1", "acme/acme-domains#859"));
    assert_eq!(q.status, FlakeStatus::Quarantined);
    let (q, _) = env.as_(&human(), |tx, ctx| flake::seen(tx, ctx, &seen("42309440998")));
    assert_eq!(q.status, FlakeStatus::Quarantined, "a hit while quarantined stays quarantined");
    assert_eq!(env.db.read(|r| flake::list(r, None, false)).unwrap().len(), 1);
    let f = env.as_(&human(), |tx, ctx| flake::fixed(tx, ctx, "FL-1", "acme/acme-domains#860"));
    assert_eq!(f.status, FlakeStatus::Fixed);
    assert!(env.db.read(|r| flake::list(r, None, false)).unwrap().is_empty());
    let (f, _) = env.as_(&human(), |tx, ctx| flake::seen(tx, ctx, &seen("42309441000")));
    assert_eq!(f.status, FlakeStatus::Open, "it flaked after the fix");
}

#[test]
fn the_session_brief_lists_its_repos_open_classes_and_leaks() {
    let mut env = Env::new("learn-brief");
    env.start_session("s1");
    let w = env.work_with(loom::domain::input::WorkCreate {
        title: "App alerts".into(),
        kind: Some(WorkType::Feature),
        repo: Some(APP.into()),
        ..Default::default()
    });
    env.as_(&session("s1"), |tx, ctx| ops::claim::claim(tx, ctx, ClaimKind::Work, &w, ClaimHow::Explicit, None));
    add(
        &mut env,
        MistakeKind::CodeDefect,
        mistake::Annotation {
            class: mistake::ClassChoice {
                new_class: Some("missing import in an app build".into()),
                ..Default::default()
            },
            ..note("tag failed")
        },
    )
    .unwrap();
    let b = env.as_(&session("s1"), |tx, ctx| ops::briefing::brief(tx, ctx, Some("s1"), false));
    assert_eq!(b.lessons.len(), 1, "{:?}", b.lessons);
    assert!(b.lessons[0].starts_with("MC-1 missing import in an app build, 1 escaped, 0 caught, unenforced"));
    assert!(b.text.contains("Mistakes that repeat in your repos"));
    let (now, cfg) = (env.now(), env.cfg.clone());
    let packet = env.db.read(|r| ops::brief::packet(r, &cfg, &w, now)).unwrap();
    assert!(
        packet.lessons.iter().any(|l| l.starts_with("acme-app: 1 escaped, 0 caught in 30 days")),
        "{:?}",
        packet.lessons
    );
}

#[test]
fn a_pre_existing_finding_never_blocks_and_goes_to_an_item_or_a_class() {
    let mut env = Env::new("learn-pre-existing");
    let w = env.work("Expiry job");
    pr_row(&mut env, 9, &w, false, "0ddba11000");
    let new = |link: Option<&str>| finding::NewFinding {
        pr: format!("{APP}#9"),
        severity: Some(FindingSeverity::PreExisting),
        title: "expiry job ignores the tenant's time zone".into(),
        link: link.map(str::to_string),
        bug_class: Some("time zone dropped".into()),
        ..Default::default()
    };
    let bare = env.try_as(&human(), Source::Cli, |tx, ctx| finding::add(tx, ctx, &new(None)));
    assert_eq!(bare.unwrap_err().exit, 2, "it must go somewhere");
    let missing = env.try_as(&human(), Source::Cli, |tx, ctx| finding::add(tx, ctx, &new(Some("MC-9"))));
    assert_eq!(missing.unwrap_err().code, ErrorCode::NotFound);
    let f = env.as_(&human(), |tx, ctx| finding::add(tx, ctx, &new(Some(&w))));
    assert_eq!((f.severity, f.repro.as_deref()), (FindingSeverity::PreExisting, None), "no repro needed, never a nit");
    assert!(!f.severity.blocks());
    let r = env.as_(&human(), |tx, ctx| {
        finding::resolve(tx, ctx, &f.id, FindingOutcome::DidntMatter, None, &Default::default())
    });
    assert_eq!((r.finding.outcome, r.mistake), (FindingOutcome::DidntMatter, None));
    let cfg = env.cfg.clone();
    let rv = env.db.read(|r| learning::reviews(r, &cfg)).unwrap();
    assert_eq!(rv.by_outcome[0].key, "didnt_matter");
}

#[test]
fn each_record_is_placed_at_the_layer_its_facts_name_and_a_late_catch_is_that_layers_leak() {
    let mut env = Env::new("learn-layers");
    let layers = env.cfg.layers();
    let at = |by: DetectedBy, signal: Option<&str>, branch: Option<&str>, f: OutcomeFacts| {
        let mut m = mistake::draft(MistakeKind::CodeDefect, Provenance::Observed, T0.parse().unwrap());
        m.detected_by = Some(by);
        m.signal = signal.map(str::to_string);
        m.git_branch = branch.map(str::to_string);
        m.outcome = Outcome::derive(&m, &f);
        mistake::caught_at(&layers, &m, &f)
    };
    let none = OutcomeFacts::default();
    assert_eq!(at(DetectedBy::Agent, None, None, none.clone()).as_deref(), Some("pre_pr"));
    assert_eq!(at(DetectedBy::Reviewer, Some("finding"), None, none.clone()).as_deref(), Some("ai_review"));
    assert_eq!(at(DetectedBy::Ci, None, None, none.clone()).as_deref(), Some("ci"));
    assert_eq!(at(DetectedBy::Ci, Some("ci_failed"), Some("release"), none.clone()).as_deref(), Some("qa"));
    assert_eq!(at(DetectedBy::Ci, Some("ci_failed"), Some("rel-v0.1.26"), none.clone()).as_deref(), Some("release"));
    assert_eq!(at(DetectedBy::Owner, None, None, none.clone()), None, "no layer says the owner noticing");
    let merged = OutcomeFacts { merged_before: true, ..none.clone() };
    assert_eq!(at(DetectedBy::Agent, None, None, merged), None, "self-caught after the merge isn't pre-PR");
    let tag = OutcomeFacts { ran_after_merge: true, ran_on: Some("rel-v0.1.26".into()), ..Default::default() };
    assert_eq!(at(DetectedBy::Ci, None, None, tag).as_deref(), Some("release"), "the run's own tag");

    let m = add(
        &mut env,
        MistakeKind::CodeDefect,
        mistake::Annotation {
            detected_by: Some(DetectedBy::Owner),
            should_catch_at: Some("ci".into()),
            ..note("govulncheck only runs on the tag")
        },
    )
    .unwrap();
    assert_eq!(m.mistake.should_catch_at.as_deref(), Some("ci"));
    let bad = mistake::Annotation { should_catch_at: Some("lint-ish".into()), ..Default::default() };
    let refused = env.try_as(&human(), Source::Cli, |tx, ctx| mistake::note(tx, ctx, &m.mistake.id, &bad));
    assert_eq!(refused.unwrap_err().exit, 2);
    let (cfg, now) = (env.cfg.clone(), env.now());
    let starts = ops::progress::week_starts(now, 2);
    let rows = env.db.read(|r| learning::layers(r, &cfg, &starts)).unwrap();
    let row = |id: &str| rows.iter().find(|r| r.id == id).unwrap();
    assert_eq!(row("ci").leaks, vec![m.mistake.id.clone()]);
    assert!(row("ci").missing, "nothing was ever caught at CI: missing, not a clean zero");
    assert_eq!((row(learning::UNPLACED).total, row(learning::UNPLACED).caught.iter().sum::<usize>()), (1, 1));
}

#[test]
fn a_mistake_from_before_the_enforcement_joins_without_leaking() {
    let mut env = Env::new("learn-before");
    let before = env.now();
    env.advance(60);
    let first = add(
        &mut env,
        MistakeKind::CodeDefect,
        mistake::Annotation {
            class: mistake::ClassChoice { new_class: Some("migration number reused".into()), ..Default::default() },
            ..note("#831 and #832 both took 00179")
        },
    )
    .unwrap();
    let class = first.joined.unwrap().class_id;
    let e = mistake::Enforcement {
        level: Some(EnforceLevel::Architecture),
        reference: Some("loom/src/domain/ops/reserve.rs".into()),
        proven_by: Some(first.mistake.id.clone()),
        ..Default::default()
    };
    env.as_(&human(), |tx, ctx| mistake::set_class(tx, ctx, &class, &e));
    let pick = || mistake::ClassChoice { class: Some(class.clone()), ..Default::default() };
    let old = add(
        &mut env,
        MistakeKind::CodeDefect,
        mistake::Annotation { at: Some(before), class: pick(), ..note("earlier") },
    );
    let joined = old.unwrap().joined.unwrap();
    assert!(!joined.leak && joined.opened.is_none(), "it happened before the check existed");
    let later = env.now().plus(std::time::Duration::from_secs(60));
    let future = add(&mut env, MistakeKind::CodeDefect, mistake::Annotation { at: Some(later), ..note("x") });
    assert_eq!(future.unwrap_err().exit, 2);
}

#[test]
fn a_confirmed_broken_repo_rule_feeds_that_rule_s_class_and_a_repeat_opens_the_item() {
    let mut env = Env::new("learn-rules-finding");
    let w = env.work("Refunds");
    pr_row(&mut env, 11, &w, false, "b1b2b3b4b5");
    pr_row(&mut env, 12, &w, false, "c1c2c3c4c5");
    let new = |pr: u32, class: &str| finding::NewFinding {
        pr: format!("{APP}#{pr}"),
        severity: Some(FindingSeverity::Should),
        title: "no test written before the fix (AGENTS.md: tests first)".into(),
        repro: Some("$ git log --stat\nfix before test\nwant: the test first".into()),
        bug_class: Some(class.into()),
        files: vec!["src/refund.ts".into()],
        ..Default::default()
    };
    let none = Default::default();
    let resolve = |env: &mut Env, id: &str, outcome: FindingOutcome, rerun: Option<finding::Rerun>| {
        env.as_(&human(), |tx, ctx| finding::resolve(tx, ctx, id, outcome, rerun, &none))
    };
    let first = env.as_(&human(), |tx, ctx| finding::add(tx, ctx, &new(11, "agents_md")));
    assert!(first.mistake_id.is_none(), "an unconfirmed finding is no mistake yet");
    let done = resolve(&mut env, &first.id, FindingOutcome::Fixed, Some(rerun("git log --stat", 1)));
    let m = done.mistake.expect("a fixed rule finding is a confirmed violation").mistake;
    assert_eq!(
        (m.kind, m.detected_by, m.signal.as_deref()),
        (MistakeKind::ProcessSkip, Some(DetectedBy::Reviewer), Some("finding"))
    );
    assert_eq!((m.repo.as_deref(), m.impact_ref.as_deref()), (Some(APP), Some(first.pr_url.as_str())));
    assert_eq!(done.finding.mistake_id.as_deref(), Some(m.id.as_str()));
    let class = env.as_(&human(), |tx, _| tx.mistake_class(m.class_id.as_deref().unwrap())).unwrap();
    assert_eq!(class.title, "AGENTS.md rules not followed");
    assert_eq!(class.rule.as_deref(), Some("rules:acme-app:agents_md"));
    assert!(class.work_id.is_none(), "one is not a repeat yet");

    let other = env.as_(&human(), |tx, ctx| finding::add(tx, ctx, &new(11, "design_md:colors")));
    let m2 = resolve(&mut env, &other.id, FindingOutcome::Intentional, None).mistake.unwrap().mistake;
    assert_ne!(m2.class_id, m.class_id, "another rule, another class");

    let second = env.as_(&human(), |tx, ctx| finding::add(tx, ctx, &new(12, "agents_md")));
    let m3 = resolve(&mut env, &second.id, FindingOutcome::Intentional, None).mistake.unwrap().mistake;
    assert_eq!(m3.class_id, m.class_id, "the same rule in the same repo joins its class");
    let class = env.as_(&human(), |tx, _| tx.mistake_class(m.class_id.as_deref().unwrap())).unwrap();
    let item = env.state(class.work_id.as_deref().expect("the repeat opened the item"));
    assert_eq!(item.title, "Make AGENTS.md rules not followed in acme-app impossible");

    let plain = env.as_(&human(), |tx, ctx| finding::add(tx, ctx, &new(12, "off-by-one")));
    let fixed = resolve(&mut env, &plain.id, FindingOutcome::Fixed, Some(rerun("git log --stat", 1)));
    assert_eq!(fixed.mistake.unwrap().mistake.kind, MistakeKind::CodeDefect, "other bug classes stay code defects");
}

#[test]
fn rejected_rule_findings_never_count_toward_a_class() {
    let mut env = Env::new("learn-rules-rejected");
    let w = env.work("Refunds");
    pr_row(&mut env, 21, &w, false, "d1d2d3d4d5");
    let new = || finding::NewFinding {
        pr: format!("{APP}#21"),
        severity: Some(FindingSeverity::Should),
        title: "skipped the design notes".into(),
        repro: Some("$ git diff\nnew colour\nwant: DESIGN.md colours".into()),
        bug_class: Some("design_md".into()),
        ..Default::default()
    };
    let none = Default::default();
    let a = env.as_(&human(), |tx, ctx| finding::add(tx, ctx, &new()));
    let b = env.as_(&human(), |tx, ctx| finding::add(tx, ctx, &new()));
    let c = env.as_(&human(), |tx, ctx| finding::add(tx, ctx, &new()));
    env.as_(&human(), |tx, ctx| finding::resolve(tx, ctx, &a.id, FindingOutcome::Dup, None, &none));
    env.as_(&human(), |tx, ctx| finding::resolve(tx, ctx, &b.id, FindingOutcome::Declined, None, &none));
    env.as_(&human(), |tx, ctx| {
        finding::resolve(tx, ctx, &c.id, FindingOutcome::Unproven, Some(rerun("git diff", 0)), &none)
    });
    let classes = env.as_(&human(), |tx, _| tx.mistake_classes());
    assert!(classes.is_empty(), "no class from rejected findings: {classes:?}");
    let items = env.as_(&human(), |tx, _| tx.mistake_class_by_rule("rules:acme-app:design_md"));
    assert!(items.is_none());
}

/// CER-492: a class that keeps repeating becomes one proposal with its evidence and metric, then one item (never
/// two); once the item ships the metric is measured again, and a change that made it worse is proposed for revert.
#[test]
fn loom_proposes_changes_to_itself_and_measures_them() {
    let mut env = Env::new("learn-improve");
    let mut a = note("two branches took the same migration number");
    a.class = mistake::ClassChoice { class: None, new_class: Some("Migration numbers reused".into()), scope: None };
    let first = add(&mut env, MistakeKind::ProcessSkip, a).unwrap();
    let class = first.mistake.class_id.clone().unwrap();
    let mut b = note("again on the next pair of branches");
    b.class = mistake::ClassChoice { class: Some(class.clone()), new_class: None, scope: None };
    add(&mut env, MistakeKind::ProcessSkip, b.clone()).unwrap();
    let props = env.as_(&human(), |tx, ctx| ops::improve::review(&*tx, ctx));
    let p = props.iter().find(|p| p.metric == format!("class:{class}")).expect("the repeating class");
    assert_eq!(p.value, 2.0);
    let made = env.as_(&human(), |tx, ctx| ops::improve::apply(tx, ctx, "acme-engineering", &props));
    assert_eq!(made.len(), props.len());
    assert!(env.as_(&human(), |tx, ctx| ops::improve::apply(tx, ctx, "acme-engineering", &props)).is_empty(), "once");
    let item = made[0].clone();
    assert_eq!(env.state(&item).horizon, Horizon::Next, "proposed, never applied silently");
    env.advance(24 * 60);
    let shipped = env.now();
    env.db
        .write(|tx| {
            let mut w = tx.work(&item)?.unwrap();
            w.stage = Stage::InProd;
            w.stage_since = Some(shipped);
            tx.update_work(&w)
        })
        .unwrap();
    env.advance(24 * 60);
    for _ in 0..3 {
        add(&mut env, MistakeKind::ProcessSkip, b.clone()).unwrap();
    }
    let early = env.as_(&human(), |tx, ctx| ops::improve::measure(tx, ctx, true, Some("acme-engineering")));
    assert!(early.is_empty(), "not measured until its whole window lies after the ship");
    env.advance(13 * 24 * 60);
    let look = env.as_(&human(), |tx, ctx| ops::improve::measure(tx, ctx, false, Some("acme-engineering")));
    assert_eq!(look.len(), 1, "a look measures");
    let m = env.as_(&human(), |tx, ctx| ops::improve::measure(tx, ctx, true, Some("acme-engineering")));
    assert_eq!((m[0].before, m[0].after, m[0].verdict.as_str()), (2.0, 3.0, "worse"), "a look used nothing up");
    let revert = env.db.read(|r| r.works(&loom::store::WorkQuery::default())).unwrap();
    assert!(
        revert.iter().any(|w| w.title.starts_with(&format!("Revert {item}"))),
        "a worse change is proposed for revert"
    );
    assert!(env.as_(&human(), |tx, ctx| ops::improve::measure(tx, ctx, true, None)).is_empty(), "measured once");
}
