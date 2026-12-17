//! loom's own secrets in the system's credential store (CER-647, CER-748): the board token, the hub token and the
//! laptop's team key.
//! - macOS: the Keychain (generic password, service "loom"); macOS asks before any other program reads an item, so
//!   an agent can't just `cat` it.
//! - Windows: the Credential Manager (generic credential `loom:<account>`).
//! - Linux: the Secret Service (GNOME Keyring, KWallet) through `/usr/bin/secret-tool`, attributes service=loom and
//!   account=<account>.
//!
//! The account is the database path for the board token and `<database path>#<file name>` for the other secrets, so
//! every database keeps its own. A secret's file (in the vault folder, `VAULT_DIR`) is moved into the store the first
//! time it is read, then deleted. A file whose value differs from the store's is never deleted: it moves in when it is the
//! newer one (the hub token's, written only while the store can't be used), and otherwise stays as it is.
//!
//! Only the Keychain asks before another program reads an item. Any program running as the user reads the
//! Credential Manager entry or the Secret Service item without a prompt: no weaker than a 0600 file, but no barrier
//! to a script an agent writes and runs (kept as built, D-1102; CONTRACT's threat model says so).

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::error::{Error, Result};

pub const SERVICE: &str = "loom";
pub use system::UNAVAILABLE;
/// The folder beside the database that holds what is kept in files where no system store is used: the vault's values
/// (`vault::Store::File`) and the files loom's own secrets fall back to, with every temporary copy made while one is
/// written. Only its owner can enter it (0700) and each file is 0600: that is the protection at rest. The hooks'
/// refusals of agents' reads there are a tripwire on top (D-1742).
pub const VAULT_DIR: &str = "vault";

/// The vault folder of the database `db`.
pub fn vault_dir(db: &Path) -> PathBuf {
    db.parent().map(|d| d.join(VAULT_DIR)).unwrap_or_else(|| PathBuf::from(VAULT_DIR))
}

/// Makes `dir` (a vault folder) only its owner can enter, made 0700 when missing and narrowed to it when not.
pub fn private_folder(dir: &Path) -> Result<()> {
    crate::sys::create_private_dir(dir)?;
    crate::sys::make_private_dir(dir)?;
    Ok(())
}
/// `Err(None)`: the store can't be used here; `Err(Some(e))`: it failed.
pub type Reply<T> = std::result::Result<T, Option<Error>>;

/// A credential store: one value per account under loom's service.
pub trait Store {
    fn read(&self, account: &str) -> Reply<Option<String>>;
    /// Adds or replaces the account's value; `label` is what the store shows for it.
    fn write(&self, account: &str, label: &str, value: &str) -> Reply<()>;
    /// Removes the account's value: whether there was one.
    fn delete(&self, account: &str) -> Reply<bool>;
}

/// This system's store.
pub struct System;

impl Store for System {
    fn read(&self, account: &str) -> Reply<Option<String>> {
        system::read(account)
    }

    fn write(&self, account: &str, label: &str, value: &str) -> Reply<()> {
        system::write(account, label, value)
    }

    fn delete(&self, account: &str) -> Reply<bool> {
        system::delete(account)
    }
}

/// The system's store for a database that proves its owner (`Db::proves_owner`); none for a test database, which
/// keeps its secrets in files, so the test suites never touch the user's store.
pub fn for_db(proves_owner: bool) -> Option<&'static dyn Store> {
    proves_owner.then(system)
}

#[cfg(not(test))]
fn system() -> &'static dyn Store {
    &System
}

/// Unit tests never reach the user's store: a database that proves its owner gets this thread's `Fake`.
#[cfg(test)]
fn system() -> &'static dyn Store {
    fake::this_thread()
}

/// One secret of one database: its item in the store, and its file in the vault folder, which held it before and
/// still holds it where no store is used.
pub struct Secret {
    /// What it is, for messages: "the hub token".
    pub what: &'static str,
    /// `<vault folder>/<file>`: 0600 in a 0700 folder.
    pub file: PathBuf,
    /// Where older builds kept the file, next to the database: moved into the vault folder when found.
    legacy: PathBuf,
    account: String,
    valid: fn(&str) -> bool,
    /// What the value is read under (the hub token: the link it belongs to). This process's copy read under
    /// anything else is stale, so the store is read again.
    under: String,
    /// The file is written only while the store can't be used, so a file whose value differs from the store's is
    /// the newer one and moves in. Otherwise the store's value wins and a differing file stays where it is.
    newer_in_file: bool,
}

impl Secret {
    /// A secret whose account is `<database path>#<file>`.
    pub fn new(db: &Path, file: &str, what: &'static str, valid: fn(&str) -> bool) -> Secret {
        let legacy = db.parent().map(|d| d.join(file)).unwrap_or_else(|| PathBuf::from(file));
        let account = format!("{}#{file}", db_account(db));
        Secret { what, file: vault_dir(db).join(file), legacy, account, valid, under: String::new(), newer_in_file: false }
    }

    /// A secret whose file, when it differs from the store, is the newer value (`newer_in_file`).
    pub fn newer_in_file(self) -> Secret {
        Secret { newer_in_file: true, ..self }
    }

    /// The secret read under `under`: a copy this process read under another value is read again.
    pub fn under(self, under: impl Into<String>) -> Secret {
        Secret { under: under.into(), ..self }
    }

    /// The board token, whose account is the database path alone.
    pub fn board(db: &Path, file: &str, what: &'static str, valid: fn(&str) -> bool) -> Secret {
        Secret { account: db_account(db), ..Secret::new(db, file, what, valid) }
    }

    /// Where older builds kept the file, beside the database.
    pub fn legacy(&self) -> &Path {
        &self.legacy
    }

    /// Moves the file an older build kept beside the database into the vault folder, in one rename so no copy is
    /// left beside the data. Where the vault folder has one too, the old copy moves over it when it is the newer
    /// value (`newer_in_file`: only an older build writes it now), goes when it holds the same value, and otherwise
    /// stays as it is (a differing team key is never deleted).
    pub(crate) fn adopt_legacy(&self) -> Result<()> {
        match fs::symlink_metadata(&self.legacy) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
            Ok(_) => {}
        }
        if let Some(dir) = self.file.parent() {
            private_folder(dir)?;
        }
        if self.file.exists() && !self.newer_in_file {
            if fs::read(&self.legacy)? == fs::read(&self.file)? {
                remove(&self.legacy)?;
            }
            return Ok(());
        }
        fs::rename(&self.legacy, &self.file)?;
        crate::sys::make_private(&self.file)?;
        Ok(())
    }

    /// Removes its file and the copy an older build left beside the database, except a copy holding another value
    /// than `kept` (the one now in the store) of a secret whose file never wins: a differing team key is never deleted.
    fn remove_files(&self, kept: Option<&str>) -> Result<()> {
        remove(&self.file)?;
        let differs = kept.is_some_and(|v| fs::read_to_string(&self.legacy).is_ok_and(|l| l.trim() != v));
        if self.newer_in_file || !differs {
            remove(&self.legacy)?;
        }
        Ok(())
    }

    /// The value in its file, trimmed, when the file holds a valid one.
    pub fn read_file(&self) -> Result<Option<String>> {
        self.adopt_legacy()?;
        match fs::read_to_string(&self.file) {
            Ok(s) if (self.valid)(s.trim()) => Ok(Some(s.trim().to_string())),
            Ok(_) => Ok(None),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// Writes `value` to its file, which only its owner can read (0600), in the vault folder (0700).
    pub fn write_file(&self, value: &str) -> Result<()> {
        if let Some(dir) = self.file.parent().filter(|d| !d.as_os_str().is_empty()) {
            private_folder(dir)?;
        }
        let mut f = crate::sys::open_private(OpenOptions::new().write(true).create(true).truncate(true), &self.file)?;
        crate::sys::make_private(&self.file)?;
        f.write_all(value.as_bytes())?;
        Ok(())
    }
}

/// The database's path with its folder resolved, so every spelling of it names one account.
fn db_account(db: &Path) -> String {
    let dir = db.parent().and_then(|d| fs::canonicalize(d).ok());
    match (dir, db.file_name()) {
        (Some(dir), Some(name)) => dir.join(name).display().to_string(),
        _ => db.display().to_string(),
    }
}

/// How long this process leaves a secret alone after the person refused loom's read of it (macOS asks; Deny).
const REFUSED_FOR: std::time::Duration = std::time::Duration::from_secs(5 * 60);

/// The store's answer when the person said no to macOS's prompt for one of loom's items (Deny). The store doesn't
/// know which secret it is: `named` puts the secret's name in.
pub fn denied() -> Error {
    let mut e = Error::refused("macOS asked whether loom may use its secret in the Keychain and the answer was Deny");
    e.details = serde_json::json!({"store": "denied"});
    e
}

/// The refusal of `s`, for the person: what to allow, and when loom asks again. Only a secret read under a link
/// (the hub token) is asked for again by the next `loom link join`.
fn denial(s: &Secret) -> Error {
    let again = if s.under.is_empty() { "" } else { ", or after the next `loom link join`" };
    let mut e = Error::refused(format!(
        "macOS asked whether loom may use {} in the Keychain and the answer was Deny: open Keychain Access, find the \
         \"loom\" item and allow loom, or answer Always Allow when it asks. loom asks again in a few minutes{again}",
        s.what
    ));
    e.details = serde_json::json!({"store": "denied"});
    e
}

/// Whether `e` is the store's refusal of a read the person denied.
pub fn is_denied(e: &Error) -> bool {
    e.details.get("store").and_then(serde_json::Value::as_str) == Some("denied")
}

/// The secrets whose read the person refused, by account, each with what it was read under and when.
fn refusals() -> &'static Mutex<BTreeMap<String, (String, std::time::Instant)>> {
    static REFUSED: Mutex<BTreeMap<String, (String, std::time::Instant)>> = Mutex::new(BTreeMap::new());
    &REFUSED
}

/// The refusal still standing for this secret: the same account and `under`, within `REFUSED_FOR`.
fn refused(s: &Secret) -> Option<Error> {
    let refusals = refusals().lock().ok()?;
    refusals
        .get(&s.account)
        .filter(|(under, at)| *under == s.under && at.elapsed() < REFUSED_FOR)
        .map(|_| denial(s))
}

/// The store's refusal, with the secret's name in it.
fn named<T>(s: &Secret, result: Result<T>) -> Result<T> {
    result.map_err(|e| if is_denied(&e) { denial(s) } else { e })
}

/// Remembers a refusal of a read, so the next use answers it without asking again.
fn noted<T>(s: &Secret, result: Result<T>) -> Result<T> {
    let result = named(s, result);
    if let Err(e) = &result
        && is_denied(e)
        && let Ok(mut refusals) = refusals().lock()
    {
        refusals.insert(s.account.clone(), (s.under.clone(), std::time::Instant::now()));
    }
    result
}

/// What the store holds for a secret.
#[derive(Debug, PartialEq, Eq)]
pub enum Held {
    Value(String),
    /// Neither the store nor the old file has it.
    Missing,
    /// The store can't be used here.
    NoStore,
}

/// The values this process read from the store, by account, each with what it was read under (`Secret::under`):
/// each is read once per process, so `loom serve`, whose background link reads its secrets when it starts, never asks
/// the store again on a later pass (macOS asks once per item and binary, "Always Allow").
fn read_once() -> &'static Mutex<BTreeMap<String, (String, String)>> {
    static VALUES: Mutex<BTreeMap<String, (String, String)>> = Mutex::new(BTreeMap::new());
    &VALUES
}

fn remember(s: &Secret, value: &str) {
    if let Ok(mut v) = read_once().lock() {
        v.insert(s.account.clone(), (s.under.clone(), value.to_string()));
    }
}

/// Drops this process's copy of the secret, so the next use reads the store again (a hub that refused its token).
pub fn forget(s: &Secret) {
    if let Ok(mut v) = read_once().lock() {
        v.remove(&s.account);
    }
}

/// Drops this process's copy and any refusal it remembers, as a process that starts now would have neither.
#[cfg(test)]
pub fn start_over(s: &Secret) {
    forget(s);
    refusals().lock().unwrap().remove(&s.account);
}

fn remembered(s: &Secret) -> Option<String> {
    let values = read_once().lock().ok()?;
    values.get(&s.account).filter(|(under, _)| *under == s.under).map(|(_, value)| value.clone())
}

/// What this process already knows without asking the store: its copy of the secret, or the refusal still standing.
fn known(s: &Secret) -> Result<Option<String>> {
    if let Some(v) = remembered(s)
        && newer_file(s, &v)?.is_none()
    {
        return Ok(Some(v));
    }
    refused(s).map_or(Ok(None), Err)
}

/// The secret as this process knows it, else as `ask` gets it from the store under its lock. A thread that
/// waited for the lock while another one asked takes that answer, so the person is asked once however many threads
/// want the secret.
fn ask_once(s: &Secret, ask: impl FnOnce() -> Result<Held>) -> Result<Held> {
    if let Some(v) = known(s)? {
        return Ok(Held::Value(v));
    }
    locked(s, || {
        if let Some(v) = known(s)? {
            return Ok(Held::Value(v));
        }
        let held = noted(s, ask())?;
        if let Held::Value(v) = &held {
            remember(s, v);
        }
        Ok(held)
    })
}

/// The secret in `store`; when the store has none, its old file's value moved in and the file deleted. A file whose
/// value differs from the store's is never deleted: it moves in when it is the newer one (`newer_in_file`).
pub fn load(store: &dyn Store, s: &Secret) -> Result<Held> {
    ask_once(s, || load_unlocked(store, s))
}

/// The secret, or a new one from `make` put in the store; `None` when the store can't be used. `make` runs under
/// the secret's lock, before the new value is put, so what it records lands before any other process can see the
/// new value.
pub fn load_or_create(store: &dyn Store, s: &Secret, make: impl FnOnce() -> Result<String>) -> Result<Option<String>> {
    let held = ask_once(s, || match load_unlocked(store, s)? {
        Held::Missing => put(store, s, &make()?),
        held => Ok(held),
    })?;
    Ok(match held {
        Held::Value(v) => Some(v),
        Held::Missing | Held::NoStore => None,
    })
}

/// Puts `value` in the store and deletes the old file, which it replaces; false when the store can't be used.
pub fn keep(store: &dyn Store, s: &Secret, value: &str) -> Result<bool> {
    let kept = named(s, locked(s, || Ok(matches!(put(store, s, value)?, Held::Value(_)))))?;
    if kept {
        remember(s, value);
    }
    Ok(kept)
}

/// Removes the secret from the store (when one is used) and its file; false when the store can't be used, so its
/// item may still be there.
pub fn delete(store: Option<&dyn Store>, s: &Secret) -> Result<bool> {
    forget(s);
    let cleared = match store.map(|store| store.delete(&s.account)) {
        None | Some(Ok(_)) => true,
        Some(Err(None)) => false,
        Some(Err(Some(e))) => return named(s, Err(e)),
    };
    s.remove_files(None)?;
    Ok(cleared)
}

/// Says once per process and secret that the secret stays in its file because the store can't be used.
pub fn warn_file(s: &Secret) {
    static WARNED: Mutex<BTreeSet<&'static str>> = Mutex::new(BTreeSet::new());
    if WARNED.lock().map(|mut w| w.insert(s.what)).unwrap_or(true) {
        eprintln!(
            "loom: the system's credential store can't be used here, so {} stays in {} (0600)",
            s.what,
            s.file.display()
        );
    }
}

fn load_unlocked(store: &dyn Store, s: &Secret) -> Result<Held> {
    match store.read(&s.account) {
        Ok(Some(v)) if (s.valid)(&v) => {
            return match newer_file(s, &v)? {
                Some(newer) => put(store, s, &newer),
                None => Ok(Held::Value(v)),
            };
        }
        Ok(_) => {}
        Err(None) => return Ok(Held::NoStore),
        Err(Some(e)) => return Err(e),
    }
    match s.read_file()? {
        Some(v) => put(store, s, &v),
        None => Ok(Held::Missing),
    }
}

/// The file's value when it is newer than the store's `held` (`newer_in_file`). A file holding `held` is a leftover
/// copy and is deleted; any other file is left as it is.
fn newer_file(s: &Secret, held: &str) -> Result<Option<String>> {
    match s.read_file()? {
        Some(f) if f == held => remove(&s.file).map(|()| None),
        Some(f) if s.newer_in_file => Ok(Some(f)),
        _ => Ok(None),
    }
}

/// Writes `value`, reads it back and only then deletes the old file.
fn put(store: &dyn Store, s: &Secret, value: &str) -> Result<Held> {
    match store.write(&s.account, &format!("loom: {}", s.what), value) {
        Ok(()) => {}
        Err(None) => return Ok(Held::NoStore),
        Err(Some(e)) => return Err(e),
    }
    match store.read(&s.account) {
        Ok(Some(stored)) if stored == value => {
            s.remove_files(Some(value))?;
            Ok(Held::Value(stored))
        }
        Ok(_) => Err(Error::internal(format!("the system's store did not keep {}", s.what))),
        Err(None) => Ok(Held::NoStore),
        Err(Some(e)) => Err(e),
    }
}

/// Runs `f` holding this secret's own lock, so two first uses never make or keep two different values. Each secret has
/// its own: a prompt the person hasn't answered for one never holds up another.
fn locked<T>(s: &Secret, f: impl FnOnce() -> Result<T>) -> Result<T> {
    // Beside the database, where every build takes it.
    let mut name = s.legacy.file_name().unwrap_or_default().to_os_string();
    name.push(".lock");
    let path = s.legacy.with_file_name(name);
    let lock = crate::sys::open_private(OpenOptions::new().write(true).create(true).truncate(false), &path)?;
    lock.lock()?;
    f()
}

fn remove(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

/// A lookup's answer, checked on a miss against a listing that never unlocks: an item that is there but was not
/// returned (a keyring whose unlock prompt was dismissed answers as if it had none) means the store can't be used
/// now, so `load_or_create` never makes a value over an existing item.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn looked_up(found: Option<String>, listed: impl FnOnce() -> Reply<bool>) -> Reply<Option<String>> {
    match found {
        Some(value) => Ok(Some(value)),
        None if listed()? => Err(None),
        None => Ok(None),
    }
}

#[cfg(windows)]
use credentials as system;
#[cfg(target_os = "macos")]
use keychain as system;
#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
use none as system;
#[cfg(target_os = "linux")]
use secret_service as system;

#[cfg(target_os = "macos")]
mod keychain {
    use security_framework::base::Error as SecError;
    use security_framework::passwords::{delete_generic_password, get_generic_password, set_generic_password};

    use super::{Reply, SERVICE};
    use crate::error::Error;

    pub const UNAVAILABLE: &str = "the Keychain is locked or can't be used in this session (unlock it with `security \
        unlock-keychain`, or sign in to this Mac in its own window)";
    const NOT_FOUND: i32 = -25300;
    /// No such keychain, not available, no default keychain, user interaction not allowed (a locked
    /// keychain in an ssh session): this Mac has no Keychain loom can use.
    const UNUSABLE: [i32; 4] = [-25294, -25291, -25307, -25308];
    /// The person answered Deny (errSecAuthFailed) or cancelled (errSecUserCanceled) the Keychain's prompt.
    const DENIED: [i32; 2] = [-25293, -128];

    fn failed(what: &str, e: SecError) -> Option<Error> {
        if DENIED.contains(&e.code()) {
            return Some(super::denied());
        }
        (!UNUSABLE.contains(&e.code())).then(|| {
            Error::internal(format!("Keychain {what}: {}", e.message().unwrap_or_else(|| e.code().to_string())))
        })
    }

    pub fn read(account: &str) -> Reply<Option<String>> {
        match get_generic_password(SERVICE, account) {
            Ok(bytes) => Ok(String::from_utf8(bytes).ok()),
            Err(e) if e.code() == NOT_FOUND => Ok(None),
            Err(e) => Err(failed("read", e)),
        }
    }

    pub fn write(account: &str, _label: &str, value: &str) -> Reply<()> {
        set_generic_password(SERVICE, account, value.as_bytes()).map_err(|e| failed("store", e))
    }

    pub fn delete(account: &str) -> Reply<bool> {
        match delete_generic_password(SERVICE, account) {
            Ok(()) => Ok(true),
            Err(e) if e.code() == NOT_FOUND => Ok(false),
            Err(e) => Err(failed("delete", e)),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::super::{Secret, System, load_or_create};
        use super::*;

        struct Item(String);

        impl Drop for Item {
            fn drop(&mut self) {
                let _ = delete_generic_password(SERVICE, &self.0);
            }
        }

        fn hex(t: &str) -> bool {
            t.len() >= 32 && t.bytes().all(|b| b.is_ascii_hexdigit())
        }

        #[test]
        fn migrates_a_token_file_once_then_reads_the_keychain() {
            let dir = std::env::temp_dir().join(format!("loom-keychain-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let db = dir.join(format!("loom-test-{}.db", std::process::id()));
            let secret = Secret::board(&db, "serve.token", "the board's token", hex);
            let item = Item(secret.account.clone());
            let old = "ab".repeat(32);
            std::fs::write(secret.legacy(), &old).unwrap();

            let Some(first) = load_or_create(&System, &secret, || Ok("cd".repeat(32))).unwrap() else {
                eprintln!("no usable Keychain here; skipping");
                return;
            };
            assert_eq!(first, old, "the file's token moved into the Keychain");
            assert!(!secret.file.exists() && !secret.legacy().exists(), "the token file is deleted after the move");
            assert_eq!(get_generic_password(SERVICE, &item.0).unwrap(), old.as_bytes());

            let again = load_or_create(&System, &secret, || Ok("cd".repeat(32))).unwrap().unwrap();
            assert_eq!(again, old, "later calls read the Keychain");
            assert!(!secret.file.exists(), "and create no file");
            let _ = std::fs::remove_dir_all(&dir);
        }

        #[test]
        fn creates_a_token_when_there_is_none() {
            let dir = std::env::temp_dir().join(format!("loom-keychain-new-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let db = dir.join(format!("loom-test-new-{}.db", std::process::id()));
            let secret = Secret::board(&db, "serve.token", "the board's token", hex);
            let _item = Item(secret.account.clone());
            let made = "ef".repeat(32);
            let Some(token) = load_or_create(&System, &secret, || Ok(made.clone())).unwrap() else { return };
            assert_eq!(token, made);
            assert_eq!(load_or_create(&System, &secret, || Ok("00".repeat(32))).unwrap().unwrap(), token);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}

/// Linux: the Secret Service through `secret-tool` (libsecret), at its fixed path with a clean environment apart
/// from the session bus it must reach.
#[cfg(target_os = "linux")]
mod secret_service {
    use std::io::Write;
    use std::path::Path;
    use std::process::{Command, Stdio};

    use super::{Reply, SERVICE};

    pub const SECRET_TOOL: &str = "/usr/bin/secret-tool";
    pub const UNAVAILABLE: &str = "the Secret Service can't be used here: its keyring is locked, or this session has \
        none (unlock the keyring from your desktop session; without one, install libsecret-tools and a keyring such \
        as GNOME Keyring or KWallet)";

    fn tool(args: &[&str]) -> Command {
        let mut c = Command::new(SECRET_TOOL);
        c.args(args).env_clear();
        for k in ["DBUS_SESSION_BUS_ADDRESS", "XDG_RUNTIME_DIR", "HOME", "LANG"] {
            if let Ok(v) = std::env::var(k) {
                c.env(k, v);
            }
        }
        c
    }

    /// `lookup` and `clear` exit 1 both for no such secret (silently) and for no Secret Service (saying why).
    fn quiet(args: &[&str]) -> Reply<Option<String>> {
        if !Path::new(SECRET_TOOL).is_file() {
            return Err(None);
        }
        let out = tool(args).stdin(Stdio::null()).output().map_err(|_| None)?;
        match (out.status.success(), out.stderr.is_empty()) {
            (true, _) => Ok(Some(String::from_utf8_lossy(&out.stdout).trim().to_string())),
            (false, true) => Ok(None),
            (false, false) => Err(None),
        }
    }

    pub fn read(account: &str) -> Reply<Option<String>> {
        super::looked_up(quiet(&["lookup", "service", SERVICE, "account", account])?, || listed(account))
    }

    /// Whether `search` lists an item for the account. Without `--unlock` it never asks to unlock, and it lists a
    /// locked item without its value.
    fn listed(account: &str) -> Reply<bool> {
        Ok(quiet(&["search", "service", SERVICE, "account", account])?.is_some_and(|out| !out.is_empty()))
    }

    pub fn write(account: &str, label: &str, value: &str) -> Reply<()> {
        let mut child = tool(&["store", "--label", label, "service", SERVICE, "account", account])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| None)?;
        let wrote = child.stdin.take().map(|mut i| i.write_all(value.as_bytes()));
        let ok = child.wait().map_err(|_| None)?.success();
        if ok && matches!(wrote, Some(Ok(()))) { Ok(()) } else { Err(None) }
    }

    pub fn delete(account: &str) -> Reply<bool> {
        quiet(&["clear", "service", SERVICE, "account", account]).map(|cleared| cleared.is_some())
    }
}

/// Windows: a generic credential in the Credential Manager.
#[cfg(windows)]
mod credentials {
    use windows::Win32::Foundation::{ERROR_NOT_FOUND, FILETIME};
    use windows::Win32::Security::Credentials::{
        CRED_FLAGS, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree, CredReadW,
        CredWriteW,
    };
    use windows::core::{HSTRING, PWSTR};

    use super::{Reply, SERVICE};

    pub const UNAVAILABLE: &str = "the Windows Credential Manager can't be used in this session (sign in to Windows \
        and use loom from your own desktop)";

    fn target(account: &str) -> String {
        format!("{SERVICE}:{account}")
    }

    pub fn read(account: &str) -> Reply<Option<String>> {
        let name = HSTRING::from(target(account));
        let mut cred: *mut CREDENTIALW = std::ptr::null_mut();
        // SAFETY: CredReadW fills `cred` with a buffer we free with CredFree once its blob is copied.
        match unsafe { CredReadW(&name, CRED_TYPE_GENERIC, None, &mut cred) } {
            Ok(()) => {
                let value = unsafe {
                    let c = &*cred;
                    let blob = std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize);
                    let v = String::from_utf8_lossy(blob).to_string();
                    CredFree(cred as *const _);
                    v
                };
                Ok(Some(value))
            }
            Err(e) if e.code() == ERROR_NOT_FOUND.to_hresult() => Ok(None),
            Err(_) => Err(None),
        }
    }

    pub fn write(account: &str, _label: &str, value: &str) -> Reply<()> {
        let mut name: Vec<u16> = target(account).encode_utf16().chain([0]).collect();
        let mut user: Vec<u16> = SERVICE.encode_utf16().chain([0]).collect();
        let mut blob = value.as_bytes().to_vec();
        let cred = CREDENTIALW {
            Flags: CRED_FLAGS(0),
            Type: CRED_TYPE_GENERIC,
            TargetName: PWSTR(name.as_mut_ptr()),
            Comment: PWSTR::null(),
            LastWritten: FILETIME::default(),
            CredentialBlobSize: blob.len() as u32,
            CredentialBlob: blob.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            AttributeCount: 0,
            Attributes: std::ptr::null_mut(),
            TargetAlias: PWSTR::null(),
            UserName: PWSTR(user.as_mut_ptr()),
        };
        // SAFETY: every pointer in `cred` points into a buffer alive for this call.
        unsafe { CredWriteW(&cred, 0) }.map_err(|_| None)
    }

    pub fn delete(account: &str) -> Reply<bool> {
        let name = HSTRING::from(target(account));
        match unsafe { CredDeleteW(&name, CRED_TYPE_GENERIC, None) } {
            Ok(()) => Ok(true),
            Err(e) if e.code() == ERROR_NOT_FOUND.to_hresult() => Ok(false),
            Err(_) => Err(None),
        }
    }
}

/// Any other system: no store loom knows.
#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
mod none {
    use super::Reply;

    pub const UNAVAILABLE: &str = "this system has no secure store loom knows";

    pub fn read(_account: &str) -> Reply<Option<String>> {
        Err(None)
    }

    pub fn write(_account: &str, _label: &str, _value: &str) -> Reply<()> {
        Err(None)
    }

    pub fn delete(_account: &str) -> Reply<bool> {
        Ok(false)
    }
}

/// A store in memory for tests: `usable` false answers as a system with no store does.
#[cfg(test)]
pub(crate) mod fake {
    use std::cell::{Cell, RefCell};
    use std::collections::BTreeMap;

    use super::{Reply, Store};

    #[derive(Default)]
    pub struct Fake {
        pub items: RefCell<BTreeMap<String, String>>,
        pub unusable: Cell<bool>,
        /// Answers every read, write and delete as the person's Deny.
        pub denies: Cell<bool>,
        /// How many reads reached it.
        pub reads: Cell<usize>,
        /// What happens while the person looks at the next read's prompt.
        pub meanwhile: RefCell<Option<Box<dyn FnOnce()>>>,
    }

    thread_local! {
        static THIS_THREAD: &'static Fake = Box::leak(Box::default());
    }

    /// The store `for_db` gives this thread's tests.
    pub fn this_thread() -> &'static Fake {
        THIS_THREAD.with(|f| *f)
    }

    impl Fake {
        pub fn unusable() -> Fake {
            Fake { unusable: Cell::new(true), ..Fake::default() }
        }

        /// The store becomes usable or not, as a keychain that locks and unlocks again.
        pub fn set_usable(&self, usable: bool) {
            self.unusable.set(!usable);
        }

        /// What another process keeps: the store changes, this process's copy doesn't.
        pub fn put(&self, s: &super::Secret, value: &str) {
            self.items.borrow_mut().insert(s.account.clone(), value.to_string());
        }

        /// The one value it holds, whatever its account.
        pub fn only(&self) -> Option<String> {
            let items = self.items.borrow();
            assert!(items.len() <= 1, "{items:?}");
            items.values().next().cloned()
        }
    }

    impl Store for Fake {
        fn read(&self, account: &str) -> Reply<Option<String>> {
            self.reads.set(self.reads.get() + 1);
            if let Some(happens) = self.meanwhile.take() {
                happens();
            }
            if self.denies.get() {
                return Err(Some(super::denied()));
            }
            if self.unusable.get() {
                return Err(None);
            }
            Ok(self.items.borrow().get(account).cloned())
        }

        fn write(&self, account: &str, _label: &str, value: &str) -> Reply<()> {
            if self.denies.get() {
                return Err(Some(super::denied()));
            }
            if self.unusable.get() {
                return Err(None);
            }
            self.items.borrow_mut().insert(account.to_string(), value.to_string());
            Ok(())
        }

        fn delete(&self, account: &str) -> Reply<bool> {
            if self.denies.get() {
                return Err(Some(super::denied()));
            }
            if self.unusable.get() {
                return Err(None);
            }
            Ok(self.items.borrow_mut().remove(account).is_some())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::Fake;
    use super::*;

    /// The store is read once per process for each secret: `loom serve`'s background link reads
    /// its secrets at start and its passes use that copy, so macOS asks once per item and binary. `forget` (a refused hub token) reads
    /// it again; `keep` and `delete` keep the copy in step.
    #[test]
    fn a_secret_is_read_from_the_store_once_per_process() {
        let dir = scratch("once");
        let s = Secret::new(&dir.join("loom.db"), "hub.token", "the hub token", hex);
        let store = Fake::default();
        keep(&store, &s, &"ab".repeat(32)).unwrap();
        let after_keep = store.reads.get();
        for _ in 0..5 {
            assert_eq!(load(&store, &s).unwrap(), Held::Value("ab".repeat(32)));
        }
        assert_eq!(store.reads.get(), after_keep, "no pass asks the store again");
        forget(&s);
        assert_eq!(load(&store, &s).unwrap(), Held::Value("ab".repeat(32)));
        assert_eq!(store.reads.get(), after_keep + 1, "forgotten: read once more");
        delete(Some(&store), &s).unwrap();
        assert_eq!(load(&store, &s).unwrap(), Held::Missing, "deleted: nothing kept in the process");
        let _ = fs::remove_dir_all(&dir);
    }

    /// Two threads want the same secret while the person is still being asked (the board answers while its background
    /// link waits on the prompt): the second takes the first one's answer, a value or a Deny, and asks nothing.
    #[test]
    fn a_thread_that_waited_for_the_prompt_takes_its_answer() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::mpsc::{Receiver, Sender, channel};

        /// Each read says it was asked, then waits for the person's answer.
        struct Prompt {
            reads: AtomicUsize,
            asked: Sender<()>,
            answer: Mutex<Receiver<Option<String>>>,
        }
        impl Store for Prompt {
            fn read(&self, _: &str) -> Reply<Option<String>> {
                self.reads.fetch_add(1, Ordering::SeqCst);
                self.asked.send(()).unwrap();
                // A second prompt finds no answer waiting: its sender is gone.
                match self.answer.lock().unwrap().recv() {
                    Ok(Some(value)) => Ok(Some(value)),
                    _ => Err(Some(denied())),
                }
            }
            fn write(&self, _: &str, _: &str, _: &str) -> Reply<()> {
                unreachable!("nothing is written")
            }
            fn delete(&self, _: &str) -> Reply<bool> {
                unreachable!("nothing is deleted")
            }
        }

        for (name, answer) in [("prompt-allowed", Some("ab".repeat(32))), ("prompt-denied", None)] {
            let dir = scratch(name);
            let secret = || Secret::new(&dir.join("loom.db"), "hub.token", "the hub token", hex);
            let (asked, was_asked) = channel();
            let (person, answers) = channel();
            let store = Prompt { reads: AtomicUsize::new(0), asked, answer: Mutex::new(answers) };
            let (first, second) = std::thread::scope(|threads| {
                let first = threads.spawn(|| load(&store, &secret()));
                was_asked.recv().unwrap();
                let (starting, started) = channel();
                let (store, secret) = (&store, &secret);
                let second = threads.spawn(move || {
                    starting.send(()).unwrap();
                    load(store, &secret())
                });
                started.recv().unwrap();
                // Time for the second thread to reach the lock; without it the test still passes, proving less.
                std::thread::sleep(std::time::Duration::from_millis(200));
                person.send(answer.clone()).unwrap();
                drop(person);
                (first.join().unwrap(), second.join().unwrap())
            });
            for got in [first, second] {
                match &answer {
                    Some(value) => assert_eq!(got.unwrap(), Held::Value(value.clone())),
                    None => assert!(is_denied(&got.unwrap_err())),
                }
            }
            assert_eq!(store.reads.load(Ordering::SeqCst), 1, "{name}: the person is asked once");
            let _ = fs::remove_dir_all(&dir);
        }
    }

    /// A prompt the person hasn't answered for one secret holds up that secret only: the board token is read while the
    /// link's team key waits (`loom ui` beside a running `loom serve`).
    #[test]
    fn a_prompt_for_one_secret_holds_up_no_other() {
        use std::sync::mpsc::{Receiver, Sender, channel};

        /// The team key's read waits for the person; every other secret is there at once.
        struct Asks(Sender<()>, Mutex<Receiver<()>>);
        impl Store for Asks {
            fn read(&self, account: &str) -> Reply<Option<String>> {
                if account.ends_with("#team.key") {
                    self.0.send(()).unwrap();
                    let _ = self.1.lock().unwrap().recv();
                }
                Ok(Some("ab".repeat(32)))
            }
            fn write(&self, _: &str, _: &str, _: &str) -> Reply<()> {
                unreachable!("nothing is written")
            }
            fn delete(&self, _: &str) -> Reply<bool> {
                unreachable!("nothing is deleted")
            }
        }

        let dir = scratch("own-locks");
        let db = dir.join("loom.db");
        let (asked, was_asked) = channel();
        let (person, answer) = channel();
        let store = Asks(asked, Mutex::new(answer));
        let (got, read) = channel();
        std::thread::scope(|threads| {
            threads.spawn(|| load(&store, &Secret::new(&db, "team.key", "the team key", hex)).unwrap());
            was_asked.recv().unwrap();
            threads.spawn(|| got.send(load(&store, &Secret::board(&db, "serve.token", "the board's token", hex)).unwrap()));
            let board = read.recv_timeout(std::time::Duration::from_secs(10));
            person.send(()).unwrap();
            assert_eq!(board.expect("the board token waits for no other secret"), Held::Value("ab".repeat(32)));
        });
        let _ = fs::remove_dir_all(&dir);
    }

    /// The person answered Deny on macOS's prompt. The refusal stands for this process and secret: later uses
    /// answer it at once and never ask the store again (no prompt every pass, no lock held behind one), and
    /// nothing is made in its place. A new link (another `under`) asks once more.
    #[test]
    fn a_refused_read_is_asked_once_not_on_every_pass() {
        let dir = scratch("denied");
        let token = Secret::new(&dir.join("loom.db"), "hub.token", "the hub token", hex).under("gen-1");
        let key = Secret::new(&dir.join("loom.db"), "team.key", "the team key", hex);
        let store = Fake::default();
        store.denies.set(true);
        for _ in 0..3 {
            let e = load(&store, &token).unwrap_err();
            assert!(is_denied(&e) && e.message.contains("Keychain Access"), "{}", e.message);
            assert!(e.message.contains("use the hub token") && e.message.contains("link join"), "{}", e.message);
        }
        assert_eq!(store.reads.get(), 1, "the refused read is asked once");
        for _ in 0..3 {
            let e = load_or_create(&store, &key, || Ok("cd".repeat(32))).unwrap_err();
            assert!(is_denied(&e) && e.message.contains("use the team key"), "{}", e.message);
            assert!(!e.message.contains("link join"), "only the hub token comes back with a link: {}", e.message);
        }
        assert_eq!(store.reads.get(), 2, "the team key's room pass asks once too");
        assert!(store.items.borrow().is_empty() && !key.file.exists(), "no second key is made over a refusal");
        let relinked = Secret::new(&dir.join("loom.db"), "hub.token", "the hub token", hex).under("gen-2");
        store.denies.set(false);
        store.put(&relinked, &"ab".repeat(32));
        assert_eq!(load(&store, &relinked).unwrap(), Held::Value("ab".repeat(32)), "a new link asks again");
        let _ = fs::remove_dir_all(&dir);
    }

    /// A Deny on putting or deleting a secret names the secret and says "use", never "read", and leaves later reads
    /// free to ask.
    #[test]
    fn a_refused_write_or_delete_names_its_secret() {
        let dir = scratch("denied-write");
        let token = Secret::new(&dir.join("loom.db"), "hub.token", "the hub token", hex).under("gen-1");
        let store = Fake::default();
        store.denies.set(true);
        let kept = keep(&store, &token, &"ab".repeat(32)).unwrap_err();
        let deleted = delete(Some(&store), &token).unwrap_err();
        for e in [&kept, &deleted] {
            assert!(is_denied(e) && e.message.contains("use the hub token"), "{}", e.message);
            assert!(!e.message.contains("read"), "{}", e.message);
        }
        store.denies.set(false);
        store.put(&token, &"ab".repeat(32));
        assert_eq!(load(&store, &token).unwrap(), Held::Value("ab".repeat(32)), "a refused write is not a refused read");
        let _ = fs::remove_dir_all(&dir);
    }

    fn hex(t: &str) -> bool {
        t.len() >= 32 && t.bytes().all(|b| b.is_ascii_hexdigit())
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("loom-store-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Linux's Secret Service answers a dismissed unlock prompt as it answers "no such item": a miss is checked
    /// against a listing, and an item that is there means the store can't be used now, never that there is none.
    #[test]
    fn a_miss_with_an_item_listed_is_a_store_that_cant_be_used_now() {
        assert!(matches!(looked_up(None, || Ok(true)), Err(None)), "listed but not returned");
        assert!(matches!(looked_up(None, || Ok(false)), Ok(None)), "no item at all");
        assert!(matches!(looked_up(None, || Err(None)), Err(None)), "no listing either");
        let found = looked_up(Some("ab".into()), || panic!("a value needs no listing"));
        assert!(matches!(found.as_ref().map(Option::as_deref), Ok(Some("ab"))));
    }

    #[test]
    fn the_board_token_keeps_the_database_path_and_other_secrets_add_their_file() {
        let dir = scratch("accounts");
        let db = dir.join("loom.db");
        let real = fs::canonicalize(&dir).unwrap().join("loom.db").display().to_string();
        assert_eq!(Secret::board(&db, "serve.token", "the board's token", hex).account, real);
        assert_eq!(Secret::new(&db, "hub.token", "the hub token", hex).account, format!("{real}#hub.token"));
        assert_eq!(Secret::new(&db, "team.key", "the team key", hex).file, dir.join("vault").join("team.key"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_old_file_moves_into_the_store_once_and_is_deleted() {
        let dir = scratch("move");
        let s = Secret::new(&dir.join("loom.db"), "hub.token", "the hub token", hex);
        let old = "ab".repeat(32);
        fs::write(s.legacy(), &old).unwrap();
        let store = Fake::default();
        assert_eq!(load(&store, &s).unwrap(), Held::Value(old.clone()));
        assert!(!s.file.exists() && !s.legacy().exists(), "the old file is gone");
        assert_eq!(store.only().as_deref(), Some(old.as_str()));
        assert_eq!(load(&store, &s).unwrap(), Held::Value(old.clone()), "later: read from the store");
        fs::write(&s.file, "cd".repeat(32)).unwrap();
        assert_eq!(load(&store, &s).unwrap(), Held::Value(old.clone()), "the store wins over a file that came back");
        assert!(s.file.exists(), "a file that differs is never deleted");
        fs::write(&s.file, &old).unwrap();
        assert_eq!(load(&store, &s).unwrap(), Held::Value(old), "a copy of the store's value");
        assert!(!s.file.exists(), "is a leftover and goes");
        let _ = fs::remove_dir_all(&dir);
    }

    /// A store that was unusable for a while never costs a value written meanwhile: the hub token's file, written
    /// only then, is the newer one and moves in; any other secret keeps the store's value and the file stays.
    #[test]
    fn a_file_written_while_the_store_was_away_is_never_lost() {
        let dir = scratch("away");
        let db = dir.join("loom.db");
        let (old, new) = ("ab".repeat(32), "cd".repeat(32));
        let store = Fake::default();
        let token = Secret::new(&db, "hub.token", "the hub token", hex).newer_in_file();
        assert!(keep(&store, &token, &old).unwrap());
        store.set_usable(false);
        assert!(!keep(&store, &token, &new).unwrap());
        token.write_file(&new).unwrap();
        assert_eq!(load(&store, &token).unwrap(), Held::NoStore);
        store.set_usable(true);
        assert_eq!(load(&store, &token).unwrap(), Held::Value(new.clone()), "the newer file moves in");
        assert_eq!((store.only(), token.file.exists()), (Some(new.clone()), false));
        forget(&token);
        assert_eq!(load(&store, &token).unwrap(), Held::Value(new.clone()), "and stays");

        let store = Fake::default();
        let key = Secret::new(&db, "team.key", "the team key", hex);
        assert_eq!(load_or_create(&store, &key, || Ok(old.clone())).unwrap(), Some(old.clone()));
        key.write_file(&new).unwrap();
        assert_eq!(load_or_create(&store, &key, || panic!("a second key")).unwrap(), Some(old.clone()));
        forget(&key);
        assert_eq!(load(&store, &key).unwrap(), Held::Value(old), "the store's key wins");
        assert_eq!(fs::read_to_string(&key.file).unwrap(), new, "and the file is never deleted");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unusable_store_says_so_and_keeps_the_old_file() {
        let dir = scratch("none");
        let s = Secret::new(&dir.join("loom.db"), "hub.token", "the hub token", hex);
        s.write_file(&"cd".repeat(32)).unwrap();
        assert_eq!(load(&Fake::unusable(), &s).unwrap(), Held::NoStore);
        assert_eq!(load_or_create(&Fake::unusable(), &s, || Ok("ef".repeat(32))).unwrap(), None);
        assert!(!keep(&Fake::unusable(), &s, &"ef".repeat(32)).unwrap());
        assert!(s.file.exists(), "nothing is lost while the store is away");
        fs::remove_file(&s.file).unwrap();
        assert_eq!(load(&Fake::default(), &s).unwrap(), Held::Missing, "neither holds one");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_or_create_makes_one_value_and_keeps_it() {
        let dir = scratch("create");
        let s = Secret::new(&dir.join("loom.db"), "team.key", "the team key", hex);
        let store = Fake::default();
        let made = load_or_create(&store, &s, || Ok("ab".repeat(32))).unwrap();
        assert_eq!(made, Some("ab".repeat(32)));
        let again = load_or_create(&store, &s, || panic!("made a second value")).unwrap();
        assert_eq!(again, made);
        assert!(!s.file.exists(), "made in the store, never in a file");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn delete_clears_the_store_and_the_file() {
        let dir = scratch("delete");
        let s = Secret::new(&dir.join("loom.db"), "hub.token", "the hub token", hex);
        let store = Fake::default();
        assert!(keep(&store, &s, &"ab".repeat(32)).unwrap());
        s.write_file(&"cd".repeat(32)).unwrap();
        fs::write(s.legacy(), "ef".repeat(32)).unwrap();
        delete(Some(&store), &s).unwrap();
        assert_eq!(store.only(), None);
        assert!(!s.file.exists() && !s.legacy().exists(), "an older build's copy beside the database goes too");
        let _ = fs::remove_dir_all(&dir);
    }
}
