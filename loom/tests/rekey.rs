//! Per-project keys and `loom work rekey`: items count per key; a rekey gives an item a label under another key and
//! changes no record: the item keeps the id it was created with in every row and event, and every label it ever
//! had keeps naming it at every door (a lookup, a branch, a PR body, a search).

mod common;

use common::*;
use loom::config::ProjectConfig;
use loom::domain::event::ty;
use loom::domain::input::{WorkCreate, WorkEdit};
use loom::domain::item_key::{ItemKeys, Labels};
use loom::domain::model::*;
use loom::domain::ops::msg::{Kind, Post};
use loom::domain::ops::{self, msg, rekey::Rekey, rekey::RekeyMove, rekey::RekeyReport, room};
use loom::domain::project;
use loom::error::{ErrorCode, Result};
use loom::search::index::Indexer;
use loom::store::search::{Scope, SearchDb};
use loom::store::{EventQuery, Store, readonly};
use serde_json::json;

fn project(env: &mut Env, name: &str, key: &str, repos: &[&str]) {
    let p = ProjectConfig { key: key.into(), repos: repos.iter().map(|r| r.to_string()).collect() };
    env.cfg.work.projects.insert(name.into(), p);
}

fn item(env: &mut Env, title: &str, repo: &str) -> String {
    env.work_with(WorkCreate { title: title.into(), repo: Some(repo.into()), ..Default::default() })
}

fn try_rekey(env: &mut Env, what: Rekey, to: &str, dry_run: bool) -> Result<RekeyReport> {
    env.try_as(&human(), Source::Cli, |tx, ctx| ops::rekey::rekey(tx, ctx, what, to, dry_run))
}

fn rekey(env: &mut Env, ids: &[&str], to: &str) -> RekeyReport {
    let ids: Vec<String> = ids.iter().map(|s| s.to_string()).collect();
    try_rekey(env, Rekey::Items(&ids), to, false).unwrap()
}

fn moves(r: &RekeyReport) -> Vec<(&str, &str)> {
    r.moves.iter().map(|m| (m.from.as_str(), m.to.as_str())).collect()
}

fn shown(env: &mut Env, id: &str) -> String {
    env.db_read(|r| Ok(Labels::load(r)?.show(id).to_string()))
}

fn named(env: &mut Env, label: &str) -> Option<String> {
    env.db_read(|r| r.resolve_work_id(label))
}

fn current_labels(env: &Env, id: &str) -> i64 {
    let path = env.dir.join("loom.db");
    let sql = "SELECT count(*) AS n FROM work_label WHERE work_id = ?1 AND current = 1";
    readonly::query(&path, sql, &[id.to_string()], 1).unwrap().rows[0]["n"].as_i64().unwrap()
}

/// Every row of every table but the log, the labels, meta and derived search and activity state, read from the
/// database file itself: what a rekey must leave as it was.
fn records(env: &Env) -> Vec<String> {
    let path = env.dir.join("loom.db");
    let q = |sql: &str| readonly::query(&path, sql, &[], 100_000).unwrap();
    let tables =
        q("SELECT name FROM sqlite_master WHERE type = 'table' AND sql NOT LIKE 'CREATE VIRTUAL%' ORDER BY name");
    let mut out = Vec::new();
    for t in tables.rows.iter().filter_map(|r| r["name"].as_str()) {
        let derived =
            t.starts_with("sqlite_") || t.starts_with("search") || t.contains("_fts") || t.ends_with("_vocab");
        if derived || matches!(t, "event" | "work_label" | "meta" | "activity_day" | "work_activity") {
            continue;
        }
        for row in q(&format!("SELECT * FROM \"{t}\"")).rows {
            out.push(format!("{t} {}", serde_json::Value::Object(row)));
        }
    }
    out.sort();
    out
}

fn meta(env: &mut Env, key: &str) -> Option<String> {
    env.db_read(|r| r.meta(key))
}

#[test]
fn each_key_counts_its_own_items() {
    let mut env = Env::new("rekey-count");
    project(&mut env, "ops", "OPS", &["infra"]);
    let ids = [
        item(&mut env, "App one", "acme-app"),
        item(&mut env, "Infra one", "acme-infra"),
        item(&mut env, "App two", "app"),
        item(&mut env, "Infra two", "infra"),
    ];
    assert_eq!(ids, ["ITEM-1", "OPS-1", "ITEM-2", "OPS-2"]);
    let path = env.dir.join("loom.db");
    let rows = readonly::query(&path, "SELECT id FROM work ORDER BY num", &[], 10).unwrap().rows;
    let by_num: Vec<&str> = rows.iter().map(|r| r["id"].as_str().unwrap()).collect();
    assert_eq!(by_num, ids, "num stays the creation order across keys");
    let cfg = env.cfg.clone();
    let keys = env.db_read(|r| ItemKeys::load(&cfg, r));
    assert_eq!(keys.keys(), ["ITEM", "OPS"]);
}

/// S1: a key respelled in another case is the same key: its counter goes on and its ids keep naming their items.
#[test]
fn a_key_in_another_case_keeps_its_counter() {
    let mut env = Env::new("rekey-case");
    item(&mut env, "One", "acme-app");
    item(&mut env, "Two", "acme-app");
    env.cfg.work.prefix = "item".into();
    assert_eq!(item(&mut env, "Three", "acme-app"), "ITEM-3");
    for name in ["item-1", "Item-1", "ITEM-1"] {
        assert_eq!(named(&mut env, name).as_deref(), Some("ITEM-1"), "{name}");
    }
}

#[test]
fn a_rekey_shows_a_label_and_changes_no_record() {
    let mut env = Env::new("rekey-label");
    let parent = item(&mut env, "Parent", "acme-app");
    let child = env.work_with(WorkCreate {
        title: "Child".into(),
        parent_id: Some(parent.clone()),
        blocked_by: vec![parent.clone()],
        ..Default::default()
    });
    env.as_(&human(), |tx, ctx| ops::work::comment(tx, ctx, &parent, "a note"));
    env.builder("s1", &parent).unwrap();
    project(&mut env, "ops", "OPS", &["infra"]);
    let before = records(&env);

    let report = rekey(&mut env, &[&parent], "OPS");
    assert_eq!(report.moves, [RekeyMove { from: "ITEM-1".into(), to: "OPS-1".into(), title: "Parent".into() }]);

    assert_eq!(records(&env), before, "no record changes: the item keeps its id everywhere");
    assert_eq!(shown(&mut env, "ITEM-1"), "OPS-1");
    assert_eq!(env.state("OPS-1").id, "ITEM-1", "the label reads the item");
    assert_eq!(env.state(&child).parent_id.as_deref(), Some("ITEM-1"));
    assert_eq!(env.db_read(|r| r.earlier_labels("ITEM-1")), ["ITEM-1"]);
    let replay = env.as_(&human(), ops::rebuild::rebuild);
    assert_eq!(replay.changed, 0, "the projection after a rekey is what a replay of the log gives");
    let events = env.db_read(|r| r.events(&EventQuery { kinds: vec![ty::WORK_REKEYED.into()], ..Default::default() }));
    assert_eq!(events[0].work_id.as_deref(), Some("ITEM-1"));
    assert_eq!(events[0].data, json!({"label": "OPS-1", "n": 1}));
}

/// S2: per-item meta (`room.read.<id>`, an overlap cache by branch) is the item's by the id it was created with, so
/// a rekey touches none of it, and an entry that happens to be named like the new label stays its own.
#[test]
fn a_rekey_leaves_every_meta_entry_as_it_was() {
    let mut env = Env::new("rekey-meta");
    let id = item(&mut env, "App", "acme-app");
    project(&mut env, "ops", "OPS", &["infra"]);
    env.as_(&human(), |tx, _| {
        tx.set_meta("room.read.ITEM-1", "a")?;
        tx.set_meta("overlap.OPS-1", "the OPS-1 branch's cache")
    });
    rekey(&mut env, &[&id], "OPS");
    assert_eq!(meta(&mut env, "room.read.ITEM-1").as_deref(), Some("a"));
    assert_eq!(meta(&mut env, "room.read.OPS-1"), None);
    assert_eq!(meta(&mut env, "overlap.OPS-1").as_deref(), Some("the OPS-1 branch's cache"));
}

#[test]
fn a_label_once_used_is_never_given_to_another_item() {
    let mut env = Env::new("rekey-counter");
    for t in ["One", "Two", "Three"] {
        item(&mut env, t, "acme-app");
    }
    project(&mut env, "ops", "OPS", &["infra"]);
    rekey(&mut env, &["ITEM-3"], "OPS");
    assert_eq!(item(&mut env, "Four", "acme-app"), "ITEM-4", "ITEM-3 still names its item, so the next is ITEM-4");
    assert_eq!(item(&mut env, "Infra", "acme-infra"), "OPS-4", "OPS-3 is a label");
}

/// Twice and back (ITEM-1 to OPS-1 to ITEM-1): one label shows at every step, and OPS-1, freed by the move back,
/// still names the item and is never issued to another.
#[test]
fn twice_and_back_shows_one_label_and_never_reissues_the_freed_number() {
    let mut env = Env::new("rekey-back");
    project(&mut env, "ops", "OPS", &["infra"]);
    project(&mut env, "web", "WEB", &["landing"]);
    let id = item(&mut env, "App", "acme-app");

    assert_eq!(moves(&rekey(&mut env, &[&id], "OPS")), [("ITEM-1", "OPS-1")]);
    assert_eq!((shown(&mut env, &id), current_labels(&env, &id)), ("OPS-1".into(), 1));
    assert_eq!(moves(&rekey(&mut env, &["OPS-1"], "ITEM")), [("OPS-1", "ITEM-1")], "its own id is free to it");
    assert_eq!((shown(&mut env, &id), current_labels(&env, &id)), ("ITEM-1".into(), 0), "its id shows again");
    assert_eq!(named(&mut env, "OPS-1").as_deref(), Some("ITEM-1"));
    assert_eq!(item(&mut env, "Infra", "acme-infra"), "OPS-2", "OPS-1 is never issued again");
    assert_eq!(env.db_read(|r| r.earlier_labels(&id)), ["OPS-1"]);

    rekey(&mut env, &[&id], "WEB");
    assert_eq!(moves(&rekey(&mut env, &["WEB-1"], "OPS")), [("WEB-1", "OPS-1")], "its own old label is free to it");
    assert_eq!((shown(&mut env, &id), current_labels(&env, &id)), ("OPS-1".into(), 1));
    assert_eq!(env.db_read(|r| r.earlier_labels(&id)), ["WEB-1", "ITEM-1"]);
    for label in ["ITEM-1", "item-1", "OPS-1", "WEB-1", "web-1"] {
        assert_eq!(named(&mut env, label).as_deref(), Some("ITEM-1"), "{label}");
    }
    let replay = env.as_(&human(), ops::rebuild::rebuild);
    assert_eq!(replay.changed, 0);
}

#[test]
fn a_taken_number_takes_the_next_and_a_label_has_one_item() {
    let mut env = Env::new("rekey-taken");
    project(&mut env, "ops", "OPS", &["infra"]);
    item(&mut env, "Infra", "acme-infra");
    let app = item(&mut env, "App", "acme-app");
    assert_eq!(moves(&rekey(&mut env, &[&app], "OPS")), [("ITEM-1", "OPS-2")], "OPS-1 is taken");
    let other = item(&mut env, "App two", "acme-app");
    let err = env.try_as(&human(), Source::Cli, |tx, ctx| tx.relabel_work(&other, "ops-2", 2, ctx.now)).unwrap_err();
    assert!(err.message.contains("already names ITEM-1"), "{}", err.message);
}

#[test]
fn a_whole_project_moves_and_keeps_its_numbers_where_free() {
    let mut env = Env::new("rekey-project");
    item(&mut env, "App", "acme-app");
    item(&mut env, "Infra a", "acme-infra");
    item(&mut env, "Infra b", "infra");
    project(&mut env, "ops", "OPS", &["infra"]);
    item(&mut env, "Infra new", "acme-infra");

    let plan = try_rekey(&mut env, Rekey::Project("ops"), "OPS", true).unwrap();
    assert_eq!(moves(&plan), [("ITEM-2", "OPS-2"), ("ITEM-3", "OPS-3")]);
    assert_eq!(shown(&mut env, "ITEM-2"), "ITEM-2", "a dry run writes nothing");

    let done = try_rekey(&mut env, Rekey::Project("ops"), "OPS", false).unwrap();
    assert_eq!(moves(&done), moves(&plan));
    assert_eq!(shown(&mut env, "ITEM-1"), "ITEM-1", "an item outside the project stays");
    let again = try_rekey(&mut env, Rekey::Project("ops"), "OPS", false).unwrap();
    assert!(again.moves.is_empty(), "a second run has nothing to move");
}

#[test]
fn a_rekey_is_the_owners_and_only_to_a_configured_key() {
    let mut env = Env::new("rekey-refuse");
    let id = item(&mut env, "App", "acme-app");
    let ids = vec![id.clone()];
    let err = try_rekey(&mut env, Rekey::Items(&ids), "OPS", false).unwrap_err();
    assert_eq!(err.code, ErrorCode::Usage, "{}", err.message);
    project(&mut env, "ops", "OPS", &["infra"]);
    env.start_session("s1");
    let as_agent = env.try_as(&agent("s1", "a1"), Source::Cli, |tx, ctx| {
        ops::rekey::rekey(tx, ctx, Rekey::Items(&ids), "OPS", false)
    });
    assert_eq!(as_agent.unwrap_err().code, ErrorCode::Refused, "an agent without full access");
    let preview = env
        .try_as(&agent("s1", "a1"), Source::Cli, |tx, ctx| ops::rekey::rekey(tx, ctx, Rekey::Items(&ids), "OPS", true));
    assert_eq!(moves(&preview.unwrap()), [("ITEM-1", "OPS-1")], "a dry run is anyone's");
    assert_eq!(shown(&mut env, &id), "ITEM-1");
}

/// S10: the linked hub's outcomes are TEAM-n, so no local item takes TEAM: not by a rekey, not when created.
#[test]
fn the_team_hubs_key_is_never_a_local_key() {
    let mut env = Env::new("rekey-hub");
    let id = item(&mut env, "App", "acme-app");
    env.link_hub("https://hub.example");
    project(&mut env, "team", "TEAM", &["infra"]);
    let ids = vec![id];
    let err = try_rekey(&mut env, Rekey::Items(&ids), "team", false).unwrap_err();
    assert!(err.message.contains("team hub's key"), "{}", err.message);
    let made = env.try_as(&human(), Source::Cli, |tx, ctx| {
        let input = WorkCreate {
            title: "Infra".into(),
            kind: Some(WorkType::Feature),
            repo: Some("acme-infra".into()),
            ..Default::default()
        };
        ops::work::create(tx, ctx, &input)
    });
    let err = made.expect_err("refused");
    assert!(err.message.contains("team hub's key"), "{}", err.message);
}

/// S8: create and edit store the items' created ids, whichever label named them, and check cycles on those.
#[test]
fn parents_and_blockers_named_by_label_are_stored_by_id() {
    let mut env = Env::new("rekey-refs");
    project(&mut env, "ops", "OPS", &["infra"]);
    project(&mut env, "web", "WEB", &["landing"]);
    let moved = item(&mut env, "Moved", "acme-app");
    rekey(&mut env, &[&moved], "OPS");
    rekey(&mut env, &["OPS-1"], "WEB");
    let child = env.work_with(WorkCreate {
        title: "Child".into(),
        parent_id: Some("OPS-1".into()),
        blocked_by: vec!["web-1".into()],
        ..Default::default()
    });
    assert_eq!(env.state(&child).parent_id.as_deref(), Some("ITEM-1"));
    assert_eq!(env.db_read(|r| r.deps(&child)), ["ITEM-1"]);

    let other = item(&mut env, "Other", "acme-app");
    let edit = WorkEdit {
        parent_id: Some(Some("WEB-1".into())),
        blocked_by: Some(vec!["OPS-1".into()]),
        ..Default::default()
    };
    env.as_(&human(), |tx, ctx| ops::work::edit(tx, ctx, &other, &edit));
    assert_eq!(env.state(&other).parent_id.as_deref(), Some("ITEM-1"));
    assert_eq!(env.db_read(|r| r.deps(&other)), ["ITEM-1"]);

    let own = WorkEdit { parent_id: Some(Some("OPS-1".into())), ..Default::default() };
    let err = env.try_as(&human(), Source::Cli, |tx, ctx| ops::work::edit(tx, ctx, "WEB-1", &own)).unwrap_err();
    assert!(err.message.contains("own parent"), "{}", err.message);
    let cycle = WorkEdit { blocked_by: Some(vec![child.clone()]), ..Default::default() };
    let err = env.try_as(&human(), Source::Cli, |tx, ctx| ops::work::edit(tx, ctx, "OPS-1", &cycle)).unwrap_err();
    assert!(err.message.contains("cycle"), "{}", err.message);
}

/// S5: an order made before a rekey stays a hold after it, and `--clear` removes its edge.
#[test]
fn an_order_survives_a_rekey_and_clears() {
    let mut env = Env::new("rekey-order");
    project(&mut env, "ops", "OPS", &["infra"]);
    let first = item(&mut env, "First", "acme-app");
    let held = item(&mut env, "Held", "acme-app");
    env.as_(&human(), |tx, ctx| ops::work::order(tx, ctx, &held, Some(&first)));
    rekey(&mut env, &[&first], "OPS");
    assert_eq!(env.db_read(|r| ops::work::ordered_after(r, &held)).as_deref(), Some("ITEM-1"));
    assert_eq!(env.db_read(|r| r.deps(&held)), ["ITEM-1"]);
    env.as_(&human(), |tx, ctx| ops::work::order(tx, ctx, &held, Some("OPS-1")));
    assert_eq!(env.db_read(|r| r.deps(&held)), ["ITEM-1"], "the same hold by its label is no change");
    env.as_(&human(), |tx, ctx| ops::work::order(tx, ctx, &held, None));
    assert_eq!(env.db_read(|r| r.deps(&held)), Vec::<String>::new(), "--clear removes the edge");
}

/// S3: a released item keeps its release and its stage through a rekey and a replay.
#[test]
fn a_released_item_keeps_its_release_and_stage() {
    let mut env = Env::new("rekey-release");
    project(&mut env, "ops", "OPS", &["infra"]);
    let id = item(&mut env, "Shipped", "acme-app");
    env.emit(&human(), Source::Cli, |ctx| {
        ctx.event(ty::RELEASE_RECORDED).subject("REL-1").data(json!({"tags": {"app": "v1"}, "work_ids": [&id]}))
    });
    env.emit(&human(), Source::Cli, |ctx| ctx.event(ty::RELEASE_VERIFIED).subject("REL-1"));
    let stage = env.state(&id).stage;
    rekey(&mut env, &[&id], "OPS");
    assert_eq!(env.state("OPS-1").stage, stage);
    assert_eq!(env.db_read(|r| project::releases_naming(r, &id)).len(), 1, "its release still names it");
    let replay = env.as_(&human(), ops::rebuild::rebuild);
    assert_eq!(replay.changed, 0);
    assert_eq!(env.state(&id).stage, stage);
}

/// S4: a handoff sent before a rekey moves the item's claim when accepted after it, and the item's channel keeps
/// the posts made before.
#[test]
fn a_handoff_sent_before_a_rekey_moves_the_claim() {
    let mut env = Env::new("rekey-handoff");
    project(&mut env, "ops", "OPS", &["infra"]);
    env.start_session("s1");
    env.start_session("s2");
    env.as_(&session("s1"), |tx, ctx| ops::claim::name_session(tx, ctx, None, "acme-12"));
    env.as_(&session("s2"), |tx, ctx| ops::claim::name_session(tx, ctx, None, "acme-a0"));
    let w = item(&mut env, "Handed over", "acme-app");
    env.as_(&session("s1"), |tx, ctx| ops::claim::claim(tx, ctx, ClaimKind::Work, &w, ClaimHow::Auto, None));
    let p = Post {
        kind: Kind::Handoff,
        to: Some("acme-a0".into()),
        text: "yours from here".into(),
        work: Some(w.clone()),
        ..Default::default()
    };
    let id = env.as_(&session("s1"), |tx, ctx| msg::post(tx, ctx, &p)).id;
    rekey(&mut env, &[&w], "OPS");
    let acked = env.as_(&session("s2"), |tx, ctx| room::ack(tx, ctx, &id, None));
    assert_eq!(acked.transfer.unwrap().moved.len(), 1);
    let (now, cfg) = (env.now(), env.cfg.clone());
    let (owner, thread) = env
        .db
        .read(|r| {
            let ctx = human().resolve(r, &cfg, now, Source::Cli)?;
            let w = ops::need_work(r, "OPS-1")?;
            Ok((ops::claim::owner(r, now, ClaimKind::Work, &w.id)?, room::thread(r, &ctx, &w.id)?))
        })
        .unwrap();
    assert_eq!(owner.unwrap().claim.session_id, "s2");
    assert_eq!(thread.iter().map(|m| m.kind).collect::<Vec<_>>(), vec![Kind::Handoff, Kind::Ack]);
}

/// S9: an item's mentions are found by any id or label it has or had.
#[test]
fn mentions_are_found_by_every_label() {
    let mut env = Env::new("rekey-mentions");
    project(&mut env, "ops", "OPS", &["infra"]);
    let id = item(&mut env, "Mentioned", "acme-app");
    let other = item(&mut env, "Other", "acme-app");
    env.as_(&human(), |tx, ctx| ops::work::comment(tx, ctx, &other, "depends on ITEM-1 landing"));
    rekey(&mut env, &[&id], "OPS");
    env.as_(&human(), |tx, ctx| ops::work::comment(tx, ctx, &other, "and OPS-1 again"));
    let db = env.dir.join("loom.db");
    Indexer::new(SearchDb::open(&db, false).unwrap(), &env.cfg).unwrap().once(env.now()).unwrap();
    let reader = SearchDb::open(&db, true).unwrap();
    let comments = |name: &str| {
        let hits = reader.mentions(name, &Scope::default(), 20).unwrap();
        let mut keys: Vec<String> = hits.into_iter().filter(|d| d.kind == "comment").map(|d| d.key).collect();
        keys.sort();
        keys
    };
    let both = comments("ITEM-1");
    assert_eq!(both.len(), 2, "{both:?}");
    assert_eq!(comments("OPS-1"), both);
    assert_eq!(comments("ops-1"), both);
}

#[test]
fn every_door_reads_a_label() {
    let mut env = Env::new("rekey-doors");
    let a = item(&mut env, "Moved", "acme-app");
    item(&mut env, "Stays", "acme-app");
    project(&mut env, "ops", "OPS", &["infra"]);
    rekey(&mut env, &[&a], "OPS");
    let cfg = env.cfg.clone();
    env.db_read(|r| {
        let keys = ItemKeys::load(&cfg, r)?;
        assert_eq!(keys.keys(), ["ITEM", "OPS"]);
        for name in ["OPS-1", "ops-1", "ITEM-1", "item-1"] {
            assert_eq!(ops::need_work(r, name)?.id, "ITEM-1", "{name}");
        }
        assert_eq!(loom::gh::link::existing_named(r, &keys, "ops-1-fix", vec![], &[])?, ["ITEM-1"]);
        assert_eq!(loom::gh::link::existing_named(r, &keys, "item-1-fix", vec![], &[])?, ["ITEM-1"]);
        let named = loom::gh::link::work_from_text("Work: OPS-1", &keys, loom::gh::link::PR_KEYWORDS);
        assert_eq!(loom::gh::link::existing_named(r, &keys, "other", named, &[])?, ["ITEM-1"]);
        Ok(())
    });
}

/// S11: a bare number counts under the one key of its list; in a list of two keys it ends the list.
#[test]
fn shorthand_numbers_belong_to_a_one_key_list() {
    let keys = ItemKeys::new(["ITEM", "OPS"]);
    let cases: &[(&str, &[&str])] = &[
        ("Work: ITEM-1/2/3", &["ITEM-1", "ITEM-2", "ITEM-3"]),
        ("Work: ITEM-1, 2 and ITEM-4", &["ITEM-1", "ITEM-2", "ITEM-4"]),
        ("Work: ITEM-1, OPS-2/3", &["ITEM-1", "OPS-2"]),
        ("Work: ITEM-1/2, OPS-3, 4", &["ITEM-1", "ITEM-2", "OPS-3"]),
        ("Work: ITEM-1, OPS-2, ITEM-5", &["ITEM-1", "OPS-2", "ITEM-5"]),
    ];
    for (text, want) in cases {
        assert_eq!(loom::gh::link::work_from_text(text, &keys, loom::gh::link::PR_KEYWORDS), *want, "{text}");
    }
}

/// What the apps list (`agent.list`, the desktop's Today and agent board) carries each id as stored, whatever its
/// key: the apps show ids as given and never parse them.
#[test]
fn the_app_board_lists_ids_of_two_keys_as_given() {
    let mut env = Env::new("rekey-board");
    project(&mut env, "ops", "OPS", &["infra"]);
    item(&mut env, "App", "acme-app");
    item(&mut env, "Infra", "acme-infra");
    let now = env.now();
    let cfg = env.cfg.clone();
    let rows = env.db_read(|r| {
        let ctx = human().resolve(r, &cfg, now, Source::Ui)?;
        let doing = ops::doing::Doing::read(r, &ctx, true)?;
        ops::today_board::agent_board(r, &ctx, &doing, ops::today_board::AgentFilter::Open)
    });
    let mut ids: Vec<String> = rows.iter().map(|row| row.work.id.clone()).collect();
    ids.sort();
    assert_eq!(ids, ["ITEM-1", "OPS-1"]);
    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("../fixtures/contract/agent-cards.json")).unwrap();
    let shown: Vec<&str> = fixture.as_array().unwrap().iter().map(|c| c["id"].as_str().unwrap()).collect();
    assert_eq!(shown, ["ITEM-12", "OPS-3"], "the apps' fixture holds two keys");
}

fn label_rows(env: &Env) -> Vec<String> {
    let sql = "SELECT label, work_id, key, n, at, current FROM work_label ORDER BY label";
    let rows = readonly::query(&env.dir.join("loom.db"), sql, &[], 100).unwrap().rows;
    rows.into_iter().map(|r| serde_json::Value::Object(r).to_string()).collect()
}

/// Class A (S17): the labels are the log's. With every label row lost, a rebuild brings back each label, the one
/// shown and the numbers they hold, from `work.rekeyed`.
#[cfg(feature = "test-fault")]
#[test]
fn the_labels_come_back_from_the_log() {
    let mut env = Env::new("rekey-replay");
    let a = item(&mut env, "One", "acme-app");
    let b = item(&mut env, "Two", "acme-app");
    project(&mut env, "ops", "OPS", &["infra"]);
    rekey(&mut env, &[&a, &b], "OPS");
    rekey(&mut env, &[&a], "ITEM");
    let before = label_rows(&env);
    assert_eq!(before.len(), 2, "OPS-1 stays held, OPS-2 is shown: {before:#?}");
    let event = env.db_read(|r| r.events(&EventQuery { kinds: vec![ty::WORK_REKEYED.into()], ..Default::default() }));
    assert_eq!(event[0].data, json!({"label": "OPS-1", "n": 1}), "the event carries the label and its number");

    loom::store::fault::clear_labels(&env.dir.join("loom.db")).unwrap();
    let replay = env.as_(&human(), ops::rebuild::rebuild);
    assert_eq!(label_rows(&env), before, "the rebuild gave back every label");
    assert_eq!(replay.changed, 2, "the rebuild counts the labels it put back");
    assert_eq!(env.as_(&human(), ops::rebuild::rebuild).changed, 0);
    assert_eq!((shown(&mut env, "ITEM-1"), shown(&mut env, "ITEM-2")), ("ITEM-1".into(), "OPS-2".into()));
    assert_eq!(item(&mut env, "Three", "infra"), "OPS-3", "OPS-1 stays held by ITEM-1");
}

/// Class A (S16): opening a v25 database adds the label table and its indexes and rewrites nothing else; a rollup
/// rebuild would write here and fail.
#[cfg(feature = "test-fault")]
#[test]
fn opening_a_v25_database_only_adds_the_label_table() {
    let mut env = Env::new("rekey-v25");
    item(&mut env, "One", "acme-app");
    let path = env.dir.join("loom.db");
    loom::store::fault::before_labels(&path).unwrap();
    loom::store::fault::fail_inserts(&path, "activity_day").unwrap();
    env.db = loom::store::Db::open(&path).expect("the migration writes no rollup");
    loom::store::fault::clear(&path, "activity_day").unwrap();
    assert!(label_rows(&env).is_empty());
    assert_eq!(item(&mut env, "Two", "acme-app"), "ITEM-2");
}

/// S1: an id a store made while the key was configured in lower case (`item-1`) is found by any case of it, and its
/// label replaces it in what loom shows.
#[cfg(feature = "test-fault")]
#[test]
fn a_lower_case_id_from_before_is_found_in_any_case() {
    let mut env = Env::new("rekey-legacy-case");
    item(&mut env, "One", "acme-app");
    let path = env.dir.join("loom.db");
    loom::store::fault::set_item_id(&path, "ITEM-1", "item-1").unwrap();
    env.db = loom::store::Db::open(&path).unwrap();
    for name in ["item-1", "ITEM-1", "Item-1"] {
        assert_eq!(named(&mut env, name).as_deref(), Some("item-1"), "{name}");
        assert_eq!(env.db_read(|r| ops::need_work(r, name)).id, "item-1", "{name}");
    }
    project(&mut env, "ops", "OPS", &["infra"]);
    assert_eq!(moves(&rekey(&mut env, &["ITEM-1"], "OPS")), [("item-1", "OPS-1")]);
    let labels = env.db_read(|r| Labels::load(r));
    assert_eq!(labels.text("item-1 moved"), "OPS-1 moved");
}

/// S13: a number is one spelling. An imported `ITEM-01` moving where `OPS-1` is taken takes the next number, and the
/// plan, the check, the stored label and the report all say the same.
#[test]
fn a_number_has_one_spelling_in_the_plan_the_store_and_the_report() {
    let mut env = Env::new("rekey-zero");
    project(&mut env, "ops", "OPS", &["infra"]);
    let taken = item(&mut env, "Infra one", "infra");
    let imported = env.work_with(WorkCreate {
        title: "From Linear".into(),
        ext_source: Some(ExtSource::Linear),
        ext_ref: Some("ITEM-01".into()),
        ..Default::default()
    });
    assert_eq!((taken.as_str(), imported.as_str()), ("OPS-1", "ITEM-01"));
    assert_eq!(moves(&rekey(&mut env, &[&imported], "OPS")), [("ITEM-01", "OPS-2")]);
    assert_eq!(named(&mut env, "OPS-2").as_deref(), Some("ITEM-01"));
    assert_eq!(named(&mut env, "OPS-1").as_deref(), Some("OPS-1"));
    assert_eq!(shown(&mut env, "ITEM-01"), "OPS-2");
}

/// S10: a team hub whose key local items already use is not linked, and the reason says which item to move; a
/// Linear import never takes the linked hub's key.
#[test]
fn a_hub_whose_key_local_items_use_is_refused_plainly() {
    let mut env = Env::new("rekey-hub-late");
    let a = item(&mut env, "App", "acme-app");
    project(&mut env, "team", "TEAM", &["infra"]);
    rekey(&mut env, &[&a], "TEAM");
    let hub =
        loom::link::Linked { url: "https://hub.example".into(), person: env.cfg.me.id.clone(), prefix: "TEAM".into() };
    let err = env.try_as(&human(), Source::Cli, |tx, _| loom::link::set_linked(tx, &hub)).unwrap_err();
    assert!(err.message.contains("TEAM-1") && err.message.contains("work rekey"), "{}", err.message);

    let mut env = Env::new("rekey-hub-linear");
    project(&mut env, "team", "TEAM", &["infra"]);
    env.link_hub("https://hub.example");
    let made = env.try_as(&human(), Source::Cli, |tx, ctx| {
        let input = WorkCreate {
            title: "From Linear".into(),
            kind: Some(WorkType::Feature),
            ext_source: Some(ExtSource::Linear),
            ext_ref: Some("TEAM-5".into()),
            ..Default::default()
        };
        ops::work::create(tx, ctx, &input)
    });
    let err = made.expect_err("refused");
    assert!(err.message.contains("team hub's key"), "{}", err.message);
}

/// S23: the taken-number check reads numbers, not strings. A Linear import `OPS-01` holds OPS's number 1, so a move
/// to OPS takes the next number instead of a second item numbered 1.
#[test]
fn a_number_held_in_another_spelling_is_taken() {
    let mut env = Env::new("rekey-spelling");
    project(&mut env, "ops", "OPS", &["infra"]);
    let imported = env.work_with(WorkCreate {
        title: "From Linear".into(),
        ext_source: Some(ExtSource::Linear),
        ext_ref: Some("OPS-01".into()),
        ..Default::default()
    });
    let app = item(&mut env, "App", "acme-app");
    assert_eq!((imported.as_str(), app.as_str()), ("OPS-01", "ITEM-1"));
    assert_eq!(moves(&rekey(&mut env, &[&app], "OPS")), [("ITEM-1", "OPS-2")], "OPS-01 holds 1");
    assert_eq!(named(&mut env, "OPS-1"), None, "no label OPS-1 was made");
}

/// S23: a move back to an item's own key returns it to its first id, whatever number its label had, and mints no
/// label: `ITEM-01` comes back as `ITEM-01`, and an item that took OPS's next number comes back as its own id.
#[test]
fn a_move_back_home_returns_to_the_first_id() {
    let mut env = Env::new("rekey-home");
    project(&mut env, "ops", "OPS", &["infra"]);
    item(&mut env, "Infra", "acme-infra");
    let imported = env.work_with(WorkCreate {
        title: "From Linear".into(),
        ext_source: Some(ExtSource::Linear),
        ext_ref: Some("ITEM-01".into()),
        ..Default::default()
    });
    let app = item(&mut env, "App", "acme-app");
    assert_eq!(app, "ITEM-2");
    let away = rekey(&mut env, &[&imported, &app], "OPS");
    assert_eq!(moves(&away), [("ITEM-01", "OPS-3"), ("ITEM-2", "OPS-2")], "OPS-1 is the infra item's");

    let back = rekey(&mut env, &["OPS-3", "OPS-2"], "ITEM");
    assert_eq!(moves(&back), [("OPS-3", "ITEM-01"), ("OPS-2", "ITEM-2")], "home to each first id");
    for id in [&imported, &app] {
        assert_eq!((shown(&mut env, id), current_labels(&env, id)), (id.clone(), 0), "{id}");
    }
    let labels: Vec<String> = env.db_read(|r| r.work_labels()).into_iter().map(|l| l.label).collect();
    assert_eq!(labels, ["OPS-2", "OPS-3"], "no ITEM label was made");
    assert_eq!(env.as_(&human(), ops::rebuild::rebuild).changed, 0);
}

/// S26: a part this laptop sends the shared board carries the label it shows the item with, beside the first id the
/// hub matches it by, so another laptop's desktop board names it as this one does. An item never moved has none.
#[test]
fn a_shared_boards_part_carries_its_label() {
    let mut env = Env::new("rekey-shared-part");
    project(&mut env, "ops", "OPS", &["infra"]);
    env.link_hub("https://hub.example");
    let moved = item(&mut env, "App", "acme-app");
    let stays = item(&mut env, "Docs", "acme-app");
    let shared: loom::contract::SharedId = "shared:01ARZ3NDEKTSV4RRFFQ69G5FAV".parse().unwrap();
    for id in [&moved, &stays] {
        env.as_(&human(), |tx, ctx| ops::today_board::link(tx, ctx, id, shared));
    }
    assert_eq!(moves(&rekey(&mut env, &[&moved], "OPS")), [("ITEM-1", "OPS-1")]);
    let parts = env.as_(&human(), |tx, ctx| loom::link::desktop::outgoing_parts(&*tx, ctx));
    let links: Vec<serde_json::Value> =
        parts.iter().map(|p| serde_json::to_value(&p.link).unwrap()).map(|l| json!([l["local_id"], l["label"]])).collect();
    assert_eq!(links, [json!([moved, "OPS-1"]), json!([stays, null])]);
}
