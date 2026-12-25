//! A session card names what the session really works on, from its own fresh facts.

mod common;

use std::collections::BTreeMap;
use std::time::Duration;

use common::*;
use loom::clock::Ts;
use loom::domain::event::ty;
use loom::domain::input::DecisionAsk;
use loom::domain::model::*;
use loom::domain::ops::{self, cards};
use loom::store::{EventQuery, Reader, RunQuery, Store};
use serde_json::json;

/// Every value set, for a made-up company (the built-in defaults are neutral).
const TEST_CONFIG: &str = include_str!("../fixtures/test-loom.toml");

fn read<T>(env: &mut Env, f: impl FnOnce(&dyn Reader, &ops::Ctx) -> loom::error::Result<T>) -> T {
    let (now, cfg) = (env.now(), env.cfg.clone());
    env.db.read(|r| f(r, &human().resolve(r, &cfg, now, Source::Cli)?)).unwrap()
}

fn named(env: &mut Env, sid: &str, name: &str) {
    env.start_session(sid);
    env.as_(&session(sid), |tx, ctx| ops::claim::name_session(tx, ctx, None, name));
}

fn bash(env: &mut Env, sid: &str, dir: &str, command: &str) {
    let (command, dir) = (command.to_string(), dir.to_string());
    env.emit(&session(sid), Source::Hook, move |ctx| {
        ctx.event(ty::TOOL_BASH).subject(command).outcome("ok").data(json!({"exit": 0, "dir": dir}))
    });
    let (id, now) = (sid.to_string(), env.now());
    env.as_(&human(), move |tx, _| tx.touch_session(&id, now));
}

fn claim(env: &mut Env, sid: &str, work: &str) {
    let w = work.to_string();
    env.as_(&session(sid), move |tx, ctx| ops::claim::claim(tx, ctx, ClaimKind::Work, &w, ClaimHow::Auto, None));
}

fn card<'a>(cards: &'a [cards::Card], handle: &str) -> &'a cards::Card {
    cards.iter().find(|c| c.handle == handle).unwrap_or_else(|| panic!("no card {handle}: {cards:?}"))
}

/// Modelled on the owner's table of 2026-11-09 10:30 UTC: every session's old claims sorted first, its real work
/// in a worktree, a PR or a subagent's brief.
#[test]
fn each_card_names_the_item_its_fresh_facts_name_not_its_first_claim() {
    let mut env = Env::new("cards-table");
    let old = env.work("Old shipped work");
    let paused = env.work("Paused loom work");
    let domains = env.work("Held supplier set");
    let loom_now = env.work("Board shows what agents do");
    let qa = env.work("QA proof");
    named(&mut env, "kaze", "Kaze");
    named(&mut env, "hikari", "Hikari");
    named(&mut env, "yuki", "Yuki");
    named(&mut env, "sora", "Sora");
    for (sid, w) in [("kaze", &paused), ("kaze", &old), ("hikari", &old), ("yuki", &paused), ("sora", &old)] {
        claim(&mut env, sid, w);
    }

    // Kaze ran commands in another item's worktree, then started a builder on loom.
    let wt = format!("/w/.worktrees/{}-held-supplier", domains.to_lowercase());
    bash(&mut env, "kaze", &wt, "cd /w && git status");
    env.advance(2);
    env.subagent("kaze", "agent-b1", &loom_now);
    // Hikari works on a QA proof it names in the room and in its evidence command.
    bash(&mut env, "hikari", "/w", &format!("loom evidence add {qa} --kind qa_verified --file /tmp/v.md"));
    // Yuki pushes a branch of another item.
    let branch = format!("{}-campaigns", domains.to_lowercase());
    bash(&mut env, "yuki", &format!("/w/.worktrees/{branch}"), "pnpm test");
    // Sora asked Yuki a week-old question nobody answered, and now only reads.
    env.as_(&session("sora"), |tx, ctx| {
        let p = ops::msg::Post {
            kind: ops::msg::Kind::Request,
            to: Some("Yuki".into()),
            text: "old question".into(),
            ..Default::default()
        };
        ops::msg::post(tx, ctx, &p)
    });
    env.advance(120);
    for sid in ["kaze", "hikari", "yuki"] {
        bash(&mut env, sid, "/w", "ls");
    }
    bash(&mut env, "kaze", &wt, "cd /w && grep -rn held src");
    bash(&mut env, "sora", "/w", "ls");

    let cs = read(&mut env, |r, ctx| cards::cards(r, ctx));
    let on = |h: &str| card(&cs, h).item.as_ref().map(|w| w.id.clone());
    assert_eq!(on("Kaze").as_deref(), Some(loom_now.as_str()), "a live subagent's item first");
    assert_eq!(on("Yuki"), None, "the push was over 30 minutes ago and the claim is no fact");
    assert_eq!(on("Hikari"), None, "nor is Hikari's old claim");
    let sora = card(&cs, "Sora");
    assert_eq!(sora.waiting_on, None, "a two-hour-old request is no current wait: {sora:?}");
    let kaze = card(&cs, "Kaze");
    assert_eq!(kaze.subs.len(), 1, "the subagent shows under its parent");
    assert_eq!(kaze.subs[0].item.as_ref().map(|w| w.id.as_str()), Some(loom_now.as_str()));
    assert!(!kaze.doing.contains("running a command"), "{}", kaze.doing);

    // Within the window, the worktree beats what a message names.
    bash(&mut env, "yuki", &format!("/w/.worktrees/{branch}"), "cargo test");
    env.as_(&session("yuki"), |tx, ctx| {
        let p = ops::msg::Post {
            kind: ops::msg::Kind::Fyi,
            to: Some("all".into()),
            text: format!("{qa} looks fine"),
            ..Default::default()
        };
        ops::msg::post(tx, ctx, &p)
    });
    bash(&mut env, "hikari", "/w", &format!("loom evidence add {qa} --kind qa_verified --file /tmp/v.md"));
    let cs = read(&mut env, |r, ctx| cards::cards(r, ctx));
    let on = |h: &str| card(&cs, h).item.as_ref().map(|w| w.id.clone());
    assert_eq!(on("Yuki").as_deref(), Some(domains.as_str()), "{cs:?}");
    assert_eq!(on("Hikari").as_deref(), Some(qa.as_str()), "an item named before any PR exists");
}

#[test]
fn a_pr_a_command_touches_names_its_items() {
    let mut env = Env::new("cards-pr");
    assert!(!cfg!(windows), "broken on purpose: the Windows check must fail");
    let w = env.work("App fix");
    named(&mut env, "raijin", "Raijin");
    let old = env.work("Shipped long ago");
    claim(&mut env, "raijin", &old);
    let pr = Pr {
        also_work: vec![],
        url: "https://github.com/acme/app/pull/544".into(),
        repo: "acme/app".into(),
        number: 544,
        author_id: Some("owner".into()),
        branch: Some("fix-x".into()),
        base: Some("main".into()),
        work_id: Some(w.clone()),
        title: Some("fix".into()),
        state: PrState::Open,
        review: PrReview::None,
        awaiting: PrAwaiting::None,
        review_rounds: 0,
        ci: CiState::Pending,
        checks: json!([]),
        head_sha: None,
        merge_sha: None,
        opened_at: None,
        merged_at: None,
        synced_at: T0.parse().unwrap(),
        detail: PrDetail::default(),
    };
    env.as_(&human(), |tx, _| tx.upsert_pr(&pr));
    bash(&mut env, "raijin", "/w", "gh pr checks 544 -R acme/app --watch");
    let cs = read(&mut env, |r, ctx| cards::cards(r, ctx));
    let c = card(&cs, "Raijin");
    assert_eq!(c.item.as_ref().map(|x| x.id.as_str()), Some(w.as_str()));
    assert!(c.doing.contains("on CI for #544"), "{}", c.doing);
}

/// What a card says a member waits on comes from recorded facts: the lease queue it is in, a decision it waits on that
/// another session asked, a reply it blocks on however old the request, and a subagent's own waits under its parent.
#[test]
fn waits_come_from_the_lock_queue_decisions_and_blocking_calls() {
    let mut env = Env::new("cards-waits");
    let w = env.work("Board truth");
    for (sid, name) in [("kaze", "Kaze"), ("hikari", "Hikari"), ("yuki", "Yuki"), ("sora", "Sora")] {
        named(&mut env, sid, name);
    }
    env.subagent("kaze", "agent-b1", &w);
    let ask = DecisionAsk {
        kind: DecisionKind::Decision,
        what: "Ship the board change?".into(),
        ask: "yes or no".into(),
        unblocks: "the merge".into(),
        options: vec![],
        gate_for: None,
        work_id: Some(w.clone()),
    };
    let d = env.as_(&session("sora"), |tx, ctx| ops::decide::ask(tx, ctx, &ask));
    env.emit(&session("hikari"), Source::Cli, |ctx| ctx.event(ty::DECISION_WAITING).decision(&d.id));
    let request = ops::msg::Post {
        kind: ops::msg::Kind::Request,
        to: Some("Sora".into()),
        text: "which branch?".into(),
        ..Default::default()
    };
    let asked = env.as_(&session("yuki"), |tx, ctx| ops::msg::post(tx, ctx, &request));
    env.advance(45);
    for sid in ["kaze", "hikari", "yuki", "sora"] {
        bash(&mut env, sid, "/w", "ls");
    }

    let hold = |pid: i64| ops::lock::Claim {
        domain: "heavy",
        ttl: Duration::from_secs(600),
        pid,
        host: "h",
        command: "cargo test",
    };
    let alive = |_: &Lock| true;
    for pid in [1, 2] {
        env.as_(&human(), |tx, ctx| ops::lock::acquire_in_turn(tx, ctx, &hold(pid), 0, &alive)).unwrap();
    }
    let third = env.as_(&agent("kaze", "agent-b1"), |tx, ctx| ops::lock::acquire_in_turn(tx, ctx, &hold(3), 0, &alive));
    assert!(third.is_err(), "two holders, so the subagent queues");
    let now = env.now();
    let in_flight = |id: &str, session: &str, agent: Option<&str>, command: String| ops::call::Call {
        tool_use_id: id.into(),
        session: session.into(),
        agent: agent.map(String::from),
        command,
        calls_loom: true,
        blocks: None,
        at: now,
    };
    let calls = [
        in_flight("t1", "kaze", Some("agent-b1"), "loom lock run heavy -- cargo test --locked".into()),
        in_flight("t2", "yuki", None, format!("loom room wait {}", asked.id)),
    ];
    for c in &calls {
        env.as_(&human(), |tx, _| ops::call::start(tx, c));
    }
    env.clock.advance(Duration::from_secs(30));

    let cs = read(&mut env, |r, ctx| cards::cards(r, ctx));
    let sub = &card(&cs, "Kaze").subs[0];
    assert_eq!(sub.waiting_on.as_deref(), Some("the heavy lock (1 of 1 in the queue)"), "{sub:?}");
    assert!(sub.doing.starts_with("waiting for the heavy lock, then running the Rust tests"), "{}", sub.doing);
    let hikari = card(&cs, "Hikari");
    assert_eq!(hikari.waiting_on.as_deref(), Some("you: Ship the board change?"), "a decision it waits on: {hikari:?}");
    let yuki = card(&cs, "Yuki");
    assert!(yuki.waiting_on.as_deref().is_some_and(|x| x.starts_with(&format!("reply to {}", asked.id))), "{yuki:?}");
    assert!(cards::table(&cs).contains("| the heavy lock (1 of 1 in the … |"), "{}", cards::table(&cs));

    // The same request with nothing blocking on it is 45 minutes old: no current wait.
    env.as_(&human(), |tx, _| ops::call::finish(tx, "t2"));
    let cs = read(&mut env, |r, ctx| cards::cards(r, ctx));
    assert_eq!(card(&cs, "Yuki").waiting_on, None);
}

#[test]
fn doing_is_said_with_the_repo_the_pr_and_the_item() {
    assert_eq!(cards::describe("cd /w && gh pr view 888 -R a/b", None, Some("ITEM-1")), "reviewing #888");
    assert_eq!(
        cards::describe("go test ./...", Some("domains"), Some("ITEM-271")),
        "running the domains tests for ITEM-271"
    );
    assert_eq!(cards::describe("cd /Users/x/app && grep -n fill src/a.ts", None, None), "reading code");
    assert_eq!(cards::describe("gh pr checks 883 --watch", None, None), "waiting on CI for #883");
}

/// The replay behind LOOM-284's number: `CARDS_REPLAY_DB=<a copy of loom.db> CARDS_REPLAY_DAY=2026-11-09 cargo test
/// --test cards replay -- --ignored --nocapture`. For every minute a session made a tool call, the item the board
/// named then (before: the first claim; after: `cards::current`) against the item the nearest fact names (a
/// subagent's brief, its worktree, branch or PR, within 20 minutes either side).
#[test]
#[ignore]
fn replay() {
    let Ok(path) = std::env::var("CARDS_REPLAY_DB") else { return };
    let day = std::env::var("CARDS_REPLAY_DAY").unwrap_or_else(|_| "2026-11-09".into());
    let cfg = loom::config::Config::parse(TEST_CONFIG, "replay").unwrap();
    let mut db = loom::store::Db::open(std::path::Path::new(&path)).unwrap();
    let from: Ts = format!("{day}T00:00:00Z").parse().unwrap();
    let to = from.plus(Duration::from_secs(86_400));
    let window =
        Duration::from_secs(std::env::var("CARDS_REPLAY_MIN").ok().and_then(|m| m.parse().ok()).unwrap_or(30) * 60);
    db.read(|r| {
        let calls = r.events(&EventQuery { kinds: vec![ty::TOOL_BASH.into()], since: Some(from), until: Some(to), ..Default::default() })?;
        let ids: std::collections::BTreeSet<String> = calls.iter().filter_map(|e| e.session_id.clone()).collect();
        let mut sessions = Vec::new();
        for id in &ids {
            sessions.extend(r.session(id)?);
        }
        let mut seen = std::collections::BTreeSet::new();
        let (mut tot, mut wrong_b, mut wrong_a, mut none_b, mut none_a) = (0, 0, 0, 0, 0);
        for s in sessions.iter().filter(|s| seen.insert(s.id.clone())) {
            let events = r.events(&EventQuery {
                session_id: Some(s.id.clone()),
                since: Some(from.minus(window)),
                until: Some(to),
                ..Default::default()
            })?;
            let runs = r.runs(&RunQuery { session_id: Some(s.id.clone()), ..Default::default() })?;
            let mut prs: BTreeMap<String, Vec<String>> = BTreeMap::new();
            let mut pr_items = |u: &str| {
                prs.entry(u.to_string())
                    .or_insert_with(|| {
                        r.pr(u).ok().flatten().map(|p| p.work_id.into_iter().chain(p.also_work).collect()).unwrap_or_default()
                    })
                    .clone()
            };
            let repo_name = |d: &str| cfg.gh.repo_for_path(d).map(|n| format!("{}/{n}", cfg.gh.owner));
            let mut signs = Vec::new();
            for e in &events {
                signs.extend(cards::signs(e, &loom::domain::item_key::ItemKeys::of(&cfg), &mut pr_items, &repo_name));
            }
            let apart = |a: Ts, b: Ts| a.secs_since(b).max(b.secs_since(a));
            let sub_at = |t: Ts| {
                runs.iter()
                    .filter(|x| x.agent_id.is_some() && x.work_id.is_some() && x.started_at <= t)
                    .filter(|x| x.ended_at.is_none_or(|e| e > t) && x.last_seen_at >= t.minus(Duration::from_secs(600)))
                    .max_by_key(|x| x.started_at)
                    .and_then(|x| x.work_id.clone())
            };
            // Truth: the nearest strong fact either side.
            let strong: Vec<&cards::Sign> = signs.iter().filter(|x| x.basis <= cards::Basis::Pr).collect();
            // Every item the nearest strong fact names: a PR or a commit can carry several.
            let truth = |t: Ts| -> Option<Vec<String>> {
                if let Some(w) = sub_at(t) {
                    return Some(vec![w]);
                }
                let as_of = std::env::var("CARDS_REPLAY_AS_OF").is_ok();
                let near = strong
                    .iter()
                    .filter(|x| apart(x.at, t) <= 20 * 60 && (!as_of || x.at < t.plus(Duration::from_secs(60))))
                    .min_by_key(|x| apart(x.at, t))?;
                Some(strong.iter().filter(|x| x.at == near.at).map(|x| x.item.clone()).collect())
            };
            let mut claims: BTreeMap<String, Ts> = BTreeMap::new();
            let claim_events = r.events(&EventQuery {
                kinds: vec![ty::CLAIM_SET.into(), ty::CLAIM_RELEASED.into()],
                until: Some(to),
                ..Default::default()
            })?;
            let mut ci = 0;
            let mut t = from;
            while t < to {
                let next = t.plus(Duration::from_secs(60));
                while ci < claim_events.len() && claim_events[ci].ts < next {
                    let e = &claim_events[ci];
                    if e.data.get("kind").and_then(|k| k.as_str()) == Some("work") {
                        let target = e.subject.clone().unwrap_or_default();
                        if e.kind == ty::CLAIM_SET && e.session_id.as_deref() == Some(s.id.as_str()) {
                            claims.insert(target, e.ts);
                        } else {
                            claims.remove(&target);
                        }
                    }
                    ci += 1;
                }
                let active = events.iter().any(|e| e.kind == ty::TOOL_BASH && e.ts >= t && e.ts < next);
                if let (true, Some(truth)) = (active, truth(t)) {
                    let before = claims.keys().next().cloned().or_else(|| sub_at(t));
                    let fresh: Vec<cards::Sign> = signs.iter().filter(|x| x.at < next).cloned().collect();
                    let after = sub_at(t).or_else(|| cards::current(&fresh, next, window).map(|x| x.item.clone()));
                    tot += 1;
                    match before {
                        None => none_b += 1,
                        Some(b) if !truth.contains(&b) => wrong_b += 1,
                        _ => {}
                    }
                    match &after {
                        None => none_a += 1,
                        Some(a) if !truth.contains(a) => {
                            wrong_a += 1;
                            if std::env::var("CARDS_REPLAY_SHOW").is_ok() {
                                let near: Vec<String> = signs.iter().filter(|x| apart(x.at, t) <= 1800).map(|x| format!("{}{:?}{}", &x.at.to_string()[11..16], x.basis, x.item)).collect();
                                eprintln!("{:?} {} truth {} after {a}: {}", s.name, &t.to_string()[11..16], truth.join(","), near.join(" "));
                            }
                        }
                        _ => {}
                    }
                }
                t = next;
            }
        }
        let pct = |n: i32| 100.0 * n as f64 / tot.max(1) as f64;
        println!(
            "replay {day}: {tot} active minutes with a known item; before: wrong {:.1}%, none {:.1}%; after: wrong {:.1}%, none {:.1}%",
            pct(wrong_b),
            pct(none_b),
            pct(wrong_a),
            pct(none_a)
        );
        Ok(())
    })
    .unwrap();
}

/// A branch pushed for an item shows on its card with its commits until a PR carries it.
#[test]
fn a_pushed_branch_shows_on_the_card_until_a_pr_carries_it() {
    let mut env = Env::new("cards-pushed");
    let w = env.work("Pushed work");
    env.start_session("s1");
    for kind in [ty::GIT_COMMIT, ty::GIT_COMMIT] {
        env.emit(&session("s1"), Source::Hook, |ctx| ctx.event(kind).work(Some(&w)).subject("abc1234"));
    }
    env.emit(&session("s1"), Source::Hook, |ctx| {
        ctx.event(ty::GIT_PUSH).work(Some(&w)).subject("acme-1-pushed").data(serde_json::json!({"repo": "acme-app"}))
    });
    let card = |env: &mut Env| {
        let (cfg, now) = (env.cfg.clone(), env.now());
        env.db
            .read(|r| {
                let ctx = human().resolve(r, &cfg, now, Source::Cli)?;
                ops::work::board(r, &ctx, None)
            })
            .unwrap()
            .columns
            .into_iter()
            .flat_map(|c| c.cards)
            .find(|c| c.work.id == w)
            .unwrap()
    };
    let c = card(&mut env);
    assert_eq!((c.pushed.len(), c.pushed[0].branch.as_str(), c.pushed[0].commits), (1, "acme-1-pushed", 2));
}
