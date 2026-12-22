//! A message in an item's thread (`work:<ID>`) reaches the sessions working on that item, never the whole room:
//! sessions with live runs on it, holding its claims, that wrote its handoff or already posted in its thread. With
//! nobody on it, it waits in the item's mailbox for the next session that takes the item.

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
    let thread = read(&mut env, |r, ctx| ops::room::thread(r, ctx, &b));
    assert!(thread.iter().any(|m| m.id == on_b.id), "an item's address puts the message in its thread");
}

/// The owner's thread composer names only the item: no `to` with an item is the item's people, never everyone.
#[test]
fn an_item_without_a_to_means_its_people() {
    let (mut env, a, _) = two_items("reach-no-to");
    let sent = post(&mut env, &human(), None, Some(&a), "pause the deploy");
    assert_eq!(sent.to, format!("work:{a}"));
    assert!(got(&mut env, "s-run", &sent.id));
    assert!(!got(&mut env, "s-other", &sent.id) && !got(&mut env, "s-idle", &sent.id));
    let from_main = post(&mut env, &session("s-run"), None, Some(&a), "taking the totals");
    assert!(!from_main.recipients.contains(&"s-run".to_string()), "never to the sender itself");
    assert!(from_main.recipients.contains(&"s-sub".to_string()));
}

/// Nobody live on the item: the message waits in the item's mailbox, and the next session that takes the item gets
/// it; an idle session never does.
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

/// A session that ended no longer counts as on the item: the message waits until one is back on it.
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

/// What the app's thread shows before sending: who a message would reach now, and why each.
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
    let view = read(&mut env, |r, ctx| ops::room::item_thread(r, ctx, &a));
    assert_eq!(view.reaches, reach);
    assert_eq!(view.work, a);
}

/// An unknown item is refused, never sent anywhere.
#[test]
fn an_unknown_item_is_refused() {
    let (mut env, _, _) = two_items("reach-unknown");
    let p = Post { to: Some("work:ITEM-999".into()), text: "hello?".into(), ..Default::default() };
    let err = env.try_as(&human(), Source::Cli, |tx, ctx| msg::post(tx, ctx, &p)).unwrap_err();
    assert_eq!(err.code, loom::error::ErrorCode::NotFound, "{err:?}");
}

/// A session alone on the item that writes in its thread reaches nobody: its message waits for the next session that
/// takes the item, and its own prompts never use it up.
#[test]
fn a_message_from_the_only_session_on_the_item_waits_for_the_next() {
    let mut env = Env::new("reach-alone");
    env.start_session("s-alone");
    env.start_session("s-next");
    let c = env.work("Taxes");
    env.builder("s-alone", &c).unwrap();
    let sent = post(&mut env, &session("s-alone"), None, Some(&c), "the VAT table is stale");
    assert!(sent.recipients.is_empty(), "{sent:?}");
    env.as_(&session("s-alone"), |tx, ctx| msg::deliver_pending(tx, ctx, "s-alone"));
    assert_eq!(read(&mut env, |r, ctx| ops::item_reach::preview(r, ctx, &c)).waiting, 1, "still waiting");
    env.builder("s-next", &c).unwrap();
    env.as_(&session("s-next"), |tx, ctx| msg::deliver_pending(tx, ctx, "s-next"));
    assert!(got(&mut env, "s-next", &sent.id), "the next session on the item got it");
}

/// A session that holds files reserved for the item is on it, though it has no run or claim there.
#[test]
fn a_file_hold_for_the_item_counts() {
    use loom::domain::event::ty;
    use loom::domain::ops::file_claim;
    let mut env = Env::new("reach-files");
    env.start_session("s-files");
    env.start_session("s-idle");
    let a = env.work("Invoices");
    let data = serde_json::json!({"repo": "acme-app", "branch": "b", "path": "src/a.rs", "by": "edit",
        "dir": "/w/s-files", "objects": "/w/.git/objects", "head": "h", "tree": "t", "work": a});
    env.as_(&session("s-files"), |tx, ctx| {
        let ev = ctx.event(ty::CLAIM_TAKE).subject("file:acme-app:src/a.rs").data(data);
        let take = ops::emit(tx, ctx, ev)?.expect("taken");
        let res = file_claim::held::parse(&take).expect("a reservation");
        file_claim::held::settle(tx, ctx, &res, &file_claim::Settle::Land(None))
    });
    let sent = post(&mut env, &human(), Some(&format!("work:{a}")), None, "careful with src/a.rs");
    assert_eq!(sent.recipients, ["s-files"], "{sent:?}");
    let reach = read(&mut env, |r, ctx| ops::item_reach::preview(r, ctx, &a));
    assert_eq!(reach.members[0].why, [ops::item_reach::Why::Files]);
}
