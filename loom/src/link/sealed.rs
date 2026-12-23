//! Secrets and files between people, end to end (`domain::team::sealed`). A send is the owner's, from a
//! terminal or the board: it seals one copy for each of the recipient's linked laptops that takes the kind and hands
//! them to the hub. What arrives reaches the PERSON: the link pass lists it (label, sender, size; never a value) and
//! tells the owner; only the owner opens it, once, and the hub deletes every copy as it hands one out. No agent is
//! ever given one; the owner passes a secret to a session the usual way (`loom room secret --for`). This laptop's
//! record keeps who sent what label to whom and when, never the value.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::HttpTransport;
use crate::cli::app::App;
use crate::clock::Ts;
use crate::domain::model::Source;
use crate::domain::ops::{self, Ctx, emit};
use crate::domain::team::sealed::{self as e2e, Boxed, KeyMark, LaptopKey, Payload, SealedKind};
use crate::error::{Error, Result};
use crate::hub::model::{LaptopKey as HubKey, SealedCopy, SealedWaiting};
use crate::store::{Db, EventQuery, Reader, Store as _, Tx};

pub const SENT: &str = "team.sealed.sent";
pub const ARRIVED: &str = "team.sealed.arrived";
pub const OPENED: &str = "team.sealed.opened";
/// Gone without being opened here: taken on another of the person's laptops, or expired.
pub const GONE: &str = "team.sealed.gone";
/// A send that failed part way; its stored copies were withdrawn (or say why not).
pub const FAILED: &str = "team.sealed.failed";

impl HttpTransport {
    pub fn put_key(&self, public_key: &str, secrets: bool, files: bool, attachments: bool) -> Result<()> {
        let body = json!({"public_key": public_key, "secrets": secrets, "files": files, "attachments": attachments});
        self.call("PUT", "/hub/v1/key", Some(&body))?;
        Ok(())
    }

    pub fn keys(&self, person: &str) -> Result<Vec<HubKey>> {
        Ok(serde_json::from_value(self.call("GET", &format!("/hub/v1/keys/{person}"), None)?)?)
    }

    pub(crate) fn send_copy(&self, body: &Value) -> Result<()> {
        self.call("POST", "/hub/v1/sealed", Some(body))?;
        Ok(())
    }

    /// Withdraws a send this laptop's person made: every copy still on the hub goes.
    pub(crate) fn withdraw(&self, id: &str) -> Result<()> {
        self.call("DELETE", &format!("/hub/v1/sealed/{id}"), None)?;
        Ok(())
    }

    pub fn waiting(&self) -> Result<Vec<SealedWaiting>> {
        Ok(serde_json::from_value(self.call("GET", "/hub/v1/sealed", None)?)?)
    }

    pub(crate) fn take(&self, id: &str) -> Result<SealedCopy> {
        Ok(serde_json::from_value(self.call("POST", &format!("/hub/v1/sealed/{id}/take"), Some(&json!({})))?)?)
    }
}

/// Set once this database's team key is in the system's store: from then on a store that can't be used is an error
/// to fix, never a reason to make a second key in a file.
const KEY_IN_STORE: &str = "team.key_in_store";

pub(crate) fn key(app: &mut App) -> Result<LaptopKey> {
    let store = app.secret_store()?;
    let path = app.db.path().to_path_buf();
    LaptopKey::load_or_create(store, &path, &mut Marked(&mut app.db))
}

/// The database's `KEY_IN_STORE` row.
pub(crate) struct Marked<'a>(pub(crate) &'a mut Db);

impl KeyMark for Marked<'_> {
    fn is_set(&mut self) -> Result<bool> {
        Ok(self.0.read(|r| r.meta(KEY_IN_STORE))?.is_some())
    }

    fn set(&mut self) -> Result<()> {
        self.0.write(|tx| tx.set_meta(KEY_IN_STORE, "1"))
    }
}

/// What this laptop takes now, by its owner's switches.
fn takes(r: &dyn Reader, cfg: &crate::config::Config) -> Result<(bool, bool)> {
    Ok((ops::settings::flag(r, cfg, "team.secrets")?, ops::settings::flag(r, cfg, "team.files")?))
}

/// Registers this laptop's public key and switches with the hub (every link pass, and before a send).
pub fn register(app: &mut App, hub: &HttpTransport) -> Result<()> {
    let k = key(app)?;
    let cfg = app.cfg.clone();
    let (secrets, files) = app.read(|r, _| takes(r, &cfg))?;
    let attachments = app.read(|r, _| ops::settings::flag(r, &cfg, super::attach::ATTACHMENTS))?;
    hub.put_key(&k.public_hex(), secrets, files, attachments)
}

/// Only the person at this laptop: a human at the terminal (proven) or on the board, never an agent, whatever
/// access it has.
pub(crate) fn person_only(ctx: &Ctx, what: &str) -> Result<()> {
    if !ctx.is_human() {
        return Err(Error::refused(format!(
            "{what} is for the person, never an agent: the owner runs it in a terminal or on the board"
        )));
    }
    ctx.prove_owner_for(crate::owner::Act::Secret, what)
}

/// One send as this laptop's record keeps it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Sent {
    pub id: String,
    pub kind: SealedKind,
    pub label: String,
    pub to: String,
    /// How many of their laptops got a copy.
    pub laptops: usize,
    pub size: usize,
}

/// Seals `bytes` for every linked laptop of teammate `to` that takes `kind`, and hands the copies to the hub.
pub fn send(
    app: &mut App,
    source: Source,
    kind: SealedKind,
    to: &str,
    label: &str,
    name: Option<&str>,
    bytes: Vec<u8>,
) -> Result<Sent> {
    let label = e2e::check_label(label)?;
    let to = app.write(source, |tx, ctx| {
        person_only(ctx, &format!("sending a {}", kind.as_str()))?;
        ops::settings::need_flag(&*tx, ctx.cfg, kind.setting(), &format!("sending a {}", kind.as_str()))?;
        ops::team::teammate(ctx.cfg, to)
            .filter(|a| a.session.is_none())
            .map(|a| a.person)
            .ok_or_else(|| Error::usage(format!("{to:?} is not a [team] member: a {} goes to a person", kind.as_str())))
    })?;
    if bytes.is_empty() {
        return Err(Error::usage(format!("an empty {} sends nothing", kind.as_str())));
    }
    if bytes.len() > kind.max_bytes() {
        return Err(Error::usage(format!("a {} is at most {} bytes", kind.as_str(), kind.max_bytes())));
    }
    let hub = super::need_hub(app)?;
    register(app, &hub)?;
    let all = hub.keys(&to)?;
    let takes = |k: &HubKey| match kind {
        SealedKind::Secret => k.secrets,
        SealedKind::File => k.files,
        SealedKind::Attachment => k.attachments,
    };
    let pinned = app.write(source, |tx, ctx| super::pins::trusted(tx, ctx, &to, &all))?;
    let open: Vec<&HubKey> = pinned.iter().filter(|k| takes(k)).take(e2e::MAX_LAPTOPS).collect();
    if open.is_empty() {
        return Err(Error::refused(if all.is_empty() {
            format!("{to} has no linked laptop with a key yet: nothing was sent")
        } else if !all.iter().any(|k| takes(k)) {
            format!("{to} has switched {}s off ({} = off): nothing was sent", kind.as_str(), kind.setting())
        } else {
            format!(
                "{to}'s laptops that take it are new and not trusted yet: compare their fingerprints with {to} \
                 (`loom team keys`), then `loom team trust {to}`; nothing was sent"
            )
        }));
    }
    let k = key(app)?;
    let name = name.and_then(e2e::clean_name);
    let payload = Payload { kind, label: label.clone(), name: name.clone(), session: None, bytes };
    let now = app.clock.now();
    let id = ops::new_id(now);
    for (n, dest) in open.iter().enumerate() {
        let stored = k.seal(&dest.public_key, &payload).and_then(|Boxed { nonce, ciphertext }| {
            hub.send_copy(&json!({
                "send_id": id, "kind": kind, "to_person": to, "to_token": dest.token_id, "label": label,
                "name": name, "size": payload.bytes.len(), "nonce": nonce, "ciphertext": ciphertext,
            }))
        });
        if let Err(e) = stored {
            // A send reaches all of the person's laptops or none: copies already stored are withdrawn.
            let withdrawn = n == 0 || hub.withdraw(&id).is_ok();
            let data = json!({"id": id, "kind": kind, "label": label, "to": to, "stored": n, "withdrawn": withdrawn});
            app.write(source, |tx, ctx| {
                emit(tx, ctx, ctx.event(FAILED).subject(id.clone()).data(data))?;
                Ok(())
            })?;
            let left = if withdrawn {
                String::new()
            } else {
                format!("; {n} copy(ies) stay on the hub until they expire in 24h")
            };
            return Err(Error::new(e.code, format!("{}: nothing was sent{left}", e.message)));
        }
    }
    let sent = Sent { id: id.clone(), kind, label, to, laptops: open.len(), size: payload.bytes.len() };
    app.write(source, |tx, ctx| {
        emit(tx, ctx, ctx.event(SENT).subject(id.clone()).data(serde_json::to_value(&sent)?))?;
        Ok(())
    })?;
    Ok(sent)
}

/// One send waiting for the person here, as the board and `loom room secret list` show it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Waiting {
    pub id: String,
    pub kind: SealedKind,
    pub label: String,
    pub from: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub size: i64,
    pub at: Ts,
    pub expires_at: Ts,
}

/// The link pass: register the key, then record what waits on the hub for this laptop and tell the owner once.
pub fn step(app: &mut App, hub: &HttpTransport) -> Result<usize> {
    register(app, hub)?;
    let rows = hub.waiting()?;
    app.write(Source::Sync, |tx, ctx| arrived(tx, ctx, &rows))
}

/// Records the sends from `[team]` members that this laptop takes now; returns how many were new.
pub fn arrived(tx: &mut dyn Tx, ctx: &Ctx, rows: &[SealedWaiting]) -> Result<usize> {
    let (secrets, files) = takes(&*tx, ctx.cfg)?;
    let mut new = 0;
    for r in rows {
        let kind = match r.kind.as_str() {
            "secret" if secrets => SealedKind::Secret,
            "file" if files => SealedKind::File,
            _ => continue,
        };
        if ops::team::teammate(ctx.cfg, &r.from_person).is_none() || e2e::check_label(&r.label).is_err() {
            continue;
        }
        let w = Waiting {
            id: r.send_id.clone(),
            kind,
            label: r.label.clone(),
            from: r.from_person.clone(),
            name: r.name.as_deref().and_then(e2e::clean_name),
            size: r.size,
            at: r.created_at,
            expires_at: r.expires_at,
        };
        let ev = ctx.event(ARRIVED).subject(w.id.clone()).data(serde_json::to_value(&w)?);
        if emit(tx, ctx, ev.dedupe(format!("team.sealed:{}", w.id)))?.is_none() {
            continue;
        }
        new += 1;
        let how = match kind {
            SealedKind::Secret => format!("`loom room secret show {}`", w.id),
            SealedKind::File | SealedKind::Attachment => format!("`loom room file get {}`", w.id),
        };
        ops::team::tell_owner(
            tx,
            ctx,
            &format!(
                "{} sent you a {} \"{}\", end-to-end encrypted; only you open it, once: {how} or the board's Team \
                 page (it expires at {})",
                w.from,
                kind.as_str(),
                w.label,
                w.expires_at
            ),
        )?;
    }
    Ok(new)
}

/// What waits for the person here: arrived, not opened or gone, not expired.
pub fn waiting(r: &dyn Reader, now: Ts) -> Result<Vec<Waiting>> {
    let done: std::collections::BTreeSet<String> = r
        .events(&EventQuery { kinds: vec![OPENED.into(), GONE.into()], ..Default::default() })?
        .into_iter()
        .filter_map(|e| e.subject)
        .collect();
    Ok(r.events(&EventQuery { kinds: vec![ARRIVED.into()], ..Default::default() })?
        .into_iter()
        .filter(|e| e.subject.as_ref().is_none_or(|s| !done.contains(s)))
        .filter_map(|e| serde_json::from_value::<Waiting>(e.data).ok())
        .filter(|w| w.expires_at > now)
        .collect())
}

/// A send opened here: its value or file is the caller's to show once and never keep.
#[derive(Clone, Debug, PartialEq)]
pub struct Opened {
    pub waiting: Waiting,
    pub name: Option<String>,
    pub bytes: Vec<u8>,
}

/// The send `id` waiting for the person here. A caller that opens only one kind checks it on this, before `take`.
pub fn find(r: &dyn Reader, now: Ts, id: &str) -> Result<Waiting> {
    waiting(r, now)?
        .into_iter()
        .find(|w| w.id == id.trim())
        .ok_or_else(|| Error::not_found("secret or file waiting for you", id))
}

/// The person opens one send: the hub hands out this laptop's copy and deletes every copy; it is opened with this
/// laptop's key and checked against what the hub said it was. Whatever opening needs is made sure of before the hub
/// is asked, so a send that can't be opened now stays there.
pub fn take(app: &mut App, source: Source, id: &str) -> Result<Opened> {
    let now = app.clock.now();
    let (w, me) = app.write(source, |tx, ctx| {
        person_only(ctx, "opening a teammate's secret or file")?;
        let w = find(&*tx, now, id)?;
        ops::settings::need_flag(&*tx, ctx.cfg, w.kind.setting(), &format!("receiving a {}", w.kind.as_str()))?;
        Ok((w, super::linked(&*tx)?.map(|l| l.person).unwrap_or_default()))
    })?;
    let hub = super::need_hub(app)?;
    let key = key(app)?;
    if !hub.keys(&me)?.iter().any(|k| k.public_key == key.public_hex()) {
        return Err(Error::refused(
            "this laptop's team key is not the one the hub has for it, so it can't open what was sealed for that one. \
             It still waits: open it on another of your laptops, or ask for it again after `loom link sync`",
        ));
    }
    if app.read(|r, _| super::pins::pins(r, Some(&w.from)))?.is_empty() {
        let keys = hub.keys(&w.from)?;
        app.write(source, |tx, ctx| super::pins::trusted(tx, ctx, &w.from, &keys).map(|_| ()))?;
    }
    let copy = match hub.take(&w.id) {
        Ok(c) => c,
        Err(e) if e.code == crate::error::ErrorCode::Usage => {
            app.write(source, |tx, ctx| {
                emit(tx, ctx, ctx.event(GONE).subject(w.id.clone()).data(json!({"why": e.message})))?;
                Ok(())
            })?;
            return Err(e);
        }
        Err(e) => return Err(e),
    };
    if !app.read(|r, _| super::pins::is_trusted(r, &w.from, &copy.from_key))? {
        return Err(Error::refused(format!(
            "it was sealed by a key that is not one of {}'s trusted laptops ({}); it was not shown. Compare with {} \
             (`loom team keys`) before trusting anything",
            w.from,
            super::pins::fingerprint(&copy.from_key),
            w.from
        )));
    }
    let p =
        key.open(&copy.from_key, &Boxed { nonce: copy.nonce.clone(), ciphertext: copy.ciphertext.clone() })?;
    let name = p.name.as_deref().and_then(e2e::clean_name);
    if p.kind.as_str() != copy.kind
        || p.label != copy.label
        || copy.from_person != w.from
        || p.kind != w.kind
        || name != copy.name.as_deref().and_then(e2e::clean_name)
    {
        return Err(Error::refused("the copy doesn't match what the hub said was sent; it was not shown"));
    }
    app.write(source, |tx, ctx| {
        let data = json!({"id": w.id, "kind": w.kind, "label": w.label, "from": w.from});
        emit(tx, ctx, ctx.event(OPENED).subject(w.id.clone()).data(data))?;
        Ok(())
    })?;
    Ok(Opened { waiting: w, name, bytes: p.bytes })
}

/// `take` of a file into `dir`, 0600, under the name it was sealed with; the path. It is written under a name of its own
/// first, made before the hub is asked: one that can't be saved there stays on the hub, and only that file is ever
/// removed, whatever appears in `dir` while the person answers a prompt.
pub fn take_into(
    app: &mut App,
    source: Source,
    w: &Waiting,
    dir: &std::path::Path,
) -> Result<(Opened, std::path::PathBuf)> {
    use std::io::Write;
    let listed = dir.join(file_name(w.name.as_deref(), &w.id));
    let unsaved = |e: &dyn std::fmt::Display| {
        Error::usage(format!("cannot write {}: {e}; it still waits for you", listed.display()))
    };
    if listed.symlink_metadata().is_ok() {
        return Err(unsaved(&"a file is already there"));
    }
    let part = dir.join(format!(".loom-{}.part", crate::server::random_hex(8)?));
    let mut f = crate::sys::open_private(std::fs::OpenOptions::new().write(true).create_new(true), &part)
        .map_err(|e| unsaved(&e))?;
    let saved = take(app, source, &w.id).and_then(|o| {
        f.write_all(&o.bytes)?;
        let path = publish(&part, dir, &file_name(o.name.as_deref(), &w.id), &o.bytes)?;
        Ok((o, path))
    });
    let _ = std::fs::remove_file(&part);
    saved
}

fn file_name(name: Option<&str>, id: &str) -> String {
    name.and_then(e2e::clean_name).unwrap_or_else(|| format!("{id}.bin"))
}

/// Gives the file at `part` its `name` in `dir`, never over another: the hub has deleted its copy by now, so a name
/// taken meanwhile gets a number (`report-1.txt`). A disk without hard links gets a new file with the same `bytes`.
fn publish(part: &std::path::Path, dir: &std::path::Path, name: &str, bytes: &[u8]) -> Result<std::path::PathBuf> {
    use std::io::{ErrorKind::AlreadyExists, Write};
    let (stem, ext) = name.rsplit_once('.').map_or((name, String::new()), |(s, e)| (s, format!(".{e}")));
    for n in 0..1000 {
        let path = dir.join(if n == 0 { name.to_string() } else { format!("{stem}-{n}{ext}") });
        let made = std::fs::hard_link(part, &path).or_else(|e| {
            if e.kind() == AlreadyExists {
                return Err(e);
            }
            crate::sys::open_private(std::fs::OpenOptions::new().write(true).create_new(true), &path)?.write_all(bytes)
        });
        match made {
            Ok(()) => return Ok(path),
            Err(e) if e.kind() == AlreadyExists => {}
            Err(e) => return Err(Error::usage(format!("cannot write {}: {e}", path.display()))),
        }
    }
    Err(Error::usage(format!("{} has too many files named {name}", dir.display())))
}
