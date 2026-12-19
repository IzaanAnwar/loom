//! A PR links the items its title or body name over the one its branch names, a wrong link can be
//! removed for good (`work unlink`), and the item's stage drops back to what its other facts give.

mod common;

use common::*;
use loom::cli::app::Caller;
use loom::domain::event::ty;
use loom::domain::input::WorkCreate;
use loom::domain::model::*;
use loom::domain::ops;
use loom::error::ErrorCode;
use loom::gh::node::Response;
use loom::store::{EventQuery, Store};
use serde_json::{Value, json};

const ENG: &str = "acme/acme-engineering";
const DOMAINS: &str = "acme/acme-domains";

fn url(repo: &str, n: i64) -> String {
    format!("https://github.com/{repo}/pull/{n}")
}

struct Node<'a> {
    repo: &'a str,
    n: i64,
    branch: String,
    title: &'a str,
    body: &'a str,
    merged: bool,
}

impl Node<'_> {
    fn json(&self) -> Value {
        let head = format!("h{}", self.n);
        json!({
            "repository": {"nameWithOwner": self.repo},
            "number": self.n, "title": self.title, "url": url(self.repo, self.n),
            "state": if self.merged { "MERGED" } else { "OPEN" }, "isDraft": false,
            "createdAt": "2026-11-03T09:00:00Z", "mergedAt": self.merged.then_some("2026-11-03T09:30:00Z"),
            "closedAt": null, "body": self.body,
            "headRefName": self.branch, "headRefOid": head, "baseRefName": "main",
            "author": {"login": "owner-login", "__typename": "User"},
            "mergeCommit": self.merged.then(|| json!({"oid": format!("m{}", self.n)})),
            "reviewDecision": null, "reviews": {"nodes": []},
            "commits": {"nodes": [{"commit": {"oid": head, "statusCheckRollup": null}}]},
            "reviewRequests": {"nodes": []}, "closingIssuesReferences": {"nodes": []},
            "files": {"nodes": [{"path": "loom/src/x.rs"}]}, "updatedAt": "2026-11-03T09:30:00Z", "changedFiles": 1
        })
    }
}

fn sync(env: &mut Env, nodes: &[&Node]) {
    env.advance(1);
    let nodes: Vec<Value> = nodes.iter().map(|n| n.json()).collect();
    let resp: Response = serde_json::from_value(json!({"data": {"open": {"nodes": nodes}}})).unwrap();
    let at = env.now();
    env.as_(&human(), |tx, ctx| loom::gh::sync::apply(tx, ctx, &resp, &Default::default(), at, None));
}

fn links(env: &mut Env, url: &str) -> Vec<String> {
    let p = env.db.read(|r| r.pr(url)).unwrap().expect("synced");
    p.work_id.into_iter().chain(p.also_work).collect()
}

fn eng_work(env: &mut Env, title: &str) -> String {
    env.work_with(WorkCreate { title: title.into(), repo: Some("acme-engineering".into()), ..Default::default() })
}

fn unlink(env: &mut Env, who: &Caller, work: &str, pr: &str, reason: &str) -> loom::error::Result<Pr> {
    env.try_as(who, Source::Cli, |tx, ctx| loom::gh::sync::unlink_pr(tx, ctx, work, pr, reason))
}

fn link(env: &mut Env, work: &str, pr: &str) {
    env.as_(&human(), |tx, ctx| loom::gh::sync::link_pr(tx, ctx, work, pr));
}

#[test]
fn names_in_the_title_or_body_win_over_the_branch() {
    let mut env = Env::new("links-names");
    let freed = eng_work(&mut env, "slot frees");
    let real = eng_work(&mut env, "four builders");
    let other = eng_work(&mut env, "plain branch");
    // engineering#62: branch cut for one item, title and body naming the item it became.
    let pr62 = Node {
        repo: ENG,
        n: 62,
        branch: format!("{}-freed", freed.to_lowercase()),
        title: &format!("loom: a slot frees only when a builder ends; 4 builders ({real})"),
        body: &format!("Work: {real}"),
        merged: true,
    };
    // A PR that names nothing links its branch's item.
    let plain = Node {
        repo: ENG,
        n: 63,
        branch: format!("{}-plain", other.to_lowercase()),
        title: "loom: tidy",
        body: "",
        merged: false,
    };
    sync(&mut env, &[&pr62, &plain]);
    assert_eq!(links(&mut env, &url(ENG, 62)), vec![real.clone()]);
    assert_eq!(links(&mut env, &url(ENG, 63)), vec![other.clone()]);
    assert_eq!(env.state(&freed).stage, Stage::Planned, "the branch's item got none of #62's facts");
    assert_eq!(env.state(&real).stage, Stage::Merged);

    // A stored PR the sync no longer fetches is relinked from its branch, title and the body's names it kept.
    let late = Node {
        repo: ENG,
        n: 64,
        branch: format!("{}-x", freed.to_lowercase()),
        title: "loom: body names it",
        body: &format!("Work: {real}"),
        merged: true,
    };
    sync(&mut env, &[&late]);
    assert_eq!(links(&mut env, &url(ENG, 64)), vec![real.clone()]);
    let mut row = env.db.read(|r| r.pr(&url(ENG, 64))).unwrap().unwrap();
    row.work_id = None;
    row.also_work.clear();
    env.as_(&human(), |tx, _| tx.upsert_pr(&row));
    sync(&mut env, &[]);
    assert_eq!(links(&mut env, &url(ENG, 64)), vec![real.clone()], "relink weighs the body's names too");
}

#[test]
fn an_unlinked_pair_stays_unlinked_until_linked_by_hand() {
    let mut env = Env::new("links-unlink");
    let a = eng_work(&mut env, "A");
    let b = eng_work(&mut env, "B");
    let pr = Node {
        repo: ENG,
        n: 7,
        branch: format!("{}-x", a.to_lowercase()),
        title: "loom: change",
        body: "",
        merged: false,
    };
    sync(&mut env, &[&pr]);
    let u = url(ENG, 7);
    link(&mut env, &b, &u);
    assert_eq!(links(&mut env, &u), vec![a.clone(), b.clone()]);
    assert_eq!(env.state(&a).stage, Stage::InPr);

    let err = unlink(&mut env, &human(), &a, &u, "  ").unwrap_err();
    assert_eq!(err.code, ErrorCode::Usage, "a reason is required");
    env.start_session("s1");
    let p = unlink(&mut env, &session("s1"), &a, &u, "the branch named the wrong item").unwrap();
    assert_eq!((p.work_id.as_deref(), p.also_work.len()), (Some(b.as_str()), 0), "the next item becomes primary");
    let ev =
        env.db.read(|r| r.events(&EventQuery { kinds: vec![ty::PR_UNLINKED.into()], ..Default::default() })).unwrap();
    assert_eq!(ev.len(), 1);
    assert_eq!((ev[0].work_id.as_deref(), ev[0].subject.as_deref()), (Some(a.as_str()), Some(u.as_str())));
    assert_eq!(ev[0].session_id.as_deref(), Some("s1"), "who unlinked it");
    assert_eq!(ev[0].data["reason"], "the branch named the wrong item");
    assert_eq!(env.state(&a).stage, Stage::Planned);
    assert_eq!(unlink(&mut env, &human(), &a, &u, "again").unwrap_err().code, ErrorCode::Usage, "not linked");

    // The open PR's branch still names A: neither the sync nor the relink brings it back.
    sync(&mut env, &[&pr]);
    assert_eq!(links(&mut env, &u), vec![b.clone()]);
    sync(&mut env, &[]);
    assert_eq!(links(&mut env, &u), vec![b.clone()]);
    assert_eq!(env.state(&a).stage, Stage::Planned);

    // Linking it by hand lifts the unlink, and its facts count again.
    link(&mut env, &a, &u);
    assert_eq!(links(&mut env, &u), vec![b.clone(), a.clone()]);
    assert_eq!(env.state(&a).stage, Stage::InPr);
    sync(&mut env, &[&pr]);
    assert_eq!(links(&mut env, &u), vec![a.clone(), b.clone()], "the branch's item leads again");
}

#[test]
fn unlinking_the_only_shipped_pr_drops_the_stage_to_the_other_facts() {
    let mut env = Env::new("links-restage");
    let w = eng_work(&mut env, "tld rules");
    env.builder("s1", &w).unwrap();
    // engineering#62 merged and was installed under the item: done, though it shipped another item.
    let pr62 = Node {
        repo: ENG,
        n: 62,
        branch: format!("{}-freed", w.to_lowercase()),
        title: "loom: slots",
        body: "",
        merged: true,
    };
    sync(&mut env, &[&pr62]);
    let (cfg, now) = (env.cfg.clone(), env.now());
    let installed = env.db.read(|r| loom::gh::release::not_installed(r, ENG)).unwrap();
    env.db
        .write(|tx| {
            let ctx = human().resolve(&*tx, &cfg, now, Source::Cli)?;
            loom::gh::release::installed(tx, &ctx, ENG, "abc", &installed)
        })
        .unwrap();
    assert_eq!((env.state(&w).stage, env.state(&w).state), (Stage::InProd, WorkState::Done));

    unlink(&mut env, &human(), &w, &url(ENG, 62), "engineering#62 is ITEM-230's PR").unwrap();
    let after = env.state(&w);
    assert_eq!((after.stage, after.state), (Stage::Building, WorkState::InProgress), "its run is all that is left");
    assert_eq!(after.stage_cause.map(|c| c.kind).as_deref(), Some(ty::PR_UNLINKED));

    // Its real PR, domains#861, is open: in PR.
    let pr861 = Node {
        repo: DOMAINS,
        n: 861,
        branch: format!("{}-tld-rules", w.to_lowercase()),
        title: "tld rules",
        body: "",
        merged: false,
    };
    sync(&mut env, &[&pr861]);
    assert_eq!((env.state(&w).stage, env.state(&w).state), (Stage::InPr, WorkState::InReview));
    let report = env.as_(&human(), |tx, ctx| ops::rebuild::rebuild(tx, ctx));
    assert_eq!(report.changed, 0, "a replay lands where the live projection did");
}

fn sync_by(env: &mut Env, login: &str, nodes: &[&Node]) {
    env.advance(1);
    let nodes: Vec<Value> = nodes
        .iter()
        .map(|n| {
            let mut v = n.json();
            v["author"] = json!({"login": login, "__typename": "User"});
            v
        })
        .collect();
    let resp: Response = serde_json::from_value(json!({"data": {"open": {"nodes": nodes}}})).unwrap();
    let at = env.now();
    env.as_(&human(), |tx, ctx| loom::gh::sync::apply(tx, ctx, &resp, &Default::default(), at, None));
}

fn proposed(env: &mut Env, work: &str) -> Vec<String> {
    env.db.read(|r| loom::gh::sync::proposed_links(r, Some(work))).unwrap().into_iter().map(|l| l.url).collect()
}

/// A teammate's PR naming an item by number (their branch `item-5-…`, their body's `Work: ITEM-19`) is
/// proposed, not linked, unless they are on the item; an earlier auto link of that kind comes off, and `work unlink`
/// keeps a pair unlinked.
#[test]
fn a_teammates_pr_naming_an_item_by_number_is_proposed_not_linked() {
    let mut env = Env::new("links-author");
    env.as_(&human(), |tx, ctx| ops::people::reconcile(tx, ctx.cfg).map(|_| ()));
    let unrelated = eng_work(&mut env, "Our item that only shares a number");
    let theirs = env.work_with(WorkCreate {
        title: "Ana's RDAP work".into(),
        repo: Some("acme-engineering".into()),
        accountable_id: Some("ana".into()),
        ..Default::default()
    });
    let named = env.work_with(WorkCreate {
        title: "Shared item".into(),
        body_md: "Ana builds the API: @ana-gh".into(),
        repo: Some("acme-engineering".into()),
        ..Default::default()
    });
    let ana = "ana-gh";
    let n =
        |n: i64, branch: String, body: &'static str| Node { repo: ENG, n, branch, title: "rdap", body, merged: false };
    let by_number = n(27, format!("{}-rdap-cache", unrelated.to_lowercase()), "");
    sync_by(&mut env, ana, &[&by_number]);
    assert!(links(&mut env, &url(ENG, 27)).is_empty(), "a branch number match alone doesn't link a teammate's PR");
    assert_eq!(proposed(&mut env, &unrelated), [url(ENG, 27)], "it is proposed on the item instead");
    assert!(env.state(&unrelated).stage == Stage::Planned, "and the item doesn't move");
    let foreign_body = Box::leak(format!("Work: {unrelated}").into_boxed_str());
    let foreign = n(31, "mailbox-settings".into(), foreign_body);
    sync_by(&mut env, ana, &[&foreign]);
    assert!(links(&mut env, &url(ENG, 31)).is_empty(), "foreign work ids in the PR body are proposals");
    // A release of that merge respects the sync's decision, even when the merge commit
    // copied the same `Work:` line.
    let range = loom::gh::release::Range {
        branches: vec!["mailbox-settings".into()],
        text: format!("Work: {unrelated}"),
        ..Default::default()
    };
    let shipped = env
        .db
        .read(|r| {
            loom::gh::release::shipped_work(
                r,
                &loom::domain::item_key::ItemKeys::new(["ITEM"]),
                &[url(ENG, 31)],
                &range,
            )
        })
        .unwrap();
    assert!(!shipped.contains(&unrelated), "the release does not attach the foreign PR's id: {shipped:?}");

    let own = n(28, format!("{}-x", theirs.to_lowercase()), "");
    let mentioned = n(29, "feature".into(), Box::leak(format!("Work: {named}").into_boxed_str()));
    sync_by(&mut env, ana, &[&own, &mentioned]);
    assert_eq!(links(&mut env, &url(ENG, 28)), std::slice::from_ref(&theirs), "the item they are accountable for");
    assert_eq!(links(&mut env, &url(ENG, 29)), std::slice::from_ref(&named), "the item that names their login");

    // An owner-session PR still links by its branch.
    let ours = n(30, format!("{}-y", unrelated.to_lowercase()), "");
    sync(&mut env, &[&ours]);
    assert_eq!(links(&mut env, &url(ENG, 30)), std::slice::from_ref(&unrelated));

    // A link the old rule applied comes off at the next sync and is proposed.
    let old_row = {
        let mut p = env.db.read(|r| r.pr(&url(ENG, 28))).unwrap().unwrap();
        p.url = url(ENG, 31);
        p.number = 31;
        p.work_id = Some(unrelated.clone());
        p.also_work = vec![];
        p
    };
    env.as_(&human(), |tx, _| tx.upsert_pr(&old_row));
    let stale = n(31, format!("{}-rdap", unrelated.to_lowercase()), "");
    sync_by(&mut env, ana, &[&stale]);
    assert!(links(&mut env, &url(ENG, 31)).is_empty(), "demoted");
    assert!(proposed(&mut env, &unrelated).contains(&url(ENG, 31)));

    // Accept one, dismiss the other; an unlinked pair is never proposed again.
    link(&mut env, &unrelated, &url(ENG, 27));
    assert_eq!(links(&mut env, &url(ENG, 27)), std::slice::from_ref(&unrelated));
    unlink(&mut env, &human(), &unrelated, &url(ENG, 31), "another tracker's number").unwrap();
    assert!(proposed(&mut env, &unrelated).is_empty(), "{:?}", proposed(&mut env, &unrelated));
    sync_by(&mut env, ana, &[&by_number, &stale]);
    assert_eq!(links(&mut env, &url(ENG, 27)), std::slice::from_ref(&unrelated), "a link by hand stays");
    assert!(links(&mut env, &url(ENG, 31)).is_empty() && proposed(&mut env, &unrelated).is_empty());

    // The sync's own takedown is no unlink: once Ana is on the item, her demoted PR links again.
    let later = eng_work(&mut env, "An item Ana joins later");
    let mut row = env.db.read(|r| r.pr(&url(ENG, 28))).unwrap().unwrap();
    (row.url, row.number, row.work_id, row.also_work) = (url(ENG, 32), 32, Some(later.clone()), vec![]);
    env.as_(&human(), |tx, _| tx.upsert_pr(&row));
    let joins = n(32, format!("{}-rdap", later.to_lowercase()), "");
    sync_by(&mut env, ana, &[&joins]);
    assert!(links(&mut env, &url(ENG, 32)).is_empty(), "demoted by the sync");
    let edit = loom::domain::input::WorkEdit { body_md: Some("Ana helps: @ana-gh".into()), ..Default::default() };
    env.as_(&human(), |tx, ctx| ops::work::edit(tx, ctx, &later, &edit));
    sync_by(&mut env, ana, &[&joins]);
    assert_eq!(links(&mut env, &url(ENG, 32)), std::slice::from_ref(&later), "relinked once she may link it");

    // An owner's "Not this item" on a proposal holds even once the author may link it.
    let edit = loom::domain::input::WorkEdit { body_md: Some("Ana helps: @ana-gh".into()), ..Default::default() };
    env.as_(&human(), |tx, ctx| ops::work::edit(tx, ctx, &unrelated, &edit));
    sync_by(&mut env, ana, &[&stale]);
    assert!(links(&mut env, &url(ENG, 31)).is_empty(), "the dismissed pair stays unlinked");
}

/// A QA deploy counts for every item a PR links, also one linked after the deploy was recorded (ITEM-147
/// and ITEM-140 joined ITEM-146's PRs a day after their QA deploy and said "no QA deploy yet").
#[test]
fn an_item_linked_after_the_qa_deploy_shares_it() {
    let mut env = Env::new("links-share-deploy");
    let first = eng_work(&mut env, "First item");
    let later = eng_work(&mut env, "Item linked later");
    let merge = "ab8aed88f3d1926368d0e24d4a567bf7ed042b9c";
    env.advance(1);
    let mut node =
        Node { repo: ENG, n: 40, branch: format!("{}-x", first.to_lowercase()), title: "x", body: "", merged: true }
            .json();
    node["mergeCommit"] = json!({"oid": merge});
    let resp: Response = serde_json::from_value(json!({"data": {"open": {"nodes": [node]}}})).unwrap();
    let at = env.now();
    env.as_(&human(), |tx, ctx| loom::gh::sync::apply(tx, ctx, &resp, &Default::default(), at, None));
    let input = loom::domain::input::EvidenceAdd {
        work_id: first.clone(),
        kind: EvidenceKind::QaDeploy,
        proof_n: None,
        revision: Some(merge.into()),
        reference: Some("https://github.com/x/actions/runs/1".into()),
        body_md: "`Build and Deploy` passed".into(),
        ok: true,
        flags: vec![],
    };
    env.as_(&human(), |tx, ctx| ops::evidence::add(tx, ctx, &input));
    link(&mut env, &later, &url(ENG, 40));
    let ev = env.db.read(|r| r.evidence(&later)).unwrap();
    assert!(ops::evidence::has_qa_deploy(&ev, merge), "{ev:?}");
    link(&mut env, &later, &url(ENG, 40));
    assert_eq!(env.db.read(|r| r.evidence(&later)).unwrap().len(), ev.len(), "once");
}
