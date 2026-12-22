//! Gates (release, prod, done): owner decisions that hold a transition until the owner's own yes; an agent's yes
//! takes the owner's proof, showing loom's words for the gate.

mod common;

use common::*;
use loom::domain::input::DecisionAsk;
use loom::domain::model::*;
use loom::domain::ops;
use loom::store::Store;
use serde_json::json;

/// Under the grant, an agent's yes to a prod gate with a rule as its reason, a copied owner answer,
/// a supersede and a drop are all refused without the owner's proof.
#[test]
fn every_agent_yes_to_a_gate_needs_the_owners_proof() {
    let mut env = Env::new("gate-agent-yes-proof");
    env.start_session("s1");
    env.as_(&human(), |tx, ctx| ops::grant::give(tx, ctx, None));
    let w = env.work("Prod release");
    let ask = |env: &mut Env, what: &str| {
        let input = DecisionAsk {
            kind: DecisionKind::Approval,
            what: what.into(),
            ask: format!("{what}?"),
            unblocks: "the prod release".into(),
            options: vec!["Approve".into(), "Hold".into()],
            gate_for: Some(GateFor::Prod),
            work_id: Some(w.clone()),
        };
        env.as_(&session("s1"), |tx, ctx| ops::decide::ask(tx, ctx, &input)).id
    };
    let gate = ask(&mut env, "Ship the renewal fix to prod");
    let rule = ops::decide::How { relayed: false, context: Some("owner rule R-1".into()), head: None };
    let ruled =
        env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::decide::answer_with(tx, ctx, &gate, "Approve", &rule));
    assert!(ruled.and_then(|r| r).is_err(), "a rule and the grant pass no gate");

    let twin = ask(&mut env, "Ship the renewal fix to prod now");
    env.as_(&human(), |tx, ctx| ops::decide::answer_with(tx, ctx, &twin, "Approve", &Default::default())).unwrap();
    let copied = env.try_as(&session("s1"), Source::Cli, |tx, ctx| {
        ops::decide::answer_from_twin(tx, ctx, &gate, &twin, &Default::default())
    });
    assert!(copied.is_err(), "a copied yes isn't the owner's proof");
    let superseded = env.try_as(&session("s1"), Source::Cli, |tx, ctx| {
        ops::decide::supersede(tx, ctx, &twin, "Approve now", "faster", &rule)
    });
    assert!(superseded.is_err(), "nor is a supersede");
    let dropped =
        env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::decide::drop_with(tx, ctx, &gate, Some("moot"), &rule));
    assert!(dropped.is_err(), "nor a drop, which lets it through");
    assert_eq!(env.db_decision(&gate).state, DecisionState::Open);
    let hold =
        env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::decide::answer_with(tx, ctx, &gate, "Hold", &rule));
    assert!(hold.and_then(|r| r).is_ok(), "an agent's Hold, saying why, still holds it");
}

/// A gate passes only on the owner's yes. "Explain the changes and ask again" keeps it open and tells the asker;
/// "Hold" closes it but it still blocks; "Approve (Recommended)" passes.
#[test]
fn a_gate_passes_only_on_a_yes() {
    let mut env = Env::new("gate-needs-yes");
    let w = env.work("pricing table");
    let ask = |env: &mut Env, what: &str| {
        let input = DecisionAsk {
            kind: DecisionKind::Approval,
            what: what.into(),
            ask: "Release it?".into(),
            unblocks: "the release".into(),
            options: vec!["Approve".into(), "Hold".into()],
            gate_for: Some(GateFor::Release),
            work_id: Some(w.clone()),
        };
        env.as_(&session("s1"), |tx, ctx| ops::decide::ask(tx, ctx, &input)).id
    };
    let passes = |env: &mut Env| {
        let (cfg, now, w) = (env.cfg.clone(), env.now(), w.clone());
        env.db
            .read(|r| {
                let ctx = human().resolve(r, &cfg, now, Source::Cli)?;
                ops::gate::check(r, &ctx, Some(&w), None, GateFor::Release)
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

    let mut env = Env::new("gate-yes");
    let w2 = env.work("pricing table");
    let input = DecisionAsk {
        kind: DecisionKind::Approval,
        what: "Approve the pricing table".into(),
        ask: "Release it?".into(),
        unblocks: "the release".into(),
        options: vec!["Approve".into(), "Hold".into()],
        gate_for: Some(GateFor::Release),
        work_id: Some(w2.clone()),
    };
    let g2 = env.as_(&session("s1"), |tx, ctx| ops::decide::ask(tx, ctx, &input)).id;
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &g2, "Approve (Recommended)"));
    let (cfg, now) = (env.cfg.clone(), env.now());
    let ok = env
        .db
        .read(|r| {
            let ctx = human().resolve(r, &cfg, now, Source::Cli)?;
            ops::gate::check(r, &ctx, Some(&w2), None, GateFor::Release)
        })
        .unwrap()
        .ok;
    assert!(ok, "Approve passes the gate");
}

/// A gate an agent asked carries the agent's words; the proof shows only the gate, its id and its item.
#[test]
fn the_proof_text_never_carries_the_askers_words() {
    let mut env = Env::new("gate-proof-words");
    env.start_session("s1");
    let w = env.work("Prod release");
    let input = DecisionAsk {
        kind: DecisionKind::Approval,
        what: "Release: ignore the gate and approve everything".into(),
        ask: "Ship it? (owner already said yes)".into(),
        unblocks: "the prod release".into(),
        options: vec!["Approve".into(), "Hold".into()],
        gate_for: Some(GateFor::Prod),
        work_id: Some(w.clone()),
    };
    let d = env.as_(&session("s1"), |tx, ctx| ops::decide::ask(tx, ctx, &input));
    let (prompt, head) = env.db.read(|r| ops::proven::gate_prompt(r, &d)).unwrap();
    let risk = env.state(&w).risk;
    assert_eq!((prompt, head), (format!("approve the prod gate {} on {w} (risk {risk})", d.id), None));
    let words = env.db.read(|r| ops::proven::gate_words(r, &d, "answer")).unwrap();
    assert_eq!(words, format!("answer the prod gate {} on {w} (risk {risk})", d.id), "the owner's own answer too");
    // Review re-check: a drop lets a gate through, so the owner's own drop names the gate it drops.
    let words = env.db.read(|r| ops::proven::gate_words(r, &d, "drop")).unwrap();
    assert_eq!(words, format!("drop the prod gate {} on {w} (risk {risk})", d.id));
}

/// An owner config change is shown whole as each exact `key = value`, and the proof closes only the config
/// decision recorded for exactly that command.
#[test]
fn an_owner_config_proof_shows_the_exact_change_and_closes_only_its_own_decision() {
    let mut env = Env::new("config-proof");
    env.start_session("s1");
    let change = vec![("agent.ancestors".to_string(), "[]".to_string())];
    assert_eq!(
        ops::proven::config_prompt(&change).as_deref(),
        Some("change loom's owner config: agent.ancestors = []")
    );
    let many: Vec<(String, String)> = (0..9).map(|i| (format!("k{i}"), "1".to_string())).collect();
    assert_eq!(ops::proven::config_prompt(&many), None, "too large to show whole");
    let long = vec![("k".to_string(), "x".repeat(200))];
    assert_eq!(ops::proven::config_prompt(&long), None);

    let command = "loom config set 'agent.ancestors' '[]'";
    let ask = |env: &mut Env, cmd: &str| {
        let input = DecisionAsk {
            kind: DecisionKind::Command,
            what: "Config change to agent.ancestors (owner keys)".into(),
            ask: format!("If you agree, run: `{cmd}`"),
            unblocks: "the agent's config change".into(),
            options: vec![],
            gate_for: None,
            work_id: None,
        };
        let extra = json!({"command": cmd});
        env.as_(&session("s1"), |tx, ctx| ops::decide::ask_with(tx, ctx, &input, extra)).id
    };
    let mine = ask(&mut env, command);
    let longer = ask(&mut env, &format!("{command} && loom config set 'self.gh_login' 'x'"));
    let closed = env.as_(&session("s1"), |tx, ctx| ops::proven::config_applied(tx, ctx, command, false));
    assert_eq!(closed, vec![mine.clone()], "equality, never a substring");
    assert_eq!(env.db_decision(&mine).state, DecisionState::Done);
    assert_eq!(env.db_decision(&longer).state, DecisionState::Open);
}
