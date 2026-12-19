//! Per-project keys and `loom work rekey`: items count per key, a rekey moves an item's id in every record, and
//! its old id keeps naming it at every door (a lookup, an argument, a URL, a desktop call, a branch or a PR body).

mod common;

use common::*;
use loom::config::ProjectConfig;
use loom::domain::input::WorkCreate;
use loom::domain::item_key::{self, ItemKeys};
use loom::domain::model::Source;
use loom::domain::ops::{self, rekey::Rekey, rekey::RekeyMove, rekey::RekeyReport};
use loom::error::{ErrorCode, Result};
use loom::store::readonly;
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

/// Every (table.column) that holds exactly `id`, read from the database file itself: a rekey leaves the old id
/// only as its alias and as the subject of its own `work.rekeyed` event.
fn holders(env: &Env, id: &str) -> Vec<String> {
    let path = env.dir.join("loom.db");
    let q = |sql: &str, params: &[String]| readonly::query(&path, sql, params, 10_000).unwrap();
    let tables = q("SELECT name FROM sqlite_master WHERE type = 'table' AND sql NOT LIKE 'CREATE VIRTUAL%'", &[]);
    let mut out = Vec::new();
    for t in tables.rows.iter().filter_map(|r| r["name"].as_str()) {
        if t.starts_with("sqlite_") || t.contains("_fts") || t.ends_with("_vocab") {
            continue;
        }
        let cols = q("SELECT name FROM pragma_table_info(?1)", &[t.to_string()]);
        for c in cols.rows.iter().filter_map(|r| r["name"].as_str()) {
            let sql = format!("SELECT count(*) AS n FROM \"{t}\" WHERE \"{c}\" = ?1");
            let n = q(&sql, &[id.to_string()]).rows[0]["n"].as_i64().unwrap();
            let own = (t == "work_alias" && c == "old_id") || (t == "event" && c == "subject");
            if n > 0 && !own {
                out.push(format!("{t}.{c}"));
            }
        }
    }
    out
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

#[test]
fn a_rekey_moves_the_id_everywhere_and_the_old_id_still_names_the_item() {
    let mut env = Env::new("rekey-move");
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

    let report = rekey(&mut env, &[&parent], "OPS");
    assert_eq!(report.moves, [RekeyMove { from: "ITEM-1".into(), to: "OPS-1".into(), title: "Parent".into() }]);

    assert_eq!(env.state("ITEM-1").id, "OPS-1", "the old id reads the item");
    assert_eq!(env.state(&child).parent_id.as_deref(), Some("OPS-1"));
    assert_eq!(env.db_read(|r| r.deps(&child)), ["OPS-1"]);
    assert_eq!(env.db_read(|r| r.work_aliases("OPS-1")), ["ITEM-1"]);
    assert_eq!(env.db_read(|r| r.resolve_work_id("ITEM-1")).as_deref(), Some("OPS-1"));
    assert_eq!(holders(&env, "ITEM-1"), Vec::<String>::new(), "no record keeps the old id");

    let replay = env.as_(&human(), ops::rebuild::rebuild);
    assert_eq!(replay.changed, 0, "the projection after a rekey is what a replay of the log gives");
    assert_eq!(env.state(&child).parent_id.as_deref(), Some("OPS-1"));
}

#[test]
fn an_old_id_is_never_given_to_another_item() {
    let mut env = Env::new("rekey-counter");
    for t in ["One", "Two", "Three"] {
        item(&mut env, t, "acme-app");
    }
    project(&mut env, "ops", "OPS", &["infra"]);
    rekey(&mut env, &["ITEM-3"], "OPS");
    assert_eq!(item(&mut env, "Four", "acme-app"), "ITEM-4", "ITEM-3 is an alias, so the next is ITEM-4");
    assert_eq!(item(&mut env, "Infra", "acme-infra"), "OPS-4", "OPS-3 is taken");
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
    assert!(env.db_read(|r| r.work("ITEM-2")).is_some_and(|w| w.id == "ITEM-2"), "a dry run writes nothing");

    let done = try_rekey(&mut env, Rekey::Project("ops"), "OPS", false).unwrap();
    assert_eq!(moves(&done), moves(&plan));
    assert_eq!(env.state("ITEM-1").id, "ITEM-1", "an item outside the project stays");
    let again = try_rekey(&mut env, Rekey::Project("ops"), "OPS", false).unwrap();
    assert!(again.moves.is_empty(), "a second run has nothing to move");
}

#[test]
fn a_taken_number_takes_the_next_and_a_move_back_frees_the_alias() {
    let mut env = Env::new("rekey-chain");
    project(&mut env, "ops", "OPS", &["infra"]);
    project(&mut env, "web", "WEB", &["landing"]);
    item(&mut env, "Infra", "acme-infra");
    let app = item(&mut env, "App", "acme-app");
    assert_eq!(app, "ITEM-1");

    assert_eq!(moves(&rekey(&mut env, &[&app], "OPS")), [("ITEM-1", "OPS-2")], "OPS-1 is taken");
    assert_eq!(moves(&rekey(&mut env, &["OPS-2"], "WEB")), [("OPS-2", "WEB-2")]);
    for old in ["ITEM-1", "OPS-2"] {
        assert_eq!(env.db_read(|r| r.resolve_work_id(old)).as_deref(), Some("WEB-2"), "{old} follows the chain");
    }
    assert_eq!(moves(&rekey(&mut env, &["ITEM-1"], "OPS")), [("WEB-2", "OPS-2")], "its own alias is free to it");
    assert_eq!(env.db_read(|r| r.work_aliases("OPS-2")), ["ITEM-1", "WEB-2"]);
    assert_eq!(holders(&env, "WEB-2"), Vec::<String>::new());
    assert_eq!(item(&mut env, "Infra two", "infra"), "OPS-3");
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
    assert_eq!(env.state(&id).id, "ITEM-1");
}

#[test]
fn every_door_reads_the_old_id() {
    let mut env = Env::new("rekey-doors");
    let a = item(&mut env, "Moved", "acme-app");
    let b = item(&mut env, "Stays", "acme-app");
    project(&mut env, "ops", "OPS", &["infra"]);
    rekey(&mut env, &[&a], "OPS");
    let cfg = env.cfg.clone();
    env.db_read(|r| {
        let keys = ItemKeys::load(&cfg, r)?;
        assert_eq!(keys.keys(), ["ITEM", "OPS"]);
        // A command's arguments.
        assert_eq!(item_key::resolve_arg(r, &keys, "ITEM-1")?.as_deref(), Some("OPS-1"));
        assert_eq!(item_key::resolve_arg(r, &keys, "item-1")?.as_deref(), Some("OPS-1"));
        assert_eq!(item_key::resolve_arg(r, &keys, "--work=ITEM-1")?.as_deref(), Some("--work=OPS-1"));
        assert_eq!(item_key::resolve_arg(r, &keys, "ITEM-1,ITEM-2")?.as_deref(), Some("OPS-1,ITEM-2"));
        assert_eq!(item_key::resolve_arg(r, &keys, &b)?, None, "an id that did not move is left");
        assert_eq!(item_key::resolve_arg(r, &keys, "item-2")?, None, "an id is never only respelled");
        assert_eq!(item_key::resolve_arg(r, &keys, "see ITEM-1")?, None, "text is not an argument");
        // The board's URLs.
        let url = item_key::resolve_target(r, &keys, "/api/work/ITEM-1/thread?work=ITEM-1&q=ITEM-1x")?;
        assert_eq!(url.as_deref(), Some("/api/work/OPS-1/thread?work=OPS-1&q=ITEM-1x"));
        assert_eq!(item_key::resolve_target(r, &keys, "/api/work/ITEM-2")?, None);
        // A desktop call.
        let mut args = json!({"id": "ITEM-1", "before": "ITEM-2", "ids": ["ITEM-1"]});
        item_key::resolve_json(r, &keys, &mut args)?;
        assert_eq!(args, json!({"id": "OPS-1", "before": "ITEM-2", "ids": ["OPS-1"]}));
        // A branch, a PR title and body.
        assert_eq!(loom::gh::link::existing_named(r, &keys, "item-1-fix", vec![], &[])?, ["OPS-1"]);
        let named = loom::gh::link::work_from_text("Work: ITEM-1", &keys, loom::gh::link::PR_KEYWORDS);
        assert_eq!(loom::gh::link::existing_named(r, &keys, "other", named, &[])?, ["OPS-1"]);
        let mixed = loom::gh::link::work_from_text("Work: OPS-1, ITEM-2", &keys, loom::gh::link::PR_KEYWORDS);
        assert_eq!(mixed, ["OPS-1", "ITEM-2"], "one line names items of two keys");
        Ok(())
    });
}

/// What the apps list (`agent.list`, the desktop's Today and agent board) carries each id as stored, whatever its
/// key: the apps show ids as given and never parse them.
#[test]
fn the_app_board_lists_ids_of_two_keys_as_given() {
    let mut env = Env::new("rekey-board");
    project(&mut env, "ops", "OPS", &["infra"]);
    item(&mut env, "App", "acme-app");
    item(&mut env, "Infra", "acme-infra");
    let rows = env.db_read(|r| ops::today_board::agent_board(r, false));
    let mut ids: Vec<String> = rows.iter().map(|row| row.work.id.clone()).collect();
    ids.sort();
    assert_eq!(ids, ["ITEM-1", "OPS-1"]);
    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("../fixtures/contract/agent-cards.json")).unwrap();
    let shown: Vec<&str> = fixture.as_array().unwrap().iter().map(|c| c["id"].as_str().unwrap()).collect();
    assert_eq!(shown, ["ITEM-12", "OPS-3"], "the apps' fixture holds two keys");
}
