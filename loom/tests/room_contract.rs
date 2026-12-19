//! The Room and Brief contract (`fixtures/contract/room/`): every operation the apps call has an args and a result
//! fixture, built from loom's own record (D-1743, LOOM-850's two lanes, Umi's handoff of 17 Dec), and each one
//! round-trips through its Rust type unchanged.

use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Map, Value};

use loom::contract::*;

fn fixture(name: &str) -> Value {
    let path = format!("{}/fixtures/contract/room/{name}.json", env!("CARGO_MANIFEST_DIR"));
    let raw = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    serde_json::from_str(&raw).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn round_trips<T: DeserializeOwned + Serialize>(name: &str) -> T {
    let value = fixture(name);
    let parsed: T = serde_json::from_value(value.clone()).unwrap_or_else(|e| panic!("{name}: {e}"));
    assert_eq!(serde_json::to_value(&parsed).unwrap(), value, "{name} round-trips");
    parsed
}

fn empty(name: &str) {
    assert_eq!(fixture(name), Value::Object(Map::new()), "{name} takes an empty object");
}

#[test]
fn every_room_and_brief_operation_has_fixtures_that_round_trip() {
    for op in ROOM_OPERATIONS {
        let (args, result) = (format!("{op}.args"), format!("{op}.result"));
        match *op {
            "room.now" | "room.talk" | "room.ended" => empty(&args),
            "ask.answer" => drop(round_trips::<AskAnswerArgs>(&args)),
            "ask.confirm" => drop(round_trips::<AskConfirmArgs>(&args)),
            "brief.draft" => drop(round_trips::<BriefDraftArgs>(&args)),
            "brief.read" => drop(round_trips::<ItemArgs>(&args)),
            "brief.start" => drop(round_trips::<BriefStartArgs>(&args)),
            "brief.steer.preview" | "brief.steer.apply" => drop(round_trips::<SteerArgs>(&args)),
            other => panic!("{other} has no args type"),
        }
        match *op {
            "room.now" => drop(round_trips::<RoomNow>(&result)),
            "room.talk" => drop(round_trips::<RoomTalk>(&result)),
            "room.ended" => drop(round_trips::<RoomEnded>(&result)),
            "ask.answer" | "ask.confirm" => drop(round_trips::<AskAnswered>(&result)),
            "brief.steer.preview" => drop(round_trips::<SteerImpact>(&result)),
            _ => drop(round_trips::<Brief>(&result)),
        }
    }
}

#[test]
fn an_ask_says_what_its_asker_does_meanwhile_and_when_it_ends() {
    let life: AskLife = round_trips("ask-life");
    assert!(!life.meanwhile.is_empty());
    assert_eq!(life.on_end, OnEnd::Default { option: "Kai plans as if the credit is cash".into() });
}

/// A brief keeps the owner's words as said in every version; a steer adds a version and never rewrites them.
#[test]
fn a_steer_adds_a_version_and_keeps_the_words() {
    let started: Brief = round_trips("brief.start.result");
    let steered: Brief = round_trips("brief.steer.apply.result");
    assert_eq!(steered.words, started.words);
    assert_eq!(steered.version, started.version + 1);
    assert_eq!(steered.versions[..started.versions.len()], started.versions[..]);
    assert!(started.reading.questions.len() <= 2, "at most two questions");
    let technical = |q: &&Question| q.call == Call::Technical;
    assert!(started.reading.questions.iter().filter(|q| !technical(q)).all(|q| q.suggestion.is_none()));
}

/// The JSON Schemas in `fixtures/contract/room/schemas/` are the ones the Rust types generate (`LOOM_BLESS=1`
/// rewrites them), and every fixture is valid against its type's schema.
#[test]
fn the_schemas_are_generated_from_the_types_and_every_fixture_fits_its_schema() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/contract/room/schemas");
    let bless = std::env::var_os("LOOM_BLESS").is_some();
    let generated = room_schemas();
    for (name, schema) in &generated {
        let path = dir.join(format!("{name}.schema.json"));
        let text = serde_json::to_string_pretty(schema).unwrap() + "\n";
        if bless {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(&path, &text).unwrap();
        }
        let stored = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        assert_eq!(stored, text, "{name}'s schema is stale; rerun with LOOM_BLESS=1");
    }
    let files = std::fs::read_dir(&dir).unwrap().count();
    assert_eq!(files, generated.len(), "a schema file with no type");

    let of = |name: &str| generated.iter().find(|(n, _)| *n == name).unwrap().1.clone();
    let mut checked = 0;
    for op in ROOM_OPERATIONS {
        for (side, ty) in [("args", args_type(op)), ("result", result_type(op))] {
            let Some(ty) = ty else { continue };
            let value = fixture(&format!("{op}.{side}"));
            let validator = jsonschema::validator_for(&of(ty)).unwrap();
            let errors: Vec<String> = validator.iter_errors(&value).map(|e| e.to_string()).collect();
            assert!(errors.is_empty(), "{op}.{side} against {ty}: {errors:?}");
            checked += 1;
        }
    }
    assert!(jsonschema::validator_for(&of("AskLife")).unwrap().is_valid(&fixture("ask-life")));
    assert_eq!(checked, 16, "every typed fixture was checked");
}

fn args_type(op: &str) -> Option<&'static str> {
    Some(match op {
        "ask.answer" => "AskAnswerArgs",
        "ask.confirm" => "AskConfirmArgs",
        "brief.draft" => "BriefDraftArgs",
        "brief.start" => "BriefStartArgs",
        "brief.steer.preview" | "brief.steer.apply" => "SteerArgs",
        _ => return None,
    })
}

fn result_type(op: &str) -> Option<&'static str> {
    Some(match op {
        "room.now" => "RoomNow",
        "room.talk" => "RoomTalk",
        "room.ended" => "RoomEnded",
        "ask.answer" | "ask.confirm" => "AskAnswered",
        "brief.steer.preview" => "SteerImpact",
        _ => "Brief",
    })
}
