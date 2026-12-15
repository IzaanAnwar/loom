//! Gates the sync opens reach the owner only once ready: green checks and a passing review on the PR's head.

mod common;

use common::*;
use loom::cli::app::Caller;
use loom::cli::hook::text;
use loom::domain::event::ty;
use loom::domain::input::{DecisionAsk, EvidenceAdd};
use loom::domain::model::*;
use loom::domain::ops;
use loom::error::ErrorCode;
use loom::gh::node::Response;
use loom::store::{DecisionQuery, Store, Tx};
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
    sync_files(env, work, head, rollup, &["src/lib/payments/invoice.ts"]);
}

/// `sync`, with the PR changing `files`.
fn sync_files(env: &mut Env, work: &str, head: &str, rollup: &str, files: &[&str]) {
    sync_pr(env, work, Pull { head, rollup, files, ..Pull::default() });
}

/// What one sync reads about the PR: open, titled "feat: invoices", on a branch naming `work` unless told otherwise.
struct Pull<'a> {
    head: &'a str,
    rollup: &'a str,
    files: &'a [&'a str],
    state: &'a str,
    title: &'a str,
    branch: Option<&'a str>,
    base: &'a str,
    /// GitHub's `baseRefOid`.
    base_oid: Option<&'a str>,
    /// The repo's trunk tips as GitHub reports them: (branch, commit id).
    tips: &'a [(&'a str, &'a str)],
    /// Paths GitHub lists as RENAMED.
    renamed: &'a [&'a str],
    /// CER-660: the transaction alone, without the clone fetch the real syncs run before it.
    no_prefetch: bool,
}

impl Default for Pull<'_> {
    fn default() -> Self {
        Pull {
            head: "1234567abcd",
            rollup: "SUCCESS",
            files: &["src/lib/payments/invoice.ts"],
            state: "OPEN",
            title: "feat: invoices",
            branch: None,
            base: "release",
            base_oid: None,
            tips: &[],
            renamed: &[],
            no_prefetch: false,
        }
    }
}

fn sync_pr(env: &mut Env, work: &str, p: Pull) {
    env.advance(1);
    let nodes: Vec<_> = p
        .files
        .iter()
        .map(|f| json!({"path": f, "changeType": if p.renamed.contains(f) { "RENAMED" } else { "MODIFIED" }}))
        .collect();
    let mut repository = json!({"nameWithOwner": "acme/acme-app"});
    for (i, (name, oid)) in p.tips.iter().enumerate() {
        repository[format!("t{i}")] = json!({"name": name, "target": {"oid": oid}});
    }
    let at = env.now().to_string();
    let (merged_at, merge_commit, closed_at) = match p.state {
        "MERGED" => (json!(at), json!({"oid": "m3rg3d0000"}), json!(at)),
        "CLOSED" => (json!(null), json!(null), json!(at)),
        _ => (json!(null), json!(null), json!(null)),
    };
    let branch = p.branch.map(str::to_string).unwrap_or_else(|| format!("{}-invoices", work.to_lowercase()));
    let node = json!({
        "repository": repository,
        "number": 560, "title": p.title, "url": PR, "state": p.state, "isDraft": false,
        "createdAt": "2026-11-03T09:00:00Z", "mergedAt": merged_at, "closedAt": closed_at, "body": "",
        "headRefName": branch, "headRefOid": p.head, "baseRefName": p.base, "baseRefOid": p.base_oid,
        "author": {"login": "owner-login", "__typename": "User"}, "mergeCommit": merge_commit, "reviewDecision": null,
        "reviews": {"nodes": []},
        "commits": {"nodes": [{"commit": {"oid": p.head, "statusCheckRollup": {"state": p.rollup, "contexts": {"nodes": []}}}}]},
        "reviewRequests": {"nodes": []}, "closingIssuesReferences": {"nodes": []},
        "files": {"nodes": nodes},
        "updatedAt": at, "changedFiles": p.files.len()
    });
    let resp: Response = serde_json::from_value(json!({"data": {"open": {"nodes": [node]}}})).unwrap();
    let at = env.now();
    if !p.no_prefetch {
        loom::gh::sync::prefetch(&env.cfg.gh, env.cfg.me.gh_login.as_deref(), &resp, at);
    }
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
    let relayed = ops::decide::How { relayed: true, context: Some("owner in chat: 'approve 610'".into()), head: None };
    let refused = answer(&mut env, relayed).unwrap_err();
    assert!(refused.message.contains("owner's own confirmation"), "{}", refused.message);
    let off = |tx: &mut dyn loom::store::Tx, ctx: &ops::Ctx| {
        ops::settings::set(tx, ctx, ops::settings::GATES_OWNER_ONLY, Some("off"), Some("the flow before D-1023"))
    };
    assert!(env.try_as(&session("s1"), Source::Cli, off).is_err(), "only the owner changes who passes gates");
    env.as_(&human(), off);
    let bare = answer(&mut env, ops::decide::How::default()).unwrap_err();
    assert_eq!(bare.code, ErrorCode::Refused, "the grant alone passes no gate");
    let rule = ops::decide::How {
        relayed: false,
        context: Some("owner rule: merges are the orchestrator's".into()),
        head: None,
    };
    let ruled = answer(&mut env, rule).unwrap_err();
    assert!(ruled.message.contains("owner's own confirmation"), "{}", ruled.message);
    // CER-745 review M1 (D-1392): the owner's words relayed no longer pass even a gate with the setting off; an
    // agent's yes takes the owner's own proof, grant or not.
    let owners = ops::decide::How {
        relayed: true,
        context: Some("owner in Hoshi's chat 20:24: 'approve 610'".into()),
        head: None,
    };
    assert!(answer(&mut env, owners).is_err(), "relayed words never pass a gate");
    assert_eq!(env.db_decision(&d.id).state, DecisionState::Open);
    let needed = env
        .try_as(&session("s1"), Source::Cli, |_, ctx| {
            Ok(ops::proven::needed(ctx, &d, "Approve", &ops::decide::How::default()))
        })
        .unwrap();
    assert!(needed, "under the grant too, the agent's yes asks the owner's proof");
}

/// CER-745 review M1: under the grant, an agent's yes to a prod gate with a rule as its reason, a copied owner answer,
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
    agent_passed_before(&mut env, "s1", &d.id);
    assert!(check(&mut env), "passed by an agent while the setting is off");
    // Owner-only: that answer no longer lets the merge through, and the gate waits on the owner with its PR's facts.
    set(&mut env, "on");
    assert!(!check(&mut env), "an agent's yes holds the merge");
    // CER-654: the same judgement the team hub hears (the link sends it as asked again, waiting on the owner).
    let gate = env.db_decision(&d.id);
    assert!(env.db.read(|r| ops::gate::merge_gate_holds(r, &gate)).unwrap(), "held for the hub too");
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
    assert!(card.passed_by.as_deref().is_some_and(|p| p.starts_with("passed by agent:")), "{:?}", card.passed_by);
    // No session holds its PR: Hold says so rather than promise the builder hears it.
    assert_eq!(card.descriptions, vec![ops::ask_card::GATE_APPROVE, ops::ask_card::GATE_HOLD_NOBODY]);
    assert!(
        card.headline.starts_with("Approve the billing change in ") && card.headline.ends_with("#560: feat: invoices?"),
        "{}",
        card.headline
    );
    // The owner's own Approve passes it.
    env.as_(&human(), |tx, ctx| ops::decide::answer_with(tx, ctx, &d.id, "Approve", &Default::default())).unwrap();
    assert!(check(&mut env), "the owner's yes passes it");
    assert!(!home(&mut env).needs_me.decisions.iter().any(|r| r.decision.id == d.id));
}

fn owner_only_check(env: &mut Env, w: &str) -> GateCheck {
    let (cfg, now, w) = (env.cfg.clone(), env.now(), w.to_string());
    env.db
        .read(|r| {
            let ctx = human().resolve(r, &cfg, now, Source::Cli)?;
            ops::gate::check(r, &ctx, Some(&w), Some(PR), GateFor::Merge)
        })
        .unwrap()
}

fn card_of(env: &mut Env, id: &str) -> ops::cockpit::Card {
    let (cfg, now, id) = (env.cfg.clone(), env.now(), id.to_string());
    env.db
        .read(|r| {
            let ctx = human().resolve(r, &cfg, now, Source::Cli)?;
            ops::cockpit::card_for(r, &ctx, &id)
        })
        .unwrap()
}

fn on_needs_you(env: &mut Env, id: &str) -> bool {
    home(env).needs_me.decisions.iter().any(|r| r.decision.id == id)
}

fn told(env: &mut Env, sid: &str) -> Vec<String> {
    let now = env.now();
    env.db.read(|r| ops::msg::list(r, now, sid, false)).unwrap().into_iter().map(|m| m.text).collect()
}

/// An agent's yes recorded before CER-745 (D-1392), when a grant and a rule could pass a gate: databases still hold
/// such answers, and the owner-only rules keep holding the merge on them.
fn agent_passed_before(env: &mut Env, sid: &str, id: &str) {
    let (id, sid) = (id.to_string(), sid.to_string());
    env.as_(&session(&sid), move |tx, ctx| {
        let d = ops::need_decision(&*tx, &id)?;
        let from = json!({"via": "session", "actor": ctx.actor.id, "session_id": sid, "context": "owner rule R-1"});
        let ev = ctx.event(ty::DECISION_ANSWERED).decision(&id).work(d.work_id.as_deref()).outcome("ok");
        ops::emit(tx, ctx, ev.data(json!({"answer": "Approve", "from": from}))).map(|_| ())
    });
}

fn owner_answers(env: &mut Env, id: &str, answer: &str) -> std::result::Result<Decision, loom::error::Error> {
    let (id, answer) = (id.to_string(), answer.to_string());
    env.as_(&human(), move |tx, ctx| ops::decide::answer_with(tx, ctx, &id, &answer, &Default::default()))
}

/// Review B1, S1, S3, S10: a merge gate the owner (or anyone) dropped while its PR is open still holds the merge, waits
/// on Needs you with no "drop it" offer, and only the owner's own yes passes it; a Hold or a question back keeps it
/// there and reaches the session holding its PR, and Hold says so only when a session holds it.
#[test]
fn a_dropped_merge_gate_holds_until_the_owners_own_yes() {
    let mut env = quiet_council("gate-owner-dropped");
    let w = env.work("Invoices");
    sync(&mut env, &w, "1234567abcd", "SUCCESS");
    let d = gate(&mut env, &w);
    env.advance(4 * 24 * 60);
    // The owner's own Drop while the PR is open changes nothing, so it says what does.
    let id = d.id.clone();
    let refused =
        env.try_as(&human(), Source::Cli, |tx, ctx| ops::decide::drop(tx, ctx, &id, Some("not needed any more")));
    assert!(refused.unwrap_err().message.contains("close the PR to clear this"));
    // A drop recorded otherwise (an agent before gates were the owner's alone) still holds.
    env.start_session("s0");
    let (id, work) = (d.id.clone(), w.clone());
    env.emit(&session("s0"), Source::Cli, move |ctx| {
        ctx.event(ty::DECISION_DROPPED).decision(&id).work(Some(&work)).data(json!({"reason": "not needed any more"}))
    });
    let g = owner_only_check(&mut env, &w);
    assert!(!g.ok, "dropped while its PR is open: the merge still waits");
    let why = loom::cli::core::gate::closed_by(&g);
    assert!(why.contains("waits on the owner's own Approve on Needs you"), "{why}");
    assert!(!why.contains("supersede"), "{why}");
    assert!(on_needs_you(&mut env, &d.id), "it waits on Needs you");
    let card = card_of(&mut env, &d.id);
    assert!(!card.still_needed, "a gate is never offered as no longer needed");
    assert!(card.passed_by.as_deref().is_some_and(|p| p.starts_with("dropped by")), "{:?}", card.passed_by);
    assert_eq!(card.descriptions[1], ops::ask_card::GATE_HOLD_NOBODY, "no session holds the PR: nobody is told");

    env.start_session("s1");
    env.as_(&session("s1"), |tx, ctx| ops::claim::claim(tx, ctx, ClaimKind::Pr, PR, ClaimHow::Auto, None));
    assert_eq!(card_of(&mut env, &d.id).descriptions[1], ops::ask_card::GATE_HOLD, "s1 holds the PR");
    // Hold, a question back and other words keep it held and on Needs you; s1 hears each.
    let held = owner_answers(&mut env, &d.id, "Hold").expect("a Hold is noted");
    assert_eq!(held.state, DecisionState::Dropped, "nothing replaces the gate's state");
    assert!(owner_answers(&mut env, &d.id, "what does it change?").is_err(), "a question is no answer");
    owner_answers(&mut env, &d.id, "put a plain summary in the PR body first").unwrap();
    assert!(!owner_only_check(&mut env, &w).ok);
    assert!(on_needs_you(&mut env, &d.id));
    let held = card_of(&mut env, &d.id).held.expect("the owner's words show on the card");
    assert!(held.told && held.said.contains("plain summary"), "{held:?}");
    let heard = told(&mut env, "s1");
    assert!(heard.iter().any(|t| t.contains("didn't approve") && t.contains("Hold")), "{heard:?}");
    assert!(heard.iter().any(|t| t.contains("what does it change?")), "{heard:?}");
    // The owner's own yes passes it.
    let passed = owner_answers(&mut env, &d.id, "Approve").unwrap();
    assert_eq!(passed.state, DecisionState::Answered);
    assert!(owner_only_check(&mut env, &w).ok, "the owner's yes lets the merge through");
    assert!(!on_needs_you(&mut env, &d.id));
}

/// Final review B1: every owner answer on a merge gate someone else passed or dropped is an owner act. With owner
/// proof required (D-648) and no terminal, a terminal answer (a Hold, a question back, a yes) is refused before
/// anything is written; the board's answer, proven by its sign-in, still passes it. It runs in a child process: the
/// proof mode is set once per process.
#[test]
fn an_owner_answer_on_a_held_gate_needs_the_owners_proof() {
    const CHILD: &str = "LOOM_TEST_OWNER_PROOF_CHILD";
    const NAME: &str = "an_owner_answer_on_a_held_gate_needs_the_owners_proof";
    if std::env::var_os(CHILD).is_none() {
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", NAME, "--nocapture", "--test-threads=1"])
            .env(CHILD, "1")
            .output()
            .unwrap();
        let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(out.status.success() && said.contains("1 passed"), "{said}");
        return;
    }
    loom::owner::without_terminal();
    let mut env = quiet_council("gate-owner-proof");
    let w = env.work("Invoices");
    sync(&mut env, &w, "1234567abcd", "SUCCESS");
    let d = gate(&mut env, &w);
    env.start_session("s0");
    let (id, work) = (d.id.clone(), w.clone());
    env.emit(&session("s0"), Source::Cli, move |ctx| {
        ctx.event(ty::DECISION_DROPPED).decision(&id).work(Some(&work)).data(json!({"reason": "not needed any more"}))
    });
    loom::owner::set_mode(loom::owner::Mode::Required);
    let events = |env: &mut Env| {
        let q = loom::store::EventQuery { decision_id: Some(d.id.clone()), ..Default::default() };
        env.db_read(|r| r.events(&q)).len()
    };
    let before = events(&mut env);
    for answer in ["Hold", "what does it change?", "put a plain summary in the PR body first", "Approve"] {
        let (id, answer) = (d.id.clone(), answer.to_string());
        let refused = env.try_as(&human(), Source::Cli, move |tx, ctx| {
            ops::decide::answer_with(tx, ctx, &id, &answer, &Default::default())
        });
        let e = refused.expect_err("no terminal: no owner");
        assert!(e.message.contains("no terminal"), "{}", e.message);
    }
    assert_eq!(events(&mut env), before, "nothing written");
    assert_eq!(env.db_decision(&d.id).state, DecisionState::Dropped);
    assert!(!owner_only_check(&mut env, &w).ok, "still holding");
    // The board proves the owner by its sign-in.
    let id = d.id.clone();
    let passed = env
        .try_as(&human(), Source::Ui, move |tx, ctx| {
            ops::decide::answer_with(tx, ctx, &id, "Approve", &Default::default())
        })
        .unwrap()
        .unwrap();
    assert_eq!(passed.state, DecisionState::Answered);
    assert!(owner_only_check(&mut env, &w).ok, "the board's yes lets the merge through");
}

/// Review B1, re-review NEW-B1: only loom's own drops let a merge gate go: moot (the PR no longer touches its paths)
/// or its PR closed, recorded by loom itself. The same words from anyone else, or "the item shipped" from anyone,
/// release nothing while the PR is open.
#[test]
fn only_loom_dropping_a_gate_as_moot_lets_the_merge_go() {
    let mut env = quiet_council("gate-owner-moot");
    let w = env.work("Invoices");
    sync(&mut env, &w, "1234567abcd", "SUCCESS");
    let d = gate(&mut env, &w);
    let drop_as = |env: &mut Env, who: Caller, reason: &'static str, loom: bool| {
        let (id, work) = (d.id.clone(), w.clone());
        env.as_(&who, move |tx, ctx| {
            let by = if loom { ops::gate::loom_ctx(tx, ctx)? } else { ctx.clone() };
            let ev = by.event(ty::DECISION_DROPPED).decision(&id).work(Some(&work)).data(json!({"reason": reason}));
            ops::emit(tx, &by, ev).map(|_| ())
        });
    };
    drop_as(&mut env, human(), ops::gate::MOOT_GATE, false);
    assert!(!owner_only_check(&mut env, &w).ok, "the moot words from the owner's terminal release nothing");
    drop_as(&mut env, session("s1"), ops::gate::MOOT_GATE, false);
    assert!(!owner_only_check(&mut env, &w).ok, "nor from an agent");
    drop_as(&mut env, human(), ops::gate::SHIPPED_GATE, true);
    assert!(!owner_only_check(&mut env, &w).ok, "an item shipping never releases a merge gate while its PR is open");
    assert!(on_needs_you(&mut env, &d.id));
    drop_as(&mut env, human(), ops::gate::MOOT_GATE, true);
    assert!(owner_only_check(&mut env, &w).ok, "moot, by loom: nothing to hold");
    assert!(!on_needs_you(&mut env, &d.id));
}

/// Re-review NEW-B1: an agent can't cancel an item whose open PR waits on a merge gate; cancelled anyway (the owner,
/// a tracker), the gate still holds the merge and stays on Needs you until the owner answers or the PR closes.
#[test]
fn a_cancelled_item_never_releases_its_open_prs_merge_gate() {
    let mut env = quiet_council("gate-owner-cancel");
    env.start_session("s1");
    let w = env.work("Invoices");
    sync(&mut env, &w, "1234567abcd", "SUCCESS");
    review(&mut env, &w, true, Some("1234567abcd"));
    let d = gate(&mut env, &w);
    assert!(on_needs_you(&mut env, &d.id));
    let id = w.clone();
    let refused = env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::work::cancel(tx, ctx, &id, "not needed"));
    let msg = refused.unwrap_err().message;
    assert!(msg.contains("Only the owner cancels it") && msg.contains(&d.id), "{msg}");
    assert_ne!(env.state(&w).stage, Stage::Cancelled);
    env.as_(&human(), |tx, ctx| ops::work::cancel(tx, ctx, &w, "folded into another item"));
    assert_eq!(env.state(&w).stage, Stage::Cancelled);
    assert_eq!(env.db_decision(&d.id).state, DecisionState::Open, "its gate isn't dropped while the PR is open");
    assert!(!owner_only_check(&mut env, &w).ok, "the merge still waits on the owner");
    let by_pr =
        env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::gate::check(&*tx, ctx, None, Some(PR), GateFor::Merge));
    assert!(!by_pr.unwrap().ok, "gate check --pr too");
    assert!(on_needs_you(&mut env, &d.id), "the owner sees it on Needs you");
    owner_answers(&mut env, &d.id, "Approve").unwrap();
    assert!(owner_only_check(&mut env, &w).ok, "the owner's yes lets it go");
}

/// Re-review NEW-B2: a PR's merge gate holds its merge whichever item the PR is linked to now; an agent can't move
/// the PR off the gated item, and the owner doing so changes nothing for `gate check --pr`.
#[test]
fn a_pr_moved_to_another_item_keeps_its_merge_gate() {
    let mut env = quiet_council("gate-owner-relink");
    env.start_session("s1");
    let w = env.work("Invoices");
    let other = env.work_with(loom::domain::input::WorkCreate {
        title: "Copy fix".into(),
        risk: Some(Risk::Low),
        ..Default::default()
    });
    sync(&mut env, &w, "1234567abcd", "SUCCESS");
    let d = gate(&mut env, &w);
    let check_pr = |env: &mut Env| {
        env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::gate::check(&*tx, ctx, None, Some(PR), GateFor::Merge))
            .unwrap()
    };
    let o = other.clone();
    env.as_(&session("s1"), move |tx, ctx| loom::gh::sync::link_pr_why(tx, ctx, &o, PR, Some("it delivers the copy")));
    let ww = w.clone();
    let refused = env
        .try_as(&session("s1"), Source::Cli, move |tx, ctx| loom::gh::sync::unlink_pr(tx, ctx, &ww, PR, "wrong item"));
    assert!(refused.unwrap_err().message.contains("Only the owner moves it"));
    let ww = w.clone();
    env.as_(&human(), move |tx, ctx| loom::gh::sync::unlink_pr(tx, ctx, &ww, PR, "wrong item"));
    let p = env.db.read(|r| r.pr(PR)).unwrap().unwrap();
    assert_eq!(p.work_id.as_deref(), Some(other.as_str()), "the PR is on the low-risk item now");
    let g = check_pr(&mut env);
    assert!(!g.ok && g.open.iter().any(|x| x.id == d.id), "{:?}", g.open);
    let o = other.clone();
    let on_other = env
        .try_as(&session("s1"), Source::Cli, move |tx, ctx| {
            ops::gate::check(&*tx, ctx, Some(&o), Some(PR), GateFor::Merge)
        })
        .unwrap();
    assert!(!on_other.ok, "checked against the new item too");
}

/// Re-review NEW-S2: a path gate is judged moot by the PR's files against the paths it opened with: editing
/// loom.toml's domains or paths releases nothing; a new head that no longer touches them does.
#[test]
fn editing_the_config_never_releases_an_open_path_gate() {
    let mut env = quiet_council("gate-owner-config-paths");
    let w = env.work("Invoices");
    sync(&mut env, &w, "1234567abcd", "SUCCESS");
    let d = gate(&mut env, &w);
    env.cfg.domain.get_mut("billing").unwrap().paths = vec!["**/nothing/**".into()];
    sync(&mut env, &w, "1234567abcd", "SUCCESS");
    sync(&mut env, &w, "2345678bcde", "SUCCESS");
    assert_eq!(env.db_decision(&d.id).state, DecisionState::Open, "other paths in loom.toml: still open");
    env.cfg.gate.merge.domains.retain(|x| x != "billing");
    sync(&mut env, &w, "3456789cdef", "SUCCESS");
    assert_eq!(env.db_decision(&d.id).state, DecisionState::Open, "billing no longer gated in loom.toml: still open");
    assert!(!owner_only_check(&mut env, &w).ok);
    sync_files(&mut env, &w, "456789adef0", "SUCCESS", &["README.md"]);
    assert_eq!(env.db_decision(&d.id).state, DecisionState::Dropped, "the PR's files left billing: moot");
    assert!(owner_only_check(&mut env, &w).ok);
}

/// Re-review NEW-S1: a Hold says the builder was told only when a live session got it.
#[test]
fn a_hold_is_told_only_to_a_live_session() {
    let mut env = quiet_council("gate-owner-told");
    env.start_session("s1");
    env.as_(&human(), |tx, ctx| ops::grant::give(tx, ctx, None));
    let w = env.work("Invoices");
    let ask = DecisionAsk {
        kind: DecisionKind::Approval,
        what: "Merge the invoices change".into(),
        ask: "Approve the merge?".into(),
        unblocks: "the invoices release".into(),
        options: vec!["Approve".into(), "Hold".into()],
        gate_for: Some(GateFor::Merge),
        work_id: Some(w.clone()),
    };
    let asked = env.as_(&session("s1"), |tx, ctx| ops::decide::ask(tx, ctx, &ask));
    env.as_(&human(), |tx, ctx| ops::settings::set(tx, ctx, ops::settings::GATES_OWNER_ONLY, Some("off"), None));
    agent_passed_before(&mut env, "s1", &asked.id);
    env.as_(&human(), |tx, ctx| ops::settings::set(tx, ctx, ops::settings::GATES_OWNER_ONLY, Some("on"), None));
    sync(&mut env, &w, "1234567abcd", "SUCCESS");
    env.as_(&session("s1"), |tx, ctx| ops::session::end(tx, ctx, "s1", "exit", None));
    owner_answers(&mut env, &asked.id, "Hold").unwrap();
    let held = card_of(&mut env, &asked.id).held.expect("the Hold shows");
    assert!(!held.told, "s1 ended: nobody got it");
    env.start_session("s2");
    env.as_(&session("s2"), |tx, ctx| ops::claim::claim(tx, ctx, ClaimKind::Pr, PR, ClaimHow::Auto, None));
    owner_answers(&mut env, &asked.id, "Hold, add screenshots").unwrap();
    assert!(card_of(&mut env, &asked.id).held.unwrap().told, "s2 holds the PR and is live");
    assert!(told(&mut env, "s2").iter().any(|t| t.contains("add screenshots")));
}

/// Re-review nit: the owner's own Hold on a gate keeps it on Needs you while the PR is open, with Approve there: no
/// terminal supersede needed.
#[test]
fn an_owner_held_gate_stays_on_needs_you_with_approve() {
    let mut env = quiet_council("gate-owner-held");
    let w = env.work("Invoices");
    sync(&mut env, &w, "1234567abcd", "SUCCESS");
    review(&mut env, &w, true, Some("1234567abcd"));
    let d = gate(&mut env, &w);
    let held = owner_answers(&mut env, &d.id, "Hold").unwrap();
    assert_eq!(held.state, DecisionState::Answered);
    assert!(on_needs_you(&mut env, &d.id), "the owner's Hold keeps it on Needs you");
    let card = card_of(&mut env, &d.id);
    assert_eq!(card.held.as_ref().map(|h| h.said.as_str()), Some("Hold"));
    assert!(card.passed_by.is_none());
    let g = owner_only_check(&mut env, &w);
    let why = loom::cli::core::gate::closed_by(&g);
    assert!(why.contains("waits on the owner's Approve on Needs you") && !why.contains("supersede"), "{why}");
    let passed = owner_answers(&mut env, &d.id, "Approve").unwrap();
    assert_eq!(passed.answer.as_deref(), Some("Approve"));
    assert!(owner_only_check(&mut env, &w).ok);
    assert!(!on_needs_you(&mut env, &d.id));
}

/// Re-review nit: a session holding a PR whose merge gate an agent passed (still waiting on the owner) keeps its
/// claims while quiet.
#[test]
fn a_session_whose_pr_waits_on_the_owners_gate_keeps_its_claims() {
    let mut env = quiet_council("gate-owner-quiet");
    env.start_session("s1");
    env.start_session("s2");
    env.as_(&human(), |tx, ctx| ops::grant::give(tx, ctx, None));
    let w = env.work("Invoices");
    sync(&mut env, &w, "1234567abcd", "SUCCESS");
    let d = gate(&mut env, &w);
    env.as_(&session("s2"), |tx, ctx| ops::claim::claim(tx, ctx, ClaimKind::Pr, PR, ClaimHow::Auto, None));
    env.as_(&human(), |tx, ctx| ops::settings::set(tx, ctx, ops::settings::GATES_OWNER_ONLY, Some("off"), None));
    agent_passed_before(&mut env, "s1", &d.id);
    env.as_(&human(), |tx, ctx| ops::settings::set(tx, ctx, ops::settings::GATES_OWNER_ONLY, Some("on"), None));
    assert!(on_needs_you(&mut env, &d.id));
    env.advance(49 * 60);
    env.as_(&human(), |tx, ctx| ops::truth::sweep(tx, ctx, true));
    let kept = env.db.read(|r| r.claims(None)).unwrap().iter().any(|c| c.target == PR && c.session_id == "s2");
    assert!(kept, "s2's PR waits on the owner's gate: its claim stays");
}

/// Review S2: a merge gate an agent asked (naming no PR) that an agent passed waits on Needs you while its item has an
/// open PR, and holds that PR's merge.
#[test]
fn an_agent_asked_merge_gate_an_agent_passed_waits_on_the_owner() {
    let mut env = quiet_council("gate-owner-asked");
    env.start_session("s1");
    env.as_(&human(), |tx, ctx| ops::grant::give(tx, ctx, None));
    let w = env.work("Invoices");
    let ask = DecisionAsk {
        kind: DecisionKind::Approval,
        what: "Merge the invoices change".into(),
        ask: "Approve the merge?".into(),
        unblocks: "the invoices release".into(),
        options: vec!["Approve".into(), "Hold".into()],
        gate_for: Some(GateFor::Merge),
        work_id: Some(w.clone()),
    };
    let asked = env.as_(&session("s1"), |tx, ctx| ops::decide::ask(tx, ctx, &ask));
    env.as_(&human(), |tx, ctx| ops::settings::set(tx, ctx, ops::settings::GATES_OWNER_ONLY, Some("off"), None));
    agent_passed_before(&mut env, "s1", &asked.id);
    env.as_(&human(), |tx, ctx| ops::settings::set(tx, ctx, ops::settings::GATES_OWNER_ONLY, Some("on"), None));
    assert!(!on_needs_you(&mut env, &asked.id), "no PR open on its item yet");
    sync(&mut env, &w, "1234567abcd", "SUCCESS");
    assert!(on_needs_you(&mut env, &asked.id), "its item has an open PR now");
    let g = owner_only_check(&mut env, &w);
    assert!(g.open.iter().any(|d| d.id == asked.id), "{:?}", g.open);
    let why = loom::cli::core::gate::closed_by(&g);
    assert!(why.contains("approved by agent:main") && why.contains("not the owner"), "{why}");
}

/// D-1023 tests the review listed: with merge gates the owner's alone, no agent supersedes, drops or copies a twin's
/// answer onto a merge gate, under full access and relaying the owner's words alike.
#[test]
fn no_agent_supersedes_drops_or_copies_onto_a_merge_gate() {
    let mut env = quiet_council("gate-owner-agent-ways");
    env.start_session("s1");
    env.as_(&human(), |tx, ctx| ops::grant::give(tx, ctx, None));
    let w = env.work("Invoices");
    sync(&mut env, &w, "1234567abcd", "SUCCESS");
    let d = gate(&mut env, &w);
    let relayed = ops::decide::How { relayed: true, context: Some("owner in chat: 'merge it'".into()), head: None };
    let id = d.id.clone();
    let drop =
        env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::decide::drop_with(tx, ctx, &id, Some("moot"), &relayed));
    assert!(drop.unwrap_err().message.contains("owner's own confirmation"));
    let twin_ask = DecisionAsk {
        kind: DecisionKind::Approval,
        what: "Merge the invoices change".into(),
        ask: "Approve?".into(),
        unblocks: "the invoices release".into(),
        options: vec!["Approve".into(), "Hold".into()],
        gate_for: None,
        work_id: Some(w.clone()),
    };
    let twin = env.as_(&human(), |tx, ctx| ops::decide::ask(tx, ctx, &twin_ask));
    owner_answers(&mut env, &twin.id, "Approve").unwrap();
    let copied = env
        .try_as(&session("s1"), Source::Cli, |tx, ctx| ops::decide::answer_from_twin(tx, ctx, &id, &twin.id, &relayed));
    assert!(copied.unwrap_err().message.contains("owner's own confirmation"));
    owner_answers(&mut env, &d.id, "Hold").unwrap();
    let superseded = env.try_as(&session("s1"), Source::Cli, |tx, ctx| {
        ops::decide::supersede(tx, ctx, &id, "Approve", "the owner said so", &relayed)
    });
    assert!(superseded.unwrap_err().message.contains("owner's own confirmation"));
    assert!(!owner_only_check(&mut env, &w).ok);
}

/// Review B2: only the owner's own stored setting turns owner-only gates off; a config file saying off (which an agent
/// can write) changes nothing.
#[test]
fn a_config_file_never_turns_owner_only_gates_off() {
    let mut env = quiet_council("gate-owner-config");
    env.cfg.settings.insert(ops::settings::GATES_OWNER_ONLY.into(), "off".into());
    let cfg = env.cfg.clone();
    assert!(env.db.read(|r| ops::settings::gates_owner_only(r, &cfg)).unwrap(), "loom.toml says off: still on");
    let listed = env.db.read(|r| ops::settings::list(r, &cfg)).unwrap();
    let s = listed.iter().find(|s| s.key == ops::settings::GATES_OWNER_ONLY).unwrap();
    assert_eq!((s.value.as_str(), s.default.as_str()), ("on", "on"));
    let w = env.work("Invoices");
    sync(&mut env, &w, "1234567abcd", "SUCCESS");
    env.start_session("s1");
    env.as_(&human(), |tx, ctx| ops::grant::give(tx, ctx, None));
    let d = gate(&mut env, &w);
    // An agent's Hold, which no proof covers, still meets the owner-only rule the file can't turn off.
    let how = ops::decide::How { relayed: true, context: Some("owner in chat".into()), head: None };
    let refused = env.try_as(&session("s1"), Source::Cli, |tx, ctx| {
        ops::decide::answer_with(tx, ctx, &d.id, "Hold", &how).map(|o| o.map(|_| ()))
    });
    assert!(refused.unwrap_err().message.contains("owner's alone"));
}

/// The review's missing tests: Explain more is the owner's alone, and its mark clears when the asker rewords the ask
/// or, for a gate, when its PR body changes.
#[test]
fn explain_more_is_the_owners_and_clears_on_a_rewording_or_a_new_pr_body() {
    let mut env = quiet_council("gate-explain");
    env.start_session("s1");
    let w = env.work("Invoices");
    sync(&mut env, &w, "1234567abcd", "SUCCESS");
    let g = gate(&mut env, &w);
    let ask = DecisionAsk {
        kind: DecisionKind::Decision,
        what: "Export columns".into(),
        ask: "Which columns go out first?".into(),
        unblocks: "the export ships with the release".into(),
        options: vec!["All".into(), "Core".into()],
        gate_for: None,
        work_id: Some(w.clone()),
    };
    let q = env.as_(&session("s1"), |tx, ctx| ops::decide::ask(tx, ctx, &ask));
    let id = q.id.clone();
    let refused = env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::decide::explain(tx, ctx, &id, None));
    assert_eq!(refused.unwrap_err().code, ErrorCode::Refused, "only the owner asks for it");
    env.as_(&human(), |tx, ctx| ops::decide::explain(tx, ctx, &q.id, Some("what is a column here?")));
    assert!(card_of(&mut env, &q.id).explain_asked.is_some());
    assert!(told(&mut env, "s1").iter().any(|t| t.contains("plainer explanation") && t.contains("what is a column")));
    env.advance(5);
    let reword = ops::question::Reword {
        why: Some("The export ships Friday and waits on the columns".into()),
        situation: Some("The export is built; nobody picked its columns".into()),
        does: vec!["every column goes out".into(), "five columns go out".into()],
        ..Default::default()
    };
    env.as_(&session("s1"), |tx, ctx| ops::question::reword(tx, ctx, &q.id, &reword));
    assert!(card_of(&mut env, &q.id).explain_asked.is_none(), "the rewording answers it");

    env.as_(&human(), |tx, ctx| ops::decide::explain(tx, ctx, &g.id, None));
    assert!(card_of(&mut env, &g.id).explain_asked.is_some());
    env.advance(5);
    let now = env.now();
    let body = GhThread {
        id: "pr-body-560".into(),
        work_id: Some(w.clone()),
        parent: PR.into(),
        kind: ThreadKind::PrBody,
        author: Some("owner-login".into()),
        body_md: "Adds invoices.\n\n- Bills each customer monthly".into(),
        state: None,
        path: None,
        line: None,
        url: None,
        created_at: now,
        updated_at: now,
        synced_at: now,
    };
    env.db.write(|tx: &mut dyn Tx| tx.upsert_thread(&body)).unwrap();
    let card = card_of(&mut env, &g.id);
    assert!(card.explain_asked.is_none(), "a PR body edited after the ask clears it");
    assert_eq!(card.gate.unwrap().summary, vec!["Adds invoices.", "Bills each customer monthly"]);
}

fn git(dir: &std::path::Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// `git` that may fail: its output, or the error text.
fn git_ok(dir: &std::path::Path, args: &[&str]) -> Result<String, String> {
    let out = std::process::Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

/// Commits `files` (written, or removed when the content is None) in `dir` and returns the new head.
fn commit_files(dir: &std::path::Path, files: &[(&str, Option<&str>)], msg: &str) -> String {
    for (path, content) in files {
        let at = dir.join(path);
        match content {
            Some(c) => {
                std::fs::create_dir_all(at.parent().unwrap()).unwrap();
                std::fs::write(&at, c).unwrap();
                git(dir, &["add", path]);
            }
            None => {
                git(dir, &["rm", "-q", path]);
            }
        }
    }
    git(dir, &["commit", "-q", "--allow-empty", "-m", msg]);
    git(dir, &["rev-parse", "HEAD"])
}

/// Third review B1 (D-1023): the clone's refs decide which gates open, never which drop. Moving a trunk's remote ref
/// to the PR head in the local clone (its own change then reads as nothing) leaves the path gate holding; a real head
/// whose files, per GitHub's own list for the PR, leave the paths drops it as moot.
#[test]
fn the_local_clone_never_drops_a_path_gate() {
    let mut env = quiet_council("gate-owner-clone-refs");
    let clone = env.dir.join("clones").join("acme-app");
    std::fs::create_dir_all(&clone).unwrap();
    git(&clone, &["init", "-q", "-b", "release"]);
    git(&clone, &["config", "user.email", "t@example.com"]);
    git(&clone, &["config", "user.name", "t"]);
    let base = commit_files(&clone, &[("README.md", Some("acme\n"))], "base");
    git(&clone, &["update-ref", "refs/remotes/origin/release", &base]);
    git(&clone, &["update-ref", "refs/remotes/origin/main", &base]);
    git(&clone, &["checkout", "-q", "-b", "feature"]);
    let head = commit_files(&clone, &[("src/lib/payments/invoice.ts", Some("bill\n"))], "invoices");

    let w = env.work("Invoices");
    sync_files(&mut env, &w, &head, "SUCCESS", &["src/lib/payments/invoice.ts"]);
    let d = gate(&mut env, &w);
    assert!(d.what.contains("billing paths"), "{}", d.what);

    // Someone moves origin/main in the clone to the PR head: the clone now sees no change of the PR's own.
    git(&clone, &["update-ref", "refs/remotes/origin/main", &head]);
    sync_files(&mut env, &w, &head, "SUCCESS", &["src/lib/payments/invoice.ts"]);
    assert_eq!(env.db_decision(&d.id).state, DecisionState::Open, "a moved local ref drops nothing");
    // And origin/release too, with a new head on top that touches only the README.
    git(&clone, &["update-ref", "refs/remotes/origin/release", &head]);
    let readme = commit_files(&clone, &[("README.md", Some("acme app\n"))], "readme");
    sync_files(&mut env, &w, &readme, "SUCCESS", &["README.md", "src/lib/payments/invoice.ts"]);
    assert_eq!(env.db_decision(&d.id).state, DecisionState::Open, "GitHub still lists the billing file");
    assert!(!owner_only_check(&mut env, &w).ok);
    assert_eq!(gates(&mut env, &w).len(), 1, "no second gate");

    // A real head that takes the billing change out: GitHub's list leaves billing, so loom drops it as moot.
    let out = commit_files(&clone, &[("src/lib/payments/invoice.ts", None)], "no billing");
    sync_files(&mut env, &w, &out, "SUCCESS", &["README.md"]);
    assert_eq!(env.db_decision(&d.id).state, DecisionState::Dropped, "the PR's files left billing: moot");
    assert!(owner_only_check(&mut env, &w).ok);
}

/// Third review B2: a gate dropped because its PR closed holds again when the PR reopens, the same gate (none asked
/// twice) and on Needs you; so does an agent-asked merge gate naming the PR.
#[test]
fn a_reopened_pr_brings_back_its_merge_gate() {
    let mut env = quiet_council("gate-owner-reopen");
    env.start_session("s1");
    let w = env.work("Invoices");
    sync(&mut env, &w, "1234567abcd", "SUCCESS");
    review(&mut env, &w, true, Some("1234567abcd"));
    let d = gate(&mut env, &w);
    let ask = DecisionAsk {
        kind: DecisionKind::Approval,
        what: "Merge the invoices change".into(),
        ask: "Approve the merge?".into(),
        unblocks: format!("{w} merge ({PR})"),
        options: vec!["Approve".into(), "Hold".into()],
        gate_for: Some(GateFor::Merge),
        work_id: Some(w.clone()),
    };
    let asked = env.as_(&session("s1"), |tx, ctx| ops::decide::ask(tx, ctx, &ask));
    assert!(on_needs_you(&mut env, &d.id));

    sync_pr(&mut env, &w, Pull { state: "CLOSED", ..Pull::default() });
    assert_eq!(env.db_decision(&d.id).state, DecisionState::Dropped, "closed: loom drops it");
    assert_eq!(env.db_decision(&asked.id).state, DecisionState::Dropped);
    assert!(!on_needs_you(&mut env, &d.id), "nothing to approve while the PR is closed");

    sync(&mut env, &w, "1234567abcd", "SUCCESS");
    assert_eq!(gates(&mut env, &w).len(), 2, "reopened: no new gate is asked");
    let g = owner_only_check(&mut env, &w);
    assert!(!g.ok, "the old gates hold again");
    let held: Vec<&str> = g.open.iter().map(|x| x.id.as_str()).collect();
    assert!(held.contains(&d.id.as_str()) && held.contains(&asked.id.as_str()), "{held:?}");
    assert!(on_needs_you(&mut env, &d.id), "it is back on Needs you");
    assert!(card_of(&mut env, &d.id).passed_by.is_none(), "nobody passed it");
    // With owner-only gates off, too: the drop only stood for the PR being closed.
    env.as_(&human(), |tx, ctx| ops::settings::set(tx, ctx, ops::settings::GATES_OWNER_ONLY, Some("off"), None));
    assert!(!owner_only_check(&mut env, &w).ok);
    env.as_(&human(), |tx, ctx| ops::settings::set(tx, ctx, ops::settings::GATES_OWNER_ONLY, Some("on"), None));
    owner_answers(&mut env, &d.id, "Approve").unwrap();
    owner_answers(&mut env, &asked.id, "Approve").unwrap();
    assert!(owner_only_check(&mut env, &w).ok, "the owner's own yes passes them");
    sync(&mut env, &w, "1234567abcd", "SUCCESS");
    assert_eq!(gates(&mut env, &w).len(), 2, "still none asked twice");
}

/// Third review S1: a Hold on an agent-asked gate whose asker has ended reaches the live session holding the PR, and
/// only then says the builder was told.
#[test]
fn a_hold_on_a_gone_askers_gate_reaches_the_prs_session() {
    let mut env = quiet_council("gate-owner-told-holder");
    env.start_session("s1");
    let w = env.work("Invoices");
    let ask = DecisionAsk {
        kind: DecisionKind::Approval,
        what: "Merge the invoices change".into(),
        ask: "Approve the merge?".into(),
        unblocks: "the invoices release".into(),
        options: vec!["Approve".into(), "Hold".into()],
        gate_for: Some(GateFor::Merge),
        work_id: Some(w.clone()),
    };
    let asked = env.as_(&session("s1"), |tx, ctx| ops::decide::ask(tx, ctx, &ask));
    sync_files(&mut env, &w, "1234567abcd", "SUCCESS", &["README.md"]);
    env.as_(&session("s1"), |tx, ctx| ops::session::end(tx, ctx, "s1", "exit", None));
    env.start_session("s2");
    env.as_(&session("s2"), |tx, ctx| ops::claim::claim(tx, ctx, ClaimKind::Pr, PR, ClaimHow::Auto, None));
    owner_answers(&mut env, &asked.id, "Hold").unwrap();
    let held = card_of(&mut env, &asked.id).held.expect("the Hold shows");
    assert!(held.told, "s2 holds the PR and is live");
    let heard = told(&mut env, "s2");
    assert!(heard.iter().any(|t| t.contains(&asked.id) && t.contains("Hold")), "{heard:?}");
}

/// Third review S2: `gate check --pr` reads the gates of every item the PR delivers: a retitle that puts another item
/// first leaves the old item's merge gate holding.
#[test]
fn a_retitled_pr_keeps_its_old_items_gate() {
    let mut env = quiet_council("gate-owner-retitle");
    env.start_session("s1");
    let w = env.work("Invoices");
    let other = env.work_with(loom::domain::input::WorkCreate {
        title: "Copy fix".into(),
        risk: Some(Risk::Low),
        ..Default::default()
    });
    let title = format!("feat: invoices ({w})");
    let files: &[&str] = &["README.md"];
    sync_pr(&mut env, &w, Pull { files, title: &title, branch: Some("feature-x"), ..Pull::default() });
    assert_eq!(env.db.read(|r| r.pr(PR)).unwrap().unwrap().work_id.as_deref(), Some(w.as_str()));
    let ask = DecisionAsk {
        kind: DecisionKind::Approval,
        what: "Merge the invoices change".into(),
        ask: "Approve the merge?".into(),
        unblocks: "the invoices release".into(),
        options: vec!["Approve".into(), "Hold".into()],
        gate_for: Some(GateFor::Merge),
        work_id: Some(w.clone()),
    };
    let asked = env.as_(&session("s1"), |tx, ctx| ops::decide::ask(tx, ctx, &ask));
    let title = format!("fix: copy ({other})");
    sync_pr(&mut env, &w, Pull { files, title: &title, branch: Some("feature-x"), ..Pull::default() });
    let p = env.db.read(|r| r.pr(PR)).unwrap().unwrap();
    assert_eq!(p.work_id.as_deref(), Some(other.as_str()), "the retitle put the other item first");
    assert!(p.also_work.contains(&w), "{:?}", p.also_work);
    let g = env
        .try_as(&session("s1"), Source::Cli, |tx, ctx| ops::gate::check(&*tx, ctx, None, Some(PR), GateFor::Merge))
        .unwrap();
    assert!(!g.ok && g.open.iter().any(|x| x.id == asked.id), "{:?}", g.open);
}

/// Third review nits: in an agent session LOOM_ACTOR can't name a service; no caller but the owner (a service
/// neither) cancels an item or unlinks a PR a merge gate holds; an open merge gate of a cancelled item is closed once
/// its PR merges, not left open behind a card Needs you no longer shows.
#[test]
fn only_the_owner_moves_a_gated_pr_and_a_merge_closes_a_shipped_items_gate() {
    let mut env = quiet_council("gate-owner-nits");
    env.start_session("s1");
    let w = env.work("Invoices");
    sync(&mut env, &w, "1234567abcd", "SUCCESS");
    let d = gate(&mut env, &w);
    let as_service = Caller { actor_id: Some("service:gh".into()), ..session("s1") };
    let refused = env.try_as(&as_service, Source::Cli, |_, _| Ok(()));
    assert!(refused.unwrap_err().message.contains("names a service"), "no service actor inside an agent session");

    let service = Caller { actor_id: Some("service:gh".into()), ..Default::default() };
    let id = w.clone();
    let refused = env.try_as(&service, Source::Cli, |tx, ctx| ops::work::cancel(tx, ctx, &id, "not planned"));
    assert_eq!(refused.unwrap_err().code, ErrorCode::Refused, "a service doesn't cancel it either");
    let id = w.clone();
    let refused =
        env.try_as(&service, Source::Cli, move |tx, ctx| loom::gh::sync::unlink_pr(tx, ctx, &id, PR, "wrong"));
    assert_eq!(refused.unwrap_err().code, ErrorCode::Refused, "nor unlink its PR");

    env.as_(&human(), |tx, ctx| ops::work::cancel(tx, ctx, &w, "folded into another item"));
    assert_eq!(env.db_decision(&d.id).state, DecisionState::Open, "its PR is open: the gate stays");
    sync_pr(&mut env, &w, Pull { state: "MERGED", ..Pull::default() });
    assert_eq!(env.db_decision(&d.id).state, DecisionState::Dropped, "merged: the cancelled item's gate is closed");
    assert!(!on_needs_you(&mut env, &d.id));
}

/// A clone of acme-app with `release` and `main` at one base commit and a `feature` head on top that changes a
/// billing file; then the clone's own remote refs (origin/release, origin/main, origin/stale) are moved to that head,
/// so a read of its refs sees no change of the PR's own. Returns (base, head).
fn moved_clone(env: &Env) -> (String, String) {
    let clone = env.dir.join("clones").join("acme-app");
    std::fs::create_dir_all(&clone).unwrap();
    git(&clone, &["init", "-q", "-b", "release"]);
    git(&clone, &["config", "user.email", "t@example.com"]);
    git(&clone, &["config", "user.name", "t"]);
    let base = commit_files(&clone, &[("README.md", Some("acme\n"))], "base");
    git(&clone, &["checkout", "-q", "-b", "feature"]);
    let head = commit_files(&clone, &[("src/lib/payments/invoice.ts", Some("bill\n"))], "invoices");
    for r in ["release", "main", "stale"] {
        git(&clone, &["update-ref", &format!("refs/remotes/origin/{r}"), &head]);
    }
    (base, head)
}

/// Final review S1: the local clone narrows which gates open only for a PR into a branch that isn't a trunk, and
/// only read at the commits GitHub names for its base and the trunks. Moving origin/main (or the base's own ref) in
/// the clone opens the gate all the same: a PR into main by GitHub's list, a PR into another branch by GitHub's tips.
#[test]
fn a_moved_trunk_ref_in_the_clone_still_opens_the_gate() {
    let mut env = quiet_council("gate-clone-moved-main");
    let (_, head) = moved_clone(&env);
    let w = env.work("Invoices");
    sync_pr(&mut env, &w, Pull { head: &head, base: "main", base_oid: Some(&head), ..Pull::default() });
    assert!(gate(&mut env, &w).what.contains("billing paths"), "into main: GitHub's own list");

    let mut env = quiet_council("gate-clone-moved-stale");
    let (base, head) = moved_clone(&env);
    let w = env.work("Invoices");
    let tips = [("main", base.as_str()), ("release", base.as_str())];
    sync_pr(&mut env, &w, Pull { head: &head, base: "stale", base_oid: Some(&base), tips: &tips, ..Pull::default() });
    assert!(gate(&mut env, &w).what.contains("billing paths"), "into another branch: read at GitHub's tips");
}

/// Final review S1 (the CER-308 case still narrows): a PR into a branch behind a trunk, read at GitHub's tips, opens
/// no gate for a file that is already on the trunk; a trunk tip the clone lacks narrows nothing.
#[test]
fn the_clone_narrows_a_stale_bases_files_only_at_githubs_tips() {
    let run = |name: &str, known_tip: bool| {
        let mut env = quiet_council(name);
        let clone = env.dir.join("clones").join("acme-app");
        std::fs::create_dir_all(&clone).unwrap();
        git(&clone, &["init", "-q", "-b", "release"]);
        git(&clone, &["config", "user.email", "t@example.com"]);
        git(&clone, &["config", "user.name", "t"]);
        let stale = commit_files(&clone, &[("README.md", Some("acme\n"))], "base");
        let release = commit_files(&clone, &[("src/lib/payments/audit.ts", Some("audited\n"))], "billing on release");
        git(&clone, &["checkout", "-q", "-b", "feature"]);
        let head = commit_files(&clone, &[("a.ts", Some("one\n"))], "the change");
        git(&clone, &["update-ref", "refs/remotes/origin/stale", &stale]);
        let tip = if known_tip { release.clone() } else { "f".repeat(40) };
        let tips = [("release", tip.as_str())];
        let w = env.work("Own change");
        let files: &[&str] = &["a.ts", "src/lib/payments/audit.ts"];
        sync_pr(
            &mut env,
            &w,
            Pull { head: &head, files, base: "stale", base_oid: Some(&stale), tips: &tips, ..Pull::default() },
        );
        gates(&mut env, &w).into_iter().filter(|d| d.state == DecisionState::Open).count()
    };
    assert_eq!(run("gate-clone-narrow", true), 0, "the billing file is release's, not this PR's");
    assert_eq!(run("gate-clone-narrow-unknown", false), 1, "a tip the clone lacks narrows nothing");
}

/// CER-654: a clone that hasn't fetched the trunk tip GitHub names fetches it once, so CER-308 trimming still works:
/// the billing file that is already on release opens no gate for a PR into a stale branch.
#[test]
fn a_clone_missing_the_trunk_tip_fetches_it_and_still_trims() {
    let mut env = quiet_council("gate-clone-fetch-tip");
    let upstream = env.dir.join("upstream");
    std::fs::create_dir_all(&upstream).unwrap();
    git(&upstream, &["init", "-q", "-b", "release"]);
    git(&upstream, &["config", "user.email", "t@example.com"]);
    git(&upstream, &["config", "user.name", "t"]);
    let stale = commit_files(&upstream, &[("README.md", Some("acme\n"))], "base");
    git(&upstream, &["branch", "stale"]);
    let clones = env.dir.join("clones");
    std::fs::create_dir_all(&clones).unwrap();
    git(&clones, &["clone", "-q", upstream.to_str().unwrap(), "acme-app"]);
    let clone = clones.join("acme-app");
    git(&clone, &["config", "user.email", "t@example.com"]);
    git(&clone, &["config", "user.name", "t"]);
    // Release moves on upstream after the clone was made: the clone lacks GitHub's release tip.
    let release = commit_files(&upstream, &[("src/lib/payments/audit.ts", Some("audited\n"))], "billing on release");
    git(&clone, &["checkout", "-q", "-b", "feature", &stale]);
    let head = commit_files(&clone, &[("a.ts", Some("one\n"))], "the change");
    assert!(git_ok(&clone, &["cat-file", "-e", &format!("{release}^{{commit}}")]).is_err(), "the clone lacks the tip");
    let tips = [("release", release.as_str())];
    let w = env.work("Own change");
    let files: &[&str] = &["a.ts", "src/lib/payments/audit.ts"];
    sync_pr(
        &mut env,
        &w,
        Pull { head: &head, files, base: "stale", base_oid: Some(&stale), tips: &tips, ..Pull::default() },
    );
    let open = gates(&mut env, &w).into_iter().filter(|d| d.state == DecisionState::Open).count();
    assert_eq!(open, 0, "the tip was fetched and the billing file is release's, not this PR's");
    assert!(git_ok(&clone, &["cat-file", "-e", &format!("{release}^{{commit}}")]).is_ok(), "fetched once");
}

/// CER-660: the sync's write transaction never fetches: a clone lacking GitHub's base tip is only read there (it
/// can't narrow, so GitHub's list opens the gate), and the tip is still missing afterwards. The fetch runs before
/// the transaction (`sync::prefetch`).
#[test]
fn the_sync_transaction_never_fetches_from_the_network() {
    let mut env = quiet_council("gate-clone-no-fetch-in-tx");
    let upstream = env.dir.join("upstream");
    std::fs::create_dir_all(&upstream).unwrap();
    git(&upstream, &["init", "-q", "-b", "release"]);
    git(&upstream, &["config", "user.email", "t@example.com"]);
    git(&upstream, &["config", "user.name", "t"]);
    let first = commit_files(&upstream, &[("README.md", Some("acme\n"))], "base");
    git(&upstream, &["branch", "stale"]);
    let clones = env.dir.join("clones");
    std::fs::create_dir_all(&clones).unwrap();
    git(&clones, &["clone", "-q", upstream.to_str().unwrap(), "acme-app"]);
    let clone = clones.join("acme-app");
    git(&clone, &["config", "user.email", "t@example.com"]);
    git(&clone, &["config", "user.name", "t"]);
    git(&clone, &["checkout", "-q", "-b", "feature", &first]);
    let head = commit_files(&clone, &[("a.ts", Some("one\n"))], "the change");
    // The base moves on upstream after the clone was made: the clone lacks GitHub's base tip.
    git(&upstream, &["checkout", "-q", "stale"]);
    let stale = commit_files(&upstream, &[("docs/notes.md", Some("later\n"))], "stale moves on");
    let missing = |c: &str| git_ok(&clone, &["cat-file", "-e", &format!("{c}^{{commit}}")]).is_err();
    assert!(missing(&stale), "the clone lacks the base tip");
    let w = env.work("Own change");
    let files: &[&str] = &["a.ts", "src/lib/payments/audit.ts"];
    let pull = Pull { head: &head, files, base: "stale", base_oid: Some(&stale), no_prefetch: true, ..Pull::default() };
    sync_pr(&mut env, &w, pull);
    let open = gates(&mut env, &w).into_iter().filter(|d| d.state == DecisionState::Open).count();
    assert_eq!(open, 1, "the clone can't be read at GitHub's base: GitHub's own list gates");
    assert!(missing(&stale), "nothing was fetched in the transaction");
}

/// CER-660: a PR head the clone lacks is fetched before the sync's write transaction, never inside it (the gates,
/// restaging and the council read it there).
#[test]
fn a_missing_pr_head_is_fetched_before_the_transaction_only() {
    let run = |name: &str, prefetch: bool| {
        let mut env = quiet_council(name);
        let upstream = env.dir.join("upstream");
        std::fs::create_dir_all(&upstream).unwrap();
        git(&upstream, &["init", "-q", "-b", "release"]);
        git(&upstream, &["config", "user.email", "t@example.com"]);
        git(&upstream, &["config", "user.name", "t"]);
        let base = commit_files(&upstream, &[("README.md", Some("acme\n"))], "base");
        git(&upstream, &["branch", "stale"]);
        let clones = env.dir.join("clones");
        std::fs::create_dir_all(&clones).unwrap();
        git(&clones, &["clone", "-q", upstream.to_str().unwrap(), "acme-app"]);
        let clone = clones.join("acme-app");
        // The PR's head exists only upstream, as GitHub keeps it (refs/pull/<n>/head).
        git(&upstream, &["checkout", "-q", "-b", "feature", &base]);
        let head = commit_files(&upstream, &[("a.ts", Some("one\n"))], "the change");
        git(&upstream, &["update-ref", "refs/pull/560/head", &head]);
        let w = env.work("Own change");
        let files: &[&str] = &["a.ts", "src/lib/payments/audit.ts"];
        let pull =
            Pull { head: &head, files, base: "stale", base_oid: Some(&base), no_prefetch: !prefetch, ..Pull::default() };
        sync_pr(&mut env, &w, pull);
        git_ok(&clone, &["cat-file", "-e", &format!("{head}^{{commit}}")]).is_ok()
    };
    assert!(!run("gate-head-no-fetch-in-tx", false), "the transaction fetched the head");
    assert!(run("gate-head-prefetched", true), "the prefetch brings the head in");
}

/// CER-654: on a PR into a trunk, a rename's old path is read from the clone at GitHub's base: a billing file moved
/// out of billing still opens the billing gate (extra gates only), and a rename that never touched billing no
/// longer gates billing just because GitHub's list hides where it came from. Without the clone, every domain is
/// gated as before.
#[test]
fn a_trunk_prs_rename_is_resolved_by_the_clone_at_githubs_base() {
    let run = |name: &str, from: &str, to: &str, with_clone: bool| {
        let mut env = quiet_council(name);
        let clone = env.dir.join("clones").join("acme-app");
        std::fs::create_dir_all(&clone).unwrap();
        git(&clone, &["init", "-q", "-b", "main"]);
        git(&clone, &["config", "user.email", "t@example.com"]);
        git(&clone, &["config", "user.name", "t"]);
        let base = commit_files(&clone, &[(from, Some("same\n"))], "base");
        git(&clone, &["update-ref", "refs/remotes/origin/main", &base]);
        git(&clone, &["checkout", "-q", "-b", "feature"]);
        std::fs::create_dir_all(clone.join(to).parent().unwrap()).unwrap();
        git(&clone, &["mv", from, to]);
        let head = commit_files(&clone, &[], "move it");
        let w = env.work("Move");
        let files = [to];
        let base_oid = if with_clone { base.clone() } else { "e".repeat(40) };
        sync_pr(
            &mut env,
            &w,
            Pull {
                head: &head,
                files: &files,
                renamed: &files,
                base: "main",
                base_oid: Some(&base_oid),
                ..Pull::default()
            },
        );
        gates(&mut env, &w).into_iter().filter(|d| d.what.contains("billing paths")).count()
    };
    assert_eq!(run("gate-rename-out", "src/lib/payments/invoice.ts", "src/lib/legacy/invoice.ts", true), 1, "old path");
    assert_eq!(run("gate-rename-plain", "docs/a.md", "docs/b.md", true), 0, "nothing of billing moved");
    assert_eq!(run("gate-rename-blind", "docs/a.md", "docs/b.md", false), 1, "no clone at the base: every domain");
}

/// CER-654: sync reads the merge gates naming a PR from the store by that PR, not every merge gate ever.
#[test]
fn the_merge_gate_scan_reads_only_the_prs_gates() {
    let mut env = quiet_council("gate-scan-by-pr");
    let w = env.work("Invoices");
    let one = "https://github.com/acme/acme-app/pull/1";
    let two = "https://github.com/acme/acme-app/pull/12";
    for url in [one, two] {
        let ask = DecisionAsk {
            kind: DecisionKind::Approval,
            what: format!("Merge gate for {url}"),
            ask: "Approve the merge?".into(),
            unblocks: format!("the merge of the PR ({url})"),
            options: vec!["Approve".into(), "Hold".into()],
            gate_for: Some(GateFor::Merge),
            work_id: Some(w.clone()),
        };
        env.as_(&human(), |tx, ctx| ops::decide::ask(tx, ctx, &ask));
    }
    let q = |url: &str| loom::store::DecisionQuery {
        gate_for: Some(GateFor::Merge),
        unblocks_pr: Some(url.to_string()),
        ..Default::default()
    };
    let mut named = |url: &str| env.db.read(|r| r.decisions(&q(url))).unwrap();
    assert_eq!(named(one).len(), 1, "PR 1 only, not PR 12 whose url starts the same");
    assert!(named(one)[0].unblocks.ends_with(&format!("({one})")));
    assert_eq!(named(two).len(), 1);
}

/// Final review S2: GitHub's list names a renamed file by its new path only, so a list with a rename is not fully
/// visible: every domain is gated, and a gate it holds never drops as moot.
#[test]
fn a_renamed_gated_file_opens_the_gate_and_never_drops_it_as_moot() {
    let mut env = quiet_council("gate-renamed");
    let w = env.work("Invoices");
    let moved: &[&str] = &["src/lib/legacy/invoice.ts"];
    sync_pr(&mut env, &w, Pull { files: moved, renamed: moved, ..Pull::default() });
    let billing = gates(&mut env, &w).into_iter().find(|d| d.what.contains("billing paths")).expect("a billing gate");
    assert!(billing.ask.contains("renames or copies"), "{}", billing.ask);

    let mut env = quiet_council("gate-renamed-out");
    let w = env.work("Invoices");
    sync(&mut env, &w, "1234567abcd", "SUCCESS");
    let d = gate(&mut env, &w);
    sync_pr(&mut env, &w, Pull { head: "2345678bcde", files: moved, renamed: moved, ..Pull::default() });
    assert_eq!(env.db_decision(&d.id).state, DecisionState::Open, "renamed out of billing: GitHub doesn't say so");
    assert!(!owner_only_check(&mut env, &w).ok);
}

/// Final review S3, S4, N2: a gate drops as moot only for a PR into a trunk (a PR into another branch can be
/// retargeted after), never one from before its paths were kept, and also one an agent passed (not the owner's own
/// yes) once GitHub's list leaves its paths.
#[test]
fn a_gate_drops_as_moot_only_into_a_trunk_and_only_with_its_paths() {
    let mut env = quiet_council("gate-moot-trunk");
    let w = env.work("Invoices");
    sync(&mut env, &w, "1234567abcd", "SUCCESS");
    let d = gate(&mut env, &w);
    let readme: &[&str] = &["README.md"];
    sync_pr(&mut env, &w, Pull { head: "2345678bcde", files: readme, base: "stale", ..Pull::default() });
    assert_eq!(env.db_decision(&d.id).state, DecisionState::Open, "into a branch that isn't a trunk: never moot");
    assert!(!owner_only_check(&mut env, &w).ok);
    sync_pr(&mut env, &w, Pull { head: "2345678bcde", files: readme, ..Pull::default() });
    assert_eq!(env.db_decision(&d.id).state, DecisionState::Dropped, "back into release, GitHub's list left billing");

    // A gate from before its paths were kept: only the owner or the PR closing releases it.
    let mut env = quiet_council("gate-moot-legacy");
    env.start_session("s1");
    let w = env.work("Invoices");
    let ask = DecisionAsk {
        kind: DecisionKind::Approval,
        what: "Merge gate: acme-app#560 changes billing paths".into(),
        ask: "Approve the billing change before merge".into(),
        unblocks: format!("{w} merge ({PR})"),
        options: vec!["Approve".into(), "Hold".into()],
        gate_for: Some(GateFor::Merge),
        work_id: Some(w.clone()),
    };
    let legacy = env.as_(&human(), |tx, ctx| ops::decide::ask(tx, ctx, &ask));
    sync(&mut env, &w, "1234567abcd", "SUCCESS");
    assert_eq!(gate(&mut env, &w).id, legacy.id, "none asked twice");
    sync_pr(&mut env, &w, Pull { head: "2345678bcde", files: readme, ..Pull::default() });
    assert_eq!(env.db_decision(&legacy.id).state, DecisionState::Open, "no stored paths: never moot");

    // An agent's yes from before gates were the owner's alone: moot once GitHub's list leaves billing.
    let mut env = quiet_council("gate-moot-agent-passed");
    env.start_session("s1");
    let w = env.work("Invoices");
    sync(&mut env, &w, "1234567abcd", "SUCCESS");
    let d = gate(&mut env, &w);
    let (id, work) = (d.id.clone(), w.clone());
    env.emit(&session("s1"), Source::Cli, move |ctx| {
        ctx.event(ty::DECISION_ANSWERED).decision(&id).work(Some(&work)).data(json!({"answer": "Approve"}))
    });
    assert!(!owner_only_check(&mut env, &w).ok, "an agent's yes waits on the owner");
    sync_pr(&mut env, &w, Pull { head: "2345678bcde", files: readme, ..Pull::default() });
    assert_eq!(env.db_decision(&d.id).state, DecisionState::Dropped, "GitHub's list left billing: moot");
    assert!(owner_only_check(&mut env, &w).ok);
    assert!(!on_needs_you(&mut env, &d.id));
}

/// Final review N3: after a retitle puts another item first, the old item's gate for the same change still counts
/// as asked: no second gate on the new first item.
#[test]
fn a_retitle_asks_no_second_gate_for_the_same_change() {
    let mut env = quiet_council("gate-retitle-dup");
    let w = env.work("Invoices");
    let other = env.work_with(loom::domain::input::WorkCreate {
        title: "Copy fix".into(),
        risk: Some(Risk::Low),
        ..Default::default()
    });
    let title = format!("feat: invoices ({w})");
    sync_pr(&mut env, &w, Pull { title: &title, branch: Some("feature-x"), ..Pull::default() });
    let d = gate(&mut env, &w);
    let title = format!("fix: copy ({other})");
    sync_pr(&mut env, &w, Pull { head: "2345678bcde", title: &title, branch: Some("feature-x"), ..Pull::default() });
    assert_eq!(env.db.read(|r| r.pr(PR)).unwrap().unwrap().work_id.as_deref(), Some(other.as_str()));
    assert!(gates(&mut env, &other).is_empty(), "{:?}", gates(&mut env, &other));
    assert_eq!(env.db_decision(&d.id).state, DecisionState::Open);
}

/// CER-745 (D-1392): an agent's command passes a gate only with a fresh owner proof. The proof's words come from the
/// decision's own facts, never the caller's; a declined proof records nothing; one proof passes the merge gate at that
/// head only, and a new head holds the merge again until a new proof.
#[test]
fn an_agents_gate_answer_passes_only_with_a_fresh_owner_proof_for_that_head() {
    use ops::proven::{self, Proven};
    let mut env = quiet_council("gate-proof");
    env.start_session("s1");
    let w = env.work("Invoices");
    sync(&mut env, &w, "1234567abcd", "SUCCESS");
    let d = gate(&mut env, &w);
    let plain = env.try_as(&session("s1"), Source::Cli, |tx, ctx| {
        ops::decide::answer_with(tx, ctx, &d.id, "Approve", &Default::default())
    });
    assert!(plain.and_then(|r| r).is_err(), "no proof: refused");
    let needed = env
        .try_as(&session("s1"), Source::Cli, |_, ctx| Ok(proven::needed(ctx, &d, "Approve", &Default::default())))
        .unwrap();
    assert!(needed, "the agent's approve asks the owner's proof");

    let (prompt, head) = env.db.read(|r| proven::gate_prompt(r, &d)).unwrap();
    assert_eq!(head.as_deref(), Some("1234567abcd"));
    let risk = env.state(&w).risk;
    assert_eq!(
        prompt,
        format!("approve the merge gate {} for acme/acme-app#560 at 1234567 on {w} (risk {risk})", d.id)
    );
    assert!(!prompt.contains(&d.what) && !prompt.contains(&d.ask), "never the decision's prose");

    let declined = Proven::by(prompt.clone(), head.clone(), &|_| Err(loom::error::Error::refused("declined")));
    assert!(declined.is_err());
    assert_eq!(env.db_decision(&d.id).state, DecisionState::Open, "a declined proof records nothing");

    let shown = std::cell::RefCell::new(String::new());
    let p = Proven::by(prompt.clone(), head.clone(), &|t| {
        *shown.borrow_mut() = t.to_string();
        Ok(())
    })
    .unwrap();
    assert_eq!(*shown.borrow(), prompt, "the dialog shows loom's words");
    let after = env
        .try_as(&session("s1"), Source::Cli, |tx, ctx| proven::answer(tx, ctx, &d.id, "Approve", &p))
        .unwrap()
        .unwrap();
    let from = after.answer_from.clone().unwrap();
    assert_eq!((from.via, from.relayed, from.head.as_deref()), (AnswerVia::Terminal, false, Some("1234567abcd")));
    assert_eq!(after.answered_by.as_deref(), Some(env.cfg.me.id.as_str()), "the owner's answer");
    assert!(owner_only_check(&mut env, &w).ok, "it passes the merge at that head");

    sync(&mut env, &w, "89abcdef0123", "SUCCESS");
    assert!(!owner_only_check(&mut env, &w).ok, "a new head holds the merge again");
    let stale = env.try_as(&session("s1"), Source::Cli, |tx, ctx| proven::answer(tx, ctx, &d.id, "Approve", &p));
    assert!(stale.and_then(|r| r).is_err(), "the old proof doesn't cover the new head");
    let d = env.db_decision(&d.id);
    let (prompt, head) = env.db.read(|r| proven::gate_prompt(r, &d)).unwrap();
    assert!(prompt.contains("at 89abcde"), "{prompt}");
    let p = Proven::by(prompt, head, &|_| Ok(())).unwrap();
    env.try_as(&session("s1"), Source::Cli, |tx, ctx| proven::answer(tx, ctx, &d.id, "Approve", &p)).unwrap().unwrap();
    assert!(owner_only_check(&mut env, &w).ok, "a new proof passes the new head");
}

/// CER-783 review round 2, S1: a merge gate on a GitHub Enterprise Server PR names that PR, and the owner's native
/// approval binds to the head loom synced for it.
#[test]
fn an_enterprise_pr_gate_binds_the_approval_to_its_synced_head() {
    let mut env = quiet_council("gate-ghes");
    env.start_session("s1");
    let w = env.work("Invoices on the enterprise host");
    let url = "https://github.acme.example/acme/acme-app/pull/77";
    let pr = Pr {
        also_work: vec![],
        url: url.into(),
        repo: "acme/acme-app".into(),
        number: 77,
        author_id: None,
        branch: Some("cer-1-invoices".into()),
        base: Some("main".into()),
        work_id: Some(w.clone()),
        title: Some("Invoices".into()),
        state: PrState::Open,
        review: PrReview::None,
        awaiting: PrAwaiting::None,
        review_rounds: 0,
        ci: CiState::Success,
        checks: serde_json::json!([]),
        head_sha: Some("abcdef1234567".into()),
        merge_sha: None,
        opened_at: None,
        merged_at: None,
        synced_at: env.now(),
        detail: PrDetail::default(),
    };
    env.as_(&human(), |tx, _| tx.upsert_pr(&pr));
    let input = DecisionAsk {
        kind: DecisionKind::Approval,
        what: "Merge the invoices PR".into(),
        ask: "Merge it?".into(),
        unblocks: format!("merging the PR ({url})"),
        options: vec!["Approve".into(), "Reject".into()],
        gate_for: Some(GateFor::Merge),
        work_id: Some(w.clone()),
    };
    let d = env.as_(&session("s1"), |tx, ctx| ops::decide::ask(tx, ctx, &input));
    assert_eq!(ops::gate::pr_of(&d.unblocks), Some(url));
    let (prompt, head) = env.db.read(|r| ops::proven::gate_prompt(r, &d)).unwrap();
    assert_eq!(head.as_deref(), Some("abcdef1234567"));
    assert!(prompt.contains(&format!("the merge gate {} for acme/acme-app#77 at abcdef1", d.id)), "{prompt}");
}

/// CER-745: a gate an agent asked carries the agent's words; the proof shows only the gate, its id and its item.
#[test]
fn the_proof_text_never_carries_the_askers_words() {
    let mut env = quiet_council("gate-proof-words");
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

    // CER-745 review S4: a merge gate with no PR head loom has seen can't be confirmed: it would pass every head.
    let input = DecisionAsk { gate_for: Some(GateFor::Merge), what: "Merge it".into(), ..input };
    let merge = env.as_(&session("s1"), |tx, ctx| ops::decide::ask(tx, ctx, &input));
    let refused = env.db.read(|r| ops::proven::gate_prompt(r, &merge)).unwrap_err();
    assert!(refused.message.contains("hasn't synced"), "{}", refused.message);
}

/// CER-745: an owner config change is shown whole as each exact `key = value`, and the proof closes only the config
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
    let closed = env.as_(&session("s1"), |tx, ctx| ops::proven::config_applied(tx, ctx, command));
    assert_eq!(closed, vec![mine.clone()], "equality, never a substring");
    assert_eq!(env.db_decision(&mine).state, DecisionState::Done);
    assert_eq!(env.db_decision(&longer).state, DecisionState::Open);
}

/// A work-wide merge gate whose explanation ends with a link to a PR loom never synced (a partner's, on another
/// host) still holds the item's own PR; only a gate naming another synced PR is that PR's alone.
#[test]
fn a_foreign_pr_link_never_releases_a_work_wide_merge_gate() {
    let mut env = quiet_council("gate-foreign-pr");
    env.start_session("s1");
    let w = env.work("Invoices");
    sync(&mut env, &w, "1234567abcd", "SUCCESS");
    let ask = |unblocks: &str| DecisionAsk {
        kind: DecisionKind::Approval,
        what: "Merge only after the partner's change".into(),
        ask: "Merge it?".into(),
        unblocks: unblocks.into(),
        options: vec!["Approve".into(), "Reject".into()],
        gate_for: Some(GateFor::Merge),
        work_id: Some(w.clone()),
    };
    let foreign = ask("merging once the partner's API is live (https://git.partner.example/partner/api/pull/5)");
    let held = env.as_(&session("s1"), |tx, ctx| ops::decide::ask(tx, ctx, &foreign));
    let check = owner_only_check(&mut env, &w);
    assert!(!check.ok && check.open.iter().any(|d| d.id == held.id), "the work-wide gate holds: {check:?}");

    let synced = env.db.read(|r| r.pr(PR)).unwrap().unwrap();
    let other = "https://github.com/acme/acme-app/pull/561";
    env.as_(&human(), |tx, _| tx.upsert_pr(&Pr { url: other.into(), number: 561, ..synced.clone() }));
    let theirs = env.as_(&session("s1"), |tx, ctx| ops::decide::ask(tx, ctx, &ask(&format!("merging #561 ({other})"))));
    let check = owner_only_check(&mut env, &w);
    assert!(!check.open.iter().any(|d| d.id == theirs.id), "another synced PR's gate is that PR's: {check:?}");
}
