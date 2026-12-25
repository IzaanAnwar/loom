//! Run and Apply asks: instead of asking the owner to paste a script or edit loom's config, an agent names the
//! script (`--run`) or the setting (`--apply key=value`), and the row's one button does it under his Touch ID. A
//! script runs only while its contents are those the agent asked with.

use serde_json::{Value, json};
use sha2::Digest;

use crate::domain::event::ty;
use crate::domain::model::DecisionState;
use crate::error::{Error, Result};
use crate::store::{EventQuery, Reader};

/// The operation a Run ask's button calls (`{id, sha256}`).
pub const RUN_OP: &str = "needs_you.run";
/// The operation an Apply ask's button calls (`{id}`).
pub const APPLY_OP: &str = "needs_you.apply";

/// A script named by `decide ask --run`: its full path and the hash of what it holds now.
pub fn script(path: &str) -> Result<Value> {
    let home = std::env::var("HOME").unwrap_or_default();
    let full = match path.strip_prefix("~/") {
        Some(rest) => std::path::Path::new(&home).join(rest),
        None => std::path::PathBuf::from(path),
    };
    if !full.is_absolute() || !full.is_file() {
        return Err(Error::usage(format!("--run names no script at a full path: {path}")));
    }
    let full = full.canonicalize().map_err(|e| Error::usage(format!("--run {path}: {e}")))?;
    Ok(json!({"path": full.display().to_string(), "sha256": sha256_of(&full)?}))
}

fn sha256_of(path: &std::path::Path) -> Result<String> {
    let bytes = std::fs::read(path).map_err(|e| Error::usage(format!("{}: {e}", path.display())))?;
    Ok(sha2::Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect())
}

/// What open decision `id` asks to run or apply (`run` or `apply` in its asked data), when it asks either.
pub fn asked(r: &dyn Reader, id: &str) -> Result<(Option<Value>, Option<Value>)> {
    let q = EventQuery {
        decision_id: Some(id.to_string()),
        kinds: vec![ty::DECISION_ASKED.into()],
        limit: Some(1),
        ..Default::default()
    };
    let e = r.events(&q)?.into_iter().next();
    let get = |k: &str| e.as_ref().and_then(|e| e.data.get(k)).filter(|v| v.is_object()).cloned();
    Ok((get("run"), get("apply")))
}

/// The script Run ask `id` runs and the words the owner confirms: refused unless it is open, asks a run, and the
/// script still holds what it held when asked, as the row showed it (`sha256`).
pub fn run_words(r: &dyn Reader, id: &str, sha256: &str) -> Result<(String, String)> {
    let d = r.decision(id)?.ok_or_else(|| Error::not_found("decision", id))?;
    if d.state != DecisionState::Open {
        return Err(Error::refused(format!("{id} is already {}", d.state)));
    }
    let (Some(run), _) = asked(r, id)? else {
        return Err(Error::refused(format!("{id} asks no script to run")));
    };
    let path = run["path"].as_str().unwrap_or_default().to_string();
    let asked_sha = run["sha256"].as_str().unwrap_or_default();
    let now_sha = sha256_of(std::path::Path::new(&path))?;
    if asked_sha != sha256 || now_sha != asked_sha {
        return Err(Error::refused(format!(
            "{path} changed since {id} asked to run it: ask again with its new contents"
        )));
    }
    Ok((format!("Run {path} ({}) for {id}: {}", &asked_sha[..12.min(asked_sha.len())], d.what), path))
}

/// The setting Apply ask `id` sets: its key and value.
pub fn apply_of(r: &dyn Reader, id: &str) -> Result<(String, String)> {
    let d = r.decision(id)?.ok_or_else(|| Error::not_found("decision", id))?;
    if d.state != DecisionState::Open {
        return Err(Error::refused(format!("{id} is already {}", d.state)));
    }
    let (_, Some(apply)) = asked(r, id)? else {
        return Err(Error::refused(format!("{id} asks no setting to apply")));
    };
    let text = |k: &str| apply[k].as_str().unwrap_or_default().to_string();
    Ok((text("key"), text("value")))
}
