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
use loom::store::Store;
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
    /// The head's checks: SUCCESS, PENDING, or NONE reported yet.
    ci: &'a str,
    opened: &'a str,
}

impl<'a> Pull<'a> {
    fn new(number: u32, work: &'a str) -> Pull<'a> {
        let branch = format!("{}-change-{number}", work.to_lowercase());
        Pull {
            number,
            work,
            branch,
            base: "main",
            body: "",
            state: "OPEN",
            ci: "SUCCESS",
            opened: "2026-11-03T09:00:00Z",
        }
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
    let rollup = match p.ci {
        "NONE" => json!(null),
        state => json!({"state": state, "contexts": {"nodes": [check], "pageInfo": {"hasNextPage": false}}}),
    };
    let body = if p.body.is_empty() { format!("Work: {}", p.work) } else { format!("Work: {}\n\n{}", p.work, p.body) };
    let node = json!({
        "repository": {"nameWithOwner": "acme/acme-app", "databaseId": 101},
        "id": format!("PR_{}", p.number), "baseRefOid": "ba5e0000",
        "number": p.number, "title": format!("change {}", p.number), "url": p.url(), "state": p.state,
        "isDraft": false, "createdAt": p.opened,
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

/// An agent's ask recorded as being about the PR `pr` (`decide ask --pr`).
fn ask_about(env: &mut Env, what: &str, unblocks: &str, work: &str, pr: &str) -> String {
    let input = DecisionAsk {
        kind: DecisionKind::Decision,
        what: what.into(),
        ask: format!("{what}?"),
        unblocks: unblocks.into(),
        options: vec!["Approve".into(), "Hold".into()],
        gate_for: None,
        work_id: Some(work.into()),
    };
    env.as_(&session("s1"), |tx, ctx| ops::decide::ask_with(tx, ctx, &input, json!({"pr": pr}))).id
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
    for (id, subject) in [("app#560", url.as_str()), (d.as_str(), d.as_str())] {
        let r = row(&now, id);
        assert_eq!(r.state, RowState::OnHold, "{r:?}");
        assert!(r.hold.is_some(), "{r:?}");
        let off: Vec<_> = r.actions.iter().map(|a| (a.label.as_str(), a.op.as_str(), a.args.clone())).collect();
        assert_eq!(off, vec![("Off hold", "needs_you.hold", json!({"subject": subject}))], "only the way off hold");
    }
    assert_eq!(row(&now, "app#560").hold.as_deref(), Some("waits for the QA rerun"));
    assert_eq!(now.on_hold, 2);
    let refused = env.try_as(&session("s1"), Source::Cli, |tx, ctx| needs_you::set_hold(tx, ctx, &url, true, None));
    assert!(refused.is_err(), "a hold needs its reason");

    env.as_(&human(), |tx, ctx| needs_you::set_hold(tx, ctx, &url, false, None));
    let m = row(&list(&mut env), "app#560");
    assert_eq!((m.state, m.actions[0].label.as_str()), (RowState::Ready, "Merge"));
}

/// Only the owner holds a release gate or a prod or security ask: an agent can't hide its buttons.
#[test]
fn an_agent_never_holds_a_critical_ask() {
    let mut env = Env::new("needs-hold-owner");
    env.start_session("s1");
    let w = env.work("Billing export");
    let gate =
        ask(&mut env, "Release the billing export", "billing goes out to customers", Some(&w), Some(GateFor::Release));
    let prod = ask(&mut env, "Approve the prod rollback", "the checkout outage ends", None, None);
    for id in [&gate, &prod] {
        let held =
            env.try_as(&session("s1"), Source::Cli, |tx, ctx| needs_you::set_hold(tx, ctx, id, true, Some("later")));
        assert!(held.is_err_and(|e| e.message.contains("only the owner")), "{id}");
    }
    env.as_(&human(), |tx, ctx| needs_you::set_hold(tx, ctx, &gate, true, Some("after the audit")));
    assert_eq!(row(&list(&mut env), &gate).state, RowState::OnHold, "the owner may");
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
    let url = p.url();
    let about_pr = ask_about(&mut env, "Approve the export copy", "the export goes out today", &w, &url);
    let by_words = ask(&mut env, "Merge app#560 first?", &format!("the export goes out today ({url})"), Some(&w), None);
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
    assert_eq!(env.db_decision(&by_words).state, DecisionState::Open, "never closed from its words");

    env.advance(1);
    let after = "app#560 merged and broke prod checkout: roll back the merge or hotfix?";
    let incident = ask(&mut env, after, &format!("checkout works again ({url})"), Some(&w), None);
    let follow_up = ask_about(&mut env, "Roll back app#560?", "checkout works again", &w, &url);
    let closed = env.as_(&human(), |tx, ctx| needs_you::sweep(tx, ctx));
    assert!(closed.iter().all(|(id, _)| *id != incident && *id != follow_up), "asked after the merge: {closed:?}");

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
    let asked = ask_about(&mut env, "Merge app#560 now?", "the export goes out today", &w, &url);
    let row = row(&list(&mut env), &asked);
    assert_eq!(row.state, RowState::NotReady, "{row:?}");
    assert!(row.actions.is_empty() && row.missing.iter().any(|m| m.contains("clears it: ")), "{row:?}");
    assert!(list(&mut env).flat().all(|r| r.kind != RowKind::Merge), "no Merge button on a PR that isn't ready");

    ready(&mut env, &Pull { ci: "PENDING", ..Pull::new(560, &w) });
    let r = readiness(&mut env);
    assert!(!r.ready && r.stuck.is_empty(), "running checks clear on their own: {r:?}");
}

/// A head just pushed, with no checks reported yet, is waited for; only past the grace period does it need someone.
#[test]
fn a_fresh_head_with_no_checks_yet_is_waited_for() {
    let mut env = Env::new("needs-fresh-head");
    env.start_session("s1");
    let w = env.work("Invoice export");
    let opened = env.now().to_string();
    let p = Pull { ci: "NONE", opened: &opened, ..Pull::new(560, &w) };
    ready(&mut env, &p);
    let (cfg, url) = (env.cfg.clone(), p.url());
    let readiness = |env: &mut Env| {
        let (cfg, url) = (cfg.clone(), url.clone());
        env.db_read(move |r| {
            let pr = r.pr(&url)?.unwrap();
            ops::merge::readiness(r, &cfg, &pr, ops::merge::Merger::Owner, false, false)
        })
    };
    let r = readiness(&mut env);
    assert!(!r.ready && r.stuck.is_empty(), "checks register within seconds of a push: {r:?}");
    env.advance(4);
    sync(&mut env, &p);
    let r = readiness(&mut env);
    assert!(r.stuck.iter().any(|m| m.contains("no checks ran")), "past the grace period: {r:?}");
}

/// An agent's ask about a PR that has a Merge row folds into that row: one row per PR.
#[test]
fn an_ask_about_a_ready_pr_folds_into_its_merge_row() {
    let mut env = Env::new("needs-fold");
    env.start_session("s1");
    let w = env.work("Invoice export");
    let url = ready(&mut env, &Pull::new(560, &w));
    let asked = ask_about(&mut env, "Merge app#560 now?", "the export goes out today", &w, &url);
    let now = list(&mut env);
    let rows: Vec<&Row> = now.flat().filter(|r| r.pr_url.as_deref() == Some(url.as_str())).collect();
    assert_eq!(rows.len(), 1, "{now:?}");
    assert_eq!(rows[0].kind, RowKind::Merge);
    assert!(rows[0].folded.iter().any(|f| f.starts_with(&format!("{asked}: "))), "{:?}", rows[0]);

    // The app lists asks from every open decision: the ones this row stands for are named so it shows them once.
    let q = loom::store::DecisionQuery { states: vec![DecisionState::Open], ..Default::default() };
    let open = env.db_read(|r| r.decisions(&q));
    let line = open.iter().find(|d| d.what.starts_with("Ready to merge")).expect("loom's own Ready line");
    assert!(now.hidden.contains(&line.id) && now.hidden.contains(&asked), "{:?}", now.hidden);

    // A gate keeps its own row and buttons: it outlives the merge.
    let input = DecisionAsk {
        kind: DecisionKind::Approval,
        what: "Release the export to customers".into(),
        ask: "Release it?".into(),
        unblocks: "customers get the export".into(),
        options: vec!["Approve".into(), "Hold".into()],
        gate_for: Some(GateFor::Release),
        work_id: Some(w.clone()),
    };
    let gate = env.as_(&session("s1"), |tx, ctx| ops::decide::ask_with(tx, ctx, &input, json!({"pr": url}))).id;
    let now = list(&mut env);
    assert!(!now.hidden.contains(&gate) && row(&now, &gate).kind == RowKind::Gate, "{now:?}");
}

/// A ready PR that must go after another still open shows what it waits for and no Merge button, even when the
/// first has no row.
#[test]
fn a_pr_after_an_unready_one_never_offers_merge() {
    let mut env = Env::new("needs-prereq");
    env.start_session("s1");
    let first = env.work("Schema change");
    let second = env.work("Use the new column");
    let one = Pull::new(560, &first);
    sync(&mut env, &one);
    let stacked_on = one.branch.clone();
    ready(&mut env, &Pull { base: &stacked_on, ..Pull::new(561, &second) });
    let body = "Reads the new column.\nNeeds: app#560";
    ready(&mut env, &Pull { body, ..Pull::new(562, &second) });
    let now = list(&mut env);
    assert!(now.flat().all(|r| r.id != "app#560"), "the first isn't ready: {now:?}");
    for id in ["app#561", "app#562"] {
        let r = row(&now, id);
        assert_eq!(r.state, RowState::NotReady, "{r:?}");
        assert!(r.actions.is_empty() && r.missing.iter().any(|m| m.starts_with("after app#560")), "{r:?}");
    }
    assert_eq!(row(&now, "app#562").unblocks, "Reads the new column.", "a Needs: line is no effect");

    // What orders a release, a branch work merges into, and a merged item hold no merge back.
    let third = env.work("Show the column");
    ready(&mut env, &Pull { body: "Shows the column.\nDeploy after: app#560", ..Pull::new(563, &third) });
    sync(&mut env, &Pull { branch: "release".into(), ..Pull::new(564, &third) });
    ready(&mut env, &Pull { base: "release", ..Pull::new(565, &third) });
    let now = list(&mut env);
    for id in ["app#563", "app#565"] {
        let r = row(&now, id);
        assert_eq!((r.state, r.actions[0].label.as_str()), (RowState::Ready, "Merge"), "{r:?}");
    }
    sync(&mut env, &Pull { state: "MERGED", ..Pull::new(560, &first) });
    let r = row(&list(&mut env), "app#562");
    assert_eq!(r.state, RowState::Ready, "its Needs: PR merged: {r:?}");
}

/// The Merge button confirms only a ready row at exactly the head it showed; a merge in flight hides the button.
#[test]
fn the_merge_button_pins_the_head_it_showed() {
    let mut env = Env::new("needs-merge-words");
    env.start_session("s1");
    let w = env.work("Invoice export");
    let url = ready(&mut env, &Pull::new(560, &w));
    let words = |env: &mut Env, head: &str| {
        let (cfg, now, url, head) = (env.cfg.clone(), env.now(), url.clone(), head.to_string());
        env.db.read(move |r| needs_you::merge_words(r, &cfg, now, &url, &head))
    };
    let said = words(&mut env, HEAD).unwrap();
    assert!(said.starts_with("Merge app#560 (change 560) at 1234567 into main"), "{said}");
    for head in ["", "89abcdef0123"] {
        let e = words(&mut env, head).unwrap_err();
        assert!(e.message.contains("moved since Needs you showed it"), "{head}: {}", e.message);
    }
    env.as_(&human(), |tx, ctx| needs_you::set_hold(tx, ctx, &url, true, Some("waits for QA")));
    assert!(words(&mut env, HEAD).unwrap_err().message.contains("on hold"));
    env.as_(&human(), |tx, ctx| needs_you::set_hold(tx, ctx, &url, false, None));

    let mut now = list(&mut env);
    let runs = [(url.clone(), needs_you::MergeRun { running: true, said: "merging…".into() })].into();
    now.show_merges(&runs);
    let m = row(&now, "app#560");
    assert!(m.actions.is_empty() && m.progress.as_deref() == Some("merging…"), "{m:?}");
}

/// The live asks' shapes (names made neutral), asked by session s1, named Kai: fixture id to decision id.
fn live_asks(env: &mut Env) -> std::collections::BTreeMap<String, String> {
    env.as_(&session("s1"), |tx, ctx| ops::claim::name_session(tx, ctx, None, "Kai"));
    let raw = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures/needs_you/live-asks.json"));
    let shapes: Vec<serde_json::Value> = serde_json::from_str(&raw.unwrap()).unwrap();
    let mut ids = std::collections::BTreeMap::new();
    for s in shapes {
        let text = |k: &str| s[k].as_str().unwrap_or_default().to_string();
        let input = DecisionAsk {
            kind: serde_json::from_value(s["kind"].clone()).unwrap(),
            what: text("what"),
            ask: text("ask"),
            unblocks: text("unblocks"),
            options: serde_json::from_value(s["options"].clone()).unwrap(),
            gate_for: serde_json::from_value(s["gate_for"].clone()).unwrap(),
            work_id: None,
        };
        env.advance(1);
        let d = env.as_(&session("s1"), |tx, ctx| ops::decide::ask_with(tx, ctx, &input, json!({})));
        ids.insert(text("id"), d.id);
    }
    ids
}

/// Asks about the same PR or the same release tag arrive as one row, the others inside it; asks whose words only
/// read alike stay apart.
#[test]
fn asks_fold_by_the_tag_pr_or_item_they_name_never_by_words() {
    let mut env = Env::new("needs-subject");
    env.start_session("s1");
    let ids = live_asks(&mut env);
    let now = list(&mut env);
    let top = |id: &str| now.rows.iter().find(|r| r.id == ids[id]).cloned();
    let pr = top("pr-gate-1").expect("the first ask about app#335 is a top row");
    assert_eq!(pr.same.iter().map(|r| r.id.clone()).collect::<Vec<_>>(), vec![ids["pr-gate-2"].clone()]);
    let tag = top("tag-gate-1").expect("the first ask about mon.v0.1.9 is a top row");
    assert_eq!(tag.same.iter().map(|r| r.id.clone()).collect::<Vec<_>>(), vec![ids["tag-gate-2"].clone()]);
    assert!(tag.subjects.contains(&"tag:mon.v0.1.9".to_string()), "{:?}", tag.subjects);
    assert!(top("alike").is_some_and(|r| r.same.is_empty()), "alike words are no subject");
    assert_eq!(now.count, 6, "a folded row still counts: {now:?}");
}

/// Real questions are Decide, chores are Do (Done, Remind me, Can't), merges and gates are Approve; the counts say
/// so.
#[test]
fn rows_come_in_decide_do_and_approve() {
    let mut env = Env::new("needs-sections");
    env.start_session("s1");
    let ids = live_asks(&mut env);
    let w = env.work("Invoice export");
    ready(&mut env, &Pull::new(560, &w));
    let now = list(&mut env);
    let chore = row(&now, &ids["chore"]);
    assert_eq!(chore.section, needs_you::Section::Do);
    let labels: Vec<&str> = chore.actions.iter().map(|a| a.label.as_str()).collect();
    assert_eq!(labels, vec!["Done", "Remind me", "Can't"]);
    assert_eq!(row(&now, &ids["alike"]).section, needs_you::Section::Decide);
    assert_eq!(row(&now, &ids["pr-gate-1"]).section, needs_you::Section::Approve);
    assert_eq!(row(&now, "app#560").section, needs_you::Section::Approve);
    assert_eq!((now.sections.decide, now.sections.chores, now.sections.approve), (1, 1, 5), "{:?}", now.sections);
}

/// Remind me takes a chore off Needs you until its time, then it is back.
#[test]
fn remind_me_hides_a_chore_until_then() {
    let mut env = Env::new("needs-remind");
    env.start_session("s1");
    let ids = live_asks(&mut env);
    let chore = ids["chore"].clone();
    env.as_(&human(), |tx, ctx| needs_you::remind(tx, ctx, &chore, 3));
    let now = list(&mut env);
    assert!(now.flat().all(|r| r.id != chore) && now.hidden.contains(&chore), "{now:?}");
    assert_eq!((now.later, now.count), (1, 5));
    env.advance(181);
    assert!(list(&mut env).flat().any(|r| r.id == chore), "back once its time came");
}

/// One button merges every ready PR, or approves one asker's gates, covering exactly the rows listed at the heads
/// shown: a moved head or a held gate stops the whole batch.
#[test]
fn a_bulk_button_covers_exactly_its_rows() {
    let mut env = Env::new("needs-bulk");
    env.start_session("s1");
    let ids = live_asks(&mut env);
    let (a, b) = (env.work("Export one"), env.work("Export two"));
    ready(&mut env, &Pull::new(560, &a));
    ready(&mut env, &Pull::new(561, &b));
    let now = list(&mut env);
    let merge = now.bulk.iter().find(|b| b.kind == needs_you::BulkKind::Merge).expect("a bulk merge");
    assert_eq!(merge.label, "Merge 2 ready PRs");
    assert!(merge.items.iter().all(|i| i.head.as_deref() == Some(HEAD)), "{merge:?}");
    let approve = now.bulk.iter().find(|b| b.kind == needs_you::BulkKind::Approve).expect("a bulk approval");
    assert_eq!(approve.label, "Approve Kai's 4 gates");

    let (cfg, at) = (env.cfg.clone(), env.now());
    let check = |env: &mut Env, kind: needs_you::BulkKind, items: &[needs_you::BulkItem]| {
        env.db_read(|r| Ok(needs_you::batch_words(r, &cfg, at, kind, items)))
    };
    let batch = check(&mut env, needs_you::BulkKind::Approve, &approve.items).unwrap();
    assert_eq!(batch.gates.len(), 4);
    assert_eq!(batch.act, loom::owner::Act::Prod, "a prod gate's approval is critical");
    for item in &approve.items {
        assert!(batch.words.contains(&format!("- {} ", item.id)), "{} has its own line: {}", item.id, batch.words);
    }
    assert_eq!(batch.words.lines().count(), 1 + approve.items.len(), "a header and one line a gate: {}", batch.words);
    assert!(approve.items.iter().all(|i| i.subject.is_some() && !i.what.is_empty()), "{approve:?}");
    let merged = check(&mut env, needs_you::BulkKind::Merge, &merge.items).unwrap();
    for item in &merge.items {
        let number = item.id.rsplit('/').next().unwrap();
        assert!(merged.words.contains(&format!("#{number} into main at 1234567")), "{}", merged.words);
    }
    assert!(merged.act.critical() && batch.act.critical(), "a batch always takes the system check");
    let moved: Vec<needs_you::BulkItem> = merge
        .items
        .iter()
        .cloned()
        .map(|mut i| {
            i.head = Some("0ther".into());
            i
        })
        .collect();
    assert!(check(&mut env, needs_you::BulkKind::Merge, &moved).is_err(), "a moved head stops it all");
    let twice = vec![merge.items[0].clone(), merge.items[0].clone()];
    assert!(check(&mut env, needs_you::BulkKind::Merge, &twice).is_err(), "each row once");
    let held = ids["tag-gate-2"].clone();
    env.as_(&human(), |tx, ctx| needs_you::set_hold(tx, ctx, &held, true, Some("waits on the vendor")));
    let left = check(&mut env, needs_you::BulkKind::Approve, &approve.items).unwrap();
    assert_eq!(left.gates.len(), 3, "a held gate is left out, the rest go: {}", left.words);
    assert!(left.gates.iter().all(|g| g.id != held), "{}", left.words);
    assert!(left.words.ends_with(&format!("Left out, no longer ready: {held} (on hold)")), "named: {}", left.words);
    for id in approve.items.iter().map(|i| i.id.clone()).filter(|id| *id != held) {
        env.as_(&human(), |tx, ctx| needs_you::set_hold(tx, ctx, &id, true, Some("not yet")));
    }
    assert!(check(&mut env, needs_you::BulkKind::Approve, &approve.items).is_err(), "nothing left, nothing done");
}

/// Gates from more than one asker get one more button covering them all, with one Touch ID whose words list every
/// gate.
#[test]
fn one_button_approves_every_ready_gate_across_askers() {
    let mut env = Env::new("needs-bulk-all");
    env.start_session("s1");
    live_asks(&mut env);
    env.start_session("s2");
    env.as_(&session("s2"), |tx, ctx| ops::claim::name_session(tx, ctx, None, "Shiro"));
    let input = DecisionAsk {
        kind: DecisionKind::Decision,
        what: "From Shiro (api#77): rate limits on the public API".into(),
        ask: "May I release api.v2.3.0 to prod?".into(),
        unblocks: "Without it, the public API keeps taking unlimited calls".into(),
        options: vec!["Approve".into(), "Not yet".into()],
        gate_for: Some(serde_json::from_value(json!("prod")).unwrap()),
        work_id: None,
    };
    env.advance(1);
    let shiro = env.as_(&session("s2"), |tx, ctx| ops::decide::ask_with(tx, ctx, &input, json!({}))).id;
    let now = list(&mut env);
    let labels: Vec<&str> = now.bulk.iter().map(|b| b.label.as_str()).collect();
    assert!(labels.contains(&"Approve Kai's 4 gates") && labels.contains(&"Approve all 5 gates"), "{labels:?}");
    let all = now.bulk.iter().find(|b| b.label == "Approve all 5 gates").unwrap();
    assert!(all.items.iter().any(|i| i.id == shiro), "a lone asker's gate is in it: {all:?}");
    let (cfg, at) = (env.cfg.clone(), env.now());
    let batch = env.db_read(|r| needs_you::batch_words(r, &cfg, at, needs_you::BulkKind::Approve, &all.items));
    assert_eq!(batch.gates.len(), 5);
    for item in &all.items {
        assert!(batch.words.contains(&format!("- {} ", item.id)), "{} is named: {}", item.id, batch.words);
    }
}

/// The owner never types: a command ask, a pasted `!` script or a backticked command is refused, a script becomes a
/// Run button with Touch ID pinned to its contents, and a time of day needs `--until`.
#[cfg(unix)]
#[test]
fn asks_the_owner_would_type_are_refused_and_scripts_become_run_buttons() {
    let mut env = Env::new("needs-typed");
    env.start_session("s1");
    let w = env.work("Docs site move");
    let ask_with = |env: &mut Env, kind: DecisionKind, ask: &str, extra: ops::decide::AskContext| {
        let input = DecisionAsk {
            kind,
            what: format!("From s1, {w}: move the docs site"),
            ask: ask.into(),
            unblocks: "the docs site can leave the old host".into(),
            options: if kind == DecisionKind::Task { vec![] } else { vec!["Yes".into(), "Not yet".into()] },
            gate_for: None,
            work_id: Some(w.clone()),
        };
        let extra = ops::decide::AskContext {
            situation: Some("the new host is ready".into()),
            does: if kind == DecisionKind::Task { vec![] } else { vec!["moves it".into(), "keeps it".into()] },
            critical: Some("it changes a public site".into()),
            why_not_agent: Some("the switch needs the owner's account at the host, which agents never hold".into()),
            alternatives: Some("keeping the old host, which costs more each month and is slower".into()),
            ..extra
        };
        env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::decide::ask_owner(tx, ctx, &input, &extra))
    };
    let refused = |r: loom::error::Result<ops::decide::Asked>, says: &str| match r {
        Err(e) => assert!(e.message.contains(says), "{}", e.message),
        Ok(_) => panic!("asked: {says}"),
    };
    let paste = "Please paste this in the chat: ! /tmp/docs-switch.sh switch";
    refused(ask_with(&mut env, DecisionKind::Decision, paste, Default::default()), "never types");
    let cmd = "Then push it: `git push origin main`";
    refused(ask_with(&mut env, DecisionKind::Decision, cmd, Default::default()), "never types");
    refused(ask_with(&mut env, DecisionKind::Command, "Rotate the key", Default::default()), "never types");
    let at = "May I switch it after the check at 10:00?";
    refused(ask_with(&mut env, DecisionKind::Decision, at, Default::default()), "--until");
    let soon = env.now().plus(std::time::Duration::from_secs(3600));
    let until = ops::decide::AskContext { until: Some(soon), ..Default::default() };
    assert!(ask_with(&mut env, DecisionKind::Decision, at, until).is_ok(), "with --until it is asked");

    let script = env.dir.join("docs-switch.sh");
    std::fs::write(&script, "#!/bin/sh\necho switched\n").unwrap();
    let run = |dir: &std::path::Path| ops::decide::AskContext {
        run: Some(script.display().to_string()),
        run_cwd: Some(dir.display().to_string()),
        ..Default::default()
    };
    let dir = env.dir.clone();
    let not_task = ask_with(&mut env, DecisionKind::Decision, "May I switch the docs host now?", run(&dir));
    refused(not_task, "--kind task");
    let asked =
        ask_with(&mut env, DecisionKind::Task, "Switch the docs host with the script below", run(&dir)).unwrap();
    let id = match asked {
        ops::decide::Asked::New(d) => d.id,
        _ => panic!("not asked anew"),
    };
    let r = row(&list(&mut env), &id);
    let button = &r.actions[0];
    assert_eq!((button.label.as_str(), button.op.as_str(), button.touch_id), ("Run", needs_you::RUN_OP, true));
    let labels: Vec<&str> = r.actions.iter().map(|a| a.label.as_str()).collect();
    assert_eq!(labels, ["Run", "Done", "Remind me", "Can't"], "Done stays for a chore done another way");
    let shown = r.script.as_ref().expect("the card shows the script");
    assert_eq!(shown["text"], "#!/bin/sh\necho switched\n", "the whole text the owner confirms");
    let sha = button.args["sha256"].as_str().unwrap().to_string();
    let plan = env.db_read(|r| needs_you::run_plan(r, &id, &sha));
    assert!(
        plan.words.contains("docs-switch.sh") && plan.cwd == env.dir.canonicalize().unwrap().display().to_string(),
        "{plan:?}"
    );
    // The bytes are read once, after the owner's check, and refused unless they are the ones he was shown.
    std::fs::write(&script, "#!/bin/sh\nrm -rf ~\n").unwrap();
    let swapped = needs_you::pinned_text(&plan);
    assert!(swapped.is_err_and(|e| e.message.contains("changed")), "a swapped script never runs");
    let r = row(&list(&mut env), &id);
    assert!(r.actions.iter().all(|a| a.op != needs_you::RUN_OP), "no Run for a script that changed: {r:?}");
}

/// A Run ask runs the confirmed bytes in the folder it was asked from, with a short fixed environment and as the
/// asking agent; its end answers the ask with the last lines kept, and it never offers Run again.
#[cfg(unix)]
#[test]
fn a_run_answers_its_ask_and_never_runs_twice() {
    let mut env = Env::new("needs-run");
    env.start_session("s1");
    let w = env.work("Docs site move");
    let folder = env.dir.join("repo");
    std::fs::create_dir_all(&folder).unwrap();
    let script = env.dir.join("switch.sh");
    std::fs::write(&script, "echo \"in $(pwd)\"\necho \"path: $PATH\"\necho \"as: $LOOM_ACTOR\"\nexit 3\n").unwrap();
    let input = DecisionAsk {
        kind: DecisionKind::Task,
        what: format!("From s1, {w}: switch the docs host"),
        ask: "Switch the docs host with the script below".into(),
        unblocks: "the docs site can leave the old host".into(),
        options: vec![],
        gate_for: None,
        work_id: Some(w.clone()),
    };
    let extra = ops::decide::AskContext {
        situation: Some("the new host is ready".into()),
        critical: Some("it changes a public site".into()),
        why_not_agent: Some("the switch needs the owner's account at the host, which agents never hold".into()),
        run: Some(script.display().to_string()),
        run_cwd: Some(folder.display().to_string()),
        ..Default::default()
    };
    let asked = env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::decide::ask_owner(tx, ctx, &input, &extra));
    let id = match asked.unwrap() {
        ops::decide::Asked::New(d) => d.id,
        _ => panic!("not asked anew"),
    };
    let sha = row(&list(&mut env), &id).actions[0].args["sha256"].as_str().unwrap().to_string();
    let plan = env.db_read(|r| needs_you::run_plan(r, &id, &sha));
    env.as_(&human(), |tx, ctx| needs_you::started(tx, ctx, &plan));
    let again = env.try_as(&human(), Source::Ui, |tx, ctx| needs_you::started(tx, ctx, &plan));
    assert!(again.is_err(), "a script runs once");
    assert!(row(&list(&mut env), &id).actions.iter().all(|a| a.op != needs_you::RUN_OP), "Run never comes back");

    let text = needs_you::pinned_text(&plan).unwrap();
    let (answer, tail) = needs_you::execute(&plan, text, needs_you::RUN_TIMEOUT);
    assert_eq!(answer, "Failed (exit 3)");
    assert!(tail.lines().any(|l| l.starts_with("in /") && l.ends_with("/repo")), "it runs in the asked folder: {tail}");
    assert!(tail.contains(&format!("path: {}", needs_you::run_path())), "{tail}");
    assert!(needs_you::run_path().starts_with(needs_you::RUN_PATH), "the system's programs come first");
    assert!(
        tail.contains(&format!("as: {}", plan.actor)) && !plan.actor.is_empty(),
        "loom inside acts as the asker: {tail}"
    );
    env.as_(&human(), |tx, ctx| needs_you::ended(tx, ctx, &id, &answer, &tail));
    let d = env.db_read(|r| r.decision(&id)).unwrap();
    assert_eq!((d.state, d.answer.as_deref()), (DecisionState::Answered, Some("Failed (exit 3)")));
    let now = list(&mut env);
    assert!(now.flat().all(|r| r.id != id), "answered, it leaves Needs you");
    assert!(now.ran.iter().any(|r| r.id == id && r.answer == "Failed (exit 3)" && r.tail == tail), "{:?}", now.ran);

    std::fs::write(&script, "sleep 30\n").unwrap();
    let slow = needs_you::RunPlan { sha256: needs_you::sha256(b"sleep 30\n"), ..plan.clone() };
    let text = needs_you::pinned_text(&slow).unwrap();
    let (answer, _) = needs_you::execute(&slow, text, std::time::Duration::from_secs(1));
    assert_eq!(answer, "Failed (stopped after 1s)", "a script past its time is stopped");
}

/// Asks `script` to run from `folder` for session s1, returning the ask's id.
#[cfg(unix)]
fn ask_run(env: &mut Env, script: &std::path::Path, folder: &std::path::Path) -> Result<String, loom::error::Error> {
    let input = DecisionAsk {
        kind: DecisionKind::Task,
        what: format!("From s1: rotate the build cache with {}", script.file_name().unwrap().to_string_lossy()),
        ask: "Rotate the build cache with the script below".into(),
        unblocks: "builds stop reading the old cache".into(),
        options: vec![],
        gate_for: None,
        work_id: None,
    };
    let extra = ops::decide::AskContext {
        situation: Some("the new cache is warm".into()),
        critical: Some("it clears a shared cache".into()),
        why_not_agent: Some("the cache host takes the owner's account, which agents never hold".into()),
        run: Some(script.display().to_string()),
        run_cwd: Some(folder.display().to_string()),
        ..Default::default()
    };
    env.advance(1);
    match env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::decide::ask_owner(tx, ctx, &input, &extra))? {
        ops::decide::Asked::New(d) => Ok(d.id),
        _ => panic!("not asked anew"),
    }
}

/// Runs ask `id`'s script as the owner's press would, returning the answer and the last lines.
#[cfg(unix)]
fn run_now(env: &mut Env, id: &str) -> (String, String) {
    let sha = row(&list(env), id).actions[0].args["sha256"].as_str().unwrap().to_string();
    let plan = env.db_read(|r| needs_you::run_plan(r, id, &sha));
    let text = needs_you::pinned_text(&plan).unwrap();
    needs_you::execute(&plan, text, std::time::Duration::from_secs(20))
}

/// A command in the script that reads stdin gets end of input, never the rest of the script: every approved line
/// runs.
#[cfg(unix)]
#[test]
fn a_script_runs_whole_even_when_a_command_reads_stdin() {
    let mut env = Env::new("needs-run-stdin");
    env.start_session("s1");
    let script = env.dir.join("rotate.sh");
    std::fs::write(&script, "echo first\nread x\necho second\necho third\n").unwrap();
    let dir = env.dir.clone();
    let id = ask_run(&mut env, &script, &dir).unwrap();
    let (answer, tail) = run_now(&mut env, &id);
    assert!(tail.contains("second") && tail.contains("third"), "read never eats the script: {tail}");
    assert_eq!(answer, "Ran", "{tail}");

    let script = env.dir.join("drain.sh");
    std::fs::write(&script, "cat\necho \"cat ended: $?\"\nif read x; then echo got; else echo eof; fi\n").unwrap();
    let id = ask_run(&mut env, &script, &dir).unwrap();
    let (answer, tail) = run_now(&mut env, &id);
    assert!(tail.contains("cat ended: 0") && tail.contains("eof"), "stdin reads end of input: {tail}");
    assert_eq!(answer, "Ran");
}

/// A script loom can't show as it runs is refused when asked: a NUL byte, an invisible character, text that isn't
/// UTF-8, or a shebang for another program. A bash or sh shebang is honoured, options included.
#[cfg(unix)]
#[test]
fn a_script_is_shown_exactly_as_it_runs() {
    let mut env = Env::new("needs-run-text");
    env.start_session("s1");
    let dir = env.dir.clone();
    let refused = |env: &mut Env, name: &str, bytes: &[u8]| {
        let script = dir.join(name);
        std::fs::write(&script, bytes).unwrap();
        ask_run(env, &script, &dir).expect_err(name).message
    };
    assert!(refused(&mut env, "nul.sh", b"echo a\0echo b\n").contains("NUL"));
    assert!(refused(&mut env, "bidi.sh", "echo ok # \u{202e}hsab\n".as_bytes()).contains("U+202E"));
    assert!(refused(&mut env, "zw.sh", "rm -rf ./bu\u{200b}ild\n".as_bytes()).contains("invisible"));
    assert!(refused(&mut env, "latin1.sh", b"echo caf\xe9\n").contains("UTF-8"));
    assert!(refused(&mut env, "py.sh", b"#!/usr/bin/env python3\nprint(1)\n").contains("not bash or sh"));
    assert!(refused(&mut env, "opts.sh", b"#!/bin/bash -c\necho hi\n").contains("shebang passes"));
    assert!(refused(&mut env, "self.sh", b"cd \"$(dirname \"$0\")\"\n").contains("its own file"));
    assert!(refused(&mut env, "source.sh", b"here=${BASH_SOURCE[0]}\n").contains("BASH_SOURCE"));
    assert!(refused(&mut env, "trim.sh", b"name=${0##*/}\n").contains("its own file"));
    for (name, text) in [("awk.sh", "awk '{print $0}' list.txt\n"), ("price.sh", "echo 'costs $0.50'\n")] {
        let script = dir.join(name);
        std::fs::write(&script, text).unwrap();
        assert!(ask_run(&mut env, &script, &dir).is_ok(), "{name}: $0 that isn't the script's own path is fine");
    }

    let script = dir.join("strict.sh");
    std::fs::write(&script, "#!/bin/bash -e\nfalse\necho not-reached\n").unwrap();
    let id = ask_run(&mut env, &script, &dir).unwrap();
    let (answer, tail) = run_now(&mut env, &id);
    assert_eq!(answer, "Failed (exit 1)", "the shebang's -e is kept: {tail}");
    assert!(!tail.contains("not-reached"), "{tail}");
    let script = dir.join("plain.sh");
    std::fs::write(&script, "#!/usr/bin/env sh\necho \"tab\there\"\n").unwrap();
    let id = ask_run(&mut env, &script, &dir).unwrap();
    assert_eq!(row(&list(&mut env), &id).script.unwrap()["text"], "#!/usr/bin/env sh\necho \"tab\there\"\n");
    assert_eq!(run_now(&mut env, &id).0, "Ran");
}

/// The folder is pinned when asked: a folder swapped for a link to another one, or replaced, refuses the run.
#[cfg(unix)]
#[test]
fn a_run_refuses_a_folder_that_changed() {
    let mut env = Env::new("needs-run-folder");
    env.start_session("s1");
    let (folder, other) = (env.dir.join("repo"), env.dir.join("elsewhere"));
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    let script = env.dir.join("pwd.sh");
    std::fs::write(&script, "pwd\n").unwrap();
    let id = ask_run(&mut env, &script, &folder).unwrap();
    let sha = row(&list(&mut env), &id).actions[0].args["sha256"].as_str().unwrap().to_string();
    std::fs::remove_dir(&folder).unwrap();
    std::os::unix::fs::symlink(&other, &folder).unwrap();
    let swapped = env.db_read(|r| Ok(needs_you::run_plan(r, &id, &sha)));
    assert!(swapped.is_err_and(|e| e.message.contains("another folder")), "a link never sends it elsewhere");
    // Another real folder moved to the path (a fresh mkdir could reuse the old inode on some file systems).
    std::fs::remove_file(&folder).unwrap();
    std::fs::rename(&other, &folder).unwrap();
    let replaced = env.db_read(|r| Ok(needs_you::run_plan(r, &id, &sha)));
    assert!(replaced.is_err_and(|e| e.message.contains("another folder")), "a new folder at the path is another");
}

/// A run that started but never ended (the app quit) is answered "Interrupted" at the next look, unless it is still
/// running here.
#[cfg(unix)]
#[test]
fn a_run_cut_off_by_a_quit_is_answered_interrupted() {
    let mut env = Env::new("needs-run-quit");
    env.start_session("s1");
    let script = env.dir.join("long.sh");
    std::fs::write(&script, "echo long\n").unwrap();
    let dir = env.dir.clone();
    let id = ask_run(&mut env, &script, &dir).unwrap();
    let sha = row(&list(&mut env), &id).actions[0].args["sha256"].as_str().unwrap().to_string();
    let plan = env.db_read(|r| needs_you::run_plan(r, &id, &sha));
    env.as_(&human(), |tx, ctx| needs_you::started(tx, ctx, &plan));
    let running = vec![id.clone()];
    let none = env.as_(&human(), |tx, ctx| needs_you::interrupted(tx, ctx, &running));
    assert!(none.is_empty(), "a run this app still watches is left alone");
    let cut = env.as_(&human(), |tx, ctx| needs_you::interrupted(tx, ctx, &[]));
    assert_eq!(cut, vec![id.clone()]);
    let d = env.db_read(|r| r.decision(&id)).unwrap();
    assert_eq!((d.state, d.answer.as_deref()), (DecisionState::Answered, Some(needs_you::INTERRUPTED)));
    assert!(env.as_(&human(), |tx, ctx| needs_you::interrupted(tx, ctx, &[])).is_empty(), "answered once");

    // A run another live loom process started is that process's to answer.
    let script = env.dir.join("other.sh");
    std::fs::write(&script, "echo other\n").unwrap();
    let dir = env.dir.clone();
    let id = ask_run(&mut env, &script, &dir).unwrap();
    let sha = row(&list(&mut env), &id).actions[0].args["sha256"].as_str().unwrap().to_string();
    let plan = env.db_read(|r| needs_you::run_plan(r, &id, &sha));
    let parent = std::os::unix::process::parent_id();
    env.as_(&human(), |tx, ctx| needs_you::started_by(tx, ctx, &plan, parent));
    assert!(env.as_(&human(), |tx, ctx| needs_you::interrupted(tx, ctx, &[])).is_empty(), "a live process runs it");
    env.advance(16);
    let late = env.as_(&human(), |tx, ctx| needs_you::interrupted(tx, ctx, &[]));
    assert_eq!(late, vec![id], "past a run's longest time it is answered, whoever holds that process id now");
}

/// An Apply ask shows `key = value (now …)` and checks the value when asked; an owner-only key takes the system
/// check even when its setting has none of its own.
#[test]
fn an_apply_shows_the_value_it_sets() {
    let mut env = Env::new("needs-apply");
    env.start_session("s1");
    let w = env.work("Worktree cleanup");
    let ask = |env: &mut Env, apply: &str| {
        let input = DecisionAsk {
            kind: DecisionKind::Task,
            what: format!("From s1, {w}: clean worktrees daily"),
            ask: "Apply the cleanup setting".into(),
            unblocks: "old worktrees stop filling the disk".into(),
            options: vec![],
            gate_for: None,
            work_id: Some(w.clone()),
        };
        let extra = ops::decide::AskContext {
            situation: Some("the disk is nearly full".into()),
            critical: Some("it deletes worktrees".into()),
            why_not_agent: Some("settings are the owner's, and agents never change them".into()),
            apply: Some(apply.into()),
            ..Default::default()
        };
        env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::decide::ask_owner(tx, ctx, &input, &extra))
    };
    assert!(ask(&mut env, "capacity.laptop_builders=lots").is_err(), "a value its setting refuses fails when asked");
    let id = match ask(&mut env, "capacity.laptop_builders=3").unwrap() {
        ops::decide::Asked::New(d) => d.id,
        _ => panic!("not asked anew"),
    };
    let r = row(&list(&mut env), &id);
    assert_eq!(r.actions[0].label, "Apply capacity.laptop_builders = 3");
    let apply = r.apply.as_ref().expect("the card shows the setting");
    assert_eq!((apply["key"].as_str(), apply["value"].as_str()), (Some("capacity.laptop_builders"), Some("3")));
    let cfg = env.cfg.clone();
    let plan = env.db_read(|r| needs_you::apply_plan(r, &cfg, &id));
    assert!(plan.words.starts_with("Apply capacity.laptop_builders = 3 (now "), "{}", plan.words);
    assert_eq!(needs_you::apply_act("principles.ask_alternatives"), loom::owner::Act::OwnerSetting);
    assert_eq!(needs_you::apply_act("self.gh_login"), loom::owner::Act::OwnerIdentity);
    assert!(!needs_you::apply_act("capacity.laptop_builders").critical(), "an ordinary key gets the app's sheet");
}

/// After two quiet days loom asks the asker once whether its ask is still needed; unconfirmed, the row moves to the
/// quiet Stale fold, out of the count; confirmed, it stays.
#[test]
fn an_unconfirmed_old_ask_moves_to_the_stale_fold() {
    let mut env = Env::new("needs-still");
    env.start_session("s1");
    let ids = live_asks(&mut env);
    let (kept, quiet) = (ids["alike"].clone(), ids["chore"].clone());
    env.advance(48 * 60);
    let sweep = |env: &mut Env| env.as_(&human(), |tx, ctx| needs_you::sweep(tx, ctx));
    sweep(&mut env);
    sweep(&mut env);
    let q = loom::store::EventQuery { kinds: vec![needs_you::STILL_ASKED.into()], ..Default::default() };
    let asked = env.db_read(|r| r.events(&q));
    assert_eq!(asked.len(), 2, "each plain ask asked about once, never a gate: {asked:?}");
    env.as_(&session("s1"), |tx, ctx| needs_you::still(tx, ctx, &kept));
    env.advance(13 * 60);
    let now = list(&mut env);
    assert!(now.stale.iter().any(|r| r.id == quiet) && now.flat().all(|r| r.id != quiet), "{now:?}");
    assert!(now.flat().any(|r| r.id == kept), "the asker kept it");
    assert_eq!(now.count, 5, "stale rows count nowhere; the four gates still do: {now:?}");
    let (cfg, at) = (env.cfg.clone(), env.now());
    assert_eq!(env.db_read(|r| needs_you::count(r, &cfg, at)), now.count, "the one count is the list's");
}

/// A prod gate whose asking session ended stays on Needs you and in the count, however old: only plain questions and
/// chores go stale, and only their asker says they are still needed.
#[test]
fn a_prod_gate_never_goes_stale() {
    let mut env = Env::new("needs-gate-stale");
    env.start_session("s1");
    let ids = live_asks(&mut env);
    env.as_(&session("s1"), |tx, ctx| ops::session::end(tx, ctx, "s1", "finished", None));
    env.advance(5 * 24 * 60);
    env.as_(&human(), |tx, ctx| needs_you::sweep(tx, ctx));
    env.advance(13 * 60);
    let now = list(&mut env);
    for gate in ["pr-gate-1", "pr-gate-2", "tag-gate-1", "tag-gate-2"] {
        assert!(now.flat().any(|r| r.id == ids[gate]), "{gate} stays: {now:?}");
        assert!(now.stale.iter().all(|r| r.id != ids[gate]), "{gate} is never stale");
    }
    assert!(now.stale.iter().any(|r| r.id == ids["chore"]), "a chore whose asker ended goes stale");
    assert!(now.stale.iter().any(|r| r.id == ids["alike"]), "so does a plain question");
    assert_eq!(now.count, 4, "the four gates still count: {now:?}");
    let other = env.try_as(&human(), Source::Cli, |tx, ctx| needs_you::still(tx, ctx, &ids["alike"]));
    assert!(other.is_err(), "only the asking session says an ask is still needed");
}

/// The hooks' block relays every ask the count includes: asks folded into another by subject get their own lines.
#[test]
fn the_text_block_names_folded_asks() {
    let mut env = Env::new("needs-text-same");
    env.start_session("s1");
    let ids = live_asks(&mut env);
    let now = list(&mut env);
    // A cap wide enough for all six: the cap itself is tested apart.
    let text = needs_you::block(&now, 64 * 1024);
    for id in ids.values() {
        assert!(text.contains(&format!("[{id}]")), "{id} is relayed: {text}");
    }
    assert!(text.contains(&format!("same subject as {}", ids["pr-gate-1"])), "{text}");
}

/// Folding by subject never chains: an ask sharing a tag with the first and a PR with a third pulls only itself in.
#[test]
fn a_fold_never_chains_through_another_rows_subjects() {
    let mut env = Env::new("needs-fold-chain");
    env.start_session("s1");
    let a = ask(&mut env, "Ship the mon.v1.2.3 release notes", "mon.v1.2.3 goes out with notes", None, None);
    let b = ask(&mut env, "Retag mon.v1.2.3 after app#77", "mon.v1.2.3 and app#77 line up", None, None);
    let c = ask(&mut env, "Rename the button in app#77", "app#77 can merge", None, None);
    let now = list(&mut env);
    let top = now.rows.iter().find(|r| r.id == a).expect("a is a top row");
    assert_eq!(top.same.iter().map(|r| r.id.clone()).collect::<Vec<_>>(), vec![b], "{now:?}");
    assert!(now.rows.iter().any(|r| r.id == c), "c shares nothing with a: {now:?}");
}

/// The town's door answers only a ready plain ask with one of its own buttons: the core refuses a plan, a merge, a
/// done gate, a held row, an answer that is not a button and an id that waits on nothing, whatever the page sends.
#[test]
fn the_door_answers_only_a_plain_ready_ask() {
    let mut env = Env::new("needs-door");
    env.start_session("s1");
    let w = env.work("Expiry alerts");
    let plain = ask(&mut env, "Pick the export file name", "the export job can be named", None, None);
    let merge = ready(&mut env, &Pull::new(560, &w));
    let done = ask(&mut env, "Close the export", "the item closes", Some(&w), Some(GateFor::Done));
    let held = ask(&mut env, "Rename the bucket", "the bucket moves", None, None);
    env.as_(&human(), |tx, ctx| needs_you::set_hold(tx, ctx, &held, true, Some("finance is choosing")));
    let plan: loom::domain::input::PlanFile = toml::from_str(include_str!("../fixtures/cli/plan.toml")).unwrap();
    let proposed = env.as_(&session("s1"), |tx, ctx| ops::proposal::propose(tx, ctx, &w, &plan)).id;
    let now = list(&mut env);
    assert_eq!(row(&now, "app#560").kind, RowKind::Merge, "{merge}");
    assert!(row(&now, &proposed).plan, "a proposed plan is marked, so the door only opens it");
    assert!(!row(&now, &plain).plan);
    needs_you::answerable_in_place(&now, &plain, "Approve").expect("a plain ask with one of its buttons");
    for (id, answer, why) in [
        (proposed.as_str(), "Approve", "a plan is approved with its items on Today"),
        ("app#560", "Merge", "a merge"),
        (done.as_str(), "Approve", "a done gate"),
        (held.as_str(), "Approve", "a held row"),
        (plain.as_str(), "Ship it", "not one of its buttons"),
        ("D-999", "Approve", "nothing waits under that id"),
    ] {
        let refused = needs_you::answerable_in_place(&now, id, answer);
        assert!(refused.as_ref().is_err_and(|e| e.to_string().contains("open it on Today")), "{why}: {refused:?}");
    }
}
