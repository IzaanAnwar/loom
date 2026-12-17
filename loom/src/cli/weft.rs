//! `loom weft`: Weft 1's plumbing on the command line (CER-859 A0): the record bytes and ids of a submission, the
//! op registry with where each op is folded, ref parsing, schema validation, and this device's weft cache and
//! outbox. And the stubs of spec §10.2's verbs (`loom ask`, `loom fact`, `loom wait`, ...): each takes its
//! arguments and answers, with exit 1, which package builds it, so the command surface is fixed before the lanes
//! fill it in.

use std::io::Read as _;
use std::path::PathBuf;

use clap::{Args, Subcommand};
use serde_json::{Value, json};

use crate::cli::app::{App, Out};
use crate::error::{Error, ErrorCode, Result};
use crate::weft::fold::{self, Route};
use crate::weft::{id, jcs, refs, registry, schema};

#[derive(Debug, Subcommand)]
pub enum WeftCmd {
    /// A submission's canonical bytes, `cid` and `rid` (from a file, or `-` for stdin).
    Id { file: PathBuf },
    /// The op registry: each op's authors, uv need, and the fold that judges it or the package that builds it.
    Ops,
    /// Parse a `weft:` ref.
    Ref { text: String },
    /// The schemas (`loom weft schema`), or validate a JSON file against one: `loom weft schema submission sub.json`.
    Schema { name: Option<String>, file: Option<PathBuf> },
    /// This device's weft cache: every object, or one type's (`--type ask`).
    Cache {
        #[arg(long = "type")]
        ty: Option<String>,
    },
    /// Ops made here that the hub hasn't judged yet, for a space.
    Outbox { space: String },
}

fn read_json(file: &PathBuf) -> Result<Value> {
    let mut text = String::new();
    if file.as_os_str() == "-" {
        std::io::stdin().read_to_string(&mut text).map_err(|e| Error::usage(format!("stdin: {e}")))?;
    } else {
        text = std::fs::read_to_string(file).map_err(|e| Error::usage(format!("{}: {e}", file.display())))?;
    }
    serde_json::from_str(&text).map_err(|e| Error::usage(format!("{}: not JSON: {e}", file.display())))
}

/// Runs a `loom weft` command that needs no database.
pub fn run_offline(cmd: &WeftCmd) -> Option<Result<Out>> {
    Some(match cmd {
        WeftCmd::Id { file } => id_of(file),
        WeftCmd::Ops => Ok(ops()),
        WeftCmd::Ref { text } => parse_ref(text),
        WeftCmd::Schema { name, file } => schemas(name.as_deref(), file.as_ref()),
        WeftCmd::Cache { .. } | WeftCmd::Outbox { .. } => return None,
    })
}

pub fn run(app: &mut App, cmd: WeftCmd) -> Result<Out> {
    if let Some(out) = run_offline(&cmd) {
        return out;
    }
    match cmd {
        WeftCmd::Cache { ty } => {
            let rows = app.read(|r, _| r.weft_objects(ty.as_deref()))?;
            let json: Vec<Value> = rows
                .iter()
                .map(|o| json!({"obj": o.obj, "type": o.ty, "head": o.head, "hub_seq": o.hub_seq, "legacy": o.legacy, "state": o.state}))
                .collect();
            let text = if rows.is_empty() {
                "The weft cache is empty: nothing delivered yet, and no older decision read through an alias.".to_string()
            } else {
                rows.iter()
                    .map(|o| {
                        let state = o.state.get("state").and_then(Value::as_str).unwrap_or("-");
                        let mark = if o.legacy { " (from an older decision)" } else { "" };
                        format!("{}  {}  {state}{mark}", o.obj, o.ty)
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            Out::new(&json, text)
        }
        WeftCmd::Outbox { space } => {
            let subs = app.read(|r, _| r.weft_outbox(&space))?;
            let text = if subs.is_empty() {
                format!("Nothing waits for the hub in {space}.")
            } else {
                subs.iter()
                    .map(|s| format!("{} #{} {} {}", s["author"]["device"].as_str().unwrap_or("?"), s["author_seq"], s["op"].as_str().unwrap_or("?"), s["obj"].as_str().unwrap_or("?")))
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            Out::new(&subs, text)
        }
        _ => Err(Error::internal("handled offline")),
    }
}

fn id_of(file: &PathBuf) -> Result<Out> {
    let sub = read_json(file)?;
    let bad = |e: id::IdError| Error::usage(format!("not a weft submission: {e:?}"));
    let cid = id::cid(&sub).map_err(bad)?;
    let rid = id::rid(&sub).map_err(bad)?;
    let canonical = jcs::canonical_string(&sub).map_err(|e| Error::usage(format!("no canonical form: {e:?}")))?;
    let stated = sub.get("cid").and_then(Value::as_str);
    let matches = stated.is_none_or(|c| c == cid);
    let mut text = format!("cid {cid}\nrid {rid}");
    if !matches {
        text.push_str(&format!("\nthe submission says cid {}: it doesn't match its bytes", stated.unwrap_or_default()));
    }
    let out = Out::new(&json!({"cid": cid, "rid": rid, "jcs": canonical, "cid_matches": matches}), text)?;
    Ok(if matches { out } else { out.exit(2) })
}

fn ops() -> Out {
    let rows: Vec<Value> = registry::REGISTRY
        .iter()
        .map(|e| {
            let (judged, package) = match fold::route(e.op) {
                Some(Route::Pending(p)) => (false, Some(p)),
                _ => (true, None),
            };
            json!({"op": e.op, "authors": e.authors.iter().map(|k| format!("{k:?}").to_lowercase()).collect::<Vec<_>>(),
                   "uv": format!("{:?}", e.uv).to_lowercase(), "writer_only": e.writer_only, "since": e.since,
                   "judged": judged, "package": package})
        })
        .collect();
    let judged = rows.iter().filter(|r| r["judged"] == true).count();
    let mut text = format!("{} weft/1 ops; this node judges {judged}.\n", rows.len());
    for r in &rows {
        let by = if r["judged"] == true { "judged".to_string() } else { format!("lands with {}", r["package"].as_str().unwrap_or("?")) };
        text.push_str(&format!("{:<22} {:<10} {}\n", r["op"].as_str().unwrap_or_default(), r["uv"].as_str().unwrap_or_default(), by));
    }
    Out { json: Value::Array(rows), text: text.trim_end().to_string(), exit: 0, raw: false }
}

fn parse_ref(text: &str) -> Result<Out> {
    let r = refs::Ref::parse(text).map_err(|e| Error::usage(format!("not a weft ref ({e:?}): {text}")))?;
    let json = json!({"type": r.ty, "id": r.id, "version": r.version, "rid": r.rid, "query": r.query, "pinned": r.pinned()});
    let pin = if r.pinned() { "pinned" } else { "current" };
    Out::new(&json, format!("{} {} ({pin})", r.ty, r.id))
}

fn schemas(name: Option<&str>, file: Option<&PathBuf>) -> Result<Out> {
    let Some(name) = name else {
        let names = schema::names();
        return Out::new(&names, names.join("\n"));
    };
    let Some(file) = file else {
        let s = schema::get(name).ok_or_else(|| Error::not_found("schema", name))?;
        return Out::new(&s, serde_json::to_string_pretty(&s)?);
    };
    let value = read_json(file)?;
    match schema::validate(name, &value) {
        Ok(()) => Out::new(&json!({"valid": true}), format!("{} is a valid {name}", file.display())),
        Err(errors) => Ok(Out::new(&json!({"valid": false, "errors": errors}), errors.join("\n"))?.exit(2)),
    }
}

/// The arguments of a §10.2 verb whose package isn't built yet: whatever was typed, kept for the answer.
#[derive(Debug, Args)]
pub struct Stub {
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    pub args: Vec<String>,
}

/// A §10.2 verb's answer until its package lands: which package builds it and which ops it will write.
pub fn not_built(verb: &str, args: &Stub) -> Result<Out> {
    let (package, ops): (&str, &[&str]) = match verb {
        "ask" => ("A2", &["ask.open", "ask.reword", "ask.relay", "ask.interpret", "ask.close", "ask.withdraw"]),
        "ruling" => ("A3", &["ruling.propose", "ruling.confirm", "ruling.amend", "ruling.retire", "ruling.supersede"]),
        "fact" | "probe" => ("A3", &["fact.assert", "fact.watch", "probe.publish", "probe.evaluate"]),
        "wait" => ("A1", &["wait.arm", "wait.cancel"]),
        "promise" => ("B3", &["promise.draft", "promise.freeze", "promise.check", "promise.accept"]),
        "dissent" => ("A4", &["dissent.raise", "dissent.check", "dissent.settle", "dissent.withdraw"]),
        "slice" | "bet" => ("C6", &["slice.add", "bet.propose", "bet.accept", "bet.close"]),
        "send" | "reply" | "readback" | "accept" => ("C5", &["msg.send", "msg.reply", "msg.readback", "msg.accept"]),
        "presence" | "who" => ("C5", &["presence.set"]),
        "diff" | "snapshot" | "resolve" | "mcp" => ("A5", &[]),
        "device" | "node" => ("C1", &["device.enroll", "device.revoke"]),
        "approve" => ("D2", &["approval.give"]),
        _ => ("unknown", &[]),
    };
    let message = format!(
        "`loom {verb}` is Weft's (spec §10.2) and lands with package {package} of CER-859; nothing was written. \
         `loom weft ops` lists what this node judges today."
    );
    Err(Error::new(ErrorCode::Unimplemented, message)
        .with_details(json!({"verb": verb, "package": package, "ops": ops, "args": args.args})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_verb_not_built_names_its_package_and_writes_nothing() {
        let Err(e) = not_built("wait", &Stub { args: vec!["arm".into(), "--item".into(), "ENG-1".into()] }) else {
            panic!("a stub never succeeds")
        };
        assert_eq!((e.code, e.exit), (ErrorCode::Unimplemented, 1));
        assert_eq!(e.details["package"], "A1");
        assert_eq!(e.details["args"], json!(["arm", "--item", "ENG-1"]));
        assert!(e.message.contains("nothing was written"));
        for verb in ["ask", "ruling", "fact", "probe", "wait", "promise", "dissent", "slice", "bet", "send", "reply",
                     "readback", "accept", "presence", "who", "diff", "snapshot", "resolve", "mcp", "device", "node",
                     "approve"] {
            let Err(e) = not_built(verb, &Stub { args: vec![] }) else { panic!("{verb}") };
            assert_ne!(e.details["package"], "unknown", "{verb}");
        }
    }
}
