//! Needs you: computed from loom's state, one row per thing the owner can act on now, in plain words, sorted by what
//! it blocks, each with its buttons.

mod common;

use common::*;
use loom::domain::input::{DecisionAsk, EvidenceAdd, WorkCreate};
use loom::domain::model::*;
use loom::domain::ops;
use loom::domain::ops::needs_you::{self, NeedsYou, Row, RowKind, RowState, Stakes};
use loom::domain::ops::prompt_answer::{self, Answered};
use loom::gh::node::Response;
use serde_json::json;

const PRS: &str = "https://github.com/acme/acme-app/pull";
const HEAD: &str = "1234567abcd";

/// One open PR of the owner's as a sync reads it: green at `HEAD`, on `branch` into `base`, with `body`.
struct Pull<'a> {
    number: u32,
    work: &'a str,
    branch: String,
    base: &'a str,
    body: &'a str,
    state: &'a str,
    /// The head's checks: SUCCESS or PENDING.
    ci: &'a str,
}

impl<'a> Pull<'a> {
    fn new(number: u32, work: &'a str) -> Pull<'a> {
        let branch = format!("{}-change-{number}", work.to_lowercase());
        Pull { number, work, branch, base: "main", body: "", state: "OPEN", ci: "SUCCESS" }
    }

    fn url(&self) -> String {
        format!("{PRS}/{}", self.number)
    }
}

fn sync(env: &mut Env, p: &Pull) {
    env.advance(1);
    let at = env.now().to_string();
    let merged = p.state == "MERGED";
    let (status, conclusion) = match p.ci {
        "SUCCESS" => ("COMPLETED", json!("SUCCESS")),
        _ => ("IN_PROGRESS", json!(null)),
    };
    let check = json!({"name": "build", "status": status, "conclusion": conclusion, "detailsUrl": "https://ci.example/ok",
        "steps": {"totalCount": 4}, "annotations": {"nodes": []}, "checkSuite": {"app": {"slug": "github-actions"}}});
    let rollup = json!({"state": p.ci, "contexts": {"nodes": [check], "pageInfo": {"hasNextPage": false}}});
    let body = if p.body.is_empty() { format!("Work: {}", p.work) } else { format!("Work: {}\n\n{}", p.work, p.body) };
    let node = json!({
        "repository": {"nameWithOwner": "acme/acme-app", "databaseId": 101},
        "id": format!("PR_{}", p.number), "baseRefOid": "ba5e0000",
        "number": p.number, "title": format!("change {}", p.number), "url": p.url(), "state": p.state,
        "isDraft": false, "createdAt": "2026-11-03T09:00:00Z",
        "mergedAt": if merged { json!(at) } else { json!(null) },
        "closedAt": if p.state == "OPEN" { json!(null) } else { json!(at) }, "body": body,
        "headRefName": p.branch, "headRefOid": HEAD, "baseRefName": p.base,
        "author": {"login": "owner-login", "__typename": "User"},
        "mergeCommit": if merged { json!({"oid": "m3rg3d0000"}) } else { json!(null) }, "reviewDecision": null,
        "reviews": {"nodes": []},
        "commits": {"nodes": [{"commit": {"oid": HEAD, "tree": {"oid": "7ree"}, "statusCheckRollup": rollup}}]},
        "reviewRequests": {"nodes": []}, "closingIssuesReferences": {"nodes": []},
        "files": {"nodes": [{"path": "src/export.rs", "changeType": "MODIFIED"}]},
        "baseRef": {"branchProtectionRule": null}, "restarts": {"nodes": []},
        "updatedAt": at, "changedFiles": 1
    });
    let resp: Response = serde_json::from_value(json!({"data": {"open": {"nodes": [node]}}})).unwrap();
    let at = env.now();
    let renames = loom::gh::sync::prefetch(&env.cfg.gh, &env.cfg.me.logins(), &resp, at);
    let url = p.url();
    env.as_(&human(), |tx, ctx| loom::gh::sync::apply(tx, ctx, &resp, &renames, at, Some(&url)));
    // The body as the thread sync stores it.
    let t = GhThread {
        id: format!("body:{url}"),
        work_id: Some(p.work.into()),
        parent: url.clone(),
        kind: ThreadKind::PrBody,
        author: Some("owner-login".into()),
        body_md: body,
        state: None,
        path: None,
        line: None,
        url: Some(url),
        created_at: at,
        updated_at: at,
        synced_at: at,
    };
    env.as_(&human(), |tx, _| tx.upsert_thread(&t));
}

/// A PR ready for the owner to merge: synced green with an independent review of its head.
fn ready(env: &mut Env, p: &Pull) -> String {
    sync(env, p);
    let review = EvidenceAdd {
        work_id: p.work.into(),
        kind: EvidenceKind::Review,
        proof_n: None,
        revision: Some(HEAD.into()),
        reference: Some(p.url()),
        body_md: "two reviewers, no findings".into(),
        ok: true,
        flags: Vec::new(),
    };
    env.as_(&session("s9"), |tx, ctx| ops::evidence::add(tx, ctx, &review));
    p.url()
}

fn ask(env: &mut Env, what: &str, unblocks: &str, work: Option<&str>, gate: Option<GateFor>) -> String {
    let input = DecisionAsk {
        kind: if gate.is_some() { DecisionKind::Approval } else { DecisionKind::Decision },
        what: what.into(),
        ask: format!("{what}?"),
        unblocks: unblocks.into(),
        options: vec!["Approve".into(), "Hold".into()],
        gate_for: gate,
        work_id: work.map(str::to_string),
    };
    env.as_(&session("s1"), |tx, ctx| ops::decide::ask(tx, ctx, &input)).id
}

fn list(env: &mut Env) -> NeedsYou {
    let (cfg, now) = (env.cfg.clone(), env.now());
    env.db_read(|r| needs_you::list(r, &cfg, now))
}

fn row(list: &NeedsYou, id: &str) -> Row {
    list.flat().find(|r| r.id == id).cloned().unwrap_or_else(|| panic!("no row {id} in {list:?}"))
}

fn top_ids(list: &NeedsYou) -> Vec<String> {
    list.rows.iter().map(|r| r.id.clone()).collect()
}

fn typed(env: &mut Env, prompt: &str) -> Vec<Answered> {
    let mut out = Vec::new();
    for a in prompt_answer::attempts(prompt) {
        let r = env.try_as(&session("s1"), Source::Hook, |tx, ctx| prompt_answer::record(tx, ctx, "s1", &a));
        out.extend(r.unwrap());
    }
    out
}

/// A gate answered in chat shows as answered, waiting for Touch ID, never as unanswered; a typed answer to an
/// ordinary decision takes its row off at once.
#[test]
fn an_answer_typed_in_chat_takes_the_row_off_or_asks_to_confirm_a_gate() {
    let mut env = Env::new("needs-chat");
    env.start_session("s1");
    let w = env.work("Billing export");
    let gate = ask(
        &mut env,
        "Release the billing export",
        "billing can go out to customers",
        Some(&w),
        Some(GateFor::Release),
    );
    let plain = ask(&mut env, "Pick the export file name", "the export job can be named", Some(&w), None);
    let got = typed(&mut env, &format!("approve {gate}\n{plain} Approve"));
    assert!(matches!(&got[0], Answered::Confirm { answer, .. } if answer == "Approve"), "{got:?}");
    let now = list(&mut env);
    assert!(now.flat().all(|r| r.id != plain), "the typed answer took its row off");
    let g = row(&now, &gate);
    assert_eq!(g.state, RowState::Confirm);
    assert_eq!(g.chat_answer.as_deref(), Some("Approve"));
    assert!(g.actions[0].label.contains("Confirm") && g.actions[0].touch_id, "{:?}", g.actions);
    assert_eq!(env.db_decision(&gate).state, DecisionState::Open, "typing never passes the gate itself");
}

/// A merge row says what the PR does, from its body's first lines; an agent's ask whose why is ids and links is
/// refused.
#[test]
fn a_merge_row_says_what_it_does_and_an_ask_without_an_effect_is_refused() {
    let mut env = Env::new("needs-effect");
    env.start_session("s1");
    let w = env.work("Invoice export");
    let p = Pull { body: "Adds the invoice export finance asked for.\n\nMore detail.", ..Pull::new(560, &w) };
    ready(&mut env, &p);
    let m = row(&list(&mut env), "app#560");
    assert_eq!(m.kind, RowKind::Merge);
    assert_eq!(m.unblocks, "Adds the invoice export finance asked for.");
    assert!(!m.if_waits.is_empty(), "{m:?}");

    let input = DecisionAsk {
        kind: DecisionKind::Decision,
        what: format!("From s1, {w}: which name?"),
        ask: "Which file name?".into(),
        unblocks: format!("{w} merge ({PRS}/560)"),
        options: vec!["a".into(), "b".into()],
        gate_for: None,
        work_id: Some(w.clone()),
    };
    let extra = ops::decide::AskContext {
        situation: Some("both names work".into()),
        does: vec!["names it a".into(), "names it b".into()],
        critical: Some("it is shown to customers".into()),
        ..Default::default()
    };
    let refused =
        env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::decide::ask_owner(tx, ctx, &input, &extra)).err();
    assert!(refused.is_some_and(|e| e.message.contains("names no effect")), "an id and a link say nothing");
}

/// A merge row carries a Merge button that runs the core merge, with Touch ID; nothing tells the owner to type a
/// command.
#[test]
fn a_merge_row_has_a_button_and_no_command() {
    let mut env = Env::new("needs-button");
    env.start_session("s1");
    let w = env.work("Invoice export");
    let url = ready(&mut env, &Pull::new(560, &w));
    let m = row(&list(&mut env), "app#560");
    assert_eq!(m.actions.len(), 1);
    let merge = &m.actions[0];
    assert_eq!((merge.label.as_str(), merge.op.as_str(), merge.touch_id), ("Merge", "needs_you.merge", true));
    assert_eq!(merge.args, json!({"pr": url, "head": HEAD}));
    let text = serde_json::to_string(&m).unwrap();
    assert!(!text.contains("loom pr merge") && !text.contains('`'), "{text}");
}

/// A PR stacked on another, or whose item comes after the other's, sits under it: it can only go second.
#[test]
fn a_pr_that_must_go_second_sits_under_the_first() {
    let mut env = Env::new("needs-order-prs");
    env.start_session("s1");
    let first = env.work("Schema change");
    let second = env.work("Use the new column");
    let one = Pull::new(560, &first);
    let stacked_on = one.branch.clone();
    let two = Pull { base: &stacked_on, ..Pull::new(561, &second) };
    ready(&mut env, &one);
    ready(&mut env, &two);
    let now = list(&mut env);
    assert_eq!(top_ids(&now), vec!["app#560"], "{now:?}");
    let under = &now.rows[0].under;
    assert_eq!(under.len(), 1);
    assert_eq!((under[0].id.as_str(), under[0].after.as_deref()), ("app#561", Some("app#560")));

    let third = env.work("Backfill the column");
    env.as_(&human(), |tx, ctx| ops::work::order(tx, ctx, &third, Some(&first)));
    ready(&mut env, &Pull::new(562, &third));
    let now = list(&mut env);
    assert!(now.rows[0].under.iter().any(|r| r.id == "app#562"), "ordered after the first: {now:?}");
}

/// A PR or a decision on hold says so with its reason and has no button; taking the hold off makes it ready.
#[test]
fn a_row_on_hold_is_never_ready() {
    let mut env = Env::new("needs-hold");
    env.start_session("s1");
    let w = env.work("Invoice export");
    let url = ready(&mut env, &Pull::new(560, &w));
    let d = ask(&mut env, "Pick the export file name", "the export job can be named", Some(&w), None);
    env.as_(&session("s1"), |tx, ctx| needs_you::set_hold(tx, ctx, &url, true, Some("waits for the QA rerun")));
    env.as_(&human(), |tx, ctx| needs_you::set_hold(tx, ctx, &d, true, Some("finance is choosing")));
    let now = list(&mut env);
    for id in ["app#560", d.as_str()] {
        let r = row(&now, id);
        assert_eq!(r.state, RowState::OnHold, "{r:?}");
        assert!(r.actions.is_empty() && r.hold.is_some(), "{r:?}");
    }
    assert_eq!(row(&now, "app#560").hold.as_deref(), Some("waits for the QA rerun"));
    assert_eq!(now.on_hold, 2);
    let refused = env.try_as(&session("s1"), Source::Cli, |tx, ctx| needs_you::set_hold(tx, ctx, &url, true, None));
    assert!(refused.is_err(), "a hold needs its reason");

    env.as_(&session("s1"), |tx, ctx| needs_you::set_hold(tx, ctx, &url, false, None));
    let m = row(&list(&mut env), "app#560");
    assert_eq!((m.state, m.actions.len()), (RowState::Ready, 1));
}

/// Every ready PR the owner merges gets a row with nobody asking, and every open decision is on the list and in the
/// hook's text.
#[test]
fn every_ready_pr_and_open_decision_has_a_row() {
    let mut env = Env::new("needs-complete");
    env.start_session("s1");
    let (a, b) = (env.work("Export one"), env.work("Export two"));
    ready(&mut env, &Pull::new(560, &a));
    ready(&mut env, &Pull::new(561, &b));
    let d1 = ask(&mut env, "Pick the export file name", "the export job can be named", Some(&a), None);
    let d2 = ask(&mut env, "Pick the export folder", "the export job knows where to write", None, None);
    let now = list(&mut env);
    let ids: Vec<String> = now.flat().map(|r| r.id.clone()).collect();
    for want in ["app#560", "app#561", d1.as_str(), d2.as_str()] {
        assert!(ids.iter().any(|i| i == want), "{want} missing from {ids:?}");
    }
    let text = needs_you::block(&now, needs_you::BLOCK_CAP);
    for want in ["app#560", "app#561", d1.as_str(), d2.as_str()] {
        assert!(text.contains(&format!("[{want}]")), "{want} missing from {text}");
    }
    assert_eq!(ids.iter().filter(|i| i.as_str() == "app#560").count(), 1, "loom's own Ready line is no second row");
}

/// A one-minute ask that blocks a prod security update comes before an older look at a UI from another lane.
#[test]
fn what_blocks_prod_and_security_comes_first() {
    let mut env = Env::new("needs-stakes");
    env.start_session("s1");
    let look = env.work("Settings page colours");
    let edit = env.work("Rotate the signing key file");
    let update = env.work_with(WorkCreate {
        title: "Prod security update for the session cookie".into(),
        blocked_by: vec![edit.clone()],
        ..Default::default()
    });
    // The look holds up more items than the edit does: stakes still come first.
    for title in ["Settings dark mode", "Settings spacing"] {
        env.work_with(WorkCreate { title: title.into(), blocked_by: vec![look.clone()], ..Default::default() });
    }
    let ui = ask(&mut env, "Approve the settings colours", "the settings page can ship", Some(&look), None);
    env.advance(5);
    let quick = ask(&mut env, "Approve the key file edit", "the key file edit can land", Some(&edit), None);
    let now = list(&mut env);
    assert_eq!(top_ids(&now), vec![quick.clone(), ui.clone()], "{now:?}");
    let q = row(&now, &quick);
    assert_eq!(q.stakes, Stakes::Prod);
    assert!(q.waiting.items.contains(&update), "{q:?}");
    assert!(q.if_waits.contains(&update), "{}", q.if_waits);
}

/// More waiting comes first among equal stakes; then the quicker one; held rows go last.
#[test]
fn rows_sort_by_what_waits_on_them() {
    let mut env = Env::new("needs-weight");
    env.start_session("s1");
    let lone = env.work("Docs wording");
    let hub = env.work("Shared parser");
    for title in ["Parser user one", "Parser user two"] {
        env.work_with(WorkCreate { title: title.into(), blocked_by: vec![hub.clone()], ..Default::default() });
    }
    let small = ask(&mut env, "Approve the docs wording", "the docs page can ship", Some(&lone), None);
    let big = ask(&mut env, "Approve the parser design", "the parser can be built", Some(&hub), None);
    let none = ask(&mut env, "Approve the footer link", "the footer can ship", None, None);
    let now = list(&mut env);
    assert_eq!(top_ids(&now), vec![big.clone(), small.clone(), none.clone()], "{now:?}");
    env.as_(&human(), |tx, ctx| needs_you::set_hold(tx, ctx, &big, true, Some("waits on the vendor")));
    let now = list(&mut env);
    assert_eq!(top_ids(&now), vec![small, none, big], "held last: {now:?}");
}

/// A row about a PR that merged or closed, or whose time passed, closes itself with a note.
#[test]
fn stale_rows_close_themselves_with_a_note() {
    let mut env = Env::new("needs-stale");
    env.start_session("s1");
    let w = env.work("Invoice export");
    let p = Pull::new(560, &w);
    ready(&mut env, &p);
    let about_pr = ask(&mut env, "Merge app#560 first?", "the export goes out today", Some(&w), None);
    let timed = env.as_(&human(), |tx, ctx| {
        let input = DecisionAsk {
            kind: DecisionKind::Decision,
            what: "Approve the 18:00 deploy window".into(),
            ask: "Deploy at 18:00?".into(),
            unblocks: "the evening deploy".into(),
            options: vec!["Yes".into(), "No".into()],
            gate_for: None,
            work_id: None,
        };
        let extra = ops::decide::AskContext {
            until: Some(ctx.now.plus(std::time::Duration::from_secs(3600))),
            ..Default::default()
        };
        ops::decide::ask_owner(tx, ctx, &input, &extra)
    });
    let timed = match timed {
        ops::decide::Asked::New(d) => d.id,
        _ => panic!("not asked"),
    };
    let kept = ask(&mut env, "Pick the export file name", "the export job can be named", Some(&w), None);

    sync(&mut env, &Pull { state: "MERGED", ..Pull::new(560, &w) });
    let d = env.db_decision(&about_pr);
    assert_eq!(d.state, DecisionState::Dropped, "the merge closed it");
    let note = env.db_read(|r| {
        r.events(&loom::store::EventQuery {
            decision_id: Some(about_pr.clone()),
            kinds: vec!["decision.dropped".into()],
            ..Default::default()
        })
    });
    assert!(note[0].data["reason"].as_str().unwrap().contains("app#560 merged"), "{:?}", note[0].data);
    assert_eq!(env.db_decision(&timed).state, DecisionState::Open);

    env.advance(61);
    let closed = env.as_(&human(), |tx, ctx| needs_you::sweep(tx, ctx));
    assert_eq!(closed.len(), 1, "{closed:?}");
    assert!(closed[0].0 == timed && closed[0].1.contains("time passed"), "{closed:?}");
    assert_eq!(env.db_decision(&kept).state, DecisionState::Open, "a live ask stays");
}

/// The hook text holds only open rows, one line each, at most about 2 KB with a count of the rest; answered
/// decisions never appear.
#[test]
fn the_hook_text_is_small_and_holds_only_open_rows() {
    let mut env = Env::new("needs-cap");
    env.start_session("s1");
    let mut answered = Vec::new();
    for i in 0..90 {
        let d = ask(&mut env, &format!("Old question {i}"), "an old thing could move", None, None);
        env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &d, "Approve"));
        answered.push(d);
    }
    for i in 0..40 {
        ask(
            &mut env,
            &format!("Open question {i} about the export wording"),
            "the export can ship this week",
            None,
            None,
        );
    }
    let now = list(&mut env);
    assert_eq!(now.count, 40);
    let text = needs_you::block(&now, needs_you::BLOCK_CAP);
    assert!(text.len() <= needs_you::BLOCK_CAP, "{} bytes", text.len());
    assert!(text.lines().last().unwrap().ends_with("more on the board"), "{text}");
    let shown = text.lines().filter(|l| l.contains("Open question")).count();
    let more: usize = text.lines().last().unwrap().split_whitespace().nth(1).unwrap().parse().unwrap();
    assert_eq!(shown + more, 40, "{text}");
    assert!(answered.iter().all(|d| !text.contains(&format!("[{d}]"))), "{text}");
}

/// A merge no wait clears (evidence or a review missing) says what is missing and who clears it at once; checks still
/// running are only waited for. Needs you never shows such a PR as ready to merge.
#[test]
fn a_merge_that_waiting_cannot_clear_says_so_at_once() {
    let mut env = Env::new("needs-stuck");
    env.start_session("s1");
    let w = env.work("Invoice export");
    let p = Pull::new(560, &w);
    sync(&mut env, &p);
    let (cfg, url) = (env.cfg.clone(), p.url());
    let readiness = |env: &mut Env| {
        let cfg = cfg.clone();
        let url = url.clone();
        env.db_read(move |r| {
            let pr = r.pr(&url)?.unwrap();
            ops::merge::readiness(r, &cfg, &pr, ops::merge::Merger::Owner, false, false)
        })
    };
    let r = readiness(&mut env);
    assert!(
        !r.ready && r.stuck.iter().any(|m| m.starts_with("the PR's agent clears it: ") && m.contains("review")),
        "{r:?}"
    );
    let asked = ask(&mut env, "Merge app#560 now?", "the export goes out today", Some(&w), None);
    let row = row(&list(&mut env), &asked);
    assert_eq!(row.state, RowState::NotReady, "{row:?}");
    assert!(row.actions.is_empty() && row.missing.iter().any(|m| m.contains("clears it: ")), "{row:?}");
    assert!(list(&mut env).flat().all(|r| r.kind != RowKind::Merge), "no Merge button on a PR that isn't ready");

    ready(&mut env, &Pull { ci: "PENDING", ..Pull::new(560, &w) });
    let r = readiness(&mut env);
    assert!(!r.ready && r.stuck.is_empty(), "running checks clear on their own: {r:?}");
}
