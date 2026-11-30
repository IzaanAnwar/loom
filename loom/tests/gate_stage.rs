//! Gates the sync opens reach the owner only once ready: green checks and a passing review on the PR's head.

mod common;

use common::*;
use loom::cli::hook::text;
use loom::domain::input::{DecisionAsk, EvidenceAdd};
use loom::domain::model::*;
use loom::domain::ops;
use loom::error::ErrorCode;
use loom::gh::node::Response;
use loom::store::{DecisionQuery, Store};
use serde_json::json;

const PR: &str = "https://github.com/acme/acme-app/pull/560";

/// These cover gate stages on their own; with the council on, a gate also waits on its checks and passes itself
/// (tests/train.rs).
fn quiet_council(name: &str) -> Env {
    let mut env = Env::new(name);
    env.cfg.council.check.clear();
    env
}

/// One sync of the owner's open PR on `work`, changing a billing path, at `head` with checks `rollup`.
fn sync(env: &mut Env, work: &str, head: &str, rollup: &str) {
    env.advance(1);
    let node = json!({
        "repository": {"nameWithOwner": "acme/acme-app"},
        "number": 560, "title": "feat: invoices", "url": PR, "state": "OPEN", "isDraft": false,
        "createdAt": "2026-11-03T09:00:00Z", "mergedAt": null, "closedAt": null, "body": "",
        "headRefName": format!("{}-invoices", work.to_lowercase()), "headRefOid": head, "baseRefName": "release",
        "author": {"login": "owner-login", "__typename": "User"}, "mergeCommit": null, "reviewDecision": null,
        "reviews": {"nodes": []},
        "commits": {"nodes": [{"commit": {"oid": head, "statusCheckRollup": {"state": rollup, "contexts": {"nodes": []}}}}]},
        "reviewRequests": {"nodes": []}, "closingIssuesReferences": {"nodes": []},
        "files": {"nodes": [{"path": "src/lib/payments/invoice.ts"}]},
        "updatedAt": env.now().to_string(), "changedFiles": 1
    });
    let resp: Response = serde_json::from_value(json!({"data": {"open": {"nodes": [node]}}})).unwrap();
    let at = env.now();
    env.as_(&human(), |tx, ctx| loom::gh::sync::apply(tx, ctx, &resp, at, None));
}

fn gates(env: &mut Env, work: &str) -> Vec<Decision> {
    let q = DecisionQuery { work_id: Some(work.into()), gates_only: true, ..Default::default() };
    env.db.read(|r| r.decisions(&q)).unwrap()
}

fn gate(env: &mut Env, work: &str) -> Decision {
    let all = gates(env, work);
    assert_eq!(all.len(), 1, "{all:?}");
    all.into_iter().next().unwrap()
}

fn review(env: &mut Env, work: &str, ok: bool, revision: Option<&str>) {
    let input = EvidenceAdd {
        work_id: work.into(),
        kind: EvidenceKind::Review,
        proof_n: None,
        revision: revision.map(str::to_string),
        reference: Some(PR.into()),
        body_md: "two reviewers, no findings".into(),
        ok,
        flags: vec![],
    };
    env.as_(&session("s1"), |tx, ctx| ops::evidence::add(tx, ctx, &input));
}

fn staged_whys(env: &mut Env, work: &str) -> Vec<String> {
    let thread = env.db.read(|r| ops::thread::for_work(r, work)).unwrap();
    thread.into_iter().filter(|e| e.kind == "gate_staged").map(|e| e.title).collect()
}

fn home(env: &mut Env) -> ops::home::Home {
    let (cfg, now) = (env.cfg.clone(), env.now());
    env.db
        .read(|r| {
            let ctx = human().resolve(r, &cfg, now, Source::Cli)?;
            ops::home::home(r, &ctx)
        })
        .unwrap()
}

fn status(env: &mut Env) -> Status {
    let (cfg, now) = (env.cfg.clone(), env.now());
    env.db
        .read(|r| {
            let ctx = human().resolve(r, &cfg, now, Source::Cli)?;
            ops::status::status(r, &ctx)
        })
        .unwrap()
}

fn open_decisions(env: &mut Env) -> Vec<Decision> {
    let q = DecisionQuery { states: vec![DecisionState::Open, DecisionState::Answered], ..Default::default() };
    env.db.read(|r| r.decisions(&q)).unwrap()
}

#[test]
fn a_gate_the_sync_opens_waits_on_review_and_stays_off_the_owners_surfaces() {
    let mut env = quiet_council("gate-stage-open");
    let w = env.work("Invoices");
    sync(&mut env, &w, "aaaaaaa1111", "SUCCESS");
    let d = gate(&mut env, &w);
    assert_eq!(d.stage, Some(GateStage::AwaitingReview));
    assert!(d.waits_on_review());

    let h = home(&mut env);
    assert!(h.needs_me.decisions.is_empty(), "{:?}", h.needs_me.decisions);
    assert_eq!(h.needs_me.waiting_on_review, 1);
    let row = h.up_next.items.iter().find(|i| i.work_id == w).expect("the item is up next as waiting on review");
    assert_eq!((row.status.as_str(), row.why.as_str()), ("review", format!("waiting on review: {}", d.id).as_str()));

    let s = status(&mut env);
    assert_eq!((s.decisions_open, s.gates_open, s.gates_waiting), (0, 0, 1));
    assert!(s.line.contains("waiting on review 1") && !s.line.contains("needs you"), "{}", s.line);

    let (cfg, now) = (env.cfg.clone(), env.now());
    let board = env.db.read(|r| ops::work::board(r, &human().resolve(r, &cfg, now, Source::Cli)?, None)).unwrap();
    assert!(board.needs_you.is_empty());
    assert_eq!(board.waiting_on_review, 1);

    let all = open_decisions(&mut env);
    assert_eq!(text::owner_actionable(&all).count(), 0, "the Stop hook has nothing to make the turn list");
    let context = text::decisions(&all);
    assert!(context.starts_with(&format!("1 approval waiting on review ({})", d.id)), "{context}");
    assert!(!context.contains("These items need the owner"), "{context}");

    let check =
        env.try_as(&human(), Source::Cli, |tx, ctx| ops::gate::check(&*tx, ctx, None, Some(PR), GateFor::Merge));
    assert!(!check.unwrap().ok, "a gate waiting on review still holds the merge");
}

#[test]
fn review_evidence_and_green_checks_make_it_ready() {
    let mut env = quiet_council("gate-stage-evidence");
    let w = env.work("Invoices");
    sync(&mut env, &w, "bbbbbbb2222", "PENDING");
    let bare = EvidenceAdd {
        work_id: w.clone(),
        kind: EvidenceKind::Review,
        proof_n: None,
        revision: None,
        reference: Some(PR.into()),
        body_md: "reviewed".into(),
        ok: true,
        flags: vec![],
    };
    let refused = env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::evidence::add(tx, ctx, &bare));
    assert_eq!(refused.unwrap_err().exit, 2, "a passing review names the head it read (review S7)");
    review(&mut env, &w, true, Some("bbbbbbb2222"));
    let d = gate(&mut env, &w);
    assert_eq!(d.reviewed_head.as_deref(), Some("bbbbbbb2222"));
    assert_eq!(d.stage, Some(GateStage::AwaitingReview), "checks are still running");

    sync(&mut env, &w, "bbbbbbb2222", "SUCCESS");
    let d = gate(&mut env, &w);
    assert_eq!(d.stage, Some(GateStage::Ready));
    assert_eq!(
        staged_whys(&mut env, &w),
        vec![format!("{}: ready for the owner: reviewed at bbbbbbb, checks green", d.id)]
    );
    let h = home(&mut env);
    assert_eq!(h.needs_me.decisions.iter().map(|r| r.decision.id.clone()).collect::<Vec<_>>(), vec![d.id.clone()]);
    assert_eq!(h.needs_me.waiting_on_review, 0);
    let all = open_decisions(&mut env);
    assert!(text::decisions(&all).starts_with("These items need the owner (1 open)."));

    review(&mut env, &w, false, None);
    let d = gate(&mut env, &w);
    assert_eq!((d.stage, d.reviewed_head), (Some(GateStage::AwaitingReview), None), "a failing review takes it back");
}

#[test]
fn review_evidence_for_the_head_before_the_gate_opens_counts() {
    let mut env = quiet_council("gate-stage-early-evidence");
    let w = env.work("Invoices");
    review(&mut env, &w, true, Some("ccccccc3333"));
    sync(&mut env, &w, "ccccccc3333", "SUCCESS");
    assert_eq!(gate(&mut env, &w).stage, Some(GateStage::Ready));

    let mut other = quiet_council("gate-stage-early-evidence-old");
    let w = other.work("Invoices");
    review(&mut other, &w, true, Some("0000000a1d"));
    sync(&mut other, &w, "ccccccc3333", "SUCCESS");
    assert_eq!(gate(&mut other, &w).stage, Some(GateStage::AwaitingReview), "a review of another head doesn't");
}

#[test]
fn decide_ready_marks_one_gate_reviewed() {
    let mut env = quiet_council("gate-stage-manual");
    let w = env.work("Invoices");
    sync(&mut env, &w, "ddddddd4444", "SUCCESS");
    let d = gate(&mut env, &w);
    let out = env.as_(&session("s1"), |tx, ctx| ops::decide::ready(tx, ctx, &d.id, Some("sol loop clean")));
    assert_eq!(out.stage, Some(GateStage::Ready));
    let thread = env.db.read(|r| ops::thread::for_work(r, &w)).unwrap();
    let marked = thread.iter().find(|e| e.kind == "gate_reviewed").expect("the manual review is on the thread");
    assert_eq!(marked.title, format!("marked {} reviewed at ddddddd", d.id));
    assert_eq!(marked.body_md.as_deref(), Some("sol loop clean"));

    let again = env.as_(&session("s1"), |tx, ctx| ops::decide::ready(tx, ctx, &d.id, None));
    assert_eq!(again.stage, Some(GateStage::Ready), "running it twice changes nothing");
    assert_eq!(staged_whys(&mut env, &w).len(), 1);

    let manual = DecisionAsk {
        kind: DecisionKind::Approval,
        what: "Approve the copy".into(),
        ask: "Approve".into(),
        unblocks: "the merge".into(),
        options: vec![],
        gate_for: Some(GateFor::Merge),
        work_id: Some(w.clone()),
    };
    let m = env.as_(&session("s1"), |tx, ctx| ops::decide::ask(tx, ctx, &manual));
    assert_eq!(m.stage, None, "a gate an agent asks for is the owner's at once");
    let refused = env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::decide::ready(tx, ctx, &m.id, None));
    assert_eq!(refused.unwrap_err().code, ErrorCode::Refused);
}

#[test]
fn decide_ready_waits_for_green_checks() {
    let mut env = quiet_council("gate-stage-manual-red");
    let w = env.work("Invoices");
    sync(&mut env, &w, "eeeeeee5555", "FAILURE");
    let d = gate(&mut env, &w);
    let out = env.as_(&session("s1"), |tx, ctx| ops::decide::ready(tx, ctx, &d.id, None));
    assert_eq!(out.stage, Some(GateStage::AwaitingReview));
    sync(&mut env, &w, "eeeeeee5555", "SUCCESS");
    assert_eq!(gate(&mut env, &w).stage, Some(GateStage::Ready));
}

#[test]
fn new_commits_reset_a_ready_gate() {
    let mut env = quiet_council("gate-stage-reset");
    let w = env.work("Invoices");
    sync(&mut env, &w, "fffffff6666", "SUCCESS");
    review(&mut env, &w, true, Some("fffffff6666"));
    let d = gate(&mut env, &w);
    assert_eq!(d.stage, Some(GateStage::Ready));

    sync(&mut env, &w, "9999999aaaa", "PENDING");
    let d = gate(&mut env, &w);
    assert_eq!(d.stage, Some(GateStage::AwaitingReview));
    let whys = staged_whys(&mut env, &w);
    assert_eq!(
        whys.last().unwrap(),
        &format!(
            "{}: back to waiting on review: new commits on acme-app#560 (9999999) since the review at \
             fffffff; checks pending on 9999999",
            d.id
        )
    );
    assert_eq!(home(&mut env).needs_me.waiting_on_review, 1);

    sync(&mut env, &w, "9999999aaaa", "SUCCESS");
    assert_eq!(gate(&mut env, &w).stage, Some(GateStage::AwaitingReview), "green checks alone don't do it");
    review(&mut env, &w, true, Some("9999999aaaa"));
    assert_eq!(gate(&mut env, &w).stage, Some(GateStage::Ready));
}

#[test]
fn the_owner_can_answer_a_gate_still_waiting_on_review() {
    let mut env = quiet_council("gate-stage-early-answer");
    let w = env.work("Invoices");
    sync(&mut env, &w, "1234567abcd", "PENDING");
    let d = gate(&mut env, &w);
    let answered = env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &d.id, "Approve"));
    assert_eq!((answered.state, answered.answered_by.as_deref()), (DecisionState::Answered, Some("owner")));
    let check =
        env.try_as(&human(), Source::Cli, |tx, ctx| ops::gate::check(&*tx, ctx, None, Some(PR), GateFor::Merge));
    assert!(check.unwrap().ok, "the owner's answer passes it");
    assert_eq!(home(&mut env).needs_me.waiting_on_review, 0);
}

#[test]
fn rebuild_replays_the_stages() {
    let mut env = quiet_council("gate-stage-rebuild");
    let w = env.work("Invoices");
    sync(&mut env, &w, "abcdef01234", "SUCCESS");
    review(&mut env, &w, true, Some("abcdef01234"));
    let before = gate(&mut env, &w);
    let report = env.as_(&human(), |tx, ctx| ops::rebuild::rebuild(tx, ctx));
    assert_eq!(report.changed, 0, "{report:?}");
    assert_eq!(gate(&mut env, &w), before);
}

/// CER-503: on 2026-11-23 an agent under full access passed three merge gates of a PR whose council said "money and
/// pricing UI is the owner's call", each recorded as "Approve (agent:main in Hoshi)" with no reason. Under the grant
/// an agent passes a gate only saying why, and an owner-only gate only on the owner's words relayed.
#[test]
fn an_agent_under_full_access_says_why_and_never_passes_an_owner_only_gate_alone() {
    let mut env = Env::new("gate-stage-agent-owner-gate");
    env.start_session("s1");
    env.as_(&human(), |tx, ctx| ops::grant::give(tx, ctx, None));
    let money = env.work_with(loom::domain::input::WorkCreate {
        title: "Invoices page".into(),
        areas: vec!["ui".into()],
        ..Default::default()
    });
    sync(&mut env, &money, "1234567abcd", "SUCCESS");
    let d = gates(&mut env, &money).into_iter().next().expect("a gate on the billing paths");
    let answer = |env: &mut Env, how: ops::decide::How| {
        env.try_as(&session("s1"), Source::Cli, |tx, ctx| {
            ops::decide::answer_with(tx, ctx, &d.id, "Approve", &how).map(|o| o.map(|_| ()))
        })
    };
    // D-1023: merge gates are the owner's alone by default: not even the owner's words relayed pass one, and an
    // agent can't switch that off under the grant.
    let relayed = ops::decide::How { relayed: true, context: Some("owner in chat: 'approve 610'".into()) };
    let refused = answer(&mut env, relayed).unwrap_err();
    assert!(refused.message.contains("owner's alone"), "{}", refused.message);
    let off = |tx: &mut dyn loom::store::Tx, ctx: &ops::Ctx| {
        ops::settings::set(tx, ctx, ops::settings::GATES_OWNER_ONLY, Some("off"), Some("the flow before D-1023"))
    };
    assert!(env.try_as(&session("s1"), Source::Cli, off).is_err(), "only the owner changes who passes gates");
    env.as_(&human(), off);
    let bare = answer(&mut env, ops::decide::How::default()).unwrap_err();
    assert_eq!(bare.code, ErrorCode::Refused, "the grant alone passes no gate");
    let rule = ops::decide::How { relayed: false, context: Some("owner rule: merges are the orchestrator's".into()) };
    let ruled = answer(&mut env, rule).unwrap_err();
    assert!(ruled.message.contains("needs the owner"), "{}", ruled.message);
    let owners = ops::decide::How { relayed: true, context: Some("owner in Hoshi's chat 20:24: 'approve 610'".into()) };
    answer(&mut env, owners).unwrap().unwrap();
    let passed = env.db.read(|r| r.decision(&d.id)).unwrap().unwrap();
    let from = passed.answer_from.unwrap();
    assert!(from.relayed && from.context.unwrap().contains("approve 610"), "the gate shows the owner's words");
}

/// CER-626: a merge gate passes only on the owner's yes. "Explain the changes and ask again" keeps it open and tells
/// the asker; "Hold" closes it but it still blocks; "Approve (Recommended)" passes.
#[test]
fn a_gate_passes_only_on_a_yes() {
    let mut env = quiet_council("gate-needs-yes");
    let w = env.work("pricing table");
    let ask = |env: &mut Env, what: &str| {
        let input = DecisionAsk {
            kind: DecisionKind::Approval,
            what: what.into(),
            ask: "Merge it?".into(),
            unblocks: "the merge".into(),
            options: vec!["Approve".into(), "Hold".into()],
            gate_for: Some(GateFor::Merge),
            work_id: Some(w.clone()),
        };
        env.as_(&session("s1"), |tx, ctx| ops::decide::ask(tx, ctx, &input)).id
    };
    let passes = |env: &mut Env| {
        let (cfg, now, w) = (env.cfg.clone(), env.now(), w.clone());
        env.db
            .read(|r| {
                let ctx = human().resolve(r, &cfg, now, Source::Cli)?;
                ops::gate::check(r, &ctx, Some(&w), None, GateFor::Merge)
            })
            .unwrap()
            .ok
    };
    let g = ask(&mut env, "Approve the pricing table");
    let more = env.as_(&human(), |tx, ctx| {
        ops::decide::answer_with(tx, ctx, &g, "explain the changes and ask again", &Default::default())
    });
    assert!(more.is_err(), "{more:?}");
    let d = env.db.read(|r| r.decision(&g)).unwrap().unwrap();
    assert_eq!(d.state, DecisionState::Open, "asking for more keeps the gate open");
    assert!(!passes(&mut env), "an open gate blocks");
    let done = env.try_as(&human(), Source::Cli, |tx, ctx| ops::decide::done(tx, ctx, &g));
    assert!(done.is_err(), "an open gate is answered, not marked done: {done:?}");
    let quiet = ops::decide::How::default();
    let dropped = env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::decide::drop_with(tx, ctx, &g, None, &quiet));
    assert!(dropped.is_err(), "an agent drops a gate only saying why: {dropped:?}");
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &g, "Hold"));
    assert!(!passes(&mut env), "a gate answered Hold still blocks");

    let mut env = quiet_council("gate-yes");
    let w2 = env.work("pricing table");
    let input = DecisionAsk {
        kind: DecisionKind::Approval,
        what: "Approve the pricing table".into(),
        ask: "Merge it?".into(),
        unblocks: "the merge".into(),
        options: vec!["Approve".into(), "Hold".into()],
        gate_for: Some(GateFor::Merge),
        work_id: Some(w2.clone()),
    };
    let g2 = env.as_(&session("s1"), |tx, ctx| ops::decide::ask(tx, ctx, &input)).id;
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &g2, "Approve (Recommended)"));
    let (cfg, now) = (env.cfg.clone(), env.now());
    let ok = env
        .db
        .read(|r| {
            let ctx = human().resolve(r, &cfg, now, Source::Cli)?;
            ops::gate::check(r, &ctx, Some(&w2), None, GateFor::Merge)
        })
        .unwrap()
        .ok;
    assert!(ok, "Approve passes the gate");
}

/// D-1023: every merge gate comes to the owner. A gate an agent passed under the old flow still holds the merge once
/// gates are the owner's alone, waits on Needs you with what its PR holds, and the owner's own Approve lets it through.
#[test]
fn merge_gates_are_the_owners_alone_and_show_what_their_pr_holds() {
    let mut env = quiet_council("gate-owner-only");
    env.start_session("s1");
    env.as_(&human(), |tx, ctx| ops::grant::give(tx, ctx, None));
    let w = env.work("Invoices");
    sync(&mut env, &w, "1234567abcd", "SUCCESS");
    let d = gate(&mut env, &w);
    let set = |env: &mut Env, v: &str| {
        let v = v.to_string();
        env.as_(&human(), move |tx, ctx| ops::settings::set(tx, ctx, ops::settings::GATES_OWNER_ONLY, Some(&v), None));
    };
    let check = |env: &mut Env| {
        let (cfg, now, w) = (env.cfg.clone(), env.now(), w.clone());
        env.db
            .read(|r| {
                let ctx = human().resolve(r, &cfg, now, Source::Cli)?;
                ops::gate::check(r, &ctx, Some(&w), Some(PR), GateFor::Merge)
            })
            .unwrap()
            .ok
    };
    // The flow before D-1023: an agent passes it under the grant, saying why.
    set(&mut env, "off");
    let how = ops::decide::How { relayed: false, context: Some("owner rule R-1".into()) };
    env.as_(&session("s1"), |tx, ctx| ops::decide::answer_with(tx, ctx, &d.id, "Approve", &how)).unwrap();
    assert!(check(&mut env), "passed by an agent while the setting is off");
    // Owner-only: that answer no longer lets the merge through, and the gate waits on the owner with its PR's facts.
    set(&mut env, "on");
    assert!(!check(&mut env), "an agent's yes holds the merge");
    let needs = home(&mut env).needs_me.decisions;
    assert!(needs.iter().any(|r| r.decision.id == d.id), "it waits on Needs you");
    let (cfg, now) = (env.cfg.clone(), env.now());
    let card = env
        .db
        .read(|r| {
            let ctx = human().resolve(r, &cfg, now, Source::Cli)?;
            ops::cockpit::card_for(r, &ctx, &d.id)
        })
        .unwrap();
    let g = card.gate.expect("a gate card");
    assert_eq!((g.pr_title.as_deref(), g.ci.as_str()), (Some("feat: invoices"), "green"));
    assert_eq!(g.matched, vec!["src/lib/payments/invoice.ts"]);
    assert!(g.passed_by.is_some(), "it says who passed it before");
    assert_eq!(card.descriptions, vec![ops::ask_card::GATE_APPROVE, ops::ask_card::GATE_HOLD]);
    assert!(card.headline.starts_with("Approve the billing change in ") && card.headline.ends_with("#560: feat: invoices?"), "{}", card.headline);
    // The owner's own Approve passes it.
    env.as_(&human(), |tx, ctx| ops::decide::answer_with(tx, ctx, &d.id, "Approve", &Default::default())).unwrap();
    assert!(check(&mut env), "the owner's yes passes it");
    assert!(!home(&mut env).needs_me.decisions.iter().any(|r| r.decision.id == d.id));
}
