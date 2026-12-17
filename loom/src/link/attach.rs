//! CER-632: non-secret attachments (logs, screenshots, diffs) from a session to a teammate's session, as data. The
//! file passes loom's artefact rules first (text or an image, at most 10 MB, credential-looking lines withheld) and
//! is sealed end to end like a file (`domain::team::sealed`), only to the teammate's pinned laptops (`pins`), the
//! target session inside the box. The receiving laptop takes it on its next link pass, checks the sender's key
//! against its pins and the box against the hub's row, keeps it as an artefact and hands it to that session (else
//! its orchestrator) as a teammate's data. Agents may send and receive these; secrets and files stay person-only.

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::HttpTransport;
use super::need_hub;
use super::sealed::{key, register};
use crate::cli::app::App;
use crate::domain::model::Source;
use crate::domain::ops::{self, artefact, msg};
use crate::domain::team::sealed::{self as e2e, Boxed, LaptopKey, Payload, SealedKind};
use crate::domain::team::{Address, TeamKind};
use crate::error::{Error, Result};
use crate::hub::model::SealedWaiting;

pub const ATTACHMENTS: &str = "team.attachments";
/// An attachment sent from here, one taken here, and one that arrived but could not be kept.
pub const SENT: &str = "team.attachment.sent";
pub const TAKEN: &str = "team.attachment.taken";
pub const UNREADABLE: &str = "team.attachment.unreadable";

/// One attachment as its sender's record keeps it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Attached {
    pub id: String,
    pub to: String,
    pub name: String,
    pub bytes: usize,
    pub laptops: usize,
    /// Lines withheld because they looked like a credential.
    pub withheld: usize,
    /// The sender's own copy here (`A-n`).
    pub artefact: String,
}

/// The note a received attachment's artefact carries; `artefact_from` reads the person back for copy-out.
fn from_note(person: &str) -> String {
    format!("from {person}'s laptop")
}

/// The teammate a received attachment came from, by its artefact's note.
pub fn artefact_from(a: &artefact::Artefact) -> Option<String> {
    let p = a.note.as_deref()?.strip_prefix("from ")?.strip_suffix("'s laptop")?;
    Address::parse(p).filter(|x| x.session.is_none()).map(|x| x.person)
}

/// `loom room artefact A-n`: copies the kept file to `out`, else to its name, a teammate's under `from-<person>/`.
/// Never over an existing file.
pub fn copy_out(
    a: &artefact::Artefact,
    from: &std::path::Path,
    out: Option<std::path::PathBuf>,
) -> Result<std::path::PathBuf> {
    let to = out.unwrap_or_else(|| match artefact_from(a) {
        Some(person) => std::path::PathBuf::from(format!("from-{person}")).join(&a.name),
        None => std::path::PathBuf::from(&a.name),
    });
    if let Some(dir) = to.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|e| Error::usage(format!("cannot make {}: {e}", dir.display())))?;
    }
    let mut dest = std::fs::OpenOptions::new().write(true).create_new(true).open(&to).map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            Error::refused(format!("{} exists; loom never overwrites it: pass --out <new path>", to.display()))
        } else {
            Error::usage(format!("cannot write {}: {e}", to.display()))
        }
    })?;
    std::io::copy(&mut std::fs::File::open(from)?, &mut dest)?;
    Ok(to)
}

/// Seals `content` (named `name`) for every trusted laptop of `to`'s person that takes attachments.
pub fn send(
    app: &mut App,
    source: Source,
    to: &Address,
    name: &str,
    content: &[u8],
    note: Option<&str>,
) -> Result<Attached> {
    app.read(|r, ctx| {
        ops::settings::need_flag(r, ctx.cfg, ATTACHMENTS, "sending an attachment to a teammate")?;
        ops::team::teammate(ctx.cfg, &to.person)
            .map(|_| ())
            .ok_or_else(|| Error::usage(format!("{} is not a [team] member", to.person)))
    })?;
    let name = e2e::clean_name(name).ok_or_else(|| Error::usage("an attachment needs a file name"))?;
    let label = e2e::check_label(note.unwrap_or(&name))?;
    // The same rules as a local attachment: text or an image, under the cap, credential-looking lines withheld.
    let dir = artefact::dir(app.db.path());
    let stored = artefact::store(&dir, &name, content)?;
    let bytes = std::fs::read(artefact::file(&dir, &stored))?;
    let hub = need_hub(app)?;
    register(app, &hub)?;
    let all = hub.keys(&to.person)?;
    let pinned = app.write(source, |tx, ctx| super::pins::trusted(tx, ctx, &to.person, &all))?;
    let open: Vec<_> = pinned.iter().filter(|k| k.attachments).take(e2e::MAX_LAPTOPS).collect();
    if open.is_empty() {
        return Err(Error::refused(if all.is_empty() {
            format!("{} has no linked laptop with a key yet: nothing was sent", to.person)
        } else if !all.iter().any(|k| k.attachments) {
            format!("{} has switched attachments off ({ATTACHMENTS} = off): nothing was sent", to.person)
        } else {
            format!(
                "{p}'s laptops are new and not trusted yet: the owner compares fingerprints with {p} (`loom team \
                 keys`) and runs `loom team trust {p}`; nothing was sent",
                p = to.person
            )
        }));
    }
    let k = key(app)?;
    let payload = Payload {
        kind: SealedKind::Attachment,
        label: label.clone(),
        name: Some(name.clone()),
        session: to.session.clone(),
        bytes,
    };
    let id = ops::new_id(app.clock.now());
    for (n, dest) in open.iter().enumerate() {
        let stored_copy = k.seal(&dest.public_key, &payload).and_then(|Boxed { nonce, ciphertext }| {
            hub.send_copy(&json!({
                "send_id": id, "kind": SealedKind::Attachment, "to_person": to.person, "to_token": dest.token_id,
                "label": label, "name": name, "size": payload.bytes.len(), "nonce": nonce, "ciphertext": ciphertext,
            }))
        });
        if let Err(e) = stored_copy {
            // All of the person's laptops or none: copies already stored are withdrawn.
            if n > 0 {
                let _ = hub.withdraw(&id);
            }
            return Err(Error::new(e.code, format!("{}: nothing was sent", e.message)));
        }
    }
    app.write(source, |tx, ctx| {
        let on = artefact::On::default();
        let mine = artefact::record(tx, ctx, &name, &stored, &on, Some(&format!("sent to {}", to.label())))?;
        let a = Attached {
            id: id.clone(),
            to: to.label(),
            name: name.clone(),
            bytes: payload.bytes.len(),
            laptops: open.len(),
            withheld: stored.withheld,
            artefact: mine.id,
        };
        ops::emit(tx, ctx, ctx.event(SENT).subject(id.clone()).data(json!(a)))?;
        Ok(a)
    })
}

/// The link pass: takes the attachments waiting for this laptop from teammates and hands each to its session.
/// One that can't be read or kept is recorded, its owner and sender are told, and the pass goes on. How many
/// arrived. Nothing is taken while `team.attachments` is off (the hub refuses new ones then).
pub fn step(app: &mut App, hub: &HttpTransport) -> Result<usize> {
    let cfg = app.cfg.clone();
    if !app.read(|r, _| ops::settings::flag(r, &cfg, ATTACHMENTS))? {
        return Ok(0);
    }
    let rows: Vec<SealedWaiting> =
        hub.waiting()?.into_iter().filter(|w| w.kind == SealedKind::Attachment.as_str()).collect();
    if rows.is_empty() {
        return Ok(0);
    }
    // Before any is taken, which deletes it from the hub: without the key they stay there for a later pass.
    let key = key(app)?;
    let mut n = 0;
    for w in rows {
        let fresh = app.read(|r, ctx| {
            Ok(ops::team::teammate(ctx.cfg, &w.from_person).is_some()
                && !r.has_dedupe(&format!("{TAKEN}:{}", w.send_id))?
                && !r.has_dedupe(&format!("{UNREADABLE}:{}", w.send_id))?)
        })?;
        if !fresh {
            continue;
        }
        match take_one(app, hub, &key, &w) {
            Ok(()) => n += 1,
            Err(e) if e.code == crate::error::ErrorCode::Internal => return Err(e),
            Err(e) => app.write(Source::Sync, |tx, ctx| unreadable(tx, ctx, &w, &e.message))?,
        }
    }
    Ok(n)
}

fn take_one(app: &mut App, hub: &HttpTransport, key: &LaptopKey, w: &SealedWaiting) -> Result<()> {
    e2e::check_label(&w.label)?;
    if app.read(|r, _| super::pins::pins(r, Some(&w.from_person)))?.is_empty() {
        let keys = hub.keys(&w.from_person)?;
        app.write(Source::Sync, |tx, ctx| super::pins::trusted(tx, ctx, &w.from_person, &keys).map(|_| ()))?;
    }
    let copy = hub.take(&w.send_id)?;
    if !app.read(|r, _| super::pins::is_trusted(r, &w.from_person, &copy.from_key))? {
        return Err(Error::refused(format!(
            "it was sealed by a key that is not one of {}'s trusted laptops ({})",
            w.from_person,
            super::pins::fingerprint(&copy.from_key)
        )));
    }
    let p =
        key.open(&copy.from_key, &Boxed { nonce: copy.nonce.clone(), ciphertext: copy.ciphertext.clone() })?;
    let name = p.name.as_deref().and_then(e2e::clean_name);
    if p.kind != SealedKind::Attachment
        || copy.from_person != w.from_person
        || p.label != w.label
        || name.is_none()
        || name != w.name.as_deref().and_then(e2e::clean_name)
        || p.session.as_deref().is_some_and(|s| ops::claim::check_session_name(s).is_err())
    {
        return Err(Error::refused("the box doesn't match what the hub said was sent"));
    }
    let name = name.expect("checked");
    let stored = artefact::store(&artefact::dir(app.db.path()), &name, &p.bytes)?;
    app.write(Source::Sync, |tx, ctx| deliver(tx, ctx, w, &p, &name, &stored))
}

/// An attachment that arrived but could not be read or kept: recorded once, and its owner and sender are told.
fn unreadable(tx: &mut dyn crate::store::Tx, ctx: &ops::Ctx, w: &SealedWaiting, why: &str) -> Result<()> {
    let ev = ctx.event(UNREADABLE).subject(w.send_id.clone()).data(json!({"from": w.from_person, "why": why}));
    if ops::emit(tx, ctx, ev.dedupe(format!("{UNREADABLE}:{}", w.send_id)))?.is_none() {
        return Ok(());
    }
    ops::team::tell_owner(
        tx,
        ctx,
        &format!("an attachment from {} could not be kept here ({why}); it was not delivered", w.from_person),
    )?;
    let loom = ops::team::service(tx, ctx)?;
    let back = ops::team::Outgoing {
        text: format!(
            "your attachment {} could not be kept on {}'s laptop; please send it again",
            w.send_id, ctx.cfg.me.id
        ),
        ..Default::default()
    };
    // Telling the sender is best effort: this laptop's switches may keep team messages in.
    let _ = ops::team::queue(tx, &loom, &Address { person: w.from_person.clone(), session: None }, &back);
    Ok(())
}

fn deliver(
    tx: &mut dyn crate::store::Tx,
    ctx: &ops::Ctx,
    w: &SealedWaiting,
    p: &Payload,
    name: &str,
    stored: &artefact::Stored,
) -> Result<()> {
    let ev = ctx
        .event(TAKEN)
        .subject(w.send_id.clone())
        .data(json!({"from": w.from_person, "name": name, "bytes": stored.bytes}));
    if ops::emit(tx, ctx, ev.dedupe(format!("{TAKEN}:{}", w.send_id)))?.is_none() {
        return Ok(());
    }
    let loom = ops::team::service(tx, ctx)?;
    let to = p
        .session
        .clone()
        .filter(|s| matches!(msg::To::parse(&*tx, &loom, s), Ok(msg::To::Session(_) | msg::To::Mailbox(_))))
        .unwrap_or_else(|| "orchestrator".into());
    let from = Address { person: w.from_person.clone(), session: None };
    let text = format!("{} sent a file as data: {} ({name}, {} bytes)", from.person, p.label, stored.bytes);
    let team = json!({"id": w.send_id, "from": from, "kind": TeamKind::Fyi});
    let sent = msg::post(tx, &loom, &msg::Post { to: Some(to), text, team: Some(team), ..Default::default() })?;
    let on = artefact::On { work: None, msg: Some(&sent.id), decision: None, desk: None };
    artefact::record(tx, &loom, name, stored, &on, Some(&from_note(&from.person)))?;
    Ok(())
}
