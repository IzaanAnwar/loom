//! A message to `work:<ID>` reaches only the live sessions on that item, or waits for the next one.

mod common;

use common::*;
use loom::cli::app::Caller;
use loom::config::ProjectConfig;
use loom::domain::input::WorkCreate;
use loom::domain::model::*;
use loom::domain::ops::msg::{Post, Sent};
use loom::domain::ops::{self, msg};
use loom::store::{Reader, Store};

fn read<T>(env: &mut Env, f: impl FnOnce(&dyn Reader, &ops::Ctx) -> loom::error::Result<T>) -> T {
    let (now, cfg) = (env.now(), env.cfg.clone());
    env.db.read(|r| f(r, &human().resolve(r, &cfg, now, Source::Cli)?)).unwrap()
}

fn post(env: &mut Env, from: &Caller, to: Option<&str>, work: Option<&str>, text: &str) -> Sent {
    let p =
        Post { to: to.map(str::to_string), work: work.map(str::to_string), text: text.into(), ..Default::default() };
    env.as_(from, |tx, ctx| msg::post(tx, ctx, &p))
}

fn got(env: &mut Env, session: &str, id: &str) -> bool {
    read(env, |r, ctx| msg::list(r, ctx.now, session, false)).iter().any(|m| m.id == id)
}

/// Items A and B, each with its own sessions, and one idle session on nothing.
fn two_items(name: &str) -> (Env, String, String) {
    let mut env = Env::new(name);
    for s in ["s-run", "s-sub", "s-handoff", "s-talk", "s-other", "s-idle"] {
        env.start_session(s);
    }
    let a = env.work("Invoices");
    let b = env.work("Exports");
    env.builder("s-run", &a).unwrap();
    env.subagent("s-sub", "ag-0aa1bb2c", &a);
    env.as_(&session("s-handoff"), |tx, ctx| ops::handoff::write(tx, ctx, &a, "where it stands", false));
    post(&mut env, &session("s-talk"), Some("s-run"), Some(&a), "which fixture?");
    env.builder("s-other", &b).unwrap();
    (env, a, b)
}

#[test]
fn a_thread_message_reaches_the_items_sessions_and_nobody_elses() {
    let (mut env, a, b) = two_items("reach-item");
    let sent = post(&mut env, &human(), Some(&format!("work:{a}")), Some(&a), "use the March totals");
    let mut reached = sent.recipients.clone();
    reached.sort();
    assert_eq!(reached, ["s-handoff", "s-run", "s-sub", "s-talk"], "{sent:?}");
    assert_eq!(sent.to, format!("work:{a}"));
    for s in ["s-run", "s-sub", "s-handoff", "s-talk"] {
        assert!(got(&mut env, s, &sent.id), "{s} works on {a}");
    }
    assert!(!got(&mut env, "s-other", &sent.id), "s-other works on {b}, not {a}");
    assert!(!got(&mut env, "s-idle", &sent.id), "an idle session on nothing isn't told");

    let on_b = post(&mut env, &human(), Some(&format!("work:{b}")), None, "exports are fine");
    assert_eq!(on_b.recipients, ["s-other"]);
    let desk = read(&mut env, |r, ctx| {
        let e = msg::original(r, &on_b.id)?;
        Ok(ops::desk::thread_of(ctx.cfg, &e, &Default::default()))
    });
    assert_eq!(desk, None, "a message to one session on the item is still the item's, not a private desk thread");
    let thread = read(&mut env, |r, ctx| ops::room::thread(r, ctx, &b));
    assert!(thread.iter().any(|m| m.id == on_b.id), "an item's address puts the message in its thread");
}

/// The owner's message on an item with no `to` reaches the item's sessions; an agent must name its audience.
#[test]
fn an_item_without_a_to_means_its_people() {
    let (mut env, a, _) = two_items("reach-no-to");
    let sent = post(&mut env, &human(), None, Some(&a), "pause the deploy");
    assert_eq!(sent.to, format!("work:{a}"));
    assert!(got(&mut env, "s-run", &sent.id));
    assert!(!got(&mut env, "s-other", &sent.id) && !got(&mut env, "s-idle", &sent.id));
    let p = Post { work: Some(a.clone()), text: "tests green".into(), ..Default::default() };
    let err = env.try_as(&session("s-run"), Source::Cli, |tx, ctx| msg::post(tx, ctx, &p)).unwrap_err();
    assert!(err.message.contains("--to work:"), "an agent names its audience: {err:?}");
    let from_main = post(&mut env, &session("s-run"), Some(&format!("work:{a}")), None, "taking the totals");
    assert!(!from_main.recipients.contains(&"s-run".to_string()), "never to the sender itself");
    assert!(from_main.recipients.contains(&"s-sub".to_string()));
}

/// With nobody on the item, the message waits for the next session that takes it.
#[test]
fn with_nobody_on_the_item_it_waits_for_the_next_session_that_takes_it() {
    let mut env = Env::new("reach-waits");
    env.start_session("s-idle");
    env.start_session("s-later");
    let c = env.work("Refunds");
    let sent = post(&mut env, &human(), Some(&format!("work:{c}")), None, "refunds need the new rate");
    assert!(sent.recipients.is_empty(), "{sent:?}");
    assert!(sent.note.as_deref().is_some_and(|n| n.contains("waits")), "{:?}", sent.note);
    assert!(!got(&mut env, "s-idle", &sent.id));
    let held = read(&mut env, |r, ctx| ops::item_reach::preview(r, ctx, &c));
    assert!(held.members.is_empty() && held.waiting == 1, "{held:?}");

    env.builder("s-later", &c).unwrap();
    assert!(got(&mut env, "s-later", &sent.id), "the session that took the item got it");
    assert!(!got(&mut env, "s-idle", &sent.id));
    assert_eq!(read(&mut env, |r, ctx| ops::item_reach::preview(r, ctx, &c)).waiting, 0, "delivered once");
}

/// An ended session is not reached; a later claim on the item takes the waiting mail.
#[test]
fn an_ended_session_is_not_reached_and_the_message_waits() {
    let mut env = Env::new("reach-ended");
    env.start_session("s-gone");
    let c = env.work("Ledger");
    env.builder("s-gone", &c).unwrap();
    env.as_(&session("s-gone"), |tx, ctx| ops::session::end(tx, ctx, "s-gone", "exit", None));
    let sent = post(&mut env, &human(), Some(&format!("work:{c}")), None, "the ledger is frozen");
    assert!(sent.recipients.is_empty(), "{sent:?}");
    env.start_session("s-next");
    env.as_(&session("s-next"), |tx, ctx| ops::claim::claim(tx, ctx, ClaimKind::Work, &c, ClaimHow::Explicit, None));
    assert!(got(&mut env, "s-next", &sent.id), "a claim on the item takes its waiting mail");
}

/// An item moved to another key is addressed by any label it ever had.
#[test]
fn an_earlier_label_addresses_the_item() {
    let mut env = Env::new("reach-label");
    env.start_session("s-run");
    env.start_session("s-idle");
    let a = env.work_with(WorkCreate { title: "Payouts".into(), repo: Some("acme-app".into()), ..Default::default() });
    env.builder("s-run", &a).unwrap();
    let p = ProjectConfig { key: "OPS".into(), repos: vec!["infra".into()] };
    env.cfg.work.projects.insert("ops".into(), p);
    let ids = vec![a.clone()];
    let moved = env.as_(&human(), |tx, ctx| ops::rekey::rekey(tx, ctx, ops::rekey::Rekey::Items(&ids), "OPS", false));
    let label = moved.moves[0].to.clone();
    assert_ne!(label, a);
    for name in [a.as_str(), label.as_str(), &label.to_lowercase()] {
        let sent = post(&mut env, &human(), Some(&format!("work:{name}")), None, &format!("by {name}"));
        assert_eq!(sent.recipients, ["s-run"], "work:{name}");
        assert!(!got(&mut env, "s-idle", &sent.id));
    }
    let by_work = post(&mut env, &human(), None, Some(&label), "by its label in --work");
    assert_eq!(by_work.recipients, ["s-run"]);
}

/// The thread preview names who a message would reach and why.
#[test]
fn the_thread_says_who_a_message_would_reach() {
    let (mut env, a, _) = two_items("reach-preview");
    let reach = read(&mut env, |r, ctx| ops::item_reach::preview(r, ctx, &a));
    assert_eq!(reach.to, format!("work:{a}"));
    let mut sessions: Vec<&str> = reach.members.iter().map(|m| m.session.as_str()).collect();
    sessions.sort();
    assert_eq!(sessions, ["s-handoff", "s-run", "s-sub", "s-talk"]);
    let run = reach.members.iter().find(|m| m.session == "s-run").unwrap();
    assert!(run.why.contains(&ops::item_reach::Why::Runs), "{run:?}");
    let talk = reach.members.iter().find(|m| m.session == "s-talk").unwrap();
    assert_eq!(talk.why, [ops::item_reach::Why::Thread]);
    assert_eq!((run.words.as_str(), talk.words.as_str()), ("runs on it", "wrote in its thread"), "core's own words");
    let view = read(&mut env, |r, ctx| ops::room::item_thread(r, ctx, &a));
    assert_eq!(view.reaches, reach);
    assert_eq!(view.work, a);
}

/// An unknown item is refused.
#[test]
fn an_unknown_item_is_refused() {
    let (mut env, _, _) = two_items("reach-unknown");
    let p = Post { to: Some("work:ITEM-999".into()), text: "hello?".into(), ..Default::default() };
    let err = env.try_as(&human(), Source::Cli, |tx, ctx| msg::post(tx, ctx, &p)).unwrap_err();
    assert_eq!(err.code, loom::error::ErrorCode::NotFound, "{err:?}");
}

/// The only session on the item keeps its own message waiting for the next one.
#[test]
fn a_message_from_the_only_session_on_the_item_waits_for_the_next() {
    let mut env = Env::new("reach-alone");
    env.start_session("s-alone");
    env.start_session("s-next");
    let c = env.work("Taxes");
    env.builder("s-alone", &c).unwrap();
    let sent = post(&mut env, &session("s-alone"), Some(&format!("work:{c}")), None, "the VAT table is stale");
    assert!(sent.recipients.is_empty(), "{sent:?}");
    take_file(&mut env, "s-alone", &c, "src/vat.rs");
    assert!(!got(&mut env, "s-alone", &sent.id), "never to its own sender");
    assert_eq!(read(&mut env, |r, ctx| ops::item_reach::preview(r, ctx, &c)).waiting, 1, "still waiting");
    env.builder("s-next", &c).unwrap();
    env.as_(&session("s-next"), |tx, ctx| msg::deliver_pending(tx, ctx, "s-next"));
    assert!(got(&mut env, "s-next", &sent.id), "the next session on the item got it");
}

/// Takes `path` for `work` as `sid` and holds it.
fn take_file(env: &mut Env, sid: &str, work: &str, path: &str) {
    use loom::domain::event::ty;
    use loom::domain::ops::file_claim;
    let data = serde_json::json!({"repo": "acme-app", "branch": "b", "path": path, "by": "edit",
        "dir": format!("/w/{sid}"), "objects": "/w/.git/objects", "head": "h", "tree": "t", "work": work});
    env.as_(&session(sid), |tx, ctx| {
        let ev = ctx.event(ty::CLAIM_TAKE).subject(format!("file:acme-app:{path}")).data(data);
        let take = ops::emit(tx, ctx, ev)?.expect("taken");
        let res = file_claim::held::parse(&take).expect("a reservation");
        file_claim::held::settle(tx, ctx, &res, &file_claim::Settle::Land(None))
    });
}

/// A file hold for the item counts, without a run or claim.
#[test]
fn a_file_hold_for_the_item_counts() {
    let mut env = Env::new("reach-files");
    env.start_session("s-files");
    env.start_session("s-idle");
    let a = env.work("Invoices");
    take_file(&mut env, "s-files", &a, "src/a.rs");
    let sent = post(&mut env, &human(), Some(&format!("work:{a}")), None, "careful with src/a.rs");
    assert_eq!(sent.recipients, ["s-files"], "{sent:?}");
    let reach = read(&mut env, |r, ctx| ops::item_reach::preview(r, ctx, &a));
    assert_eq!(reach.members[0].why, [ops::item_reach::Why::Files]);
}

/// An old file hold counts once the file is taken for the item again.
#[test]
fn an_old_file_hold_counts_once_the_file_is_taken_again() {
    let mut env = Env::new("reach-old-hold");
    env.start_session("s-old");
    let a = env.work("Invoices");
    take_file(&mut env, "s-old", &a, "src/a.rs");
    env.advance(13 * 60);
    env.start_session("s-new");
    let sent = post(&mut env, &human(), Some(&format!("work:{a}")), None, "careful with src/a.rs");
    assert!(sent.recipients.is_empty(), "{sent:?}");
    take_file(&mut env, "s-new", &a, "src/a.rs");
    assert!(got(&mut env, "s-new", &sent.id), "the take put s-new on the item");
    env.as_(&session("s-old"), |tx, ctx| tx.touch_session("s-old", ctx.now));
    let next = post(&mut env, &human(), Some(&format!("work:{a}")), None, "both of you");
    let mut reached = next.recipients.clone();
    reached.sort();
    assert_eq!(reached, ["s-new", "s-old"]);
}

/// Item mail nobody took within `msg::WAITS_FOR` is dropped, and a later taker doesn't get it.
#[test]
fn waiting_item_mail_expires() {
    let mut env = Env::new("reach-expires");
    let c = env.work("Archive");
    let sent = post(&mut env, &human(), Some(&format!("work:{c}")), None, "old news");
    env.advance(8 * 24 * 60);
    assert_eq!(read(&mut env, |r, ctx| ops::item_reach::preview(r, ctx, &c)).waiting, 0);
    env.start_session("s-late");
    env.builder("s-late", &c).unwrap();
    assert!(!got(&mut env, "s-late", &sent.id), "expired mail is never delivered");
}

/// A synced PR for `work`, also for `also`, on branch `feature-x`.
fn put_pr(env: &mut Env, work: &str, also: &[&str], state: PrState) -> String {
    let now = env.now();
    let url = "https://github.com/acme/acme-app/pull/7".to_string();
    let pr = Pr {
        url: url.clone(),
        repo: "acme/acme-app".into(),
        number: 7,
        author_id: None,
        branch: Some("feature-x".into()),
        base: Some("main".into()),
        work_id: Some(work.to_string()),
        also_work: also.iter().map(|w| w.to_string()).collect(),
        title: Some("Invoices and exports".into()),
        state,
        review: PrReview::None,
        awaiting: PrAwaiting::None,
        review_rounds: 0,
        ci: CiState::None,
        checks: serde_json::json!([]),
        head_sha: None,
        merge_sha: None,
        opened_at: Some(now),
        merged_at: None,
        synced_at: now,
        detail: Default::default(),
    };
    env.as_(&human(), |tx, _| tx.upsert_pr(&pr));
    url
}

/// A claim on a PR linked to a second item, or on its branch, puts the session on that item too.
#[test]
fn a_pr_linked_to_another_item_takes_that_items_waiting_mail() {
    for (n, kind) in [ClaimKind::Pr, ClaimKind::Branch].into_iter().enumerate() {
        let mut env = Env::new(&format!("reach-linked-pr-{n}"));
        env.start_session("s-pr");
        let a = env.work("Invoices");
        let b = env.work("Exports");
        let url = put_pr(&mut env, &a, &[&b], PrState::Open);
        let sent = post(&mut env, &human(), Some(&format!("work:{b}")), None, "exports change too");
        assert!(sent.recipients.is_empty(), "{sent:?}");
        let target = if kind == ClaimKind::Pr { url } else { "feature-x".to_string() };
        env.as_(&session("s-pr"), |tx, ctx| ops::claim::claim(tx, ctx, kind, &target, ClaimHow::Explicit, None));
        assert!(got(&mut env, "s-pr", &sent.id), "{kind:?}");
    }
}

/// Linking a PR to the item puts the PR's claim holder on it.
#[test]
fn a_pr_linked_later_takes_the_items_waiting_mail() {
    let mut env = Env::new("reach-link-later");
    env.start_session("s-pr");
    let a = env.work("Invoices");
    let b = env.work("Exports");
    let url = put_pr(&mut env, &a, &[], PrState::Open);
    env.as_(&session("s-pr"), |tx, ctx| ops::claim::claim(tx, ctx, ClaimKind::Pr, &url, ClaimHow::Explicit, None));
    let sent = post(&mut env, &human(), Some(&format!("work:{b}")), None, "exports change too");
    assert!(sent.recipients.is_empty(), "{sent:?}");
    env.as_(&human(), |tx, ctx| loom::gh::sync::link_pr(tx, ctx, &b, &url));
    assert!(got(&mut env, "s-pr", &sent.id));
}

/// A prompt does no work for item mail: waiting mail moves only when a session joins the item.
#[cfg(feature = "test-fault")]
#[test]
fn a_prompt_does_no_item_mail_work() {
    let mut env = Env::new("reach-prompt");
    env.start_session("s-on");
    let mine = env.work("Mine");
    let other = env.work("Other");
    env.builder("s-on", &mine).unwrap();
    post(&mut env, &session("s-on"), Some(&format!("work:{mine}")), None, "tests green");
    post(&mut env, &human(), Some(&format!("work:{other}")), None, "for later");
    let reads = env.as_(&session("s-on"), |tx, ctx| {
        let before = ops::item_reach::people_reads();
        msg::deliver_pending(tx, ctx, "s-on")?;
        Ok(ops::item_reach::people_reads() - before)
    });
    assert_eq!(reads, 0);
}

/// The owner's claim for an ended session leaves the mail waiting for the next session that takes the item.
#[test]
fn a_claim_for_an_ended_session_leaves_the_mail_waiting() {
    let mut env = Env::new("reach-claim-ended");
    env.start_session("s-gone");
    env.start_session("s-next");
    let c = env.work("Ledger");
    env.as_(&session("s-gone"), |tx, ctx| ops::session::end(tx, ctx, "s-gone", "exit", None));
    let sent = post(&mut env, &human(), Some(&format!("work:{c}")), None, "the ledger is frozen");
    env.as_(&human(), |tx, ctx| ops::claim::claim(tx, ctx, ClaimKind::Work, &c, ClaimHow::Explicit, Some("s-gone")));
    assert!(!got(&mut env, "s-gone", &sent.id));
    assert_eq!(read(&mut env, |r, ctx| ops::item_reach::preview(r, ctx, &c)).waiting, 1);
    env.builder("s-next", &c).unwrap();
    assert!(got(&mut env, "s-next", &sent.id));
}

/// A session no event puts on the item gets none of its mail.
#[test]
fn a_session_not_on_the_item_gets_none_of_its_mail() {
    let mut env = Env::new("reach-not-on");
    env.start_session("s-first");
    env.start_session("s-second");
    let x = env.work("Invoices");
    let y = env.work("Exports");
    env.as_(&session("s-first"), |tx, ctx| ops::handoff::write(tx, ctx, &x, "first notes", false));
    env.advance(1);
    env.as_(&session("s-second"), |tx, ctx| ops::handoff::write(tx, ctx, &x, "second notes", false));
    env.as_(&session("s-second"), |tx, ctx| ops::session::end(tx, ctx, "s-second", "exit", None));
    let sent = post(&mut env, &human(), Some(&format!("work:{x}")), None, "for whoever is on it");
    assert!(sent.recipients.is_empty(), "{sent:?}");
    env.as_(&session("s-first"), |tx, ctx| ops::handoff::write(tx, ctx, &y, "other notes", false));
    let url = put_pr(&mut env, &x, &[], PrState::Closed);
    env.as_(&session("s-first"), |tx, ctx| ops::claim::claim(tx, ctx, ClaimKind::Pr, &url, ClaimHow::Explicit, None));
    env.as_(&session("s-first"), |tx, ctx| msg::deliver_pending(tx, ctx, "s-first"));
    assert!(!got(&mut env, "s-first", &sent.id));
    assert_eq!(read(&mut env, |r, ctx| ops::item_reach::preview(r, ctx, &x)).waiting, 1);
}

/// A subagent's waiting message reaches its own session when that session takes the item.
#[test]
fn a_subagents_waiting_message_reaches_its_session() {
    let mut env = Env::new("reach-sub-parent");
    env.start_session("s1");
    let x = env.work("Invoices");
    let y = env.work("Exports");
    env.subagent("s1", "ag-0aa1bb2c", &y);
    let sent = post(&mut env, &agent("s1", "ag-0aa1bb2c"), Some(&format!("work:{x}")), None, "x needs a look");
    assert!(sent.recipients.is_empty(), "{sent:?}");
    env.as_(&session("s1"), |tx, ctx| ops::claim::claim(tx, ctx, ClaimKind::Work, &x, ClaimHow::Explicit, None));
    assert!(got(&mut env, "s1", &sent.id));
}

/// A subagent's question to its item doesn't get its own session reminded to answer it.
#[test]
fn a_subagents_question_to_its_item_does_not_chase_its_session() {
    let mut env = Env::new("reach-sub-chase");
    env.start_session("s1");
    env.start_session("s2");
    let x = env.work("Invoices");
    env.subagent("s1", "ag-0aa1bb2c", &x);
    env.builder("s2", &x).unwrap();
    let p = Post {
        kind: msg::Kind::Request,
        to: Some(format!("work:{x}")),
        text: "is the qa lock free?".into(),
        ..Default::default()
    };
    let sent = env.as_(&agent("s1", "ag-0aa1bb2c"), |tx, ctx| msg::post(tx, ctx, &p));
    let mut reached = sent.recipients.clone();
    reached.sort();
    assert_eq!(reached, ["s1", "s2"]);
    env.advance(24 * 60);
    env.as_(&human(), |tx, ctx| ops::room::chase(tx, ctx));
    let chases = |env: &mut Env, sid: &str| {
        let items = env.as_(&session(sid), |tx, ctx| ops::inbox::list(tx, ctx, sid));
        items.into_iter().filter(|i| i.kind == loom::domain::event::ty::MSG_CHASED).count()
    };
    assert_eq!(chases(&mut env, "s1"), 0, "no reminder about its own subagent's question");
    assert_eq!(chases(&mut env, "s2"), 1);
}

/// A session that comes back after the claim window gets the waiting mail of the item it holds.
#[test]
fn a_session_coming_back_gets_its_items_waiting_mail() {
    let mut env = Env::new("reach-back");
    env.start_session("s-a");
    let x = env.work("Invoices");
    env.builder("s-a", &x).unwrap();
    env.advance(13 * 60);
    let sent = post(&mut env, &human(), Some(&format!("work:{x}")), None, "stop before you push");
    assert!(sent.recipients.is_empty(), "{sent:?}");
    env.start_session("s-a");
    assert!(got(&mut env, "s-a", &sent.id));
}

/// A run bound to the item later puts its session on it.
#[test]
fn a_run_bound_to_the_item_takes_its_waiting_mail() {
    let mut env = Env::new("reach-bound");
    env.start_session("s-b");
    let x = env.work("Invoices");
    let y = env.work("Exports");
    let run = env.subagent("s-b", "ag-0aa1bb2c", &y);
    let sent = post(&mut env, &human(), Some(&format!("work:{x}")), None, "review this one too");
    assert!(sent.recipients.is_empty(), "{sent:?}");
    env.as_(&human(), |tx, ctx| ops::run::bind(tx, ctx, &run.id, &x, None, None));
    assert!(got(&mut env, "s-b", &sent.id));
}

/// A session that takes an item back after releasing it gets its waiting mail.
#[test]
fn a_session_taking_the_item_back_gets_its_waiting_mail() {
    let mut env = Env::new("reach-again");
    env.start_session("s-c");
    let x = env.work("Invoices");
    let claim = |env: &mut Env| {
        env.as_(&session("s-c"), |tx, ctx| ops::claim::claim(tx, ctx, ClaimKind::Work, &x, ClaimHow::Explicit, None))
    };
    claim(&mut env);
    env.as_(&session("s-c"), |tx, ctx| ops::claim::release(tx, ctx, ClaimKind::Work, &x));
    let sent = post(&mut env, &human(), Some(&format!("work:{x}")), None, "it's yours again");
    assert!(sent.recipients.is_empty(), "{sent:?}");
    claim(&mut env);
    assert!(got(&mut env, "s-c", &sent.id));
}

/// Expired item mail is dropped at the next join on any item.
#[test]
fn expired_item_mail_is_dropped_at_any_join() {
    let mut env = Env::new("reach-expire-any");
    let x = env.work("Archive");
    let y = env.work("Exports");
    post(&mut env, &human(), Some(&format!("work:{x}")), None, "old news");
    env.advance(8 * 24 * 60);
    env.start_session("s-y");
    env.as_(&session("s-y"), |tx, ctx| ops::claim::claim(tx, ctx, ClaimKind::Work, &y, ClaimHow::Explicit, None));
    let held = read(&mut env, |r, _| r.mailbox(&ops::item_reach::mailbox(&x)));
    assert!(held.is_empty(), "{held:?}");
}

/// Every event kind that changes what `people()` reads is a join, the revival path, or can't put a session on an item.
#[cfg(feature = "test-fault")]
#[test]
fn every_event_people_reads_is_a_join() {
    let (mut env, a, _) = two_items("reach-joins");
    take_file(&mut env, "s-run", &a, "src/a.rs");
    let url = put_pr(&mut env, &a, &[], PrState::Open);
    env.as_(&session("s-run"), |tx, ctx| ops::claim::claim(tx, ctx, ClaimKind::Pr, &url, ClaimHow::Explicit, None));
    read(&mut env, |r, ctx| ops::item_reach::people(r, ctx, &a));
    let consulted = ops::item_reach::consulted();
    let kinds: Vec<&str> = include_str!("../src/domain/event.rs")
        .lines()
        .filter_map(|l| l.trim().strip_prefix("pub const ")?.split_once(": &str = \"")?.1.strip_suffix("\";"))
        .collect();
    let revival = ["session.started"];
    let cannot = [
        ("run.queued", "a queued run is not live"),
        ("run.refused", "no run starts"),
        ("run.check_started", "a live run's step"),
        ("run.check_finished", "a live run's step"),
        ("run.error", "a run's failure"),
        ("run.ended", "ends a run"),
        ("run.lost", "ends a run"),
        ("run.usage", "token counts"),
        ("claim.released", "removes a claim"),
        ("claim.held", "a take landing; the take counted"),
        ("claim.cleared", "ends a file hold"),
        ("claim.refused", "a judgment on a take"),
        ("claim.conflict", "a judgment on a take"),
        ("claim.late", "a judgment on a take"),
        ("claim.unjudged", "a judgment on a take"),
        ("claim.gate", "a judgment on a take"),
        ("pr.linked", "who holds a PR changes only through claim.set"),
        ("pr.merged", "ends a PR"),
        ("pr.closed", "ends a PR"),
        ("pr.unlinked", "takes an item off a PR"),
        ("pr.link_proposed", "a proposal links nothing"),
        ("pr.link_dismissed", "a proposal links nothing"),
        ("pr.handed_over", "who holds a PR changes only through claim.set"),
        ("pr.ci", "no holder, item or branch change"),
        ("pr.jira_noted", "no holder, item or branch change"),
        ("pr.jira_note_failed", "no holder, item or branch change"),
        ("session.ended", "ends a session"),
        ("session.orchestrator_claimed", "a role, not liveness"),
        ("session.process", "a process record, not liveness"),
        ("session.named", "a name"),
        ("session.carried", "who carries on from an ended session; the session.started before it revives"),
        ("session.rested", "rest doesn't change liveness"),
        ("session.woke", "rest doesn't change liveness"),
        ("session.works_as", "a role, not liveness"),
        ("session.unreachable", "a delivery note"),
        ("session.reopened", "a mark; the session.started that follows revives it"),
        ("session.prompted", "a mark; liveness is unchanged"),
        ("session.open_failed", "a mark that a resume did not open; liveness is unchanged"),
        ("session.described", "a description, not liveness"),
        ("guest.added", "makes a guest, never on an item"),
        ("guest.revoked", "ends a guest"),
    ];
    for family in ["run", "claim", "pr", "session"] {
        assert!(consulted.contains(family), "people() reads {family}: {consulted:?}");
    }
    for read in &consulted {
        if read.contains('.') {
            assert!(ops::item_reach::JOINS.contains(&read.as_str()), "people() reads {read}, so it is a join");
            continue;
        }
        let families = if read == "session" { vec!["guest.".to_string()] } else { vec![] };
        let families: Vec<String> = families.into_iter().chain([format!("{read}.")]).collect();
        for kind in kinds.iter().filter(|k| families.iter().any(|f| k.starts_with(f.as_str()))) {
            let known = ops::item_reach::JOINS.contains(kind)
                || revival.contains(kind)
                || cannot.iter().any(|(k, _)| k == kind);
            assert!(
                known,
                "{kind} changes what people() reads ({read}): make it a join or say why it can't add a session"
            );
        }
    }
}

/// A stale session that comes back through a heartbeat or an inbox poll gets its item's waiting mail.
#[test]
fn a_session_coming_back_through_a_poll_gets_its_items_waiting_mail() {
    for (n, poll) in ["heartbeat", "inbox"].into_iter().enumerate() {
        let mut env = Env::new(&format!("reach-poll-{n}"));
        env.start_session("s-p");
        let x = env.work("Invoices");
        let run = env.builder("s-p", &x).unwrap();
        env.advance(13 * 60);
        let sent = post(&mut env, &human(), Some(&format!("work:{x}")), None, "stop before you push");
        assert!(sent.recipients.is_empty(), "{sent:?}");
        env.as_(&session("s-p"), |tx, ctx| match poll {
            "heartbeat" => ops::run::heartbeat(tx, ctx, &run.id),
            _ => ops::inbox::list(tx, ctx, "s-p").map(drop),
        });
        assert!(got(&mut env, "s-p", &sent.id), "{poll}");
    }
}

/// An ended session's polls do no item-mail work: being seen doesn't make it live.
#[cfg(feature = "test-fault")]
#[test]
fn an_ended_sessions_polls_do_no_item_mail_work() {
    let mut env = Env::new("reach-ended-polls");
    env.start_session("s-e");
    let x = env.work("Invoices");
    let run = env.builder("s-e", &x).unwrap();
    env.as_(&session("s-e"), |tx, ctx| ops::session::end(tx, ctx, "s-e", "exit", None));
    post(&mut env, &human(), Some(&format!("work:{x}")), None, "for whoever is on it");
    let reads = env.as_(&session("s-e"), |tx, ctx| {
        let before = ops::item_reach::people_reads();
        ops::run::heartbeat(tx, ctx, &run.id)?;
        ops::inbox::list(tx, ctx, "s-e")?;
        Ok(ops::item_reach::people_reads() - before)
    });
    assert_eq!(reads, 0);
}
