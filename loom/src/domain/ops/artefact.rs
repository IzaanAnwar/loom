//! Artefacts: a screenshot or a doc attached to an item or a message, kept by loom next to its database
//! (`artefacts/<sha256>.<ext>`, content-addressed) and named by its `artefact.added` event (`A-<seq>`). Text is
//! scrubbed the way the mistake history scrubs tool output (a line that looks like a credential is withheld), so a
//! file can't carry what a message may not; binary files other than images can't be checked and are refused.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{Ctx, emit, mistake, msg, need_work};
use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::model::Event;
use crate::error::{Error, Result};
use crate::store::{EventQuery, Reader, Tx};

pub const MAX_BYTES: usize = 10 * 1024 * 1024;
const IMAGES: &[(&str, &str)] = &[
    ("png", "image/png"),
    ("jpg", "image/jpeg"),
    ("jpeg", "image/jpeg"),
    ("gif", "image/gif"),
    ("webp", "image/webp"),
];
const TEXT: &[&str] = &["md", "txt", "log", "json", "jsonl", "csv", "yaml", "yml", "toml", "diff", "patch", "sql"];

/// A file as loom keeps it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stored {
    pub sha256: String,
    pub ext: String,
    pub mime: String,
    pub bytes: usize,
    /// Lines withheld because they looked like a credential (text only).
    pub withheld: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Artefact {
    pub id: String,
    pub name: String,
    #[serde(flatten)]
    pub stored: Stored,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work: Option<String>,
    /// The message it belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub msg: Option<String>,
    /// The owner task it belongs to (`D-n`): shown inside the task on the board.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub by: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by_handle: Option<String>,
    pub at: Ts,
}

impl Artefact {
    pub fn is_image(&self) -> bool {
        self.stored.mime.starts_with("image/")
    }
}

/// `<data dir>/artefacts`, beside the database.
pub fn dir(db_path: &Path) -> PathBuf {
    db_path.parent().unwrap_or(Path::new(".")).join("artefacts")
}

pub fn file(dir: &Path, s: &Stored) -> PathBuf {
    dir.join(format!("{}.{}", s.sha256, s.ext))
}

/// A file name loom gives what it keeps: `<sha256 hex>.<an allowed extension>`, nothing else.
pub fn is_kept_name(name: &str) -> bool {
    let Some((hash, ext)) = name.split_once('.') else { return false };
    hash.len() == 64
        && hash.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        && (IMAGES.iter().any(|(e, _)| *e == ext) || TEXT.contains(&ext))
}

fn kind_of(name: &str) -> Result<(String, &'static str, bool)> {
    let ext = Path::new(name).extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    if let Some((_, mime)) = IMAGES.iter().find(|(e, _)| *e == ext) {
        return Ok((ext, mime, false));
    }
    if TEXT.contains(&ext.as_str()) {
        return Ok((ext, "text/plain; charset=utf-8", true));
    }
    Err(Error::usage(format!(
        "loom keeps images ({}) and text files ({}); it checks text for credentials and can't check other files, so \
         {name:?} isn't attached",
        IMAGES.iter().map(|(e, _)| *e).collect::<Vec<_>>().join(", "),
        TEXT.join(", ")
    )))
}

/// An image's first bytes match its extension, so nothing else is kept under an image's name.
fn looks_like(ext: &str, b: &[u8]) -> bool {
    match ext {
        "png" => b.starts_with(b"\x89PNG\r\n\x1a\n"),
        "jpg" | "jpeg" => b.starts_with(&[0xff, 0xd8, 0xff]),
        "gif" => b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a"),
        "webp" => b.len() >= 12 && &b[..4] == b"RIFF" && &b[8..12] == b"WEBP",
        _ => false,
    }
}

/// A file `store` kept, named by its hash and extension (what an upload hands back): it must be there, a regular
/// file, under the size cap.
pub fn kept(dir: &Path, sha256: &str, ext: &str) -> Result<Stored> {
    let name = format!("{sha256}.{ext}");
    if !is_kept_name(&name) {
        return Err(Error::usage(format!("{name:?} is not a file loom keeps")));
    }
    let (_, mime, _) = kind_of(&name)?;
    let path = dir.join(&name);
    let meta = std::fs::symlink_metadata(&path).map_err(|_| Error::not_found("uploaded file", &name))?;
    if !meta.is_file() || meta.len() as usize > MAX_BYTES {
        return Err(Error::refused(format!("{name:?} is not a regular file under the size cap")));
    }
    Ok(Stored {
        sha256: sha256.to_string(),
        ext: ext.to_string(),
        mime: mime.to_string(),
        bytes: meta.len() as usize,
        withheld: 0,
    })
}

/// Writes `content` (scrubbed when it is text) under `dir`; the same content is stored once.
pub fn store(dir: &Path, name: &str, content: &[u8]) -> Result<Stored> {
    if content.is_empty() {
        return Err(Error::usage(format!("{name:?} is empty")));
    }
    if content.len() > MAX_BYTES {
        return Err(Error::usage(format!("{name:?} is over {} MB", MAX_BYTES / (1024 * 1024))));
    }
    let (ext, mime, is_text) = kind_of(name)?;
    if !is_text && !looks_like(&ext, content) {
        return Err(Error::usage(format!("{name:?} isn't a {ext} image")));
    }
    let (bytes, withheld) = if is_text {
        let text = std::str::from_utf8(content).map_err(|_| Error::usage(format!("{name:?} isn't UTF-8 text")))?;
        let scrubbed = mistake::scrub(text, usize::MAX);
        let withheld = scrubbed.lines().filter(|l| l.starts_with("[withheld: looks like")).count();
        (scrubbed.into_bytes(), withheld)
    } else {
        (content.to_vec(), 0)
    };
    let sha256 = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect::<String>();
    let stored = Stored { sha256, ext, mime: mime.to_string(), bytes: bytes.len(), withheld };
    std::fs::create_dir_all(dir)?;
    let path = file(dir, &stored);
    if !path.exists() {
        let tmp = path.with_extension("part");
        std::fs::write(&tmp, &bytes)?;
        std::fs::rename(&tmp, &path)?;
    }
    Ok(stored)
}

fn artefact_of(e: &Event) -> Option<Artefact> {
    let s = |k: &str| e.data.get(k).and_then(Value::as_str).map(str::to_string);
    Some(Artefact {
        id: format!("A-{}", e.seq),
        name: s("name")?,
        stored: serde_json::from_value(e.data.get("stored")?.clone()).ok()?,
        work: e.work_id.clone(),
        msg: s("msg"),
        decision: e.decision_id.clone(),
        note: s("note"),
        by: e.actor_id.clone(),
        by_handle: s("by_handle"),
        at: e.ts,
    })
}

/// What an artefact is attached to: an item, a message (whose item it takes) and an owner task.
#[derive(Clone, Copy, Debug, Default)]
pub struct On<'a> {
    pub work: Option<&'a str>,
    pub msg: Option<&'a str>,
    pub decision: Option<&'a str>,
    /// The desk thread it is sent on (a session id or `all`): only those who read that thread read the file.
    pub desk: Option<&'a str>,
}

pub fn record(
    tx: &mut dyn Tx,
    ctx: &Ctx,
    name: &str,
    stored: &Stored,
    on: &On,
    note: Option<&str>,
) -> Result<Artefact> {
    let On { work, msg: message, decision, desk } = *on;
    let mut desk = desk.map(str::to_string);
    let mut work = match work {
        Some(w) => Some(need_work(&*tx, w)?.id),
        None => None,
    };
    let message = match message {
        Some(m) => {
            // Only to a message the caller may read; a file on a desk message is on that desk too.
            let mut memo = super::desk::Memo::default();
            let orig = super::room::readable(&*tx, ctx, m, &mut memo)?;
            desk = desk.or(super::desk::classify(&*tx, ctx.cfg, &orig, &mut memo)?);
            work = work.or(orig.work_id.clone());
            Some(format!("M-{}", orig.seq))
        }
        None => None,
    };
    let note = note.map(str::trim).filter(|n| !n.is_empty());
    if let Some(n) = note
        && let Some(what) = crate::domain::mask::credential_in(n)
    {
        return Err(Error::refused(format!("the note looks like it carries a credential ({what})")));
    }
    let by_handle = match msg::me(&*tx, ctx)? {
        Some(m) => Some(msg::handle(&*tx, &m)?),
        None => None,
    };
    let name: String = Path::new(name).file_name().and_then(|n| n.to_str()).unwrap_or(name).chars().take(120).collect();
    let mut ev = ctx.event(ty::ARTEFACT_ADDED).work(work.as_deref()).subject(name.clone());
    if let Some(d) = decision {
        ev = ev.decision(d);
    }
    let ev = ev.data(json!({
        "name": name, "stored": stored, "msg": message, "note": note, "by_handle": by_handle, "desk": desk,
    }));
    let e = emit(tx, ctx, ev)?.ok_or_else(|| Error::internal("artefact.added was dropped"))?;
    artefact_of(&e).ok_or_else(|| Error::internal("artefact.added unreadable"))
}

/// Artefacts, oldest first: all, or one item's.
pub fn list(r: &dyn Reader, work: Option<&str>) -> Result<Vec<Artefact>> {
    let q =
        EventQuery { kinds: vec![ty::ARTEFACT_ADDED.into()], work_id: work.map(str::to_string), ..Default::default() };
    Ok(r.events(&q)?.iter().filter_map(artefact_of).collect())
}

/// A task's attachments, in the order they were attached.
pub fn of_decision(r: &dyn Reader, decision: &str) -> Result<Vec<Artefact>> {
    let q = EventQuery {
        kinds: vec![ty::ARTEFACT_ADDED.into()],
        decision_id: Some(decision.to_string()),
        ..Default::default()
    };
    Ok(r.events(&q)?.iter().filter_map(artefact_of).collect())
}

pub fn get(r: &dyn Reader, id: &str) -> Result<Artefact> {
    let seq = id
        .trim()
        .strip_prefix("A-")
        .or_else(|| id.trim().strip_prefix("a-"))
        .and_then(|n| n.parse::<i64>().ok())
        .ok_or_else(|| Error::usage(format!("{id:?} is not an artefact id (A-n)")))?;
    r.event(seq)?
        .filter(|e| e.kind == ty::ARTEFACT_ADDED)
        .and_then(|e| artefact_of(&e))
        .ok_or_else(|| Error::not_found("artefact", id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_scrubbed_images_kept_other_files_refused() {
        let dir = std::env::temp_dir().join(format!("loom-artefact-{}", std::process::id()));
        let doc = "QA login: see 1Password\npassword: hunter2Xq9!vL7#pR\nok\n";
        let s = store(&dir, "notes.md", doc.as_bytes()).unwrap();
        let kept = std::fs::read_to_string(file(&dir, &s)).unwrap();
        assert_eq!(s.withheld, 1, "{kept}");
        assert!(!kept.contains("hunter2"), "{kept}");
        assert!(kept.contains("QA login: see 1Password"));
        let png = store(&dir, "shot.PNG", b"\x89PNG\r\n\x1a\nxx").unwrap();
        assert_eq!((png.mime.as_str(), png.withheld), ("image/png", 0));
        assert_eq!(store(&dir, "again.png", b"\x89PNG\r\n\x1a\nxx").unwrap().sha256, png.sha256, "stored once");
        assert!(store(&dir, "blob.pdf", b"%PDF").is_err());
        assert!(store(&dir, "page.png", b"<html><script>x</script>").is_err(), "an image's bytes must be one");
        assert_eq!(super::kept(&dir, &png.sha256, "png").unwrap().bytes, png.bytes);
        assert!(super::kept(&dir, &png.sha256, "sh").is_err());
        assert!(super::kept(&dir, "../serve", "png").is_err());
        assert!(super::kept(&dir, &"0".repeat(64), "png").is_err(), "never uploaded");
        assert!(store(&dir, "key.bin", b"x").is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
