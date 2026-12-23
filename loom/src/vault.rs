//! The secrets vault. The owner pastes a value once (`loom secret put NAME`, from stdin, proven by Touch ID
//! or the password, D-648); a session the owner granted runs one command with it as an environment variable (`loom
//! secret exec NAME -- cmd`), unattended, and every use is recorded. The value is never stored in an event, sent to the
//! room or printed by loom, and the command's output has it masked byte for byte.
//!
//! What a grant means, honestly: the command has the value, so the session can read it (`| base64` gets past any
//! mask; the mask only catches accidents), and any agent on this machine that claims the granted session's id can use
//! it. Grant only what you would hand to any agent here. On macOS the value lives in the Keychain (encrypted at
//! rest); elsewhere, or with `LOOM_SECRET_STORE=file`, in a 0600 file under loom's data directory, which is no
//! boundary between processes of the same user, and `put` says so. Events record who put, granted, revoked and used
//! which name, never a value.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::domain::event::ty;
use crate::domain::mask::MASK;
use crate::domain::ops::{Ctx, emit};
use crate::error::{Error, Result};
use crate::store::{EventQuery, Reader, Tx};

/// The Keychain service vault items live under; the hooks refuse reading it as they refuse the board token's.
pub const SERVICE: &str = "loom-vault";
/// The longest value the vault keeps.
const MAX_BYTES: usize = 16 * 1024;

/// A name is also the environment variable the command sees.
pub fn valid_name(name: &str) -> bool {
    let mut c = name.chars();
    c.next().is_some_and(|f| f.is_ascii_uppercase() || f == '_')
        && c.all(|x| x.is_ascii_uppercase() || x.is_ascii_digit() || x == '_')
        && name.len() <= 64
}

fn need_name(name: &str) -> Result<()> {
    if valid_name(name) {
        Ok(())
    } else {
        Err(Error::usage(format!("a secret's name is an environment variable name (API_KEY), not {name:?}")))
    }
}

/// Where a vault value is kept.
pub enum Store {
    #[cfg(target_os = "macos")]
    Keychain {
        account_prefix: String,
    },
    File {
        dir: PathBuf,
    },
}

impl Store {
    /// The Keychain on macOS unless `LOOM_SECRET_STORE=file`; a 0600 file elsewhere.
    pub fn for_db(db: &Path) -> Result<Store> {
        let dir = db.parent().map(|d| d.join("vault")).unwrap_or_else(|| PathBuf::from("vault"));
        match std::env::var("LOOM_SECRET_STORE").unwrap_or_default().as_str() {
            "file" => return Ok(Store::File { dir }),
            "" | "keychain" => {}
            other => return Err(Error::usage(format!("LOOM_SECRET_STORE is keychain or file, not {other:?}"))),
        }
        #[cfg(target_os = "macos")]
        {
            let _ = dir;
            Ok(Store::Keychain { account_prefix: format!("{}:", db.display()) })
        }
        #[cfg(not(target_os = "macos"))]
        Ok(Store::File { dir })
    }

    pub fn encrypted(&self) -> bool {
        !matches!(self, Store::File { .. })
    }

    pub fn put(&self, name: &str, value: &[u8]) -> Result<()> {
        match self {
            #[cfg(target_os = "macos")]
            Store::Keychain { account_prefix } => {
                security_framework::passwords::set_generic_password(SERVICE, &format!("{account_prefix}{name}"), value)
                    .map_err(|e| Error::internal(format!("Keychain store: {e}")))
            }
            Store::File { dir } => {
                std::fs::create_dir_all(dir)?;
                crate::sys::make_private_dir(dir)?;
                let path = dir.join(name);
                let mut f = crate::sys::open_private(
                    std::fs::OpenOptions::new().write(true).create(true).truncate(true),
                    &path,
                )?;
                crate::sys::make_private(&path)?;
                f.write_all(value)?;
                Ok(())
            }
        }
    }

    pub fn get(&self, name: &str) -> Result<Option<Vec<u8>>> {
        match self {
            #[cfg(target_os = "macos")]
            Store::Keychain { account_prefix } => {
                match security_framework::passwords::get_generic_password(SERVICE, &format!("{account_prefix}{name}")) {
                    Ok(v) => Ok(Some(v)),
                    Err(e) if e.code() == -25300 => Ok(None),
                    Err(e) => Err(Error::internal(format!("Keychain read: {e}"))),
                }
            }
            Store::File { dir } => match std::fs::read(dir.join(name)) {
                Ok(v) => Ok(Some(v)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(e.into()),
            },
        }
    }
}

/// The value `put` stores: stdin, its last newline dropped, refused when empty or too long.
pub fn read_value(mut input: impl std::io::Read) -> Result<Vec<u8>> {
    let mut v = Vec::new();
    input.by_ref().take(MAX_BYTES as u64 + 1).read_to_end(&mut v)?;
    while v.last().is_some_and(|b| *b == b'\n' || *b == b'\r') {
        v.pop();
    }
    if v.is_empty() {
        return Err(Error::usage("no value on stdin: `loom secret put NAME` reads it from stdin"));
    }
    if v.len() > MAX_BYTES {
        return Err(Error::usage(format!("a secret is at most {MAX_BYTES} bytes")));
    }
    Ok(v)
}

/// `secret put` is the owner's: the event says a value was stored, never which.
pub fn record_put(tx: &mut dyn Tx, ctx: &Ctx, name: &str, encrypted: bool) -> Result<()> {
    need_name(name)?;
    let ctx = &owner_only(
        ctx,
        Some(&put_words(name)),
        "only the owner puts a secret in the vault (`loom secret put` from a terminal)",
    )?;
    emit(tx, ctx, ctx.event(ty::SECRET_PUT).subject(name).data(json!({"encrypted": encrypted})))?;
    Ok(())
}

/// The owner and only the owner, proven at the terminal, never an agent, not even under full access. `words` for a
/// critical act (`owner::Act::Secret`), asked every time; none for an ordinary one (a revoke).
fn owner_only<'a>(ctx: &Ctx<'a>, words: Option<&str>, refusal: &str) -> Result<Ctx<'a>> {
    if !ctx.is_human() {
        return Err(Error::refused(refusal));
    }
    match words {
        Some(w) => ctx.prove_owner_for(crate::owner::Act::Secret, w)?,
        None => ctx.prove_owner()?,
    }
    Ok(ctx.clone())
}

/// What the owner confirms to put `name` in the vault.
pub fn put_words(name: &str) -> String {
    format!("put the secret {name} in loom's vault")
}

pub fn grant(tx: &mut dyn Tx, ctx: &Ctx, name: &str, session: &str) -> Result<()> {
    need_name(name)?;
    let ctx = &owner_only(
        ctx,
        Some(&format!("let session {session} use the secret {name}")),
        "only the owner grants a secret, from a terminal or the board; ask with `loom decide ask`",
    )?;
    let session = crate::domain::ops::msg::resolve_session(&*tx, ctx, session)?;
    emit(tx, ctx, ctx.event(ty::SECRET_GRANTED).subject(name).data(json!({"session": session})))?;
    Ok(())
}

pub fn revoke(tx: &mut dyn Tx, ctx: &Ctx, name: &str, session: &str) -> Result<()> {
    need_name(name)?;
    let ctx = &owner_only(ctx, None, "only the owner revokes a secret")?;
    let session = crate::domain::ops::msg::resolve_session(&*tx, ctx, session)?;
    emit(tx, ctx, ctx.event(ty::SECRET_REVOKED).subject(name).data(json!({"session": session})))?;
    Ok(())
}

/// A name in the vault: whether it holds a value and which sessions may use it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub name: String,
    pub put_at: Option<crate::clock::Ts>,
    pub sessions: Vec<String>,
}

pub fn list(r: &dyn Reader) -> Result<Vec<Entry>> {
    let q = EventQuery {
        kinds: vec![ty::SECRET_PUT.into(), ty::SECRET_GRANTED.into(), ty::SECRET_REVOKED.into()],
        ..Default::default()
    };
    let mut out: BTreeMap<String, Entry> = BTreeMap::new();
    for e in r.events(&q)? {
        let Some(name) = e.subject.clone() else { continue };
        let entry = out.entry(name.clone()).or_insert(Entry { name, put_at: None, sessions: Vec::new() });
        let session = e.data.get("session").and_then(|s| s.as_str()).map(str::to_string);
        match (e.kind.as_str(), session) {
            (ty::SECRET_PUT, _) => entry.put_at = Some(e.ts),
            (ty::SECRET_GRANTED, Some(s)) if !entry.sessions.contains(&s) => entry.sessions.push(s),
            (ty::SECRET_REVOKED, Some(s)) => entry.sessions.retain(|x| *x != s),
            _ => {}
        }
    }
    Ok(out.into_values().collect())
}

/// Whether the caller may use `name`: the owner, or a session the owner granted it to (its subagents too).
pub fn may_use(r: &dyn Reader, ctx: &Ctx, name: &str) -> Result<bool> {
    if ctx.is_human() {
        ctx.prove_owner_for(crate::owner::Act::Secret, &format!("run a command with the secret {name}"))?;
        return Ok(true);
    }
    let Some(session) = ctx.session_id.as_deref() else { return Ok(false) };
    Ok(list(r)?.iter().any(|e| e.name == name && e.sessions.iter().any(|s| s == session)))
}

pub fn record_use(tx: &mut dyn Tx, ctx: &Ctx, name: &str, command: &[String]) -> Result<()> {
    let cmd = crate::domain::mask::mask_command(&command.join(" "));
    emit(tx, ctx, ctx.event(ty::SECRET_USED).subject(name).data(json!({"command": cmd})))?;
    Ok(())
}

/// `secret exec`: `command` with `name=value` in its environment. Its output is passed through byte for byte, binary
/// and line endings included, with every occurrence of the value (and of each of its lines) replaced by the mask.
pub fn exec(name: &str, value: &[u8], command: &[String]) -> Result<i32> {
    let (program, args) = command.split_first().ok_or_else(|| Error::usage("secret exec needs a command after --"))?;
    let text = String::from_utf8_lossy(value).into_owned();
    let mut child = Command::new(program)
        .args(args)
        .env(name, &text)
        .stdin(Stdio::inherit())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| Error::usage(format!("cannot run {program}: {e}")))?;
    let pump = |mut from: Box<dyn Read + Send>, err: bool, secret: Vec<u8>| {
        std::thread::spawn(move || {
            let mut masker = Masker::new(&secret);
            let mut buf = [0u8; 8192];
            let mut sink: Box<dyn Write> =
                if err { Box::new(std::io::stderr().lock()) } else { Box::new(std::io::stdout().lock()) };
            loop {
                let n = match from.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                let _ = sink.write_all(&masker.feed(&buf[..n]));
                let _ = sink.flush();
            }
            let _ = sink.write_all(&masker.finish());
            let _ = sink.flush();
        })
    };
    let out = child.stdout.take().map(|o| pump(Box::new(o), false, value.to_vec()));
    let err = child.stderr.take().map(|e| pump(Box::new(e), true, value.to_vec()));
    let status = child.wait()?;
    for t in [out, err].into_iter().flatten() {
        let _ = t.join();
    }
    Ok(status.code().unwrap_or(1))
}

/// Masks a stream: holds back only the bytes that could still begin a match, so a value split across two reads is
/// masked too and nothing else is changed. Parts shorter than 4 bytes are not masked (`put` says so).
pub struct Masker {
    parts: Vec<Vec<u8>>,
    pending: Vec<u8>,
}

impl Masker {
    pub fn new(secret: &[u8]) -> Masker {
        let mut parts: Vec<Vec<u8>> = std::iter::once(secret)
            .chain(secret.split(|b| *b == b'\n').map(|l| l.strip_suffix(b"\r").unwrap_or(l)))
            .filter(|p| p.len() >= 4)
            .map(<[u8]>::to_vec)
            .collect();
        parts.sort_by_key(|p| std::cmp::Reverse(p.len()));
        parts.dedup();
        Masker { parts, pending: Vec::new() }
    }

    pub fn feed(&mut self, bytes: &[u8]) -> Vec<u8> {
        self.pending.extend_from_slice(bytes);
        self.drain(false)
    }

    pub fn finish(&mut self) -> Vec<u8> {
        self.drain(true)
    }

    fn drain(&mut self, last: bool) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.pending.len());
        let mut i = 0;
        'scan: while i < self.pending.len() {
            let rest = &self.pending[i..];
            for p in &self.parts {
                if rest.starts_with(p) {
                    out.extend_from_slice(MASK.as_bytes());
                    i += p.len();
                    continue 'scan;
                }
            }
            if !last && self.parts.iter().any(|p| p.len() > rest.len() && p.starts_with(rest)) {
                break;
            }
            out.push(self.pending[i]);
            i += 1;
        }
        self.pending.drain(..i);
        out
    }
}

/// `line` with every occurrence of the value, and of each of its lines, replaced by the mask.
pub fn mask_value(line: &str, secret: &str) -> String {
    let mut m = Masker::new(secret.as_bytes());
    let mut out = m.feed(line.as_bytes());
    out.extend(m.finish());
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_values_and_masking() {
        assert!(valid_name("API_KEY") && valid_name("_X1") && !valid_name("api") && !valid_name("A-B"));
        assert_eq!(read_value(&b"s3cr3t-value\n"[..]).unwrap(), b"s3cr3t-value");
        assert!(read_value(&b"\n"[..]).is_err());
        assert_eq!(mask_value("token=s3cr3t-value; ok", "s3cr3t-value"), "token=***; ok");
    }

    /// Binary output passes unchanged, a value split across reads is still masked, and the
    /// last bytes are never dropped or given a newline.
    #[test]
    fn the_mask_keeps_every_other_byte() {
        let mut m = Masker::new(b"s3cr3t-value");
        let mut out = m.feed(b"\xff\x00\xfeab s3cr3t-");
        out.extend(m.feed(b"value\r\ns3c"));
        out.extend(m.finish());
        assert_eq!(out, b"\xff\x00\xfeab ***\r\ns3c".to_vec());
    }
}
