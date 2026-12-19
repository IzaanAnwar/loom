use super::*;
use crate::config::{Config, TEST_CONFIG};
use crate::domain::model::WorkLabel;

fn keys() -> ItemKeys {
    ItemKeys::new(["ITEM", "LOOM", "VCS", "LOOMX"])
}

#[test]
fn an_id_is_a_key_a_dash_and_digits_that_nothing_alphanumeric_follows() {
    let k = keys();
    let cases: &[(&str, Option<(&str, usize)>)] = &[
        ("ITEM-12", Some(("ITEM-12", 7))),
        ("item-12-fix", Some(("ITEM-12", 7))),
        ("LOOM-7, more", Some(("LOOM-7", 6))),
        ("loomx-3", Some(("LOOMX-3", 7))),
        ("VCS-900)", Some(("VCS-900", 7))),
        ("ITEM-12a", None),
        ("ITEM-", None),
        ("ITEM12", None),
        ("CDB-4", None),
        ("D-4", None),
        ("2ITEM-4", None),
        ("", None),
    ];
    for (text, want) in cases {
        let got = k.id_at(text);
        assert_eq!(got.as_ref().map(|(id, n)| (id.as_str(), *n)), *want, "{text:?}");
    }
}

#[test]
fn parse_takes_a_whole_id_only() {
    let k = keys();
    for (text, want) in [("LOOM-5", Some("LOOM-5")), ("loom-5", Some("LOOM-5")), ("LOOM-5,", None), (" LOOM-5", None)] {
        assert_eq!(k.parse(text).as_deref(), want, "{text:?}");
    }
}

#[test]
fn find_reads_every_key_where_a_word_starts() {
    let k = keys();
    let cases: &[(&str, &[&str])] = &[
        ("Work: LOOM-12, VCS-3 and item-4", &["LOOM-12", "VCS-3", "ITEM-4"]),
        ("see [LOOM-12](x) and (VCS-3).", &["LOOM-12", "VCS-3"]),
        ("LOOM-12 twice LOOM-12", &["LOOM-12"]),
        ("XLOOM-1 a-LOOM-2 a_LOOM-3 LOOM-4b", &[]),
        ("UTF-8 SHA-256 D-12 M-3 REL-1", &[]),
        ("é LOOM-1 ü", &["LOOM-1"]),
    ];
    for (text, want) in cases {
        assert_eq!(k.find(text), want.iter().map(|s| s.to_string()).collect::<Vec<_>>(), "{text:?}");
    }
}

#[test]
fn a_branch_names_the_item_it_starts_with() {
    let k = keys();
    for (branch, want) in [
        ("loom-110-room-steps", Some("LOOM-110")),
        ("VCS-7", Some("VCS-7")),
        ("loom-110x", None),
        ("532-dns-free", None),
        ("feat/loom-5", None),
        ("cdb-5-x", None),
    ] {
        assert_eq!(k.from_branch(branch).as_deref(), want, "{branch:?}");
    }
}

#[test]
fn keys_are_upper_case_and_one_per_spelling() {
    let k = ItemKeys::new(["Eng", "ENG", "", "ops"]);
    assert_eq!(k.keys(), ["ENG", "OPS"]);
    assert_eq!(k.parse("eng-3").as_deref(), Some("ENG-3"));
    assert_eq!(k.canonical("Ops"), Some("OPS"));
}

#[test]
fn a_configured_key_in_any_case_is_one_key() {
    let cfg = config("[work]\nprefix = \"item\"\n\n[work.projects.ops]\nkey = \"Ops\"\nrepos = [\"infra\"]\n").unwrap();
    assert_eq!(cfg.work.prefix, "ITEM");
    assert_eq!(cfg.work.projects["ops"].key, "OPS");
    assert_eq!(ItemKeys::of(&cfg).keys(), ["ITEM", "OPS"]);
}

fn config(work: &str) -> Result<Config> {
    let text = TEST_CONFIG.replacen("[work]\nprefix = \"ITEM\"\n", work, 1);
    assert_ne!(text, TEST_CONFIG, "the test config's [work] table moved");
    Config::parse(&text, "test")
}

const PROJECTS: &str = "[work]\nprefix = \"ITEM\"\n\n[work.projects.loom]\nkey = \"LOOM\"\nrepos = [\"app\"]\n\n\
                        [work.projects.vcs]\nkey = \"VCS\"\nrepos = [\"acme/acme-infra\"]\n";

#[test]
fn an_item_takes_its_repos_project_key_else_the_prefix() {
    let cfg = config(PROJECTS).unwrap();
    let app = cfg.gh.resolve("app").map(|(_, name)| name).unwrap();
    let cases: &[(Option<&str>, &str)] = &[
        (Some("app"), "LOOM"),
        (Some(&app), "LOOM"),
        (Some("infra"), "VCS"),
        (Some("acme-infra"), "VCS"),
        (Some("site"), "ITEM"),
        (None, "ITEM"),
    ];
    for (repo, want) in cases {
        assert_eq!(key_for_repo(&cfg, *repo), *want, "{repo:?}");
    }
    assert_eq!(ItemKeys::of(&cfg).keys().len(), 3);
    assert_eq!(project(&cfg, "vcs").unwrap().key, "VCS");
    assert!(project(&cfg, "cdb").unwrap_err().to_string().contains("loom, vcs"));
}

#[test]
fn config_refuses_keys_that_cannot_be_read_back() {
    let project = |key: &str, repos: &str| {
        format!("[work]\nprefix = \"ITEM\"\n\n[work.projects.a]\nkey = \"{key}\"\nrepos = [{repos}]\n")
    };
    let cases: Vec<(String, Option<&str>)> = vec![
        (project("LOOM", "\"app\""), None),
        (project("V2", ""), None),
        (project("", ""), Some("a letter, then letters or digits")),
        (project("2X", ""), Some("a letter, then letters or digits")),
        (project("LO-OM", ""), Some("a letter, then letters or digits")),
        (project("ABCDEFGHIJK", ""), Some("at most 10")),
        (project("rel", ""), Some("already names other loom records")),
        (project("item", ""), None),
        (project("w", ""), Some("already names other loom records")),
        ("[work]\nprefix = \"D\"\n".into(), Some("already names other loom records")),
        (format!("{}\n[work.projects.b]\nkey = \"loom\"\n", project("LOOM", "")), Some("both take the key")),
        (
            format!("{}\n[work.projects.b]\nkey = \"B\"\nrepos = [\"acme-app\"]\n", project("LOOM", "\"app\"")),
            Some("in both"),
        ),
        (project("LOOM", "\"app\"").replace("repos", "repo"), Some("unknown field")),
    ];
    for (work, want) in cases {
        match (config(&work), want) {
            (Ok(_), None) => {}
            (Err(e), Some(w)) => assert!(e.to_string().contains(w), "{work}: {e}"),
            (got, want) => panic!("{work}: {:?}, wanted {want:?}", got.map(|_| ())),
        }
    }
}

#[test]
fn rekey_keeps_numbers_while_free_and_counts_on_from_the_key_otherwise() {
    let ids = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    // Who holds an id now: LOOM-5 is an item, ITEM-9 moved to LOOM-9 earlier (so LOOM-9 holds ITEM-9 too).
    let holder = |id: &str| {
        Ok(match id {
            "LOOM-5" => Some("LOOM-5".to_string()),
            "LOOM-9" | "ITEM-9" => Some("LOOM-9".to_string()),
            "LOOM-20" => Some("LOOM-20".to_string()),
            _ => None,
        })
    };
    let cases: &[(&[&str], &str, u64, &[(&str, &str)])] = &[
        (&["ITEM-850"], "LOOM", 21, &[("ITEM-850", "LOOM-850")]),
        (&["ITEM-5"], "LOOM", 21, &[("ITEM-5", "LOOM-21")]),
        (&["ITEM-5", "ITEM-7"], "LOOM", 7, &[("ITEM-5", "LOOM-8"), ("ITEM-7", "LOOM-7")]),
        (&["ITEM-20", "ITEM-5"], "LOOM", 20, &[("ITEM-20", "LOOM-21"), ("ITEM-5", "LOOM-22")]),
        (&["LOOM-9"], "ITEM", 1, &[("LOOM-9", "ITEM-9")]),
        (&["LOOM-5", "LOOM-5"], "VCS", 1, &[("LOOM-5", "VCS-5")]),
        (&["LOOM-5"], "LOOM", 21, &[]),
        (&[], "LOOM", 21, &[]),
    ];
    for (items, key, next, want) in cases {
        let got = plan_ids(&ids(items), key, &holder, *next).unwrap();
        let want: Vec<(String, String)> = want.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
        assert_eq!(got, want, "{items:?} to {key}");
    }
}

fn labels() -> Labels {
    let row =
        |label: &str, work_id: &str, current: bool| WorkLabel { label: label.into(), work_id: work_id.into(), current };
    // ITEM-1 moved to OPS-1, then to WEB-1; ITEM-2 moved to OPS-2 and back to ITEM-2.
    Labels::new([row("OPS-1", "ITEM-1", false), row("WEB-1", "ITEM-1", true), row("OPS-2", "ITEM-2", false)])
}

#[test]
fn every_label_names_its_item_in_any_case() {
    let l = labels();
    let cases = [
        ("WEB-1", "ITEM-1"),
        ("ops-1", "ITEM-1"),
        ("OPS-2", "ITEM-2"),
        ("ITEM-1", "ITEM-1"),
        ("ITEM-3", "ITEM-3"),
        ("OPS-1,ITEM-3,web-1", "ITEM-1,ITEM-3,ITEM-1"),
        ("see OPS-1", "see OPS-1"),
        ("D-4", "D-4"),
    ];
    for (value, want) in cases {
        assert_eq!(l.item(value), want, "{value:?}");
    }
}

#[test]
fn only_item_fields_of_a_request_read_labels() {
    let l = labels();
    let mut args = serde_json::json!({
        "id": "WEB-1", "before": "OPS-2", "ids": ["OPS-1", "ITEM-3"], "title": "WEB-1", "body": "OPS-1",
        "path": "docs/WEB-1/notes.md", "edit": {"parent_id": "WEB-1", "text": "WEB-1"},
    });
    l.resolve_fields(&mut args);
    assert_eq!(
        args,
        serde_json::json!({
            "id": "ITEM-1", "before": "ITEM-2", "ids": ["ITEM-1", "ITEM-3"], "title": "WEB-1", "body": "OPS-1",
            "path": "docs/WEB-1/notes.md", "edit": {"parent_id": "ITEM-1", "text": "WEB-1"},
        })
    );
}

#[test]
fn what_loom_shows_names_a_moved_item_by_its_label_now() {
    let l = labels();
    let cases = [
        ("ITEM-1", "WEB-1"),
        ("ITEM-1 blocked by ITEM-2, ITEM-3.", "WEB-1 blocked by ITEM-2, ITEM-3."),
        ("(ITEM-1) [ITEM-1] `ITEM-1`: ok", "(WEB-1) [WEB-1] `WEB-1`: ok"),
        ("open http://127.0.0.1:7070/work/ITEM-1", "open http://127.0.0.1:7070/work/WEB-1"),
        ("docs/ITEM-1/notes.md and ITEM-1.md", "docs/ITEM-1/notes.md and ITEM-1.md"),
        ("branch ITEM-1-fix, item-1-fix", "branch ITEM-1-fix, item-1-fix"),
        (
            "XITEM-1 a-ITEM-1 a_ITEM-1 ITEM-12 ITEM-1x room.read.ITEM-1",
            "XITEM-1 a-ITEM-1 a_ITEM-1 ITEM-12 ITEM-1x room.read.ITEM-1",
        ),
        ("first\nITEM-1\talso", "first\nWEB-1\talso"),
        ("ITEM-1\nalso known as: OPS-1, ITEM-1\nITEM-1", "WEB-1\nalso known as: OPS-1, ITEM-1\nWEB-1"),
    ];
    for (text, want) in cases {
        assert_eq!(l.text(text), want, "{text:?}");
    }
    let mut v = serde_json::json!({
        "id": "ITEM-1", "blocked_by": [{"id": "ITEM-1"}], "title": "Port ITEM-1",
        "also_known_as": ["OPS-1", "ITEM-1"], "ext_ref": "ITEM-1", "by_id": {"ITEM-1": 1, "ITEM-2": 2},
    });
    l.json(&mut v);
    assert_eq!(
        v,
        serde_json::json!({
            "id": "WEB-1", "blocked_by": [{"id": "WEB-1"}], "title": "Port WEB-1",
            "also_known_as": ["OPS-1", "ITEM-1"], "ext_ref": "ITEM-1", "by_id": {"WEB-1": 1, "ITEM-2": 2},
        })
    );
}
