//! Event sequences through the real store and projection: the derived columns they must produce.

mod common;

use common::*;
use loom::domain::event::{NewEvent, ty};
use loom::domain::input::{DecisionAsk, EvidenceAdd, WorkCreate};
use loom::domain::model::*;
use loom::domain::ops;
use loom::error::ErrorCode;
use loom::store::{EventQuery, Store, WorkQuery};

fn pr_event(kind: &str, work: &str) -> impl FnOnce(&ops::Ctx) -> NewEvent {
    let work = work.to_string();
    let kind = kind.to_string();
    move |_| {
        NewEvent::new(&kind, "service:gh", Source::Sync)
            .work(Some(&work))
            .subject("https://github.com/acme/acme-app/pull/9")
    }
}

fn qa(env: &mut Env, work: &str, ok: bool) -> Evidence {
    let input = EvidenceAdd {
        work_id: work.into(),
        kind: EvidenceKind::QaVerified,
        proof_n: None,
        revision: None,
        reference: None,
        body_md: qa_body("3f9a2c1"),
        ok,
        flags: vec![],
    };
    env.as_(&session("s1"), |tx, ctx| ops::evidence::add(tx, ctx, &input))
}

#[test]
fn work_state_follows_runs_prs_and_evidence() {
    let mut env = Env::new("golden-work");
    env.start_session("s1");
    let w = env.work("Expiry alerts");
    assert_eq!(env.state(&w).state, WorkState::Todo);
    env.builder("s1", &w).unwrap();
    assert_eq!(env.state(&w).state, WorkState::InProgress);
    env.emit(&human(), Source::Sync, pr_event(ty::PR_OPENED, &w));
    assert_eq!(env.state(&w).state, WorkState::InReview);
    env.emit(&human(), Source::Sync, pr_event(ty::PR_MERGED, &w));
    assert_eq!(env.state(&w).state, WorkState::InReview, "a merge is not done");
    let e = qa(&mut env, &w, true);
    let done = env.state(&w);
    assert_eq!((done.state, done.overridden), (WorkState::Done, false));
    assert_eq!(e.revision.as_deref(), Some("3f9a2c1"));
    qa(&mut env, &w, false);
    assert_eq!(env.state(&w).state, WorkState::InProgress, "failing QA reopens");

    let changes = env
        .db
        .read(|r| {
            r.events(&EventQuery {
                kinds: vec![ty::WORK_STATE_CHANGED.into()],
                work_id: Some(w.clone()),
                ..Default::default()
            })
        })
        .unwrap();
    let path: Vec<String> = changes.iter().map(|e| e.data["to"].as_str().unwrap().to_string()).collect();
    assert_eq!(path, ["in_progress", "in_review", "done", "in_progress"]);
}

#[test]
fn owner_override_and_agent_refusal() {
    let mut env = Env::new("golden-override");
    env.start_session("s1");
    let w = env.work("Landing FAQ");
    let refused = env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::work::move_to(tx, ctx, &w, WorkState::Done));
    let err = refused.unwrap_err();
    assert_eq!(err.code, ErrorCode::Refused);
    assert!(err.message.contains("qa_verified"), "{}", err.message);
    assert_eq!(env.state(&w).state, WorkState::Todo);

    env.as_(&session("s1"), |tx, ctx| ops::work::move_to(tx, ctx, &w, WorkState::Backlog));
    assert_eq!(env.state(&w).state, WorkState::Backlog, "agents may prioritise");

    env.as_(&human(), |tx, ctx| ops::work::move_to(tx, ctx, &w, WorkState::Done));
    let done = env.state(&w);
    assert_eq!((done.state, done.overridden), (WorkState::Done, true), "done (owner override)");

    env.as_(&human(), |tx, ctx| ops::work::move_to(tx, ctx, &w, WorkState::InReview));
    qa(&mut env, &w, true);
    let verified = env.state(&w);
    assert_eq!((verified.state, verified.overridden), (WorkState::Done, false), "evidence clears the override");
}

#[test]
fn blocked_by_deps_gates_and_notes() {
    let mut env = Env::new("golden-blocked");
    env.start_session("s1");
    let a = env.work("Mail client");
    let b =
        env.work_with(WorkCreate { title: "Alert email".into(), blocked_by: vec![a.clone()], ..Default::default() });
    let blocked = env.state(&b);
    assert!(blocked.blocked);
    assert_eq!(
        blocked.blocked_reasons,
        vec![BlockReason::Dep { work_id: a.clone(), state: WorkState::Todo, stage: Stage::Planned }]
    );
    let refused = env.builder("s1", &b).unwrap_err();
    assert_eq!(refused.code, ErrorCode::Refused);

    let gate = DecisionAsk {
        kind: DecisionKind::Approval,
        what: "Approve copy".into(),
        ask: "Approve".into(),
        unblocks: "merge".into(),
        options: vec![],
        gate_for: Some(GateFor::Merge),
        work_id: Some(b.clone()),
    };
    let d = env.as_(&session("s1"), |tx, ctx| ops::decide::ask(tx, ctx, &gate));
    env.as_(&session("s1"), |tx, ctx| ops::work::block(tx, ctx, &b, "waiting for SMTP"));
    assert_eq!(env.state(&b).blocked_reasons.len(), 3);

    env.as_(&human(), |tx, ctx| ops::work::move_to(tx, ctx, &a, WorkState::Done));
    let agent_answer = env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::decide::answer(tx, ctx, &d.id, "ok"));
    assert_eq!(agent_answer.unwrap_err().code, ErrorCode::Refused, "only the owner passes a gate");
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &d.id, "Approve"));
    env.as_(&session("s1"), |tx, ctx| ops::work::unblock(tx, ctx, &b, None));
    let free = env.state(&b);
    assert!(!free.blocked, "{:?}", free.blocked_reasons);
}

#[test]
fn execution_states_and_card_summary() {
    let mut env = Env::new("golden-exec");
    env.start_session("s1");
    let w = env.work("DNS retry");
    let r = env.subagent("s1", "agent-1", &w);
    assert_eq!(r.exec_state, ExecState::Running);
    assert_eq!(env.state(&w).state, WorkState::InProgress);

    let ask = DecisionAsk {
        kind: DecisionKind::Decision,
        what: "Which resolver?".into(),
        ask: "Pick one".into(),
        unblocks: "the retry".into(),
        options: vec!["A".into(), "B".into()],
        gate_for: None,
        work_id: Some(w.clone()),
    };
    let d = env.as_(&agent("s1", "agent-1"), |tx, ctx| ops::decide::ask(tx, ctx, &ask));
    assert_eq!(d.run_id.as_deref(), Some(r.id.as_str()));
    assert_eq!(env.run(&r.id).exec_state, ExecState::AwaitingOwner);
    assert_eq!(env.state(&w).exec_summary.worst, Some(ExecState::AwaitingOwner));
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &d.id, "A"));
    assert_eq!(env.run(&r.id).exec_state, ExecState::Running);

    env.as_(&agent("s1", "agent-1"), |tx, ctx| ops::run::check(tx, ctx, &r.id, true, "gh pr checks"));
    assert_eq!(env.run(&r.id).exec_state, ExecState::Validating);
    env.as_(&agent("s1", "agent-1"), |tx, ctx| ops::run::check(tx, ctx, &r.id, false, "gh pr checks"));
    env.as_(&agent("s1", "agent-1"), |tx, ctx| ops::run::error(tx, ctx, &r.id, "usage_limit", "limit", None));
    assert_eq!(env.run(&r.id).exec_state, ExecState::Stalled);
    env.as_(&agent("s1", "agent-1"), |tx, ctx| ops::run::heartbeat(tx, ctx, &r.id));
    assert_eq!(env.run(&r.id).exec_state, ExecState::Running);

    env.as_(&session("s1"), |tx, ctx| ops::session::end(tx, ctx, "s1", "logout", None));
    let ended = env.run(&r.id);
    assert_eq!(ended.exec_state, ExecState::Interrupted);
    let summary = env.state(&w).exec_summary;
    assert_eq!(summary.worst, Some(ExecState::Interrupted));
    assert_eq!(summary.counts.get(&ExecState::Interrupted), Some(&1));
}

#[test]
fn a_silent_run_is_lost_after_sixteen_minutes() {
    let mut env = Env::new("golden-lost");
    env.start_session("s1");
    let w = env.work("Lost run");
    let r = env.builder("s1", &w).unwrap();
    env.advance(14);
    env.as_(&session("s1"), ops::run::sweep);
    assert_eq!(env.run(&r.id).exec_state, ExecState::Running);
    env.advance(2);
    let lost = env.as_(&session("s1"), ops::run::sweep);
    assert_eq!(lost.len(), 1);
    assert_eq!(env.run(&r.id).exec_state, ExecState::Lost);
    let session_run = env.as_(&session("s1"), |tx, ctx| ops::session::start(tx, ctx, "s1", None, "resume", None)).1;
    assert_eq!(session_run.exec_state, ExecState::Running, "an idle session is not lost");

    let brief = env.as_(&session("s1"), |tx, ctx| ops::run::resume(tx, ctx, &r.id)).unwrap();
    assert_eq!(brief.run.resumes_run_id.as_deref(), Some(r.id.as_str()));
    assert!(brief.brief.contains("git status"));
    assert_eq!(env.run(&r.id).resumed_by.as_deref(), Some(brief.run.id.as_str()));
    let summary = env.state(&w).exec_summary;
    assert_eq!(summary.worst, Some(ExecState::Running), "a resumed run no longer counts");
}

#[test]
fn capacity_queue_and_next_order() {
    let mut env = Env::new("golden-capacity");
    env.start_session("s1");
    env.as_(&session("s1"), |tx, ctx| ops::session::claim_orchestrator(tx, ctx, "s1"));
    let mut started = Vec::new();
    for i in 0..3 {
        let w = env.work(&format!("Item {i}"));
        started.push(env.builder("s1", &w).unwrap());
    }
    let low = env.work_with(WorkCreate { title: "Low".into(), priority: Some(Priority::Low), ..Default::default() });
    let fourth =
        env.work_with(WorkCreate { title: "Fourth".into(), priority: Some(Priority::Medium), ..Default::default() });
    let urgent =
        env.work_with(WorkCreate { title: "Urgent".into(), priority: Some(Priority::Urgent), ..Default::default() });
    let err = env.builder("s1", &fourth).unwrap_err();
    assert_eq!((err.code, err.exit), (ErrorCode::Capacity, 4));

    let mut q = start(&fourth);
    q.queue = true;
    let queued = env.as_(&session("s1"), |tx, ctx| ops::run::start(tx, ctx, &q)).unwrap();
    assert_eq!(queued.exec_state, ExecState::Queued);

    let now = env.now();
    let next = env.db.read(|r| {
        let ctx = human().resolve(r, &env.cfg, now, Source::Cli)?;
        ops::next::next(r, &ctx, 3)
    });
    let next = next.unwrap();
    let order: Vec<&str> = next.items.iter().map(|i| i.work_id.as_str()).collect();
    assert_eq!(order, [urgent.as_str(), fourth.as_str(), low.as_str()], "CER-507: urgent first, then the queue");
    assert_eq!(next.free_slots, 0);

    env.as_(&session("s1"), |tx, ctx| ops::run::stop(tx, ctx, &started[0].id, RunOutcome::Completed, None));
    let inbox = env.as_(&session("s1"), |tx, ctx| ops::inbox::list(tx, ctx, "s1"));
    assert_eq!(inbox.iter().filter(|i| i.kind == ty::CAPACITY_FREED).count(), 1);
    let promoted = env.builder("s1", &fourth).unwrap();
    assert_eq!(promoted.id, queued.id, "the queued run is promoted");
    assert_eq!(promoted.exec_state, ExecState::Running);
}

#[test]
fn review_load_and_model_window_hold_new_builders() {
    let mut env = Env::new("golden-limits");
    env.start_session("s1");
    let w = env.work("Fresh");
    env.as_(&human(), |tx, ctx| ops::usage::sample(tx, ctx, "seven_day", 86.0, None, None));
    assert_eq!(env.builder("s1", &w).unwrap_err().code, ErrorCode::Capacity);
    env.advance(61);
    assert!(env.builder("s1", &w).is_ok(), "a stale sample warns, it does not refuse");

    let mut env = Env::new("golden-review");
    env.start_session("s1");
    let fix = env.work("Fix");
    env.as_(&human(), |tx, ctx| ops::work::move_to(tx, ctx, &fix, WorkState::InReview));
    for i in 0..6 {
        let ask = DecisionAsk {
            kind: DecisionKind::Review,
            what: format!("Review {i}"),
            ask: "Review".into(),
            unblocks: "merge".into(),
            options: vec![],
            gate_for: None,
            work_id: None,
        };
        env.as_(&session("s1"), |tx, ctx| ops::decide::ask(tx, ctx, &ask));
    }
    let new = env.work("New");
    let err = env.builder("s1", &new).unwrap_err();
    assert!(err.message.contains("owner reviews 6/6"), "{}", err.message);
    assert!(env.builder("s1", &fix).is_ok(), "fixes on in_review work still start");
}

fn awaiting_owner_pr(env: &Env, n: i64, author: &str) -> Pr {
    Pr {
        also_work: vec![],
        url: format!("https://github.com/{}/repo-app/pull/{n}", env.cfg.gh.owner),
        repo: format!("{}/repo-app", env.cfg.gh.owner),
        number: n,
        author_id: Some(author.into()),
        branch: Some(format!("feature-{n}")),
        base: Some("main".into()),
        work_id: None,
        title: Some(format!("PR {n}")),
        state: PrState::Open,
        review: PrReview::None,
        awaiting: PrAwaiting::Owner,
        review_rounds: 0,
        ci: CiState::Success,
        checks: serde_json::json!([]),
        head_sha: None,
        merge_sha: None,
        opened_at: None,
        merged_at: None,
        synced_at: T0.parse().unwrap(),
        detail: PrDetail::default(),
    }
}

/// `loom next` held every agent on "owner reviews 11/6", counting the agents' own
/// PRs (they write as the owner), which Home leaves out; their review is owed through their gates.
#[test]
fn owner_review_load_counts_only_what_the_owner_owes() {
    let mut env = Env::new("golden-owner-owes");
    env.start_session("s1");
    let me = env.cfg.me.id.clone();
    for n in 1..=6 {
        let pr = awaiting_owner_pr(&env, n, &me);
        env.as_(&human(), |tx, _| tx.upsert_pr(&pr));
    }
    let w = env.work("Fresh");
    assert!(env.builder("s1", &w).is_ok(), "the owner's own PRs are not reviews the owner owes");
    let now = env.now();
    let (cap, home) = env
        .db
        .read(|r| {
            let ctx = human().resolve(r, &env.cfg, now, Source::Cli)?;
            Ok((ops::capacity::compute(r, &ctx)?, ops::home::home(r, &ctx)?))
        })
        .unwrap();
    let owner = cap.limits.iter().find(|l| l.name == "review.owner").unwrap();
    assert_eq!(owner.load, 0);
    assert!(home.needs_me.reviews.is_empty());

    let teammate = awaiting_owner_pr(&env, 7, "teammate");
    env.as_(&human(), |tx, _| tx.upsert_pr(&teammate));
    let cap = env.db.read(|r| ops::capacity::compute(r, &human().resolve(r, &env.cfg, now, Source::Cli)?)).unwrap();
    assert_eq!(cap.limits.iter().find(|l| l.name == "review.owner").unwrap().load, 1);

    // A ready gate on a PR that merged since waits on nobody.
    let mut merged = awaiting_owner_pr(&env, 8, &me);
    merged.state = PrState::Merged;
    env.as_(&human(), |tx, _| tx.upsert_pr(&merged));
    let gate = DecisionAsk {
        kind: DecisionKind::Approval,
        what: "Merge gate: app#8 changes billing paths".into(),
        ask: "Approve the billing change".into(),
        unblocks: format!("{w} merge ({})", merged.url),
        options: vec!["Approve".into(), "Hold".into()],
        gate_for: Some(GateFor::Merge),
        work_id: Some(w.clone()),
    };
    let d = env.as_(&human(), |tx, ctx| ops::decide::ask(tx, ctx, &gate));
    let id = d.id.clone();
    env.emit(&human(), Source::Sync, |ctx| {
        NewEvent::new(ty::DECISION_STAGED, &ctx.actor.id, Source::Sync)
            .decision(&id)
            .data(serde_json::json!({"to": "ready", "why": "reviewed"}))
    });
    let now = env.now();
    let cap = env.db.read(|r| ops::capacity::compute(r, &human().resolve(r, &env.cfg, now, Source::Cli)?)).unwrap();
    assert_eq!(cap.limits.iter().find(|l| l.name == "review.owner").unwrap().load, 1, "the merged PR's gate");
}

#[test]
fn retry_ceiling_refuses_and_asks_to_replan_once() {
    let mut env = Env::new("golden-retry");
    env.start_session("s1");
    let w = env.work("Flaky");
    for _ in 0..3 {
        let r = env.builder("s1", &w).unwrap();
        env.as_(&session("s1"), |tx, ctx| ops::run::stop(tx, ctx, &r.id, RunOutcome::Failed, None));
    }
    for _ in 0..2 {
        let err = env.builder("s1", &w).unwrap_err();
        assert_eq!(err.code, ErrorCode::Refused);
    }
    let open = env.db.read(|r| r.decisions(&Default::default())).unwrap();
    assert_eq!(open.iter().filter(|d| d.what.starts_with(&format!("Replan {w}?"))).count(), 1);
    env.advance(24 * 60 + 1);
    assert!(env.builder("s1", &w).is_ok(), "the window moves on");
}

#[test]
fn an_answer_reaches_the_asking_session_exactly_once() {
    let mut env = Env::new("golden-inbox");
    env.start_session("s1");
    env.start_session("s2");
    let ask = DecisionAsk {
        kind: DecisionKind::Decision,
        what: "Ship today?".into(),
        ask: "Yes or no".into(),
        unblocks: "the release".into(),
        options: vec!["Yes".into(), "No".into()],
        gate_for: None,
        work_id: None,
    };
    let d = env.as_(&session("s1"), |tx, ctx| ops::decide::ask(tx, ctx, &ask));
    assert!(env.as_(&session("s1"), |tx, ctx| ops::inbox::list(tx, ctx, "s1")).is_empty());
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &d.id, "Yes"));
    let first = env.as_(&session("s1"), |tx, ctx| ops::inbox::list(tx, ctx, "s1"));
    let again = env.as_(&session("s1"), |tx, ctx| ops::inbox::list(tx, ctx, "s1"));
    assert_eq!(first.len(), 1);
    assert_eq!(first, again, "listed until acked, never twice");
    assert!(first[0].text.contains("answered by owner: Yes"), "{}", first[0].text);
    assert!(env.as_(&session("s2"), |tx, ctx| ops::inbox::list(tx, ctx, "s2")).is_empty());
    let seq = first[0].seq;
    let acked = env.as_(&session("s1"), |tx, ctx| ops::inbox::ack(tx, ctx, "s1", &[seq, seq]));
    assert_eq!(acked.acked, vec![seq]);
    assert!(env.as_(&session("s1"), |tx, ctx| ops::inbox::list(tx, ctx, "s1")).is_empty());
}

#[test]
fn dead_sessions_items_are_adopted() {
    let mut env = Env::new("golden-adopt");
    env.start_session("s1");
    let w = env.work("Comment target");
    env.as_(&session("s1"), |tx, ctx| ops::session::end(tx, ctx, "s1", "crash", None));
    env.as_(&human(), |tx, ctx| ops::work::comment(tx, ctx, &w, "Use the existing template"));
    env.start_session("s2");
    let adopted = env.as_(&session("s2"), |tx, ctx| ops::inbox::adopt(tx, ctx, "s2"));
    assert_eq!(adopted.adopted.len(), 1);
    let items = env.as_(&session("s2"), |tx, ctx| ops::inbox::list(tx, ctx, "s2"));
    assert!(items[0].text.contains("commented on"), "{}", items[0].text);
    let seq = items[0].seq;
    env.as_(&session("s2"), |tx, ctx| ops::inbox::ack(tx, ctx, "s2", &[seq]));
    env.as_(&session("s2"), |tx, ctx| ops::session::end(tx, ctx, "s2", "exit", None));
    env.start_session("s3");
    let again = env.as_(&session("s3"), |tx, ctx| ops::inbox::adopt(tx, ctx, "s3"));
    assert!(again.adopted.is_empty(), "a delivered item is never adopted again");
}

/// Mail waits for its session until the session has been silent for `runs.lost_after`, to the millisecond (the rule the
/// room and the lanes use); from then a peer adopts it.
#[test]
fn a_quiet_sessions_mail_is_adopted_from_lost_after_on() {
    let mut env = Env::new("golden-adopt-quiet");
    env.start_session("s1");
    let w = env.work("Comment target");
    env.as_(&human(), |tx, ctx| ops::work::comment(tx, ctx, &w, "Use the existing template"));
    env.start_session("s2");
    let one_ms = std::time::Duration::from_millis(1);
    env.clock.advance(env.cfg.lost_after().unwrap() - one_ms);
    let early = env.as_(&session("s2"), |tx, ctx| ops::inbox::adopt(tx, ctx, "s2"));
    assert!(early.adopted.is_empty(), "a millisecond short of lost_after, s1 keeps its mail");
    env.clock.advance(one_ms);
    let adopted = env.as_(&session("s2"), |tx, ctx| ops::inbox::adopt(tx, ctx, "s2"));
    assert_eq!(adopted.adopted.len(), 1, "at lost_after s1 is quiet");
}

#[test]
fn a_linear_import_keeps_its_number() {
    let mut env = Env::new("golden-import");
    let input = WorkCreate {
        title: "Imported".into(),
        ext_source: Some(ExtSource::Linear),
        ext_ref: Some("CER-45".into()),
        ..Default::default()
    };
    assert_eq!(env.work_with(input.clone()), "CER-45");
    let dup = env.try_as(&human(), Source::Import, |tx, ctx| ops::work::create(tx, ctx, &input)).unwrap_err();
    assert_eq!(dup.exit, 2);
    assert_eq!(env.work("Next"), "CER-46");
}

#[test]
fn a_subagent_bound_before_it_starts_picks_up_its_work() {
    let mut env = Env::new("golden-bind");
    let parent = env.start_session("s1");
    let w = env.work("Bound later");
    let bound = env.as_(&session("s1"), |tx, ctx| ops::run::bind(tx, ctx, "agent-9", &w, Some(&parent.id), None));
    assert!(bound.is_none());
    let mut input = start(&w);
    input.work_id = None;
    input.agent_id = Some("agent-9".into());
    input.enforce = false;
    let r = env.as_(&session("s1"), |tx, ctx| ops::run::start(tx, ctx, &input)).unwrap();
    assert_eq!(r.work_id.as_deref(), Some(w.as_str()));
    assert_eq!(r.parent_run_id.as_deref(), Some(parent.id.as_str()));
    assert_eq!(env.state(&w).state, WorkState::InProgress);
}

#[test]
fn rebuild_reproduces_every_derived_column() {
    let mut env = Env::new("golden-rebuild");
    env.start_session("s1");
    env.as_(&session("s1"), |tx, ctx| ops::session::claim_orchestrator(tx, ctx, "s1"));
    let a = env.work("Alpha");
    let b = env.work_with(WorkCreate {
        title: "Beta".into(),
        blocked_by: vec![a.clone()],
        proofs: vec!["p".into()],
        ..Default::default()
    });
    let ra = env.subagent("s1", "ag-a", &a);
    env.emit(&human(), Source::Sync, pr_event(ty::PR_OPENED, &a));
    let turn = TokenUsage { tokens_in: 10, tokens_out: 3, cache_read: 900, cache_write: 40, model: None };
    env.as_(&agent("s1", "ag-a"), |tx, ctx| ops::run::add_tokens(tx, ctx, &ra.id, &turn, false));
    env.as_(&human(), |tx, ctx| ops::work::move_to(tx, ctx, &a, WorkState::Done));
    let ask = DecisionAsk {
        kind: DecisionKind::Approval,
        what: "Approve".into(),
        ask: "ok?".into(),
        unblocks: "merge".into(),
        options: vec![],
        gate_for: Some(GateFor::Merge),
        work_id: Some(b.clone()),
    };
    let d = env.as_(&agent("s1", "ag-a"), |tx, ctx| ops::decide::ask(tx, ctx, &ask));
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &d.id, "Approve"));
    let rb = env.builder("s1", &b).unwrap();
    let ev = EvidenceAdd {
        work_id: b.clone(),
        kind: EvidenceKind::Test,
        proof_n: Some(1),
        revision: None,
        reference: None,
        body_md: "cargo test".into(),
        ok: true,
        flags: vec![],
    };
    env.as_(&session("s1"), |tx, ctx| ops::evidence::add(tx, ctx, &ev));
    env.advance(20);
    env.as_(&session("s1"), ops::run::sweep);
    env.as_(&session("s1"), |tx, ctx| ops::run::resume(tx, ctx, &rb.id)).unwrap();
    env.as_(&session("s1"), |tx, ctx| ops::session::end(tx, ctx, "s1", "exit", None));

    let before = env.db.write(|tx| tx.projection_dump()).unwrap();
    let report = env.as_(&human(), ops::rebuild::rebuild);
    let after = env.db.write(|tx| tx.projection_dump()).unwrap();
    assert_eq!(report.changed, 0);
    assert_eq!(before.join("\n"), after.join("\n"), "byte-identical derived columns");
    assert!(report.events > 20);

    let mut drifted = env.state(&b);
    drifted.state = WorkState::Cancelled;
    env.db.write(|tx| tx.update_work(&drifted)).unwrap();
    let fixed = env.as_(&human(), ops::rebuild::rebuild);
    assert_eq!(fixed.changed, 1);
    assert_eq!(env.state(&b).state, WorkState::InProgress);
}

#[test]
fn rebuild_is_exact_for_a_run_bound_after_it_started() {
    let mut env = Env::new("golden-rebind");
    env.start_session("s1");
    let first = env.work("First");
    let second = env.work("Second");
    let mut input = start(&first);
    input.work_id = None;
    input.agent_id = Some("late".into());
    input.enforce = false;
    let r = env.as_(&session("s1"), |tx, ctx| ops::run::start(tx, ctx, &input)).unwrap();
    env.advance(5);
    env.as_(&session("s1"), |tx, ctx| ops::run::bind(tx, ctx, &r.id, &first, None, None));
    env.advance(5);
    env.as_(&session("s1"), |tx, ctx| ops::run::bind(tx, ctx, &r.id, &second, None, None));
    let bound_at = env.state(&first).state_since;
    let report = env.as_(&human(), ops::rebuild::rebuild);
    assert_eq!(report.changed, 0);
    assert_eq!(env.state(&first).state, WorkState::InProgress, "the earlier binding still started it");
    assert_eq!(env.state(&first).state_since, bound_at);
    assert_eq!(env.run(&r.id).work_id.as_deref(), Some(second.as_str()));
}

#[test]
fn a_pending_rebind_back_to_an_earlier_item_wins() {
    let mut env = Env::new("golden-pending-rebind");
    env.start_session("s1");
    let first = env.work("First");
    let second = env.work("Second");
    for w in [&first, &second, &first] {
        env.as_(&session("s1"), |tx, ctx| ops::run::bind(tx, ctx, "agent-r", w, None, None));
    }
    let mut input = start(&first);
    input.work_id = None;
    input.agent_id = Some("agent-r".into());
    input.enforce = false;
    let r = env.as_(&session("s1"), |tx, ctx| ops::run::start(tx, ctx, &input)).unwrap();
    assert_eq!(r.work_id.as_deref(), Some(first.as_str()));
}

#[test]
fn binding_an_other_run_makes_it_a_builder() {
    let mut env = Env::new("golden-bind-kind");
    env.start_session("s1");
    let w = env.work("Kind");
    let mut input = start(&w);
    input.kind = RunKind::Other;
    input.work_id = None;
    input.agent_id = Some("other-1".into());
    input.enforce = false;
    let r = env.as_(&session("s1"), |tx, ctx| ops::run::start(tx, ctx, &input)).unwrap();
    assert_eq!(r.kind, RunKind::Other);
    let bound = env.as_(&session("s1"), |tx, ctx| ops::run::bind(tx, ctx, "other-1", &w, None, None)).unwrap();
    assert_eq!(bound.kind, RunKind::Builder);

    let later = env.work("Later");
    env.as_(&session("s1"), |tx, ctx| ops::run::bind(tx, ctx, "other-2", &later, None, Some(RunKind::Reviewer)));
    input.agent_id = Some("other-2".into());
    let pending = env.as_(&session("s1"), |tx, ctx| ops::run::start(tx, ctx, &input)).unwrap();
    assert_eq!(pending.kind, RunKind::Reviewer);
    assert_eq!(env.as_(&human(), ops::rebuild::rebuild).changed, 0);
}

#[test]
fn answering_the_replan_decision_lets_the_item_run_again() {
    let mut env = Env::new("golden-replan");
    env.start_session("s1");
    let w = env.work("Flaky again");
    for _ in 0..3 {
        let r = env.builder("s1", &w).unwrap();
        env.as_(&session("s1"), |tx, ctx| ops::run::stop(tx, ctx, &r.id, RunOutcome::Failed, None));
    }
    let err = env.builder("s1", &w).unwrap_err();
    let d = err.details["decision_id"].as_str().unwrap().to_string();
    env.advance(1);
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &d, "Retry as is"));
    let r = env.builder("s1", &w).expect("the owner's answer unblocks the item");
    env.as_(&session("s1"), |tx, ctx| ops::run::stop(tx, ctx, &r.id, RunOutcome::Failed, None));
    assert!(env.builder("s1", &w).is_ok(), "only failures after the answer count");
}

#[test]
fn a_re_fired_hook_is_a_full_no_op() {
    let mut env = Env::new("golden-refire");
    let key = Some("hook:s1:session-start:1");
    let first = env.as_(&session("s1"), |tx, ctx| ops::session::start(tx, ctx, "s1", None, "startup", key)).1;
    env.as_(&session("s1"), |tx, ctx| ops::session::end(tx, ctx, "s1", "exit", Some("hook:s1:end:1")));
    env.advance(3);
    let again = env.as_(&session("s1"), |tx, ctx| ops::session::start(tx, ctx, "s1", None, "startup", key)).1;
    assert_eq!(again.id, first.id, "no second session run");
    let ended = env.db.read(|r| r.session("s1")).unwrap().unwrap();
    assert!(ended.ended_at.is_some(), "the re-fire did not reopen the session");
    env.as_(&session("s1"), |tx, ctx| ops::session::end(tx, ctx, "s1", "exit", Some("hook:s1:end:1")));
    let starts = env
        .db
        .read(|r| {
            r.events(&EventQuery {
                kinds: vec![ty::SESSION_STARTED.into(), ty::SESSION_ENDED.into()],
                ..Default::default()
            })
        })
        .unwrap();
    assert_eq!(starts.len(), 2);
}

#[test]
fn secrets_never_reach_the_lock_or_the_log() {
    let mut env = Env::new("golden-mask");
    let claim = ops::lock::Claim {
        domain: "heavy",
        ttl: std::time::Duration::from_secs(60),
        pid: 1,
        host: "h",
        command: "FOO_TOKEN=abc mvn -Ddb.password=hunter2 test",
    };
    env.as_(&human(), |tx, ctx| ops::lock::try_acquire(tx, ctx, &claim, &|_| true));
    let lock = env.db.read(|r| r.lock("heavy")).unwrap().unwrap();
    assert_eq!(lock.command.as_deref(), Some("FOO_TOKEN=*** mvn -Ddb.password=*** test"));
    env.emit(&session("s1"), Source::Hook, |ctx| {
        ctx.event(ty::TOOL_BASH).subject("curl -H 'Authorization: Bearer ghp_abcdef123' https://u:p@x.test")
    });
    let logged = env
        .db
        .read(|r| {
            r.events(&EventQuery { kinds: vec![ty::TOOL_BASH.into(), ty::LOCK_ACQUIRED.into()], ..Default::default() })
        })
        .unwrap();
    let text = serde_json::to_string(&logged).unwrap();
    for secret in ["abc", "hunter2", "abcdef123", "u:p@"] {
        assert!(!text.contains(secret), "{secret} leaked: {text}");
    }
}

#[test]
fn decompose_needs_the_owners_approval_of_this_plan() {
    let mut env = Env::new("golden-decompose");
    env.start_session("s1");
    let parent = env.work("Expiry alerts");
    let other = env.work("Something else");
    let plan: loom::domain::input::PlanFile = toml::from_str(include_str!("../fixtures/cli/plan.toml")).unwrap();
    let dry = env.as_(&session("s1"), |tx, ctx| ops::work::decompose(tx, ctx, &parent, Some(&plan), None));
    assert!(!dry.applied);
    assert_eq!(dry.items[1].blocked_by, vec![dry.items[0].id.clone()]);
    let ask = |work: &str| DecisionAsk {
        kind: DecisionKind::Approval,
        what: "Approve the plan".into(),
        ask: "Approve".into(),
        unblocks: "the children".into(),
        options: vec![],
        gate_for: None,
        work_id: Some(work.to_string()),
    };
    let unrelated = env.as_(&session("s1"), |tx, ctx| ops::decide::ask(tx, ctx, &ask(&other)));
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &unrelated.id, "Approve"));
    let refused = env.try_as(&session("s1"), Source::Cli, |tx, ctx| {
        ops::work::decompose(tx, ctx, &parent, Some(&plan), Some(&unrelated.id))
    });
    assert_eq!(refused.unwrap_err().code, ErrorCode::Refused, "another item's approval does not count");
    let mine = env.as_(&session("s1"), |tx, ctx| ops::decide::ask(tx, ctx, &ask(&parent)));
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &mine.id, "Approve"));
    let applied =
        env.as_(&session("s1"), |tx, ctx| ops::work::decompose(tx, ctx, &parent, Some(&plan), Some(&mine.id)));
    assert!(applied.applied);
    let child = env.state(&applied.items[1].id);
    assert_eq!(child.parent_id.as_deref(), Some(parent.as_str()));
    assert!(child.blocked, "the second child waits for the first");
}

#[test]
fn decompose_keeps_a_plan_item_that_names_an_existing_child() {
    let mut env = Env::new("golden-decompose-existing");
    env.start_session("s1");
    let parent = env.work("Expiry alerts");
    let core = env.work_with(WorkCreate {
        title: "Reminder scheduler".into(),
        parent_id: Some(parent.clone()),
        ..Default::default()
    });
    let stray = env.work("Not a child");
    let mut plan: loom::domain::input::PlanFile = toml::from_str(include_str!("../fixtures/cli/plan.toml")).unwrap();
    plan.items[0].existing = Some(stray.clone());
    let wrong =
        env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::work::decompose(tx, ctx, &parent, Some(&plan), None));
    assert_eq!(wrong.unwrap_err().code, ErrorCode::Usage, "an existing item outside the parent is refused");
    plan.items[0].existing = Some(core.clone());
    let ask = DecisionAsk {
        kind: DecisionKind::Approval,
        what: "Approve the plan".into(),
        ask: "Approve".into(),
        unblocks: "the children".into(),
        options: vec![],
        gate_for: None,
        work_id: Some(parent.clone()),
    };
    let d = env.as_(&session("s1"), |tx, ctx| ops::decide::ask(tx, ctx, &ask));
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &d.id, "Approve"));
    let applied = env.as_(&session("s1"), |tx, ctx| ops::work::decompose(tx, ctx, &parent, Some(&plan), Some(&d.id)));
    assert_eq!(applied.items[0].id, core, "the plan item is the existing child");
    assert!(applied.items[0].existing);
    let children =
        env.db.read(|r| r.works(&WorkQuery { parent_id: Some(parent.clone()), ..Default::default() })).unwrap();
    assert_eq!(children.len(), plan.items.len(), "no duplicate of the existing child: {children:?}");
    assert!(env.state(&applied.items[1].id).blocked, "a new child still waits on the existing one");
}

#[test]
fn every_refused_start_is_recorded() {
    let mut env = Env::new("golden-refused");
    env.start_session("s1");
    let a = env.work("Blocker");
    let b = env.work_with(WorkCreate { title: "Blocked".into(), blocked_by: vec![a.clone()], ..Default::default() });
    env.builder("s1", &b).unwrap_err();
    env.as_(&human(), |tx, ctx| ops::work::move_to(tx, ctx, &a, WorkState::Done));
    env.builder("s1", &a).unwrap_err();
    let refused =
        env.db.read(|r| r.events(&EventQuery { kinds: vec![ty::RUN_REFUSED.into()], ..Default::default() })).unwrap();
    let limits: Vec<&str> = refused.iter().map(|e| e.data["limit"].as_str().unwrap_or("?")).collect();
    assert_eq!(limits, ["blocked", "done"]);
}

#[test]
fn next_offers_no_resume_while_owner_reviews_are_full() {
    let mut env = Env::new("golden-next-review");
    env.start_session("s1");
    let w = env.work("Will be lost");
    env.builder("s1", &w).unwrap();
    env.advance(16);
    env.as_(&session("s1"), ops::run::sweep);
    for i in 0..6 {
        let ask = DecisionAsk {
            kind: DecisionKind::Review,
            what: format!("Review {i}"),
            ask: "Review".into(),
            unblocks: "merge".into(),
            options: vec![],
            gate_for: None,
            work_id: None,
        };
        env.as_(&session("s1"), |tx, ctx| ops::decide::ask(tx, ctx, &ask));
    }
    let now = env.now();
    let next = env
        .db
        .read(|r| {
            let ctx = human().resolve(r, &env.cfg, now, Source::Cli)?;
            ops::next::next(r, &ctx, 3)
        })
        .unwrap();
    assert!(next.items.is_empty(), "{:?}", next.items);
    assert!(next.held_by.unwrap().contains("owner reviews"));
}

#[test]
fn the_board_shows_done_for_the_last_fourteen_days_by_default() {
    let mut env = Env::new("golden-board-done");
    let old = env.work("Old");
    env.as_(&human(), |tx, ctx| ops::work::move_to(tx, ctx, &old, WorkState::Done));
    env.advance(15 * 24 * 60);
    let recent = env.work("Recent");
    env.as_(&human(), |tx, ctx| ops::work::move_to(tx, ctx, &recent, WorkState::Done));
    let now = env.now();
    let done = |since: Option<loom::clock::Ts>, env: &mut Env| -> Vec<String> {
        let board = env
            .db
            .read(|r| {
                let ctx = human().resolve(r, &env.cfg, now, Source::Ui)?;
                ops::work::board(r, &ctx, since)
            })
            .unwrap();
        let col = board.columns.into_iter().find(|c| c.state == WorkState::Done).unwrap();
        col.cards.into_iter().map(|c| c.work.id).collect()
    };
    assert_eq!(done(None, &mut env), vec![recent.clone()]);
    assert_eq!(done(Some(T0.parse().unwrap()), &mut env), vec![old, recent]);
}

/// An item with no real owner stays unassigned: `work new --unassigned` and `--accountable ""` store none,
/// the edit is an event that a rebuild keeps, and its Jira card has no assignee though the owner has an account.
#[test]
fn an_unassigned_item_stays_unassigned_through_a_rebuild_and_in_jira() {
    let mut env = Env::new("golden-unassigned");
    env.cfg.jira.accounts.insert("owner".into(), "acc-owner".into());
    let epic = env.work_with(WorkCreate { title: "Parent".into(), unassigned: true, ..Default::default() });
    assert_eq!(env.state(&epic).accountable_id, None);
    let both = env.try_as(&human(), Source::Cli, |tx, ctx| {
        ops::work::create(
            tx,
            ctx,
            &WorkCreate {
                title: "Both".into(),
                accountable_id: Some("owner".into()),
                unassigned: true,
                ..Default::default()
            },
        )
    });
    assert_eq!(both.unwrap_err().exit, 2, "accountable and unassigned at once is refused");
    let child = env.work_with(WorkCreate { title: "Part".into(), parent_id: Some(epic.clone()), ..Default::default() });
    let clear: loom::domain::input::WorkEdit = serde_json::from_str(r#"{"accountable_id": ""}"#).unwrap();
    env.as_(&human(), |tx, ctx| ops::work::edit(tx, ctx, &child, &clear));
    let edited = env.db.read(|r| {
        r.events(&EventQuery {
            kinds: vec![ty::WORK_EDITED.into()],
            work_id: Some(child.clone()),
            ..Default::default()
        })
    });
    assert_eq!(edited.unwrap()[0].data["accountable_id"], serde_json::Value::Null, "the edit records the unassignment");
    env.as_(&human(), |tx, ctx| ops::rebuild::rebuild(tx, ctx));
    assert_eq!((env.state(&epic).accountable_id, env.state(&child).accountable_id), (None, None), "a rebuild keeps it");
    let (cfg, now) = (env.cfg.clone(), env.now());
    let cards = env.db.read(|r| loom::jira::card::cards(r, &human().resolve(r, &cfg, now, Source::Cli)?)).unwrap();
    let assignee = |id: &str| cards.iter().find(|c| c.work_id == id).map(|c| c.assignee.clone());
    assert_eq!(assignee(&epic), Some(None), "an unassigned card gets no assignee");
    let team = env.db.read(|r| ops::load::team(r, &human().resolve(r, &cfg, now, Source::Cli)?)).unwrap();
    let carried: Vec<&String> = team.people.iter().chain(&team.sessions).flat_map(|l| &l.open).collect();
    assert!(!carried.contains(&&child) && !carried.contains(&&epic), "nobody's load: {carried:?}");
}

#[test]
fn an_edit_can_clear_parent_accountable_and_repo() {
    let mut env = Env::new("golden-edit-clear");
    let parent = env.work("Parent");
    let child =
        env.work_with(WorkCreate { title: "Child".into(), parent_id: Some(parent.clone()), ..Default::default() });
    let cleared: loom::domain::input::WorkEdit =
        serde_json::from_str(include_str!("../fixtures/api/work-edit-clear-request.json")).unwrap();
    let w = env.as_(&human(), |tx, ctx| ops::work::edit(tx, ctx, &child, &cleared));
    assert_eq!((w.parent_id, w.repo), (None, None));
    assert_eq!(w.accountable_id, None, "D-724: a cleared accountable stays unassigned, never the [self] human");
    let blank: loom::domain::input::WorkEdit = serde_json::from_str(r#"{"parent_id": ""}"#).unwrap();
    env.as_(&human(), |tx, ctx| {
        ops::work::edit(
            tx,
            ctx,
            &child,
            &loom::domain::input::WorkEdit { parent_id: Some(Some(parent.clone())), ..Default::default() },
        )
    });
    let w = env.as_(&human(), |tx, ctx| ops::work::edit(tx, ctx, &child, &blank));
    assert_eq!(w.parent_id, None, "an empty string clears too");
    let untouched: loom::domain::input::WorkEdit = serde_json::from_str(r#"{"title": "Renamed"}"#).unwrap();
    env.as_(&human(), |tx, ctx| ops::work::edit(tx, ctx, &parent, &untouched));
    assert_eq!(env.state(&parent).repo.as_deref(), Some("acme-app"), "absent leaves it");
}

#[test]
fn an_owner_created_item_reaches_the_orchestrator() {
    let mut env = Env::new("golden-create-notify");
    env.start_session("s1");
    env.as_(&session("s1"), |tx, ctx| ops::session::claim_orchestrator(tx, ctx, "s1"));
    let input = WorkCreate { title: "From the board".into(), kind: Some(WorkType::Bug), ..Default::default() };
    let w = env.try_as(&human(), Source::Ui, |tx, ctx| ops::work::create(tx, ctx, &input)).unwrap().work.id;
    let by_agent = WorkCreate { title: "From an agent run".into(), kind: Some(WorkType::Bug), ..Default::default() };
    env.as_(&session("s1"), |tx, ctx| ops::work::create(tx, ctx, &by_agent));
    let inbox = env.as_(&session("s1"), |tx, ctx| ops::inbox::list(tx, ctx, "s1"));
    assert_eq!(inbox.len(), 1);
    assert_eq!(inbox[0].work_id.as_deref(), Some(w.as_str()));
    assert!(inbox[0].text.contains("created"), "{}", inbox[0].text);
}

#[test]
fn old_done_items_are_filtered_before_cards_are_built() {
    let mut env = Env::new("golden-done-query");
    let old = env.work("Old");
    env.as_(&human(), |tx, ctx| ops::work::move_to(tx, ctx, &old, WorkState::Done));
    env.advance(60);
    let open = env.work("Open");
    let since = env.now();
    let q = loom::store::WorkQuery { done_since: Some(since), ..Default::default() };
    let ids: Vec<String> = env.db.read(|r| r.works(&q)).unwrap().into_iter().map(|w| w.id).collect();
    assert_eq!(ids, vec![open]);
}

#[test]
fn a_transcript_count_replaces_the_live_counts_and_later_turns_add_nothing() {
    let mut env = Env::new("golden-usage");
    env.start_session("s1");
    let a = env.work("Alpha");
    let r = env.subagent("s1", "ag-a", &a);
    let me = agent("s1", "ag-a");
    let turn = TokenUsage {
        tokens_in: 2,
        tokens_out: 30,
        cache_read: 4_000,
        cache_write: 100,
        model: Some("claude-sonnet-5-5".into()),
    };
    env.as_(&me, |tx, ctx| ops::run::add_tokens(tx, ctx, &r.id, &turn, false));
    let t = env.as_(&me, |tx, ctx| ops::run::add_tokens(tx, ctx, &r.id, &turn, false));
    assert_eq!((t.tokens_in, t.tokens_out, t.cache_read, t.cache_write, t.exact), (4, 60, 8_000, 200, false));
    assert_eq!(t.model.as_deref(), Some("claude-sonnet-5-5"));

    let whole =
        TokenUsage { tokens_in: 7, tokens_out: 95, cache_read: 12_500, cache_write: 300, model: turn.model.clone() };
    env.as_(&me, |tx, ctx| ops::run::add_tokens(tx, ctx, &r.id, &whole, true));
    let late = env.as_(&me, |tx, ctx| ops::run::add_tokens(tx, ctx, &r.id, &turn, false));
    assert_eq!((late.tokens_in, late.tokens_out, late.cache_read, late.cache_write), (7, 95, 12_500, 300));
    assert!(late.exact);

    let before = env.db.write(|tx| tx.projection_dump()).unwrap();
    env.as_(&human(), ops::rebuild::rebuild);
    let after = env.db.write(|tx| tx.projection_dump()).unwrap();
    assert_eq!(before.join("\n"), after.join("\n"));
}

fn shipped(key: &str, tag: &str, branches: &[&str]) -> (loom::gh::release::Shipped, loom::gh::release::Range) {
    let s = loom::gh::release::Shipped {
        key: key.into(),
        repo: format!("repo-{key}"),
        tag: tag.into(),
        prev: "v0".into(),
        commits: 1,
        prs: vec![],
        work_ids: vec![],
    };
    let r =
        loom::gh::release::Range { branches: branches.iter().map(|b| b.to_string()).collect(), ..Default::default() };
    (s, r)
}

#[test]
fn a_tag_is_recorded_once_and_a_duplicate_release_merges_into_its_holder() {
    use loom::gh::release::{merge, record};
    let mut env = Env::new("golden-release-once");
    let (a, b, c) = (env.work("Alpha"), env.work("Beta"), env.work("Gamma"));
    let branch = |w: &str| format!("{}-x", w.to_ascii_lowercase());
    let (ba, bb, bc) = (branch(&a), branch(&b), branch(&c));

    let (app, app_r) = shipped("app", "v3", &[&ba]);
    let (dom, dom_r) = shipped("domains", "v27", &[&bb]);
    let first = env.as_(&human(), |tx, ctx| record(tx, ctx, vec![app, dom], &[app_r, dom_r]));
    assert_eq!(first.release.work_ids, vec![a.clone(), b.clone()]);

    let (dom, dom_r) = shipped("domains", "v27", &[&bb, &bc]);
    let again = env.as_(&human(), |tx, ctx| record(tx, ctx, vec![dom], &[dom_r]));
    assert!(again.existing);
    assert_eq!((again.release.id.as_str(), again.added.clone()), (first.release.id.as_str(), vec![c.clone()]));
    assert_eq!(env.state(&c).released_in.as_deref(), Some(first.release.id.as_str()));

    let dup = env.db.write(|tx| {
        let rel = Release {
            id: "REL-2".into(),
            tags: [("domains".to_string(), "v27".to_string())].into(),
            recorded_at: T0.parse().unwrap(),
            verified_at: None,
            work_ids: vec![b.clone()],
            merged_into: None,
            rollback: Default::default(),
        };
        tx.insert_release(&rel, 2)?;
        Ok(rel)
    });
    dup.unwrap();
    env.emit(&human(), Source::Cli, |_| {
        NewEvent::new(ty::RELEASE_RECORDED, "owner", Source::Cli)
            .subject("REL-2")
            .data(serde_json::json!({"tags": {"domains": "v27"}, "work_ids": [b.clone()]}))
    });
    assert_eq!(env.state(&b).released_in.as_deref(), Some("REL-2"));
    let wrong = env.try_as(&human(), Source::Cli, |tx, ctx| merge(tx, ctx, "REL-1", "REL-2")).unwrap_err();
    assert!(wrong.message.contains("REL-2 does not hold app v3"), "{}", wrong.message);
    let kept = env.as_(&human(), |tx, ctx| merge(tx, ctx, "REL-2", "REL-1"));
    assert_eq!(kept.work_ids, vec![a.clone(), b.clone(), c.clone()]);
    assert_eq!(env.state(&b).released_in.as_deref(), Some("REL-1"));
    let listed: Vec<String> = env.db.read(|r| r.releases()).unwrap().into_iter().map(|r| r.id).collect();
    assert_eq!(listed, vec!["REL-1"]);

    // A recorded tag beside a new one is re-recorded into its release; the new tag gets its own.
    let d = env.work("Delta");
    let (dom, dom_r) = shipped("domains", "v27", &[]);
    let (cm, cm_r) = shipped("cm", "v9", &[&branch(&d)]);
    let mixed = env.as_(&human(), |tx, ctx| record(tx, ctx, vec![dom, cm], &[dom_r, cm_r]));
    assert!(!mixed.existing);
    assert_eq!(mixed.release.tags.keys().collect::<Vec<_>>(), vec!["cm"]);
    assert_eq!(mixed.release.work_ids, vec![d.clone()]);
    assert_eq!(mixed.amended.len(), 1);
    assert_eq!(
        (mixed.amended[0].release.as_str(), mixed.amended[0].tags.clone()),
        ("REL-1", vec!["domains=v27".to_string()])
    );

    let before = env.db.write(|tx| tx.projection_dump()).unwrap();
    env.as_(&human(), ops::rebuild::rebuild);
    assert_eq!(before, env.db.write(|tx| tx.projection_dump()).unwrap());
}

/// Hikari, 2026-11-07: landing#120 linked two items (`Work:` lines for both) and the release recorded one.
#[test]
fn a_release_ships_every_item_its_prs_link() {
    use loom::gh::release::record;
    let mut env = Env::new("golden-release-links");
    let (a, b) = (env.work("Alpha"), env.work("Beta"));
    let url = format!("https://github.com/{}/repo-landing/pull/120", env.cfg.gh.owner);
    let pr = Pr {
        also_work: vec![b.clone()],
        url: url.clone(),
        repo: format!("{}/repo-landing", env.cfg.gh.owner),
        number: 120,
        author_id: None,
        branch: Some("feature".into()),
        base: Some("main".into()),
        work_id: Some(a.clone()),
        title: Some("Two items".into()),
        state: PrState::Merged,
        review: PrReview::None,
        awaiting: PrAwaiting::None,
        review_rounds: 0,
        ci: CiState::Success,
        checks: serde_json::json!([]),
        head_sha: None,
        merge_sha: None,
        opened_at: None,
        merged_at: None,
        synced_at: T0.parse().unwrap(),
        detail: PrDetail::default(),
    };
    env.as_(&human(), |tx, _| tx.upsert_pr(&pr));
    // A rebase merge names no PR in its subject; its merge commit in the range carries it.
    let c = env.work("Gamma");
    let rebased_url = format!("https://github.com/{}/repo-landing/pull/121", env.cfg.gh.owner);
    let rebased = Pr {
        url: rebased_url.clone(),
        number: 121,
        work_id: Some(c.clone()),
        also_work: vec![],
        merge_sha: Some("c0ffee1".into()),
        ..pr.clone()
    };
    env.as_(&human(), |tx, _| tx.upsert_pr(&rebased));
    let (landing, _) = shipped("landing", "v35", &[]);
    let range = loom::gh::release::Range {
        prs: vec![120],
        shas: vec!["c0ffee1".into(), "d00d002".into()],
        ..Default::default()
    };
    let rel = env.as_(&human(), |tx, ctx| record(tx, ctx, vec![landing], &[range]));
    assert_eq!(rel.release.work_ids, vec![a, b, c]);
    let recorded = env
        .db
        .read(|r| r.events(&EventQuery { kinds: vec![ty::RELEASE_RECORDED.into()], ..Default::default() }))
        .unwrap();
    assert_eq!(recorded[0].data["prs"], serde_json::json!([url, rebased_url]), "the release names the PRs it carries");
}
