//! The JSON Schemas of weft/1 (`conformance/weft-1/schemas/`, spec §11.2): the submission envelope, uv proofs,
//! verdicts, stamps, records, delivery frames, every op body this implementation's folds judge, and every
//! projection. They ship inside the binary, and this validator checks values against them: the subset of JSON
//! Schema 2020-12 the files use (`type`, `const`, `enum`, `properties`, `required`, `additionalProperties`, `items`,
//! `minimum`, `maximum`, `minLength`, `anyOf`, `oneOf`, `$ref` to another weft schema) plus weft's named `format`s.
//! A keyword outside that subset is an error, so no schema can silently say more than is checked.

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use rust_embed::RustEmbed;
use serde_json::Value;

use super::hlc::Hlc;
use super::id::{is_hash_id, millis_utc, ulid_after};
use super::refs::Ref;
use super::registry::{KNOWN_FOLD_VERSIONS, Kind, entry};

#[derive(RustEmbed)]
#[folder = "conformance/weft-1/schemas/"]
struct Files;

/// The schema names (`submission`, `op/ask.open`, `object/ask`, ...).
pub fn names() -> Vec<String> {
    let mut out: Vec<String> =
        Files::iter().filter_map(|f| f.strip_suffix(".schema.json").map(str::to_string)).collect();
    out.sort();
    out
}

/// A schema by name.
pub fn get(name: &str) -> Option<Value> {
    let file = Files::get(&format!("{name}.schema.json"))?;
    serde_json::from_slice(&file.data).ok()
}

/// Checks `v` against the named schema; every failure with its JSON pointer.
pub fn validate(name: &str, v: &Value) -> Result<(), Vec<String>> {
    let schema = get(name).ok_or_else(|| vec![format!("no schema {name}")])?;
    let mut errors = Vec::new();
    check(&schema, v, "", &mut errors, 0);
    if errors.is_empty() { Ok(()) } else { Err(errors) }
}

/// Walks a schema's every subschema: each keyword is one this validator checks, each `$ref` resolves.
pub fn lint(name: &str) -> Result<(), Vec<String>> {
    fn walk(s: &Value, at: &str, errors: &mut Vec<String>) {
        let Some(map) = s.as_object() else { return };
        for (k, v) in map {
            let path = format!("{at}/{k}");
            match k.as_str() {
                k if ANNOTATIONS.contains(&k) => {}
                "properties" => {
                    for (p, sub) in v.as_object().into_iter().flatten() {
                        walk(sub, &format!("{path}/{p}"), errors);
                    }
                }
                "additionalProperties" | "items" => walk(v, &path, errors),
                "anyOf" | "oneOf" => {
                    for (i, sub) in v.as_array().into_iter().flatten().enumerate() {
                        walk(sub, &format!("{path}/{i}"), errors);
                    }
                }
                "$ref" => {
                    if v.as_str().and_then(|r| r.strip_prefix("weft:schema/")).and_then(get).is_none() {
                        errors.push(format!("{path}: unresolved {v}"));
                    }
                }
                "format" => {
                    if !FORMATS.contains(&v.as_str().unwrap_or_default()) {
                        errors.push(format!("{path}: unknown format {v}"));
                    }
                }
                k if KEYWORDS.contains(&k) => {}
                other => errors.push(format!("{path}: unsupported keyword {other}")),
            }
        }
    }
    let schema = get(name).ok_or_else(|| vec![format!("no schema {name}")])?;
    let mut errors = Vec::new();
    walk(&schema, "", &mut errors);
    if errors.is_empty() { Ok(()) } else { Err(errors) }
}

/// The body schema of an op, if this implementation has one.
pub fn body_schema(op: &str) -> Option<String> {
    let name = format!("op/{op}");
    get(&name).map(|_| name)
}

const ANNOTATIONS: &[&str] = &["$schema", "$id", "title", "description"];
const KEYWORDS: &[&str] = &[
    "type", "const", "enum", "properties", "required", "additionalProperties", "items", "minimum", "maximum",
    "minLength", "anyOf", "oneOf", "$ref", "format",
];

fn check(schema: &Value, v: &Value, at: &str, errors: &mut Vec<String>, depth: usize) {
    let fail = |errors: &mut Vec<String>, what: String| errors.push(format!("{}: {what}", if at.is_empty() { "/" } else { at }));
    if depth > 32 {
        fail(errors, "schema nesting too deep".into());
        return;
    }
    let Some(s) = schema.as_object() else {
        if schema != &Value::Bool(true) {
            fail(errors, "a schema must be an object".into());
        }
        return;
    };
    for k in s.keys().filter(|k| !ANNOTATIONS.contains(&k.as_str()) && !KEYWORDS.contains(&k.as_str())) {
        fail(errors, format!("unsupported schema keyword {k}"));
    }
    if let Some(r) = s.get("$ref").and_then(Value::as_str) {
        match r.strip_prefix("weft:schema/").and_then(get) {
            Some(target) => check(&target, v, at, errors, depth + 1),
            None => fail(errors, format!("unresolved $ref {r}")),
        }
    }
    if let Some(t) = s.get("type").and_then(Value::as_str) {
        let ok = match t {
            "object" => v.is_object(),
            "array" => v.is_array(),
            "string" => v.is_string(),
            "integer" => v.as_i64().is_some() || v.as_u64().is_some(),
            "number" => v.is_number(),
            "boolean" => v.is_boolean(),
            "null" => v.is_null(),
            _ => false,
        };
        if !ok {
            fail(errors, format!("not a {t}"));
            return;
        }
    }
    if let Some(c) = s.get("const")
        && c != v
    {
        fail(errors, format!("not {c}"));
    }
    if let Some(options) = s.get("enum").and_then(Value::as_array)
        && !options.contains(v)
    {
        fail(errors, format!("{v} is not one of {}", Value::Array(options.clone())));
    }
    if let Some(n) = v.as_f64() {
        if let Some(min) = s.get("minimum").and_then(Value::as_f64)
            && n < min
        {
            fail(errors, format!("{n} is below {min}"));
        }
        if let Some(max) = s.get("maximum").and_then(Value::as_f64)
            && n > max
        {
            fail(errors, format!("{n} is above {max}"));
        }
    }
    if let (Some(text), Some(min)) = (v.as_str(), s.get("minLength").and_then(Value::as_u64))
        && (text.chars().count() as u64) < min
    {
        fail(errors, format!("shorter than {min}"));
    }
    if let (Some(text), Some(f)) = (v.as_str(), s.get("format").and_then(Value::as_str))
        && !format_ok(f, text)
    {
        fail(errors, format!("{text:?} is not a {f}"));
    }
    if let Some(map) = v.as_object() {
        let props = s.get("properties").and_then(Value::as_object);
        for k in s.get("required").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
            if !map.contains_key(k) {
                fail(errors, format!("{k} is required"));
            }
        }
        for (k, item) in map {
            let path = format!("{at}/{k}");
            match props.and_then(|p| p.get(k)) {
                Some(sub) => check(sub, item, &path, errors, depth + 1),
                None => match s.get("additionalProperties") {
                    Some(Value::Bool(false)) => fail(errors, format!("{k} is not a field here")),
                    Some(Value::Bool(true)) | None => {}
                    Some(sub) => check(sub, item, &path, errors, depth + 1),
                },
            }
        }
    }
    if let (Some(items), Some(sub)) = (v.as_array(), s.get("items")) {
        for (i, item) in items.iter().enumerate() {
            check(sub, item, &format!("{at}/{i}"), errors, depth + 1);
        }
    }
    let passes = |sub: &Value| {
        let mut e = Vec::new();
        check(sub, v, at, &mut e, depth + 1);
        e.is_empty()
    };
    if let Some(any) = s.get("anyOf").and_then(Value::as_array)
        && !any.iter().any(passes)
    {
        fail(errors, "matches none of anyOf".into());
    }
    if let Some(one) = s.get("oneOf").and_then(Value::as_array) {
        let n = one.iter().filter(|sub| passes(sub)).count();
        if n != 1 {
            fail(errors, format!("matches {n} of oneOf, not exactly one"));
        }
    }
}

const FORMATS: &[&str] = &[
    "weft-ts", "weft-hash", "weft-hlc", "weft-ref", "weft-blob", "weft-principal", "weft-op", "weft-reject",
    "weft-approval-id", "weft-ask-id", "weft-device", "weft-space", "base64", "base64url",
];

fn format_ok(f: &str, s: &str) -> bool {
    match f {
        "weft-ts" => millis_utc(s),
        "weft-hash" => is_hash_id(s),
        "weft-hlc" => Hlc::parse(s).is_some(),
        "weft-ref" => Ref::parse(s).is_ok(),
        "weft-blob" => s.strip_prefix("blob:").is_some_and(is_hash_id),
        "weft-principal" => Kind::of(s).is_some() || s.strip_prefix("role:").is_some_and(|r| !r.is_empty()),
        "weft-op" => KNOWN_FOLD_VERSIONS.iter().any(|v| entry(s, *v).is_some()),
        "weft-reject" => REJECT_CODES.contains(&s) || s.strip_prefix("invariant:").is_some_and(|n| !n.is_empty()),
        "weft-approval-id" => ulid_after(s, "apr_"),
        "weft-ask-id" => ulid_after(s, "ask_"),
        "weft-device" => ulid_after(s, "device:"),
        "weft-space" => s.strip_prefix("space:").is_some_and(|r| !r.is_empty()),
        "base64" => STANDARD.decode(s).is_ok(),
        "base64url" => URL_SAFE_NO_PAD.decode(s).is_ok(),
        _ => false,
    }
}

/// Appendix B's rejection codes (`invariant:<name>` aside).
const REJECT_CODES: &[&str] = &[
    "duplicate_id_conflict",
    "missing_head",
    "prerequisite_lost",
    "prerequisite_joined",
    "not_in_fold_version",
    "not_authorised",
    "uv_required",
    "uv_from_session",
    "provenance_used",
    "illegal_transition",
    "stale_fact",
];

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::weft::fold;
    use crate::weft::registry::REGISTRY;

    /// Every op a built fold judges has a body schema, every schema parses and uses only supported keywords, and
    /// every `$ref` resolves.
    #[test]
    fn the_schemas_cover_every_judged_op_and_check_themselves() {
        for e in REGISTRY.iter().filter(|e| fold::judges(e.op)) {
            assert!(body_schema(e.op).is_some(), "{} has no body schema", e.op);
        }
        let names = names();
        assert!(names.len() > 50, "{names:?}");
        for n in &names {
            assert_eq!(lint(n), Ok(()), "{n}");
        }
    }

    #[test]
    fn the_validator_refuses_what_the_schemas_forbid() {
        assert!(validate("verdict", &json!("accepted")).is_ok());
        assert!(validate("verdict", &json!({"rejected": "invariant:budget"})).is_ok());
        assert!(validate("verdict", &json!({"rejected": "made_up"})).is_err());
        let errs = validate("op/scope.add", &json!({"principal": "robot:x", "extra": 1})).unwrap_err();
        assert!(errs.iter().any(|e| e.contains("weft-principal")) && errs.iter().any(|e| e.contains("extra")), "{errs:?}");
        assert!(validate("op/claim.take", &json!({})).unwrap_err()[0].contains("item is required"));
        assert!(validate("uv", &json!({"alg": "rsa", "key": "k", "value": "AA=="})).is_err(), "two formats only");
        assert!(validate("nothing", &json!({})).is_err());
    }
}
