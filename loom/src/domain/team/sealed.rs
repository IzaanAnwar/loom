//! End-to-end encryption for what people send each other through the hub (CER-632): secrets as text and files.
//!
//! Each laptop holds an X25519 key pair. The private key stays in `team.key` (0600) in loom's data directory, next
//! to the laptop token; the public key is registered with the hub beside that token. A sender seals one copy for
//! every linked laptop of the recipient with NaCl's `crypto_box` (X25519, XSalsa20-Poly1305) from its own laptop
//! key, so the hub only ever holds ciphertext, and the receiver opens it with the sender laptop's registered key.
//! The kind, label and file name ride inside the box too: the hub can't swap what a copy says it is.

use std::path::Path;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use crypto_box::aead::{Aead, AeadCore, OsRng};
use crypto_box::{PublicKey, SalsaBox, SecretKey};
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

/// The laptop's private key, beside loom.db.
pub const KEY_FILE: &str = "team.key";
/// The biggest file one send carries.
pub const MAX_FILE: usize = 10 * 1024 * 1024;
/// The biggest secret one send carries.
pub const MAX_SECRET: usize = 64 * 1024;
/// The longest label ("what it is").
pub const MAX_LABEL: usize = 200;
/// The hub deletes a copy nobody took after this long.
pub const KEEP_FOR: Duration = Duration::from_secs(24 * 3600);
/// The most laptops of one person a send seals to.
pub const MAX_LAPTOPS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SealedKind {
    Secret,
    File,
    /// A non-secret attachment for a session (logs, screenshots, diffs), sealed like a file.
    Attachment,
}

impl SealedKind {
    pub fn as_str(self) -> &'static str {
        match self {
            SealedKind::Secret => "secret",
            SealedKind::File => "file",
            SealedKind::Attachment => "attachment",
        }
    }

    /// The setting that switches receiving and sending this kind on or off.
    pub fn setting(self) -> &'static str {
        match self {
            SealedKind::Secret => "team.secrets",
            SealedKind::File => "team.files",
            SealedKind::Attachment => "team.attachments",
        }
    }

    pub fn max_bytes(self) -> usize {
        match self {
            SealedKind::Secret => MAX_SECRET,
            SealedKind::File | SealedKind::Attachment => MAX_FILE,
        }
    }
}

/// A label says what is sent ("the staging DB password"), never the value: one line, short, nothing credential-like.
pub fn check_label(label: &str) -> Result<String> {
    let l = label.trim();
    if l.is_empty() || l.chars().count() > MAX_LABEL || l.chars().any(char::is_control) {
        return Err(Error::usage(format!(
            "a label is one line of 1 to {MAX_LABEL} plain characters (no control characters) saying what it is"
        )));
    }
    if let Some(what) = crate::domain::mask::credential_in(l) {
        return Err(Error::refused(format!(
            "the label looks like it carries a credential ({what}); the label says what it is, the value goes on stdin"
        )));
    }
    Ok(l.to_string())
}

/// A file name as it is kept: its last path part, plain characters only.
pub fn clean_name(name: &str) -> Option<String> {
    let base = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let n: String = base.chars().filter(|c| c.is_alphanumeric() || "._- ".contains(*c)).take(120).collect();
    let n = n.trim().trim_start_matches('.').to_string();
    (!n.is_empty()).then_some(n)
}

/// What is sealed.
#[derive(Clone, Debug, PartialEq)]
pub struct Payload {
    pub kind: SealedKind,
    pub label: String,
    pub name: Option<String>,
    /// The session an attachment is for, inside the box: the hub never sees it.
    pub session: Option<String>,
    pub bytes: Vec<u8>,
}

#[derive(Serialize, Deserialize)]
struct Header {
    kind: SealedKind,
    label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    session: Option<String>,
}

impl Payload {
    /// `u32 header length (big-endian) | header JSON | bytes`.
    fn encode(&self) -> Result<Vec<u8>> {
        let h = serde_json::to_vec(&Header {
            kind: self.kind,
            label: self.label.clone(),
            name: self.name.clone(),
            session: self.session.clone(),
        })?;
        let mut out = Vec::with_capacity(4 + h.len() + self.bytes.len());
        out.extend_from_slice(&(h.len() as u32).to_be_bytes());
        out.extend_from_slice(&h);
        out.extend_from_slice(&self.bytes);
        Ok(out)
    }

    fn decode(raw: &[u8]) -> Result<Payload> {
        let bad = || Error::refused("the sealed copy is not the shape loom seals");
        let len = u32::from_be_bytes(raw.get(..4).ok_or_else(bad)?.try_into().map_err(|_| bad())?) as usize;
        let h: Header = serde_json::from_slice(raw.get(4..4 + len).ok_or_else(bad)?).map_err(|_| bad())?;
        Ok(Payload { kind: h.kind, label: h.label, name: h.name, session: h.session, bytes: raw[4 + len..].to_vec() })
    }
}

/// One sealed copy as it travels: base64 nonce and ciphertext.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Boxed {
    pub nonce: String,
    pub ciphertext: String,
}

/// The base64 ciphertext of the biggest payload of `kind`, with room for its header: what the hub takes at most.
pub fn max_ciphertext_b64(kind: SealedKind) -> usize {
    (kind.max_bytes() + 4 + 2 * MAX_LABEL + 512 + 16).div_ceil(3) * 4
}

/// This laptop's key pair.
pub struct LaptopKey {
    secret: SecretKey,
}

impl LaptopKey {
    pub fn generate() -> LaptopKey {
        LaptopKey { secret: SecretKey::generate(&mut OsRng) }
    }

    /// The key in `dir/team.key`, made (0600) the first time.
    /// The key in `dir/team.key`, made (0600) the first time: written to a private temp file and linked into
    /// place, so two first callers never see a half-written key. A key file others can read is refused.
    pub fn load_or_create(dir: &Path) -> Result<LaptopKey> {
        use std::io::Write;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let path = dir.join(KEY_FILE);
        for _ in 0..3 {
            match std::fs::metadata(&path) {
                Ok(m) => {
                    if m.permissions().mode() & 0o077 != 0 {
                        return Err(Error::refused(format!(
                            "{} can be read by others (mode {:o}): `chmod 600 {}`",
                            path.display(),
                            m.permissions().mode() & 0o777,
                            path.display()
                        )));
                    }
                    let hex = std::fs::read_to_string(&path)?;
                    let bytes = from_hex32(hex.trim())
                        .ok_or_else(|| Error::internal(format!("{} is not a loom laptop key", path.display())))?;
                    return Ok(LaptopKey { secret: SecretKey::from(bytes) });
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    let k = LaptopKey::generate();
                    let nanos =
                        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
                    let tmp = dir.join(format!(".{KEY_FILE}.{}.{nanos}", std::process::id()));
                    let written = std::fs::OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .mode(0o600)
                        .open(&tmp)
                        .and_then(|mut f| {
                            f.write_all(to_hex(&k.secret.to_bytes()).as_bytes()).and_then(|_| f.sync_all())
                        })
                        .and_then(|_| std::fs::hard_link(&tmp, &path));
                    let _ = std::fs::remove_file(&tmp);
                    match written {
                        Ok(()) => return Ok(k),
                        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                        Err(e) => return Err(e.into()),
                    }
                }
                Err(e) => return Err(e.into()),
            }
        }
        Err(Error::internal(format!("{} could not be read or made", path.display())))
    }

    pub fn public_hex(&self) -> String {
        to_hex(self.secret.public_key().as_bytes())
    }

    /// Seals `p` for the laptop whose public key is `to`.
    pub fn seal(&self, to: &str, p: &Payload) -> Result<Boxed> {
        let b = SalsaBox::new(&public(to)?, &self.secret);
        let nonce = SalsaBox::generate_nonce(&mut OsRng);
        let ct = b.encrypt(&nonce, p.encode()?.as_slice()).map_err(|_| Error::internal("sealing failed"))?;
        Ok(Boxed { nonce: B64.encode(nonce), ciphertext: B64.encode(ct) })
    }

    /// Opens a copy sealed for this laptop by the laptop whose public key is `from`; any other key, or a changed
    /// byte, fails.
    pub fn open(&self, from: &str, boxed: &Boxed) -> Result<Payload> {
        let refused =
            || Error::refused("this laptop can't open it: it was not sealed for this laptop's key by that sender");
        let nonce = B64.decode(&boxed.nonce).map_err(|_| refused())?;
        if nonce.len() != 24 {
            return Err(refused());
        }
        let ct = B64.decode(&boxed.ciphertext).map_err(|_| refused())?;
        let b = SalsaBox::new(&public(from)?, &self.secret);
        let plain = b.decrypt(crypto_box::Nonce::from_slice(&nonce), ct.as_slice()).map_err(|_| refused())?;
        Payload::decode(&plain)
    }
}

/// A public key as the hub keeps it: 64 hex characters.
pub fn valid_public(hex: &str) -> bool {
    from_hex32(hex).is_some()
}

fn public(hex: &str) -> Result<PublicKey> {
    from_hex32(hex).map(PublicKey::from).ok_or_else(|| Error::usage("a laptop public key is 64 hex characters"))
}

fn to_hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn from_hex32(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 || !s.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn payload() -> Payload {
        Payload {
            kind: SealedKind::Secret,
            label: "the staging DB password".into(),
            name: None,
            session: None,
            bytes: b"hunter2".to_vec(),
        }
    }

    #[test]
    fn only_the_recipient_laptop_opens_it_and_only_from_the_sender() {
        let (ana, bo, bo2, eve) =
            (LaptopKey::generate(), LaptopKey::generate(), LaptopKey::generate(), LaptopKey::generate());
        let boxed = ana.seal(&bo.public_hex(), &payload()).unwrap();
        assert_eq!(bo.open(&ana.public_hex(), &boxed).unwrap(), payload());
        assert!(bo2.open(&ana.public_hex(), &boxed).is_err(), "another laptop of the same person has its own copy");
        assert!(eve.open(&ana.public_hex(), &boxed).is_err(), "nobody else opens it");
        assert!(bo.open(&eve.public_hex(), &boxed).is_err(), "a copy that claims another sender fails");
        let ct = B64.decode(&boxed.ciphertext).unwrap();
        assert!(!ct.windows(7).any(|w| w == b"hunter2"), "the value is not in the ciphertext");
        let mut bent = ct.clone();
        bent[0] ^= 1;
        let bent = Boxed { nonce: boxed.nonce.clone(), ciphertext: B64.encode(bent) };
        assert!(bo.open(&ana.public_hex(), &bent).is_err(), "a changed byte fails");
    }

    #[test]
    fn a_file_round_trips_with_its_name() {
        let (ana, bo) = (LaptopKey::generate(), LaptopKey::generate());
        let p = Payload {
            kind: SealedKind::File,
            label: "logs".into(),
            name: Some("run.log".into()),
            session: None,
            bytes: vec![7; 4096],
        };
        assert_eq!(bo.open(&ana.public_hex(), &ana.seal(&bo.public_hex(), &p).unwrap()).unwrap(), p);
    }

    #[test]
    fn the_key_file_is_private_and_stable() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir()
            .join(format!("loom-key-{}", crate::domain::ops::new_id("2026-11-30T10:00:00Z".parse().unwrap())));
        std::fs::create_dir_all(&dir).unwrap();
        let a = LaptopKey::load_or_create(&dir).unwrap();
        let b = LaptopKey::load_or_create(&dir).unwrap();
        assert_eq!(a.public_hex(), b.public_hex());
        let mode = std::fs::metadata(dir.join(KEY_FILE)).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        std::fs::set_permissions(dir.join(KEY_FILE), std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(
            LaptopKey::load_or_create(&dir).err().is_some_and(|e| e.message.contains("chmod 600")),
            "a readable key is refused"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn labels_and_names_are_checked() {
        assert!(check_label("the staging DB password").is_ok());
        assert!(check_label("").is_err());
        assert!(check_label("evil \u{1b}]52;c;aGk=\u{7}").is_err(), "no terminal escapes");
        assert!(check_label("token ghp_abcdefghijklmnopqrstuvwxyz012345").is_err());
        assert_eq!(clean_name("../../etc/passwd").as_deref(), Some("passwd"));
        assert_eq!(clean_name("..").as_deref(), None);
    }
}
