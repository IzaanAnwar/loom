//! The secrets vault (CER-486). The owner pastes a value once (`loom secret put NAME`, from stdin); a session the
//! owner granted runs one command with it as an environment variable (`loom secret exec NAME -- cmd`), and the
//! command's output is masked before it is shown. The value is never printed, stored in an event, sent to the room
//! or kept in a transcript. On macOS it lives in the Keychain (encrypted at rest; macOS asks before another program
//! reads it); elsewhere, or with `LOOM_SECRET_STORE=file`, in a 0600 file under loom's data directory, which the
//! hooks keep agents out of, and `put` says it is not encrypted. Events record who put, granted, revoked and used
//! which name, never a value.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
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
                use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
                std::fs::create_dir_all(dir)?;
                std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
                let path = dir.join(name);
                let mut f =
                    std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&path)?;
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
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
    let ctx = &owner_only(ctx, "only the owner puts a secret in the vault (`loom secret put` from a terminal)")?;
    emit(tx, ctx, ctx.event(ty::SECRET_PUT).subject(name).data(json!({"encrypted": encrypted})))?;
    Ok(())
}

/// The owner and only the owner, never an agent, not even under full access: a grant is how a secret leaves the vault.
fn owner_only<'a>(ctx: &Ctx<'a>, refusal: &str) -> Result<Ctx<'a>> {
    if ctx.is_human() { Ok(ctx.clone()) } else { Err(Error::refused(refusal)) }
}

pub fn grant(tx: &mut dyn Tx, ctx: &Ctx, name: &str, session: &str) -> Result<()> {
    need_name(name)?;
    let ctx =
        &owner_only(ctx, "only the owner grants a secret, from a terminal or the board; ask with `loom decide ask`")?;
    let session = crate::domain::ops::msg::resolve_session(&*tx, ctx, session)?;
    emit(tx, ctx, ctx.event(ty::SECRET_GRANTED).subject(name).data(json!({"session": session})))?;
    Ok(())
}

pub fn revoke(tx: &mut dyn Tx, ctx: &Ctx, name: &str, session: &str) -> Result<()> {
    need_name(name)?;
    let ctx = &owner_only(ctx, "only the owner revokes a secret")?;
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

/// `secret exec`: `command` with `name=value` in its environment; every line it prints has the value masked.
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
    let pump = |from: Box<dyn std::io::Read + Send>, err: bool, secret: String| {
        std::thread::spawn(move || {
            for line in BufReader::new(from).split(b'\n').map_while(std::result::Result::ok) {
                let shown = mask_value(&String::from_utf8_lossy(&line), &secret);
                if err {
                    eprintln!("{shown}");
                } else {
                    println!("{shown}");
                }
            }
        })
    };
    let out = child.stdout.take().map(|o| pump(Box::new(o), false, text.clone()));
    let err = child.stderr.take().map(|e| pump(Box::new(e), true, text.clone()));
    let status = child.wait()?;
    for t in [out, err].into_iter().flatten() {
        let _ = t.join();
    }
    Ok(status.code().unwrap_or(1))
}

/// `line` with every occurrence of the value, and of each of its lines, replaced by the mask.
pub fn mask_value(line: &str, secret: &str) -> String {
    let mut out = line.to_string();
    for part in std::iter::once(secret).chain(secret.lines()).filter(|p| p.len() >= 4) {
        out = out.replace(part, MASK);
    }
    out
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
}
