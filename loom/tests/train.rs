//! CER-199: the proof matrix per item, the release train per service with its tag order, the council that passes
//! merge gates on evidence, and decision provenance with supersede and conflict detection.

mod common;

use common::*;
use loom::domain::event::{NewEvent, ty};
use loom::domain::input::{DecisionAsk, EvidenceAdd, WorkCreate};
use loom::domain::model::*;
use loom::domain::ops::{self, council, decide, proof, train};
use loom::error::ErrorCode;
use loom::gh::node::Response;
use loom::store::{DecisionQuery, Store};
use serde_json::json;

const APP: &str = "acme/acme-app";
const DOMAINS: &str = "acme/acme-domains";
const CM: &str = "acme/acme-cert-manager";

fn gh() -> loom::cli::app::Caller {
    loom::cli::app::Caller { actor_id: Some("service:gh".into()), ..Default::default() }
}

fn url(repo: &str, n: i64) -> String {
    format!("https://github.com/{repo}/pull/{n}")
}

/// One sync of the owner's open PR as GitHub returns it.
fn open_pr(env: &mut Env, repo: &str, n: i64, work: &str, head: &str, rollup: &str, files: &[&str]) {
    open_pr_into(env, repo, n, work, head, rollup, files, "release");
}

#[allow(clippy::too_many_arguments)]
fn open_pr_into(env: &mut Env, repo: &str, n: i64, work: &str, head: &str, rollup: &str, files: &[&str], base: &str) {
    env.advance(1);
    let files: Vec<_> = files.iter().map(|f| json!({"path": f})).collect();
    // GitHub's own commit ids for the base and the trunks: the clone's origin refs, as pushed (final review S1).
    let clone = env.dir.join("clones").join("acme-app");
    let tip = |b: &str| {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(&clone)
            .args(["rev-parse", "--verify", "--quiet", &format!("refs/remotes/origin/{b}")])
            .output()
            .ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
    };
    let mut repository = json!({"nameWithOwner": repo});
    if let Some(oid) = tip("release") {
        repository["t0"] = json!({"name": "release", "target": {"oid": oid}});
    }
    let node = json!({
        "repository": repository, "baseRefOid": tip(base),
        "number": n, "title": format!("{work}: change"), "url": url(repo, n), "state": "OPEN", "isDraft": false,
        "createdAt": "2026-11-03T09:00:00Z", "mergedAt": null, "closedAt": null, "body": "",
        "headRefName": format!("{}-change-{n}", work.to_lowercase()), "headRefOid": head, "baseRefName": base,
        "author": {"login": "owner-login", "__typename": "User"}, "mergeCommit": null, "reviewDecision": null,
        "reviews": {"nodes": []},
        "commits": {"nodes": [{"commit": {"oid": head, "statusCheckRollup": {"state": rollup, "contexts": {"nodes": []}}}}]},
        "reviewRequests": {"nodes": []}, "closingIssuesReferences": {"nodes": []},
        "files": {"nodes": files},
        "updatedAt": env.now().to_string(), "changedFiles": files.len()
    });
    let resp: Response = serde_json::from_value(json!({"data": {"open": {"nodes": [node]}}})).unwrap();
    let at = env.now();
    env.as_(&human(), |tx, ctx| loom::gh::sync::apply(tx, ctx, &resp, at, None));
}

/// A merged PR row and its lifecycle events, as the sync records them.
fn merged_pr(env: &mut Env, repo: &str, n: i64, work: Option<&str>, head: &str, merge: &str, files: &[&str]) -> Pr {
    env.advance(1);
    let at = env.now();
    let row = Pr {
        url: url(repo, n),
        repo: repo.into(),
        number: n,
        author_id: Some("owner".into()),
        branch: Some(work.map(|w| format!("{}-b{n}", w.to_lowercase())).unwrap_or_else(|| format!("fix-{n}"))),
        base: Some("release".into()),
        work_id: work.map(str::to_string),
        also_work: vec![],
        title: Some(format!("change {n}")),
        state: PrState::Merged,
        review: PrReview::None,
        awaiting: PrAwaiting::None,
        review_rounds: 0,
        ci: CiState::Success,
        checks: json!([]),
        head_sha: Some(head.into()),
        merge_sha: Some(merge.into()),
        opened_at: Some(at),
        merged_at: Some(at),
        synced_at: at,
        detail: PrDetail {
            files: files.iter().map(|f| f.to_string()).collect(),
            changed_files: Some(files.len() as u32),
            ..Default::default()
        },
    };
    env.as_(&gh(), |tx, _| tx.upsert_pr(&row));
    if let Some(w) = work {
        let u = row.url.clone();
        let ev = |kind: &str| NewEvent::new(kind, "service:gh", Source::Sync).work(Some(w)).subject(u.as_str());
        env.emit(&gh(), Source::Sync, |_| ev(ty::PR_OPENED).dedupe(format!("o:{u}")));
        env.emit(&gh(), Source::Sync, |_| ev(ty::PR_MERGED).data(json!({"merge_sha": merge})).dedupe(format!("m:{u}")));
    }
    row
}

fn evidence(
    env: &mut Env,
    who: &loom::cli::app::Caller,
    work: &str,
    kind: EvidenceKind,
    rev: &str,
    body: &str,
    flags: &[&str],
) -> loom::error::Result<Evidence> {
    let input = EvidenceAdd {
        work_id: work.into(),
        kind,
        proof_n: None,
        revision: Some(rev.into()),
        reference: None,
        body_md: body.into(),
        ok: true,
        flags: flags.iter().map(|f| f.to_string()).collect(),
    };
    env.try_as(who, Source::Cli, |tx, ctx| ops::evidence::add(tx, ctx, &input))
}

fn review(env: &mut Env, work: &str, head: &str) {
    evidence(env, &session("s1"), work, EvidenceKind::Review, head, "two reviewers, no findings", &[]).unwrap();
}

fn deployed(env: &mut Env, work: &str, merge: &str) {
    let input = EvidenceAdd {
        work_id: work.into(),
        kind: EvidenceKind::QaDeploy,
        proof_n: None,
        revision: Some(merge.into()),
        reference: Some("https://github.com/x/y/actions/runs/1".into()),
        body_md: "deployed".into(),
        ok: true,
        flags: vec![],
    };
    env.as_(&gh(), |tx, ctx| ops::evidence::add(tx, ctx, &input));
}

fn verified(env: &mut Env, work: &str, merge: &str) {
    evidence(env, &session("s1"), work, EvidenceKind::QaVerified, merge, &qa_body(merge), &[]).unwrap();
}

fn matrix(env: &mut Env, work: &str) -> proof::Matrix {
    let cfg = env.cfg.clone();
    env.db.read(|r| proof::for_work(r, &cfg, &ops::need_work(r, work)?)).unwrap()
}

fn marks(m: &proof::Matrix) -> Vec<(&'static str, proof::Mark)> {
    use proof::CellKey as K;
    m.cells
        .iter()
        .map(|c| {
            let k = match c.key {
                K::Review => "review",
                K::Ci => "ci",
                K::QaDeploy => "qa_deploy",
                K::QaVerified => "qa_verified",
                K::DeployAudit => "deploy_audit",
                K::Rollout => "rollout",
            };
            (k, c.mark)
        })
        .collect()
}

fn mark(m: &proof::Matrix, key: proof::CellKey) -> &proof::Cell {
    m.cells.iter().find(|c| c.key == key).unwrap()
}

fn the_train(env: &mut Env) -> train::Train {
    let (cfg, now) = (env.cfg.clone(), env.now());
    env.db.read(|r| train::train(r, &cfg, now, None)).unwrap()
}

fn gates(env: &mut Env, work: &str) -> Vec<Decision> {
    let q = DecisionQuery { work_id: Some(work.into()), gates_only: true, ..Default::default() };
    env.db.read(|r| r.decisions(&q)).unwrap()
}

fn gate_check(env: &mut Env, pr: &str) -> GateCheck {
    env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::gate::check(&*tx, ctx, None, Some(pr), GateFor::Merge))
        .unwrap()
}

fn needs_me(env: &mut Env) -> ops::home::NeedsMe {
    let (cfg, now) = (env.cfg.clone(), env.now());
    env.db.read(|r| ops::home::home(r, &human().resolve(r, &cfg, now, Source::Cli)?)).unwrap().needs_me
}

use proof::Mark::{Na, No, Yes};

#[test]
fn the_matrix_reads_every_proof_from_facts() {
    let mut env = Env::new("train-matrix");
    let w = env.work("Invoices");
    open_pr(&mut env, APP, 601, &w, "aaaaaaa1111", "SUCCESS", &["src/x.ts"]);
    let m = matrix(&mut env, &w);
    assert_eq!(
        marks(&m),
        vec![
            ("review", No),
            ("ci", Yes),
            ("qa_deploy", No),
            ("qa_verified", No),
            ("deploy_audit", Na),
            ("rollout", Na)
        ]
    );
    assert!(!m.ready);
    assert!(mark(&m, proof::CellKey::Review).text.contains("no review recorded for aaaaaaa"), "{:?}", m.cells[0]);

    review(&mut env, &w, "aaaaaaa1111");
    assert_eq!(matrix(&mut env, &w).cells[0].mark, Yes);

    open_pr(&mut env, APP, 601, &w, "bbbbbbb2222", "FAILURE", &["src/x.ts"]);
    let m = matrix(&mut env, &w);
    assert_eq!((m.cells[0].mark, m.cells[1].mark), (No, No), "a new head undoes the review and its CI is red");
    assert!(m.cells[0].text.contains("reviewed at aaaaaaa, head is now bbbbbbb"), "{}", m.cells[0].text);

    let builder = env.subagent("s1", "agent-b1", &w);
    let who = loom::cli::app::Caller { run_id: Some(builder.id.clone()), ..session("s1") };
    evidence(&mut env, &who, &w, EvidenceKind::Review, "bbbbbbb2222", "self review", &[]).unwrap();
    let m = matrix(&mut env, &w);
    assert!(m.cells[0].text.contains("recorded by its builder"), "four eyes: {}", m.cells[0].text);
    review(&mut env, &w, "bbbbbbb2222");

    let done = env.work("Shipped");
    merged_pr(&mut env, APP, 602, Some(&done), "ccccccc3333", "abcdef03333", &["src/y.ts"]);
    review(&mut env, &done, "ccccccc3333");
    let m = matrix(&mut env, &done);
    assert_eq!(m.cells[2].mark, No);
    assert!(m.cells[2].text.contains("no QA deploy yet: app#602"), "{}", m.cells[2].text);
    deployed(&mut env, &done, "abcdef03333");
    verified(&mut env, &done, "abcdef03333");
    let m = matrix(&mut env, &done);
    assert_eq!(
        marks(&m),
        vec![
            ("review", Yes),
            ("ci", Yes),
            ("qa_deploy", Yes),
            ("qa_verified", Yes),
            ("deploy_audit", Na),
            ("rollout", Na)
        ]
    );
    assert!(m.ready);
    assert_eq!(m.cells[2].links[0].url, "https://github.com/x/y/actions/runs/1");
}

#[test]
fn a_schema_change_needs_a_deploy_audit_after_its_merge() {
    let mut env = Env::new("train-audit");
    let w = env.work("Add column");
    merged_pr(&mut env, APP, 610, Some(&w), "ddddddd4444", "abcdef04444", &["db/migrations/0042_x.sql"]);
    let m = matrix(&mut env, &w);
    assert_eq!(mark(&m, proof::CellKey::DeployAudit).mark, No);

    let bad = evidence(&mut env, &session("s1"), &w, EvidenceKind::DeployAudit, "abcdef04444", "looked fine", &[]);
    assert_eq!(bad.unwrap_err().code, ErrorCode::Refused, "the template is required");

    let body = "Revision: abc1234\nChange: adds a column\nData read: 0 rows would be rewritten\n\
                First minute: the backfill job reads nothing\nRollback: drop it\nResult: safe\nAudited by: owner\n";
    let e = evidence(&mut env, &session("s1"), &w, EvidenceKind::DeployAudit, "abc1234", body, &[]).unwrap();
    assert_eq!(e.kind, EvidenceKind::DeployAudit);
    let m = matrix(&mut env, &w);
    assert_eq!(mark(&m, proof::CellKey::DeployAudit).mark, Yes);
    assert!(m.council.iter().any(|v| v.when == council::When::Release && v.passed), "{:?}", m.council);
}

fn thread_body(env: &mut Env, work: &str, pr_url: &str, body: &str) {
    let at = env.now();
    let t = GhThread {
        id: format!("body:{pr_url}"),
        work_id: Some(work.into()),
        parent: pr_url.into(),
        kind: ThreadKind::PrBody,
        author: Some("owner-login".into()),
        body_md: body.into(),
        state: None,
        path: None,
        line: None,
        url: Some(pr_url.into()),
        created_at: at,
        updated_at: at,
        synced_at: at,
    };
    env.as_(&gh(), |tx, _| tx.upsert_thread(&t));
}

/// An item on a merged PR with every proof in.
fn shipped(env: &mut Env, repo: &str, n: i64, title: &str, head: &str, merge: &str) -> String {
    let w = env.work_with(WorkCreate {
        title: title.into(),
        repo: Some(repo.rsplit('/').next().unwrap().into()),
        ..Default::default()
    });
    merged_pr(env, repo, n, Some(&w), head, merge, &["src/a.go"]);
    review(env, &w, head);
    deployed(env, &w, merge);
    verified(env, &w, merge);
    w
}

#[test]
fn the_train_tags_services_in_the_order_their_items_need() {
    let mut env = Env::new("train-order");
    let d = shipped(&mut env, DOMAINS, 813, "Registrar API", "1111111aaaa", "1111111ffff");
    let a = shipped(&mut env, APP, 501, "Checkout uses it", "2222222aaaa", "2222222ffff");
    thread_body(&mut env, &a, &url(APP, 501), "Uses the new API.\n\nNeeds: domains#813\n");

    let t = the_train(&mut env);
    assert_eq!(t.order, vec!["domains", "app"], "{t:#?}");
    let app = t.services.iter().find(|s| s.key == "app").unwrap();
    assert_eq!((app.state, app.after.clone()), (train::TrainState::ReadyAfter, vec!["domains".to_string()]));
    let item = &app.items[0];
    assert_eq!(item.id, a);
    assert_eq!(mark(&item.matrix, proof::CellKey::Rollout).mark, No);
    assert_eq!(item.matrix.deps[0].label, "domains#813");
    let domains = t.services.iter().find(|s| s.key == "domains").unwrap();
    assert_eq!(domains.state, train::TrainState::Ready, "{:?}", domains.reasons);
    assert_eq!(domains.items[0].id, d);

    env.advance(5);
    let now = env.now();
    let rel = Release {
        id: "REL-1".into(),
        tags: [("domains".to_string(), "v0.1.30".to_string())].into(),
        recorded_at: now,
        verified_at: None,
        work_ids: vec![d.clone()],
        merged_into: None,
        rollback: Default::default(),
    };
    env.as_(&human(), |tx, _| tx.insert_release(&rel, 1));
    env.emit(&human(), Source::Cli, |ctx| {
        ctx.event(ty::RELEASE_RECORDED).subject("REL-1").data(json!({"tags": {"domains": "v0.1.30"}, "work_ids": [d]}))
    });
    let tags =
        CommitTags { repo: DOMAINS.into(), sha: "1111111ffff".into(), tags: vec!["v0.1.30".into()], checked_at: now };
    env.as_(&gh(), |tx, _| tx.put_commit_tags(&tags));

    let t = the_train(&mut env);
    assert_eq!(t.order, vec!["app"]);
    let app = t.services.iter().find(|s| s.key == "app").unwrap();
    assert_eq!(app.state, train::TrainState::Ready, "domains#813 is in prod now: {:?}", app.reasons);
    assert_eq!(t.services.iter().find(|s| s.key == "domains").unwrap().state, train::TrainState::Empty);

    merged_pr(&mut env, APP, 502, None, "3333333aaaa", "3333333ffff", &["README.md"]);
    let app = the_train(&mut env).services.into_iter().find(|s| s.key == "app").unwrap();
    assert_eq!(app.state, train::TrainState::Blocked);
    assert!(app.reasons.iter().any(|r| r.starts_with("app#502 names no item: nothing proves it")), "{:?}", app.reasons);

    let agent = session("s1");
    let err = env.try_as(&agent, Source::Cli, |tx, ctx| train::ack(tx, ctx, "app#502", "docs only")).unwrap_err();
    assert_eq!(err.exit, 3, "the owner's call");
    env.as_(&human(), |tx, ctx| train::ack(tx, ctx, "app#502", "docs only"));
    let app = the_train(&mut env).services.into_iter().find(|s| s.key == "app").unwrap();
    assert_eq!(app.state, train::TrainState::Ready, "acked: {:?}", app.reasons);
    assert_eq!(app.untracked[0].acked.as_deref(), Some("docs only"));
}

/// D-1023 off: the council passes merge gates itself, the flow before every gate came to the owner.
fn council_passes_gates(env: &mut Env) {
    env.as_(&human(), |tx, ctx| {
        ops::settings::set(tx, ctx, ops::settings::GATES_OWNER_ONLY, Some("off"), Some("the council's own flow"))
    });
}

/// D-1023: with merge gates the owner's alone (the default), the council records its checks but never answers a gate:
/// a ready gate whose council passed waits on the owner, and the merge waits on the owner's own yes.
#[test]
fn the_council_never_passes_a_merge_gate_the_owner_owns() {
    let mut env = Env::new("train-council-owner-only");
    let w = env.work("Invoices");
    let pr = url(APP, 560);
    open_pr(&mut env, APP, 560, &w, "aaaaaaa1111", "SUCCESS", &["src/lib/payments/invoice.ts"]);
    review(&mut env, &w, "aaaaaaa1111");
    let g = gates(&mut env, &w).remove(0);
    assert_eq!((g.state, g.stage), (DecisionState::Open, Some(GateStage::Ready)), "{g:?}");
    assert!(needs_me(&mut env).decisions.iter().any(|r| r.decision.id == g.id), "it reaches the owner");
    assert!(!gate_check(&mut env, &pr).ok);
    env.as_(&human(), |tx, ctx| decide::answer(tx, ctx, &g.id, "Approve"));
    assert!(gate_check(&mut env, &pr).ok, "the owner's yes passes it");
}

#[test]
fn a_merge_gate_passes_itself_once_the_council_passes_on_the_head() {
    let mut env = Env::new("train-council");
    council_passes_gates(&mut env);
    let w = env.work("Invoices");
    let pr = url(APP, 560);
    open_pr(&mut env, APP, 560, &w, "aaaaaaa1111", "SUCCESS", &["src/lib/payments/invoice.ts"]);
    let g = &gates(&mut env, &w)[0];
    assert_eq!((g.state, g.stage), (DecisionState::Open, Some(GateStage::AwaitingReview)));
    assert!(!gate_check(&mut env, &pr).ok);

    review(&mut env, &w, "aaaaaaa1111");
    let g = &gates(&mut env, &w)[0];
    assert_eq!(g.state, DecisionState::Answered, "review and CI on the head pass the council: {g:?}");
    let from = g.answer_from.as_ref().unwrap();
    assert_eq!((from.via, from.head.as_deref()), (AnswerVia::Council, Some("aaaaaaa1111")));
    assert_eq!(g.answered_by.as_deref(), Some(council::ACTOR));
    assert!(needs_me(&mut env).decisions.is_empty(), "the owner never saw it");
    assert!(gate_check(&mut env, &pr).ok);

    open_pr(&mut env, APP, 560, &w, "bbbbbbb2222", "SUCCESS", &["src/lib/payments/invoice.ts"]);
    let check = gate_check(&mut env, &pr);
    assert!(!check.ok, "the council passed an older head");
    let v = check.council.unwrap();
    assert!(v.checks.iter().any(|c| c.id == "review" && c.mark == council::Mark::Fail), "{v:?}");
    review(&mut env, &w, "bbbbbbb2222");
    assert!(gate_check(&mut env, &pr).ok);

    let facts = env
        .db
        .read(|r| r.events(&loom::store::EventQuery { kinds: vec![ty::COUNCIL_CHECKED.into()], ..Default::default() }))
        .unwrap();
    assert!(facts.len() >= 3, "each head's result is a fact: {}", facts.len());
    assert_eq!(facts.last().unwrap().outcome.as_deref(), Some("ok"));
}

#[test]
fn a_failing_check_keeps_the_gate_off_the_owner_and_money_ui_reaches_the_owner() {
    let mut env = Env::new("train-council-owner");
    council_passes_gates(&mut env);
    let bug = env.work_with(WorkCreate { title: "Refund bug".into(), kind: Some(WorkType::Bug), ..Default::default() });
    open_pr(&mut env, APP, 570, &bug, "aaaaaaa1111", "SUCCESS", &["src/lib/payments/refund.ts"]);
    review(&mut env, &bug, "aaaaaaa1111");
    let g = gates(&mut env, &bug).remove(0);
    assert_eq!((g.state, g.stage), (DecisionState::Open, Some(GateStage::AwaitingReview)));
    evidence(
        &mut env,
        &session("s1"),
        &bug,
        EvidenceKind::Test,
        "aaaaaaa1111",
        "red before, green after",
        &["fails-without-fix"],
    )
    .unwrap();
    assert_eq!(gates(&mut env, &bug)[0].state, DecisionState::Answered);

    let ui = env.work_with(WorkCreate { title: "Pricing page".into(), areas: vec!["ui".into()], ..Default::default() });
    open_pr(&mut env, APP, 571, &ui, "ccccccc3333", "SUCCESS", &["src/routes/pricing/plans.svelte"]);
    review(&mut env, &ui, "ccccccc3333");
    evidence(
        &mut env,
        &session("s1"),
        &ui,
        EvidenceKind::Screenshot,
        "ccccccc3333",
        "8/8, beats two competitors",
        &["ui_rubric"],
    )
    .unwrap();
    let g = gates(&mut env, &ui).remove(0);
    assert_eq!((g.state, g.stage), (DecisionState::Open, Some(GateStage::Ready)), "money UI is the owner's");
    assert!(needs_me(&mut env).decisions.iter().any(|d| d.decision.id == g.id));
    let cfg = env.cfg.clone();
    let v = env
        .db
        .read(|r| {
            council::evaluate(r, &cfg, &r.pr(&url(APP, 571))?.unwrap(), &ops::need_work(r, &ui)?, council::When::Merge)
        })
        .unwrap();
    assert!(v.needs_owner && !v.passed);
}

#[test]
fn migration_numbers_clash_across_open_prs() {
    let mut env = Env::new("train-migrations");
    let a = env.work("Orders table");
    let b = env.work("Refunds table");
    open_pr(&mut env, DOMAINS, 801, &a, "aaaaaaa1111", "SUCCESS", &["internal/db/migrations/000179_orders.up.sql"]);
    open_pr(&mut env, DOMAINS, 802, &b, "bbbbbbb2222", "SUCCESS", &["internal/db/migrations/000179_refunds.up.sql"]);
    let cfg = env.cfg.clone();
    let v = env
        .db
        .read(|r| {
            council::evaluate(
                r,
                &cfg,
                &r.pr(&url(DOMAINS, 801))?.unwrap(),
                &ops::need_work(r, &a)?,
                council::When::Merge,
            )
        })
        .unwrap();
    let c = v.checks.iter().find(|c| c.id == "migration-number").unwrap();
    assert_eq!(c.mark, council::Mark::Fail);
    assert!(c.why.contains("179 in domains#802 (open)"), "{}", c.why);
    assert_eq!(council::migration_number("src/main/resources/db/migration/V140__add.sql"), Some(140));
    assert_eq!(council::migration_number("migrations/0042_ds.sql"), Some(42));
    assert_eq!(council::migration_number("migrations/README.md"), None);
}

fn ask(env: &mut Env, what: &str, work: Option<&str>, gate: Option<GateFor>) -> Decision {
    let input = DecisionAsk {
        kind: DecisionKind::Decision,
        what: what.into(),
        ask: "Ship the landing tag?".into(),
        unblocks: "landing v0.1.34".into(),
        options: vec!["Approve".into(), "Hold".into()],
        gate_for: gate,
        work_id: work.map(str::to_string),
    };
    env.as_(&session("s1"), |tx, ctx| decide::ask(tx, ctx, &input))
}

#[test]
fn answers_keep_their_provenance_and_conflicts_are_caught() {
    let mut env = Env::new("train-provenance");
    env.start_session("s2");
    let w = env.work("Landing tag");
    let d = ask(&mut env, "Tag landing v0.1.34", Some(&w), None);

    let on_board = env.try_as(&human(), Source::Ui, |tx, ctx| decide::answer(tx, ctx, &d.id, "Approve")).unwrap();
    let from = on_board.answer_from.clone().unwrap();
    assert_eq!((from.via, from.actor.as_str()), (AnswerVia::Board, "owner"));

    let how = decide::How { relayed: true, context: Some("M-123".into()), head: None };
    let relayed = env
        .try_as(&session("s2"), Source::Cli, |tx, ctx| decide::answer_with(tx, ctx, &d.id, "wait, hold it", &how))
        .unwrap();
    let refusal = relayed.unwrap_err();
    assert_eq!(refusal.code, ErrorCode::Refused);
    assert!(refusal.message.contains("recorded as a conflict"), "{}", refusal.message);
    let same = env.try_as(&session("s2"), Source::Cli, |tx, ctx| decide::answer_with(tx, ctx, &d.id, "approved", &how));
    assert!(same.unwrap().is_ok(), "the same answer again changes nothing");

    let cs = env.db.read(|r| decide::conflicts(r, T0.parse().unwrap())).unwrap();
    assert_eq!(cs.len(), 1, "{cs:?}");
    assert_eq!(
        (cs[0].kind, cs[0].standing.as_str(), cs[0].other_answer.as_str()),
        (decide::ConflictKind::LaterAnswer, "Approve", "wait, hold it")
    );
    let other = cs[0].other_from.as_ref().unwrap();
    assert!(other.relayed && other.context.as_deref() == Some("M-123") && other.via == AnswerVia::Session, "{other:?}");
    assert_eq!(needs_me(&mut env).conflicts.len(), 1);

    let plain = decide::How::default();
    let agent = env.try_as(&session("s2"), Source::Cli, |tx, ctx| {
        decide::supersede(tx, ctx, &d.id, "Hold", "owner said wait", &plain)
    });
    assert_eq!(agent.unwrap_err().code, ErrorCode::Refused, "the owner's answer moves only on the owner's word");
    let s = env.as_(&human(), |tx, ctx| decide::supersede(tx, ctx, &d.id, "Hold", "I said wait in Raijin", &plain));
    assert_eq!(s.answer.as_deref(), Some("Hold"));
    let f = s.answer_from.unwrap();
    assert_eq!((f.replaced.as_deref(), f.reason.as_deref()), (Some("Approve"), Some("I said wait in Raijin")));
    assert!(env.db.read(|r| decide::conflicts(r, T0.parse().unwrap())).unwrap().is_empty(), "the supersede settled it");
    let steps = env.db.read(|r| decide::history(r, &d.id)).unwrap();
    let kinds: Vec<&str> = steps.iter().map(|s| s.kind.as_str()).collect();
    assert_eq!(kinds, vec!["answered", "conflict", "superseded"]);

    let a = ask(&mut env, "Tag landing v0.1.35", Some(&w), None);
    let b = ask(&mut env, "tag landing  v0.1.35.", Some(&w), None);
    env.as_(&human(), |tx, ctx| decide::answer(tx, ctx, &a.id, "Approve"));
    let relayed = decide::How { relayed: true, context: Some("the owner, in s2".into()), head: None };
    env.as_(&session("s2"), |tx, ctx| decide::answer_with(tx, ctx, &b.id, "Wait", &relayed)).unwrap();
    let cs = env.db.read(|r| decide::conflicts(r, T0.parse().unwrap())).unwrap();
    assert_eq!(cs.len(), 1);
    assert_eq!(
        (cs[0].kind, cs[0].decision.as_str(), cs[0].other.as_deref()),
        (decide::ConflictKind::SameQuestion, b.id.as_str(), Some(a.id.as_str()))
    );
    // CER-306: once both were acted on, the old disagreement is history, not a "Needs you" item.
    env.as_(&human(), |tx, ctx| decide::done(tx, ctx, &a.id));
    env.as_(&human(), |tx, ctx| decide::done(tx, ctx, &b.id));
    assert!(env.db.read(|r| decide::conflicts(r, T0.parse().unwrap())).unwrap().is_empty(), "closed: not listed");

    let g = ask(&mut env, "Merge gate", Some(&w), Some(GateFor::Merge));
    env.as_(&human(), |tx, ctx| decide::answer(tx, ctx, &g.id, "Approve"));
    let how = decide::How { relayed: true, context: Some("M-9".into()), head: None };
    let r = env.try_as(&session("s2"), Source::Cli, |tx, ctx| decide::supersede(tx, ctx, &g.id, "Hold", "x", &how));
    assert_eq!(r.unwrap_err().code, ErrorCode::Refused, "a gate is the owner's to supersede");

    let report = env.as_(&human(), |tx, ctx| ops::rebuild::rebuild(tx, ctx));
    assert_eq!(report.changed, 0, "provenance replays to the same rows");
}

const LANDING: &str = "acme/acme-landing";

fn git(dir: &std::path::Path, args: &[&str], at: Option<loom::clock::Ts>) -> String {
    let mut c = std::process::Command::new("git");
    c.arg("-C").arg(dir).args(args);
    if let Some(t) = at {
        let date = format!("{} +0000", t.unix_ms() / 1000);
        c.env("GIT_COMMITTER_DATE", &date).env("GIT_AUTHOR_DATE", &date);
    }
    let out = c.output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn release(env: &mut Env, num: i64, tag: &str, at: loom::clock::Ts) {
    let rel = Release {
        id: format!("REL-{num}"),
        tags: [("landing".to_string(), tag.to_string())].into(),
        recorded_at: at,
        verified_at: None,
        work_ids: vec![],
        merged_into: None,
        rollback: Default::default(),
    };
    env.as_(&human(), |tx, _| tx.insert_release(&rel, num));
}

/// A landing clone: #9 merged on a side branch before v0.1.32, #10 and #11 in v0.1.34, #12 and #13 after it.
/// v0.1.32 is recorded on time, v0.1.34 `record_at` minutes after #11 merged; #12 and #13 follow 2 and 4 minutes after it.
fn landing(env: &mut Env, record_at: i64) {
    let clone = env.dir.join("clones").join("acme-landing");
    std::fs::create_dir_all(&clone).unwrap();
    let now = env.now();
    git(&clone, &["init", "-q", "-b", "main"], None);
    git(&clone, &["config", "user.email", "t@example.com"], None);
    git(&clone, &["config", "user.name", "t"], None);
    git(&clone, &["commit", "-q", "--allow-empty", "-m", "first"], Some(now));
    let merge = |env: &mut Env, n: i64| {
        env.advance(1);
        git(&clone, &["commit", "-q", "--allow-empty", "-m", &format!("Merge pull request #{n}")], Some(env.now()));
        let sha = git(&clone, &["rev-parse", "HEAD"], None);
        merged_pr(env, LANDING, n, None, &sha, &sha, &["src/page.astro"]);
        sha
    };
    merge(env, 9);
    git(&clone, &["reset", "-q", "--hard", "HEAD~1"], None);
    env.advance(5);
    git(&clone, &["commit", "-q", "--allow-empty", "-m", "v0.1.32"], Some(env.now()));
    git(&clone, &["tag", "v0.1.32"], None);
    release(env, 1, "v0.1.32", env.now());
    merge(env, 10);
    let tagged = merge(env, 11);
    let eleven = env.now();
    merge(env, 12);
    merge(env, 13);
    git(&clone, &["tag", "v0.1.34", &tagged], None);
    release(env, 2, "v0.1.34", loom::clock::Ts::from_unix_ms(eleven.unix_ms() + record_at * 60_000));
}

fn waiting(env: &mut Env) -> Vec<i64> {
    let gh = env.cfg.gh.clone();
    let rows = env.db.read(|r| loom::gh::release::status(r, &gh)).unwrap();
    let s = rows.into_iter().find(|s| s.key == "landing").unwrap();
    assert_eq!((s.tag.as_deref(), s.before.as_deref()), (Some("v0.1.34"), Some("v0.1.32")));
    let mut prs: Vec<i64> = s.merged_since.into_values().flatten().map(|p| p.number).collect();
    prs.sort();
    prs
}

#[test]
fn a_tag_recorded_late_still_lists_the_merges_it_does_not_contain() {
    let mut env = Env::new("train-late-record");
    landing(&mut env, 60);
    assert_eq!(waiting(&mut env), vec![12, 13], "#9 merged before v0.1.32, so it is not asked about");
    let t = the_train(&mut env);
    let s = t.services.iter().find(|s| s.key == "landing").unwrap();
    assert_ne!(s.state, train::TrainState::Empty);
    assert_eq!(s.untracked.iter().map(|p| p.label.as_str()).collect::<Vec<_>>(), ["landing#13", "landing#12"]);
}

#[test]
fn merges_the_tag_contains_are_not_listed_though_they_merged_after_the_record() {
    let mut env = Env::new("train-early-record");
    landing(&mut env, -1);
    assert_eq!(waiting(&mut env), vec![12, 13], "#11 merged after the record, but the tag contains it");
}

#[test]
fn without_a_clone_the_merges_after_the_record_are_listed() {
    let mut env = Env::new("train-no-clone");
    landing(&mut env, 3);
    env.cfg.gh.clones = Some(env.dir.join("elsewhere").to_string_lossy().into_owned());
    assert_eq!(waiting(&mut env), vec![13]);
}

const INFRA: &str = "acme/acme-infra";

fn review_ref(env: &mut Env, work: &str, rev: &str, reference: &str) {
    let input = EvidenceAdd {
        work_id: work.into(),
        kind: EvidenceKind::Review,
        proof_n: None,
        revision: Some(rev.into()),
        reference: Some(reference.into()),
        body_md: "two reviewers, no findings".into(),
        ok: true,
        flags: vec![],
    };
    env.as_(&session("s1"), |tx, ctx| ops::evidence::add(tx, ctx, &input));
}

fn service<'a>(t: &'a train::Train, key: &str) -> &'a train::ServiceTrain {
    t.services.iter().find(|s| s.key == key).unwrap()
}

/// CER-219 (M-95683): an item shipped landing and domains PRs earlier; the app train judges only its app PR.
#[test]
fn a_service_train_judges_only_the_items_prs_it_would_ship() {
    let mut env = Env::new("train-scope");
    let w = env.work("Public site audit fixes");
    merged_pr(&mut env, LANDING, 113, Some(&w), "1131131aaaa", "1131131ffff", &["src/legal.astro"]);
    deployed(&mut env, &w, "1131131ffff");
    env.advance(5);
    let at = env.now();
    release(&mut env, 1, "v0.1.34", at);
    merged_pr(&mut env, APP, 511, Some(&w), "5115111aaaa", "5115111ffff", &["src/pricing.ts"]);
    review(&mut env, &w, "5115111aaaa");
    deployed(&mut env, &w, "5115111ffff");
    merged_pr(&mut env, DOMAINS, 814, Some(&w), "8148141aaaa", "8148141ffff", &["internal/legal.go"]);
    deployed(&mut env, &w, "8148141ffff");
    verified(&mut env, &w, "8148141ffff");

    let t = the_train(&mut env);
    let app = service(&t, "app");
    let item = app.items.iter().find(|i| i.id == w).unwrap();
    assert_eq!(mark(&item.matrix, proof::CellKey::Review).mark, Yes, "{:?}", item.matrix.cells[0]);
    assert_eq!(app.state, train::TrainState::Ready, "{:?}", app.reasons);
    let domains = service(&t, "domains");
    assert_eq!(domains.state, train::TrainState::Blocked);
    assert!(domains.reasons.iter().any(|r| r.contains("domains#814: no review recorded")), "{:?}", domains.reasons);
    assert!(
        !domains.reasons.iter().any(|r| r.contains("app#511") || r.contains("landing#113")),
        "{:?}",
        domains.reasons
    );
    assert_eq!(service(&t, "landing").state, train::TrainState::Empty, "landing#113 is in v0.1.34");
}

/// CER-219 (M-96030): a review with no ref counts for the PR whose head it is, never as another PR's older review.
#[test]
fn a_review_is_judged_only_against_the_pr_it_is_about() {
    let mut env = Env::new("train-review-per-pr");
    let w = env.work("Email security");
    open_pr(&mut env, APP, 519, &w, "5195191aaaa", "SUCCESS", &["src/x.ts"]);
    review(&mut env, &w, "5195191aaaa");
    open_pr(&mut env, APP, 519, &w, "5195192bbbb", "SUCCESS", &["src/x.ts"]);
    open_pr(&mut env, INFRA, 190, &w, "1901901cccc", "SUCCESS", &["alerts.tf"]);
    review(&mut env, &w, "1901901cccc");
    let text = |env: &mut Env| mark(&matrix(env, &w), proof::CellKey::Review).text.clone();
    let t = text(&mut env);
    assert!(t.contains("app#519: reviewed at 5195191, head is now 5195192"), "{t}");
    assert!(!t.contains("infra#190"), "infra#190 is reviewed at its head: {t}");

    review_ref(&mut env, &w, "5195192bbbb", "infra#190");
    assert!(text(&mut env).contains("app#519: reviewed at 5195191"), "a ref naming another PR is not this PR's review");
    review_ref(&mut env, &w, "5195192bbbb", "app#519");
    assert_eq!(mark(&matrix(&mut env, &w), proof::CellKey::Review).mark, Yes);
}

/// A clone of the app with `release` and `patch-release` on origin.
struct AppClone {
    dir: std::path::PathBuf,
}

impl AppClone {
    fn new(env: &Env) -> AppClone {
        let root = env.dir.join("clones");
        let dir = root.join("acme-app");
        let origin = root.join("origin.git");
        std::fs::create_dir_all(&dir).unwrap();
        git(&root, &["init", "-q", "--bare", "-b", "release", origin.to_str().unwrap()], None);
        git(&dir, &["init", "-q", "-b", "release"], None);
        git(&dir, &["config", "user.email", "t@example.com"], None);
        git(&dir, &["config", "user.name", "t"], None);
        git(&dir, &["remote", "add", "origin", origin.to_str().unwrap()], None);
        let c = AppClone { dir };
        c.commit("a.ts", "one\ntwo\nthree\n", "first");
        c.commit("b.ts", "base\n", "base");
        c
    }

    fn commit(&self, file: &str, body: &str, msg: &str) -> String {
        let path = self.dir.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, body).unwrap();
        git(&self.dir, &["add", file], None);
        git(&self.dir, &["commit", "-q", "-m", msg], None);
        self.head()
    }

    fn head(&self) -> String {
        git(&self.dir, &["rev-parse", "HEAD"], None)
    }

    fn checkout(&self, args: &[&str]) {
        let mut a = vec!["checkout", "-q"];
        a.extend(args);
        git(&self.dir, &a, None);
    }

    fn merge(&self, from: &str, msg: &str) -> String {
        git(&self.dir, &["merge", "-q", "--no-ff", "--no-edit", from, "-m", msg], None);
        self.head()
    }

    fn push(&self) {
        git(&self.dir, &["push", "-q", "--all", "origin"], None);
        git(&self.dir, &["fetch", "-q", "origin"], None);
    }
}

/// CER-219 (M-95184): a review carries over merge-when-green's "update branch" merge, and only over that.
#[test]
fn a_review_carries_over_a_merge_that_only_brings_the_base_in() {
    let mut env = Env::new("train-carry");
    let c = AppClone::new(&env);
    c.checkout(&["-b", "cer-1-x"]);
    let reviewed = c.commit("a.ts", "one\nTWO\nthree\n", "the change");
    c.checkout(&["release"]);
    c.commit("c.ts", "elsewhere\n", "another PR on release");
    c.checkout(&["cer-1-x"]);
    let updated = c.merge("release", "Merge branch 'release' into cer-1-x");
    c.push();

    let w = env.work("Carry");
    open_pr(&mut env, APP, 519, &w, &reviewed, "SUCCESS", &["a.ts"]);
    review(&mut env, &w, &reviewed);
    open_pr(&mut env, APP, 519, &w, &updated, "SUCCESS", &["a.ts"]);
    let m = matrix(&mut env, &w);
    assert_eq!(mark(&m, proof::CellKey::Review).mark, Yes, "{}", mark(&m, proof::CellKey::Review).text);
    let why = &m.council[0].checks.iter().find(|c| c.id == "review").unwrap().why;
    assert!(why.contains(&format!("head {} only merges release in", &updated[..7])), "{why}");

    let own = c.commit("a.ts", "one\nTWO\nTHREE\n", "a change after the review");
    c.push();
    open_pr(&mut env, APP, 519, &w, &own, "SUCCESS", &["a.ts"]);
    assert_eq!(mark(&matrix(&mut env, &w), proof::CellKey::Review).mark, No, "a commit of its own needs a review");
}

/// 26 Nov: qa_verified refused the short commit id `evidence --revision` takes; it now takes it in any case and
/// records the full merge commit it names.
#[test]
fn qa_verified_takes_a_short_commit_id_and_records_the_full_one() {
    let mut env = Env::new("train-qa-short");
    let w = env.work("Invoices");
    let merge = "c0ffee1234567890abcdef1234567890abcdef12";
    merged_pr(&mut env, APP, 602, Some(&w), "aaaaaaa1111", merge, &["src/x.ts"]);
    deployed(&mut env, &w, merge);
    let body = qa_body("C0FFEE1").replace("Accepted by: owner\n", "Accepted by: owner\nRevision note: an older try was 1234567\n");
    let e = evidence(&mut env, &session("s1"), &w, EvidenceKind::QaVerified, "C0FFEE1", &body, &[]).unwrap();
    assert_eq!(e.revision.as_deref(), Some(merge), "the short id widens to the merge commit loom knows");
    assert_eq!(mark(&matrix(&mut env, &w), proof::CellKey::QaVerified).mark, Yes);
}

/// 26 Nov: merge-when-green timed out because the council re-asked "fails without fix" on a head that only merged
/// release in. The flagged evidence carries over that merge like the review does, and only over that.
#[test]
fn fails_without_fix_carries_over_a_merge_that_only_brings_the_base_in() {
    let mut env = Env::new("train-carry-flag");
    let c = AppClone::new(&env);
    c.checkout(&["-b", "cer-1-x"]);
    let reviewed = c.commit("a.ts", "one\nTWO\nthree\n", "the fix");
    c.checkout(&["release"]);
    c.commit("c.ts", "elsewhere\n", "another PR on release");
    c.checkout(&["cer-1-x"]);
    let updated = c.merge("release", "Merge branch 'release' into cer-1-x");
    c.push();

    let bug = env.work_with(WorkCreate { title: "Refund bug".into(), kind: Some(WorkType::Bug), ..Default::default() });
    open_pr(&mut env, APP, 519, &bug, &reviewed, "SUCCESS", &["a.ts"]);
    review(&mut env, &bug, &reviewed);
    evidence(&mut env, &session("s1"), &bug, EvidenceKind::Manual, &reviewed, "red before, green after", &["fails_without_fix"])
        .unwrap();
    open_pr(&mut env, APP, 519, &bug, &updated, "SUCCESS", &["a.ts"]);
    let m = matrix(&mut env, &bug);
    let check = |m: &proof::Matrix, id: &str| m.council[0].checks.iter().find(|c| c.id == id).unwrap().clone();
    let flag = check(&m, "fails-without-fix");
    assert_eq!(flag.mark, council::Mark::Pass, "{}", flag.why);
    assert!(flag.why.contains(&format!("head {} only merges release in", &updated[..7])), "{}", flag.why);
    assert_eq!(check(&m, "review").mark, council::Mark::Pass, "the review carries too");

    let own = c.commit("a.ts", "one\nTWO\nTHREE\n", "a change after the proof");
    c.push();
    open_pr(&mut env, APP, 519, &bug, &own, "SUCCESS", &["a.ts"]);
    let m = matrix(&mut env, &bug);
    assert_ne!(check(&m, "fails-without-fix").mark, council::Mark::Pass, "a commit of its own needs the proof again");
}

#[test]
fn a_merge_that_changes_the_prs_own_lines_does_not_carry_the_review() {
    let mut env = Env::new("train-carry-evil");
    let c = AppClone::new(&env);
    c.checkout(&["-b", "cer-1-x"]);
    let reviewed = c.commit("a.ts", "one\nTWO\nthree\n", "the change");
    c.checkout(&["release"]);
    c.commit("c.ts", "elsewhere\n", "another PR on release");
    c.checkout(&["cer-1-x"]);
    git(&c.dir, &["merge", "-q", "--no-ff", "--no-commit", "release"], None);
    std::fs::write(c.dir.join("a.ts"), "one\nTWO\nthree\nsneaked in\n").unwrap();
    git(&c.dir, &["add", "a.ts"], None);
    git(&c.dir, &["commit", "-q", "-m", "Merge branch 'release' into cer-1-x"], None);
    let updated = c.head();
    c.push();

    let w = env.work("Carry");
    open_pr(&mut env, APP, 519, &w, &reviewed, "SUCCESS", &["a.ts"]);
    review(&mut env, &w, &reviewed);
    open_pr(&mut env, APP, 519, &w, &updated, "SUCCESS", &["a.ts"]);
    let cell = mark(&matrix(&mut env, &w), proof::CellKey::Review).clone();
    assert_eq!(cell.mark, No, "the merge rewrote the PR's diff: {}", cell.text);
}

/// CER-219 (CER-146): a release into patch-release PR only carries what release's own PRs merged; those decide.
#[test]
fn a_pr_carrying_another_shared_branch_is_not_the_items_change() {
    let mut env = Env::new("train-carrier");
    let c = AppClone::new(&env);
    c.checkout(&["-b", "patch-release"]);
    c.commit("p.ts", "hotfix\n", "a patch-release fix");
    c.checkout(&["release"]);
    c.checkout(&["-b", "cer-1-x"]);
    let own = c.commit("a.ts", "one\nTWO\nthree\n", "the change");
    c.checkout(&["release"]);
    let on_release = c.merge("cer-1-x", "Merge pull request #506 from acme/cer-1-x");
    c.checkout(&["-b", "patch-release-v0.3.34"]);
    let carried = c.merge("patch-release", "Merge branch 'patch-release' into patch-release-v0.3.34");
    c.checkout(&["patch-release"]);
    let landed = c.merge("patch-release-v0.3.34", "Merge pull request #507 from acme/patch-release-v0.3.34");
    c.push();

    let w = env.work("Visitor intent");
    merged_pr(&mut env, APP, 506, Some(&w), &own, &on_release, &["a.ts"]);
    review(&mut env, &w, &own);
    deployed(&mut env, &w, &on_release);
    let mut carrier = merged_pr(&mut env, APP, 507, Some(&w), &carried, &landed, &["a.ts", "p.ts"]);
    carrier.branch = Some("patch-release-v0.3.34".into());
    carrier.base = Some("patch-release".into());
    env.as_(&gh(), |tx, _| tx.upsert_pr(&carrier));
    verified(&mut env, &w, &landed);

    let m = matrix(&mut env, &w);
    assert_eq!(
        marks(&m)[..4],
        [("review", Yes), ("ci", Yes), ("qa_deploy", Yes), ("qa_verified", Yes)],
        "{:?}",
        m.cells
    );
    let t = the_train(&mut env);
    let app = service(&t, "app");
    assert!(app.items.iter().all(|i| i.prs.iter().all(|p| p.label != "app#507")), "{:?}", app.items);

    let mut feature = carrier.clone();
    feature.branch = Some("cer-1-follow-up".into());
    env.as_(&gh(), |tx, _| tx.upsert_pr(&feature));
    let m = matrix(&mut env, &w);
    let ci = mark(&m, proof::CellKey::Ci);
    assert!(ci.links.iter().any(|l| l.label == "app#507 checks"), "a work branch is the item's own change: {ci:?}");
}

/// CER-224: a release stores each service's steps back to the tag it replaced; the train counts them for the next tag
/// and lists the changes a plain revert can't undo until a rollback note is on file.
#[test]
fn rollback_steps_are_recorded_per_release_and_shown_per_pending_tag() {
    let mut env = Env::new("train-rollback");
    let shipped = |key: &str, repo: &str, prev: &str, tag: &str| loom::gh::release::Shipped {
        key: key.into(),
        repo: repo.into(),
        tag: tag.into(),
        prev: prev.into(),
        commits: 1,
        prs: vec![],
        work_ids: vec![],
    };
    let ranges = vec![loom::gh::release::Range::default(), loom::gh::release::Range::default()];
    let rec = env.as_(&human(), |tx, ctx| {
        loom::gh::release::record(
            tx,
            ctx,
            vec![
                shipped("cm", "acme-cert-manager", "rel-v0.1.17", "rel-v0.1.18"),
                shipped("rdap", "acme-rdap", "v1", "v2"),
            ],
            &ranges,
        )
    });
    let cm = &rec.release.rollback["cm"];
    assert_eq!(cm.prev, "rel-v0.1.17");
    assert_eq!(cm.steps.len(), 4);
    assert!(cm.steps[2].ends_with("targetRevision: rel-v0.1.17"), "{:?}", cm.steps);
    assert!(!rec.release.rollback.contains_key("rdap"), "no [rollback] rdap");
    let stored = env.db.read(|r| loom::gh::release::rollback_for(r, &env.cfg, "cert-manager")).unwrap();
    assert_eq!(stored.services["cm"], *cm, "read back from the release row");
    let all = env.db.read(|r| loom::gh::release::rollback_for(r, &env.cfg, &rec.release.id)).unwrap();
    assert_eq!(all.missing, vec!["rdap".to_string()]);

    let w = env.work("Billing column");
    merged_pr(
        &mut env,
        CM,
        600,
        Some(&w),
        "6006001aaaa",
        "6006001ffff",
        &["src/main/resources/db/migration/V200__x.sql"],
    );
    let t = the_train(&mut env);
    let r = &service(&t, "cm").rollback;
    assert_eq!((r.to.as_deref(), r.steps.len()), (Some("rel-v0.1.18"), 4));
    assert!(r.steps[1].contains("back to their rel-v0.1.18 values"), "{:?}", r.steps);
    assert_eq!(r.notes.len(), 1);
    assert!(!r.notes[0].noted, "a migration a revert can't undo, no note yet");
    evidence(
        &mut env,
        &session("s1"),
        &w,
        EvidenceKind::Manual,
        "6006001aaaa",
        "Expand only; old code ignores it.",
        &["rollback_note"],
    )
    .unwrap();
    let t = the_train(&mut env);
    assert!(service(&t, "cm").rollback.notes[0].noted);

    let copy = env.work("Copy");
    merged_pr(&mut env, APP, 601, Some(&copy), "6016011aaaa", "6016011ffff", &["src/x.ts"]);
    let t = the_train(&mut env);
    assert!(service(&t, "app").rollback.notes.is_empty(), "a plain revert undoes it");
}

fn council_only(env: &mut Env, ids: &[&str]) {
    env.cfg.council.check.retain(|c| ids.contains(&c.id.as_str()));
}

fn open_gate(env: &mut Env, work: &str) -> Decision {
    gates(env, work).into_iter().find(|d| d.state == DecisionState::Open).expect("an open gate")
}

/// CER-308 (Sora 4): "update branch" merges the base into a reviewed PR; its gate stays ready (the same patch).
#[test]
fn a_gate_stays_ready_over_an_update_branch_merge() {
    let mut env = Env::new("train-gate-carry");
    env.cfg.council.check.clear();
    let c = AppClone::new(&env);
    c.checkout(&["-b", "cer-1-x"]);
    let reviewed = c.commit("src/lib/payments/a.ts", "one\n", "the change");
    c.checkout(&["release"]);
    c.commit("c.ts", "elsewhere\n", "another PR on release");
    c.checkout(&["cer-1-x"]);
    let updated = c.merge("release", "Merge branch 'release' into cer-1-x");
    c.push();
    let w = env.work("Carry");
    open_pr(&mut env, APP, 519, &w, &reviewed, "SUCCESS", &["src/lib/payments/a.ts"]);
    review(&mut env, &w, &reviewed);
    assert_eq!(open_gate(&mut env, &w).stage, Some(GateStage::Ready));
    open_pr(&mut env, APP, 519, &w, &updated, "SUCCESS", &["src/lib/payments/a.ts"]);
    assert_eq!(open_gate(&mut env, &w).stage, Some(GateStage::Ready), "the review still holds");
}

/// CER-308 (Sora 3): a grouped PR's review recorded on its second item counts for the gate on its first.
#[test]
fn review_on_a_grouped_prs_other_item_counts_for_its_gate() {
    let mut env = Env::new("train-gate-grouped");
    council_passes_gates(&mut env);
    council_only(&mut env, &["review", "ci", "rollback-note"]);
    let (first, second) = (env.work("Primary"), env.work("Secondary"));
    let pr = url(APP, 530);
    open_pr(&mut env, APP, 530, &first, "aaaaaaa5300", "SUCCESS", &["src/lib/payments/x.ts"]);
    env.as_(&human(), |tx, ctx| loom::gh::sync::link_pr(tx, ctx, &second, &pr));
    let input = EvidenceAdd {
        work_id: second.clone(),
        kind: EvidenceKind::Review,
        proof_n: None,
        revision: Some("aaaaaaa5300".into()),
        reference: Some(pr.clone()),
        body_md: "reviewed".into(),
        ok: true,
        flags: vec![],
    };
    env.as_(&session("s1"), |tx, ctx| ops::evidence::add(tx, ctx, &input));
    let g = gates(&mut env, &first).remove(0);
    assert_eq!(g.state, DecisionState::Answered, "the council passed it on the second item's review: {g:?}");
}

/// CER-308 (Hikari 2): an honest self-rubric that failed sends the gate to the owner instead of holding it.
#[test]
fn a_failed_rubric_sends_the_gate_to_the_owner() {
    let mut env = Env::new("train-gate-rubric");
    let ui =
        env.work_with(WorkCreate { title: "Settings page".into(), areas: vec!["ui".into()], ..Default::default() });
    open_pr(&mut env, APP, 572, &ui, "ccccccc5720", "SUCCESS", &["src/routes/settings/page.svelte"]);
    review(&mut env, &ui, "ccccccc5720");
    let input = EvidenceAdd {
        work_id: ui.clone(),
        kind: EvidenceKind::Screenshot,
        proof_n: None,
        revision: Some("ccccccc5720".into()),
        reference: None,
        body_md: "7/8: the empty state has no next step".into(),
        ok: false,
        flags: vec!["ui_rubric".into()],
    };
    env.as_(&session("s1"), |tx, ctx| ops::evidence::add(tx, ctx, &input));
    let g = open_gate(&mut env, &ui);
    assert_eq!(g.stage, Some(GateStage::Ready), "{g:?}");
    assert!(needs_me(&mut env).decisions.iter().any(|d| d.decision.id == g.id));
}

/// CER-308 (Hikari 1, Sora 3): a gate check names the failing council check and the command that clears it.
#[test]
fn a_gate_check_names_the_failing_check_and_its_command() {
    let mut env = Env::new("train-gate-remedy");
    let bug = env.work_with(WorkCreate { title: "Refund bug".into(), kind: Some(WorkType::Bug), ..Default::default() });
    let pr = url(APP, 573);
    open_pr(&mut env, APP, 573, &bug, "aaaaaaa5730", "SUCCESS", &["src/lib/payments/refund.ts"]);
    review(&mut env, &bug, "aaaaaaa5730");
    let check = gate_check(&mut env, &pr);
    assert!(!check.ok);
    let w = &check.waiting[0];
    assert_eq!(w.stage, GateStage::AwaitingReview);
    let c = w.failing.iter().find(|c| c.id == "fails-without-fix").expect("the failing check");
    let fix = c.fix.as_deref().unwrap();
    assert!(fix.contains(&format!("loom evidence add --work {bug} --kind manual --flag fails_without_fix")), "{fix}");
    let text = loom::cli::core::gate::closed_by(&check);
    assert!(text.contains("to clear A test that fails without the fix: `loom evidence add"), "{text}");
}

/// CER-308 (Yuki 13): a new migration at or below the target branch's highest is refused before merge.
#[test]
fn a_migration_below_the_targets_highest_fails() {
    let mut env = Env::new("train-migration-max");
    let a = env.work("Orders table");
    merged_pr(&mut env, DOMAINS, 790, None, "aaaaaaa7900", "bbbbbbb7900", &["internal/db/migrations/000199_x.up.sql"]);
    open_pr(&mut env, DOMAINS, 801, &a, "ccccccc8010", "SUCCESS", &["internal/db/migrations/000197_orders.up.sql"]);
    let cfg = env.cfg.clone();
    let eval = |env: &mut Env, n: i64| {
        env.db
            .read(|r| {
                council::evaluate(
                    r,
                    &cfg,
                    &r.pr(&url(DOMAINS, n))?.unwrap(),
                    &ops::need_work(r, &a)?,
                    council::When::Merge,
                )
            })
            .unwrap()
    };
    let v = eval(&mut env, 801);
    let c = v.checks.iter().find(|c| c.id == "migration-number").unwrap();
    assert_eq!(c.mark, council::Mark::Fail);
    assert!(
        c.why.contains("000197_orders.up.sql at or below release's highest migration 199 (domains#790)"),
        "{}",
        c.why
    );
    open_pr(&mut env, DOMAINS, 801, &a, "ccccccc8011", "SUCCESS", &["internal/db/migrations/000200_orders.up.sql"]);
    let v = eval(&mut env, 801);
    assert_eq!(v.checks.iter().find(|c| c.id == "migration-number").unwrap().mark, council::Mark::Pass);
}

/// CER-308 (Raijin 5): a PR into a branch behind release shows release's files too; only its own change opens a gate.
/// A gate GitHub's list opened (no clone then) stays, though: only GitHub's own list for the PR leaving the paths
/// drops one (D-1023, third review B1), never the local clone.
#[test]
fn gate_paths_are_the_prs_own_change_not_a_stale_bases() {
    let mut env = Env::new("train-gate-own-files");
    env.cfg.council.check.clear();
    let c = AppClone::new(&env);
    c.checkout(&["-b", "patch-release"]);
    c.checkout(&["release"]);
    c.commit("src/lib/payments/audit.ts", "audited\n", "a billing change already on release");
    c.checkout(&["-b", "cer-1-x"]);
    let head = c.commit("a.ts", "one\nTWO\nthree\n", "the change");
    c.push();
    let w = env.work("Own change");
    let files = ["a.ts", "src/lib/payments/audit.ts"];
    let clone = c.dir.clone();
    let away = clone.with_extension("away");
    std::fs::rename(&clone, &away).unwrap();
    open_pr_into(&mut env, APP, 590, &w, &head, "SUCCESS", &files, "patch-release");
    assert_eq!(
        open_gate(&mut env, &w).what,
        "Merge gate: acme-app#590 changes billing paths",
        "no clone: GitHub's list"
    );
    std::fs::rename(&away, &clone).unwrap();
    open_pr_into(&mut env, APP, 590, &w, &head, "SUCCESS", &files, "patch-release");
    assert_eq!(open_gate(&mut env, &w).what, "Merge gate: acme-app#590 changes billing paths", "the clone drops nothing");
    let w2 = env.work("Own change, read with the clone");
    open_pr_into(&mut env, APP, 593, &w2, &head, "SUCCESS", &files, "patch-release");
    let open: Vec<Decision> = gates(&mut env, &w2).into_iter().filter(|d| d.state == DecisionState::Open).collect();
    assert!(open.is_empty(), "the billing file is release's, not this PR's: {open:?}");
}

/// Review S1: a gate dropped because the PR's own change left a protected path opens again once it touches it.
#[test]
fn a_dropped_gate_reopens_when_the_change_touches_the_path_again() {
    let mut env = Env::new("train-gate-reopen");
    env.cfg.council.check.clear();
    let c = AppClone::new(&env);
    c.checkout(&["-b", "cer-1-x"]);
    let first = c.commit("src/lib/payments/fee.ts", "fee\n", "a billing change");
    c.push();
    let w = env.work("Reopen");
    open_pr(&mut env, APP, 591, &w, &first, "SUCCESS", &["src/lib/payments/fee.ts"]);
    assert_eq!(open_gate(&mut env, &w).what, "Merge gate: acme-app#591 changes billing paths");
    git(&c.dir, &["rm", "-q", "src/lib/payments/fee.ts"], None);
    git(&c.dir, &["commit", "-q", "-m", "drop it"], None);
    let second = c.commit("a.ts", "one\nTWO\nthree\n", "an unprotected change");
    c.push();
    open_pr(&mut env, APP, 591, &w, &second, "SUCCESS", &["a.ts"]);
    assert!(gates(&mut env, &w).iter().all(|d| d.state != DecisionState::Open), "moot now");
    let third = c.commit("src/lib/payments/fee.ts", "fee again\n", "billing again");
    c.push();
    open_pr(&mut env, APP, 591, &w, &third, "SUCCESS", &["a.ts", "src/lib/payments/fee.ts"]);
    let g = open_gate(&mut env, &w);
    assert_eq!(g.what, "Merge gate: acme-app#591 changes billing paths");
    assert!(!gate_check(&mut env, &url(APP, 591)).ok, "the merge is held again");
}

/// Review S2: a merge that only respaces the PR's own lines is still a change of its own (patch ids fold
/// whitespace), so the review doesn't carry.
#[test]
fn a_merge_that_respaces_the_prs_own_lines_does_not_carry_the_review() {
    let mut env = Env::new("train-carry-space");
    let c = AppClone::new(&env);
    c.checkout(&["-b", "cer-1-x"]);
    let reviewed = c.commit("a.ts", "one\nif (a && b) ok()\nthree\n", "the change");
    c.checkout(&["release"]);
    c.commit("c.ts", "elsewhere\n", "another PR on release");
    c.checkout(&["cer-1-x"]);
    git(&c.dir, &["merge", "-q", "--no-ff", "--no-commit", "release"], None);
    std::fs::write(c.dir.join("a.ts"), "one\nif (a &&b) ok()\nthree\n").unwrap();
    git(&c.dir, &["add", "a.ts"], None);
    git(&c.dir, &["commit", "-q", "-m", "Merge branch 'release' into cer-1-x"], None);
    let updated = c.head();
    c.push();

    let w = env.work("Carry");
    open_pr(&mut env, APP, 519, &w, &reviewed, "SUCCESS", &["a.ts"]);
    review(&mut env, &w, &reviewed);
    open_pr(&mut env, APP, 519, &w, &updated, "SUCCESS", &["a.ts"]);
    let cell = mark(&matrix(&mut env, &w), proof::CellKey::Review).clone();
    assert_eq!(cell.mark, No, "the merge respaced the PR's diff: {}", cell.text);
}

/// Review S3: editing the target's highest migration doesn't take it out of the max a new file must clear.
#[test]
fn editing_the_highest_migration_still_counts_it() {
    let mut env = Env::new("train-migration-edit-max");
    let a = env.work("Orders table");
    let (m197, m199) = ("internal/db/migrations/000197_a.up.sql", "internal/db/migrations/000199_c.up.sql");
    merged_pr(&mut env, DOMAINS, 790, None, "aaaaaaa7900", "bbbbbbb7900", &[m197, m199]);
    open_pr(&mut env, DOMAINS, 801, &a, "ccccccc8010", "SUCCESS", &[m199, "internal/db/migrations/000198_b.up.sql"]);
    let cfg = env.cfg.clone();
    let v = env
        .db
        .read(|r| {
            council::evaluate(
                r,
                &cfg,
                &r.pr(&url(DOMAINS, 801))?.unwrap(),
                &ops::need_work(r, &a)?,
                council::When::Merge,
            )
        })
        .unwrap();
    let c = v.checks.iter().find(|c| c.id == "migration-number").unwrap();
    assert_eq!(c.mark, council::Mark::Fail, "{}", c.why);
    assert!(c.why.contains("000198_b.up.sql at or below release's highest migration 199"), "{}", c.why);
}

/// Review S4: a flag recorded on a grouped PR's other item for a different PR (`--ref acme-app#531`) doesn't count
/// for this PR.
#[test]
fn a_flag_naming_another_pr_by_short_ref_doesnt_count() {
    let mut env = Env::new("train-gate-short-ref");
    council_only(&mut env, &["review", "ci", "old-clients"]);
    let (first, second) = (env.work("Primary"), env.work("Secondary"));
    let pr = url(APP, 530);
    open_pr(&mut env, APP, 530, &first, "aaaaaaa5300", "SUCCESS", &["src/api/v1.proto", "src/lib/payments/x.ts"]);
    env.as_(&human(), |tx, ctx| loom::gh::sync::link_pr(tx, ctx, &second, &pr));
    review(&mut env, &first, "aaaaaaa5300");
    let input = EvidenceAdd {
        work_id: second.clone(),
        kind: EvidenceKind::Manual,
        proof_n: None,
        revision: None,
        reference: Some("acme-app#531".into()),
        body_md: "old clients keep working".into(),
        ok: true,
        flags: vec!["old_client_compat".into()],
    };
    env.as_(&session("s1"), |tx, ctx| ops::evidence::add(tx, ctx, &input));
    let g = gates(&mut env, &first).remove(0);
    assert_eq!(g.state, DecisionState::Open, "another PR's flag: {g:?}");
    let check = gate_check(&mut env, &pr);
    assert!(check.waiting[0].failing.iter().any(|c| c.id == "old-clients"), "{:?}", check.waiting);
}

/// Review S2 (round 2): a merge that moves the reviewed edit into an identical block elsewhere keeps the patch id
/// (positions don't count) but not the tree; the review doesn't carry.
#[test]
fn a_merge_that_moves_the_reviewed_edit_does_not_carry_the_review() {
    let mut env = Env::new("train-carry-moved");
    let c = AppClone::new(&env);
    let block = |strict_first: bool, strict_second: bool| {
        let call = |strict: bool| if strict { "    check_strict();" } else { "    check();" };
        format!(
            "fn authorize() {{\n  pad\n  pad\n  pad\n{}\n  pad\n  pad\n  pad\n}}\nfn refund() {{\n  pad\n  pad\n  pad\n{}\n  pad\n  pad\n  pad\n}}\n",
            call(strict_first),
            call(strict_second)
        )
    };
    c.commit("pay.rs", &block(false, false), "two checks");
    c.push();
    c.checkout(&["-b", "cer-1-x"]);
    let reviewed = c.commit("pay.rs", &block(true, false), "authorize checks strictly");
    c.checkout(&["release"]);
    c.commit("c.ts", "elsewhere\n", "another PR on release");
    c.checkout(&["cer-1-x"]);
    git(&c.dir, &["merge", "-q", "--no-ff", "--no-commit", "release"], None);
    std::fs::write(c.dir.join("pay.rs"), block(false, true)).unwrap();
    git(&c.dir, &["add", "pay.rs"], None);
    git(&c.dir, &["commit", "-q", "-m", "Merge branch 'release' into cer-1-x"], None);
    let updated = c.head();
    c.push();

    let w = env.work("Carry");
    open_pr(&mut env, APP, 519, &w, &reviewed, "SUCCESS", &["pay.rs"]);
    review(&mut env, &w, &reviewed);
    open_pr(&mut env, APP, 519, &w, &updated, "SUCCESS", &["pay.rs"]);
    let cell = mark(&matrix(&mut env, &w), proof::CellKey::Review).clone();
    assert_eq!(cell.mark, No, "the merge moved the reviewed edit: {}", cell.text);
}

/// Review S7: a review annotated with the head it read (`--ref <pr>@<old sha>`, no --revision) is for that head,
/// never the PR's current one; a review naming no head at all is refused.
#[test]
fn a_review_is_for_the_head_it_names_never_the_current_one() {
    let mut env = Env::new("train-review-annotated");
    env.cfg.council.check.clear();
    let w = env.work("Annotated");
    let pr = url(APP, 532);
    open_pr(&mut env, APP, 532, &w, "aaaaaaa5320", "SUCCESS", &["src/lib/payments/x.ts"]);
    let wid = w.clone();
    env.emit(&human(), Source::Hook, |ctx| {
        NewEvent::new("git.commit", &ctx.actor.id, Source::Hook).work(Some(&wid)).subject("aaaaaaa5320").data(json!({}))
    });
    open_pr(&mut env, APP, 532, &w, "bbbbbbb5320", "SUCCESS", &["src/lib/payments/x.ts"]);
    let input = |reference: &str| EvidenceAdd {
        work_id: w.clone(),
        kind: EvidenceKind::Review,
        proof_n: None,
        revision: None,
        reference: Some(reference.into()),
        body_md: "reviewed".into(),
        ok: true,
        flags: vec![],
    };
    let e = env.as_(&session("s1"), |tx, ctx| ops::evidence::add(tx, ctx, &input(&format!("{pr}@aaaaaaa5320"))));
    assert_eq!(e.revision.as_deref(), Some("aaaaaaa5320"), "the annotated head is kept");
    assert_eq!(open_gate(&mut env, &w).stage, Some(GateStage::AwaitingReview), "the old head's review");
    let bare = env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::evidence::add(tx, ctx, &input(&pr)));
    assert_eq!(bare.unwrap_err().exit, 2, "a review names the head it read");
    assert_eq!(open_gate(&mut env, &w).stage, Some(GateStage::AwaitingReview));
}

/// A sync of PR `n` in `state` ("CLOSED" or "OPEN"), as `open_pr` does it for an open one.
fn pr_in_state(env: &mut Env, n: i64, work: &str, head: &str, files: &[&str], state: &str) {
    env.advance(1);
    let files: Vec<_> = files.iter().map(|f| json!({"path": f})).collect();
    let closed = (state == "CLOSED").then(|| env.now().to_string());
    let node = json!({
        "repository": {"nameWithOwner": APP},
        "number": n, "title": format!("{work}: change"), "url": url(APP, n), "state": state, "isDraft": false,
        "createdAt": "2026-11-03T09:00:00Z", "mergedAt": null, "closedAt": closed, "body": "",
        "headRefName": format!("{}-change-{n}", work.to_lowercase()), "headRefOid": head, "baseRefName": "release",
        "author": {"login": "owner-login", "__typename": "User"}, "mergeCommit": null, "reviewDecision": null,
        "reviews": {"nodes": []},
        "commits": {"nodes": [{"commit": {"oid": head, "statusCheckRollup": {"state": "SUCCESS", "contexts": {"nodes": []}}}}]},
        "reviewRequests": {"nodes": []}, "closingIssuesReferences": {"nodes": []},
        "files": {"nodes": files},
        "updatedAt": env.now().to_string(), "changedFiles": files.len()
    });
    let resp: Response = serde_json::from_value(json!({"data": {"open": {"nodes": [node]}}})).unwrap();
    let at = env.now();
    env.as_(&human(), |tx, ctx| loom::gh::sync::apply(tx, ctx, &resp, at, None));
}

/// Final review F-S2, third review B2: closing a PR drops its gate; reopening it brings the same gate back (none is
/// asked twice), and the merge is held.
#[test]
fn f_s2_a_reopened_pr_asks_its_closed_gate_again() {
    let mut env = Env::new("train-gate-close-reopen");
    env.cfg.council.check.clear();
    let c = AppClone::new(&env);
    c.checkout(&["-b", "cer-1-x"]);
    let head = c.commit("src/lib/payments/fee.ts", "fee\n", "a billing change");
    c.push();
    let w = env.work("Reopen after close");
    let files = ["src/lib/payments/fee.ts"];
    open_pr(&mut env, APP, 592, &w, &head, "SUCCESS", &files);
    assert_eq!(open_gate(&mut env, &w).what, "Merge gate: acme-app#592 changes billing paths");
    pr_in_state(&mut env, 592, &w, &head, &files, "CLOSED");
    assert!(gates(&mut env, &w).iter().all(|d| d.state != DecisionState::Open), "closed: the gate is dropped");
    pr_in_state(&mut env, 592, &w, &head, &files, "OPEN");
    let all = gates(&mut env, &w);
    assert_eq!(all.len(), 1, "no second gate: {all:?}");
    let g = gate_check(&mut env, &url(APP, 592));
    assert!(!g.ok && g.open.iter().any(|d| d.id == all[0].id), "the same gate holds the merge again");
}

#[test]
fn a_review_carries_over_an_empty_retrigger_commit() {
    let mut env = Env::new("train-carry-empty");
    let c = AppClone::new(&env);
    c.checkout(&["-b", "cer-1-x"]);
    let reviewed = c.commit("a.ts", "change\n", "the change");
    git(&c.dir, &["commit", "-q", "--allow-empty", "-m", "Retrigger CI"], None);
    let updated = c.head();
    c.push();

    let work = env.work("Carry review");
    council_only(&mut env, &["review"]);
    open_pr(&mut env, APP, 519, &work, &reviewed, "SUCCESS", &["a.ts"]);
    review(&mut env, &work, &reviewed);
    open_pr(&mut env, APP, 519, &work, &updated, "SUCCESS", &["a.ts"]);
    let matrix = matrix(&mut env, &work);
    assert_eq!(mark(&matrix, proof::CellKey::Review).mark, Yes);
    assert!(matrix.council[0].checks.iter().any(|check| check.why.contains("has the same tree")));
}

#[test]
fn a_tag_deploy_failure_leaves_a_pr_with_no_ci_ready_for_its_gate() {
    let mut env = Env::new("gate-no-pr-ci");
    council_only(&mut env, &["ci"]);
    let work = env.work("Invoice alerts");
    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("../fixtures/gh/graphql-repos.json")).unwrap();
    let mut node = fixture["data"]["open"]["nodes"][1].clone();
    node["body"] = json!(format!("Work: {work}"));
    node["commits"]["nodes"][0]["commit"]["statusCheckRollup"]["contexts"]["nodes"] = json!([{
        "name": "Deploy",
        "status": "COMPLETED",
        "conclusion": "FAILURE",
        "checkSuite": {"branch": {"name": "v1.2.3"}, "workflowRun": {"event": "push"}}
    }]);
    let response = serde_json::from_value(json!({"data": {"open": {"nodes": [node]}}})).unwrap();
    let now = env.now();
    env.as_(&human(), |tx, ctx| loom::gh::sync::apply(tx, ctx, &response, now, None));
    // A gate is ready only once its head is reviewed; the tag deploy's failure must not hold it after that.
    review(&mut env, &work, "3f9a2c1d0e");

    assert_eq!(open_gate(&mut env, &work).stage, Some(GateStage::Ready));
    let matrix = matrix(&mut env, &work);
    assert!(matrix.council.iter().flat_map(|verdict| &verdict.checks)
        .any(|check| check.why == "no checks run on this repo"));
}
