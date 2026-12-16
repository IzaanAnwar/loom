//! The board token: the board acts as the owner, so it lives only where the system guards it (CER-647).
//! - macOS: the Keychain (generic password, service "loom", account = the database path); macOS asks before any
//!   other program reads it, so an agent can't just `cat` it.
//! - Windows: the Credential Manager (generic credential `loom:<database path>`).
//! - Linux: the Secret Service (GNOME Keyring, KWallet) through `/usr/bin/secret-tool`, attributes service=loom and
//!   account=<database path>.
//!
//! Only the Keychain asks before another program reads the token. Any program running as the user reads the
//! Credential Manager entry or the Secret Service item without a prompt: no weaker than the old 0600 file, but no
//! barrier to a script an agent writes and runs (kept as built, D-1102; CONTRACT's threat model says so).
//!
//! Never a readable file: without a usable store the board refuses to start and says how to fix it. An old token
//! file is moved into the store and deleted. Only a test database (born with `LOOM_OWNER_PROOF=off`, D-648) may keep
//! it in a 0600 file next to the database, with the store unavailable or `LOOM_TOKEN_STORE=file`.

use std::fs::{self, OpenOptions};
use std::io::Write;
#[cfg(unix)]
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::error::{Error, Result};

pub const FILE_NAME: &str = "serve.token";
/// A re-exec hands the token to the new binary on this inherited pipe, so it never asks the Keychain again (a new
/// binary has a new code signature, and macOS would prompt before the board and search could start).
#[cfg_attr(not(unix), allow(dead_code))]
pub const HANDOFF_FD: &str = "LOOM_SERVE_TOKEN_FD";

/// A pipe's read end holding `token`, left open across exec; the caller closes it if the exec fails.
#[cfg(unix)]
pub fn handoff(token: &str) -> std::io::Result<i32> {
    let mut fds = [0i32; 2];
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    let [read, write] = fds;
    let mut w = unsafe { <fs::File as std::os::fd::FromRawFd>::from_raw_fd(write) };
    let wrote = w.write_all(token.as_bytes());
    drop(w);
    let flags = unsafe { libc::fcntl(read, libc::F_GETFD) };
    if wrote.is_err() || flags < 0 || unsafe { libc::fcntl(read, libc::F_SETFD, flags & !libc::FD_CLOEXEC) } < 0 {
        unsafe { libc::close(read) };
        return Err(wrote.err().unwrap_or_else(std::io::Error::last_os_error));
    }
    Ok(read)
}

/// Windows never re-execs (`reexec::watch`), so nothing is handed over.
#[cfg(not(unix))]
pub fn inherited() -> Option<String> {
    None
}

/// The token an old serve handed over before exec'ing this one; the fd is closed and the variable cleared.
#[cfg(unix)]
pub fn inherited() -> Option<String> {
    let fd: i32 = std::env::var(HANDOFF_FD).ok()?.parse().ok()?;
    unsafe { std::env::remove_var(HANDOFF_FD) };
    if fd < 3 {
        return None;
    }
    let mut f = unsafe { <fs::File as std::os::fd::FromRawFd>::from_raw_fd(fd) };
    let mut s = String::new();
    Read::by_ref(&mut f).take(256).read_to_string(&mut s).ok()?;
    let t = s.trim().to_string();
    valid(&t).then_some(t)
}

pub fn load_or_create(db: &Path) -> Result<String> {
    // A test database never asks for owner proof; it alone may keep the token in a file.
    let test_db = crate::owner::mode() == crate::owner::Mode::Off;
    load_or_create_for(db, test_db, &std::env::var("LOOM_TOKEN_STORE").unwrap_or_default())
}

fn load_or_create_for(db: &Path, test_db: bool, store: &str) -> Result<String> {
    let file = db.parent().map(|d| d.join(FILE_NAME)).unwrap_or_else(|| PathBuf::from(FILE_NAME));
    match store {
        "file" if test_db => return file_store(&file),
        "file" => return Err(Error::refused(FILE_REFUSED)),
        "" | "keychain" | "system" => {}
        other => return Err(Error::usage(format!("LOOM_TOKEN_STORE is system or file, not {other:?}"))),
    }
    match system::load_or_migrate(&account(db), &file)? {
        Some(token) => Ok(token),
        None if test_db => file_store(&file),
        None => Err(Error::refused(format!(
            "the board's token can't be kept safe here: {}. loom never keeps it in a file another program could \
             read, so the board did not start.",
            system::UNAVAILABLE
        ))),
    }
}

/// Why `LOOM_TOKEN_STORE=file` is refused on a real database.
const FILE_REFUSED: &str = "LOOM_TOKEN_STORE=file would keep the board's token in a file any program of yours could \
    read and then act as the owner on the board; loom allows it only for test databases. Unset it to use the \
    system's store.";

fn account(db: &Path) -> String {
    let dir = db.parent().and_then(|d| fs::canonicalize(d).ok());
    match (dir, db.file_name()) {
        (Some(dir), Some(name)) => dir.join(name).display().to_string(),
        _ => db.display().to_string(),
    }
}

fn valid(t: &str) -> bool {
    t.len() >= 32 && t.bytes().all(|b| b.is_ascii_hexdigit())
}

fn read_file(path: &Path) -> Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(s) if valid(s.trim()) => Ok(Some(s.trim().to_string())),
        Ok(_) => Ok(None),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// `n` random bytes as hex.
pub(crate) fn random_hex(n: usize) -> Result<String> {
    let mut bytes = vec![0u8; n];
    crate::sys::random(&mut bytes)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn new_token() -> Result<String> {
    random_hex(32)
}

fn file_store(path: &Path) -> Result<String> {
    if let Some(token) = read_file(path)? {
        crate::sys::make_private(path)?;
        return Ok(token);
    }
    let token = new_token()?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut f = crate::sys::open_private(OpenOptions::new().write(true).create(true).truncate(true), path)?;
    crate::sys::make_private(path)?;
    f.write_all(token.as_bytes())?;
    Ok(token)
}

#[cfg(target_os = "macos")]
use keychain as system;
#[cfg(windows)]
use credentials as system;
#[cfg(target_os = "linux")]
use secret_service as system;
#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
use none as system;

#[cfg(target_os = "macos")]
mod keychain {
    use std::path::Path;

    use security_framework::base::Error as SecError;
    use security_framework::passwords::{get_generic_password, set_generic_password};

    use super::{new_token, read_file, valid};
    use crate::error::{Error, Result};

    pub const SERVICE: &str = "loom";
    pub const UNAVAILABLE: &str = "the Keychain is locked or unavailable (unlock it with `security unlock-keychain`, \
        or sign in to this Mac in its own window) and start the board again";
    const NOT_FOUND: i32 = -25300;
    /// No such keychain, not available, no default keychain, user interaction not allowed (a locked
    /// keychain in an ssh session): this Mac has no Keychain loom can use.
    const UNUSABLE: [i32; 4] = [-25294, -25291, -25307, -25308];

    fn failed(what: &str, e: SecError) -> Error {
        Error::internal(format!("Keychain {what}: {}", e.message().unwrap_or_else(|| e.code().to_string())))
    }

    /// The stored token, moving an existing token file into the Keychain once; `None` without a Keychain.
    pub fn load_or_migrate(account: &str, legacy: &Path) -> Result<Option<String>> {
        match get_generic_password(SERVICE, account) {
            Ok(bytes) => {
                if let Some(token) = String::from_utf8(bytes).ok().filter(|t| valid(t)) {
                    remove(legacy)?;
                    return Ok(Some(token));
                }
            }
            Err(e) if e.code() == NOT_FOUND => {}
            Err(e) if UNUSABLE.contains(&e.code()) => return Ok(None),
            Err(e) => return Err(failed("read", e)),
        }
        let token = match read_file(legacy)? {
            Some(t) => t,
            None => new_token()?,
        };
        match set_generic_password(SERVICE, account, token.as_bytes()) {
            Ok(()) => {}
            Err(e) if UNUSABLE.contains(&e.code()) => return Ok(None),
            Err(e) => return Err(failed("store", e)),
        }
        remove(legacy)?;
        let stored = get_generic_password(SERVICE, account).map_err(|e| failed("read back", e))?;
        Ok(Some(String::from_utf8(stored).map_err(|_| Error::internal("Keychain token is not text"))?))
    }

    use super::remove;

    pub fn get_secret(account: &str) -> Result<Option<String>> {
        match get_generic_password(SERVICE, account) {
            Ok(bytes) => Ok(String::from_utf8(bytes).ok()),
            Err(e) if e.code() == NOT_FOUND => Ok(None),
            Err(e) if UNUSABLE.contains(&e.code()) => Err(Error::refused(UNAVAILABLE)),
            Err(e) => Err(failed("read", e)),
        }
    }

    pub fn put_secret(account: &str, value: &str, _label: &str) -> Result<()> {
        match set_generic_password(SERVICE, account, value.as_bytes()) {
            Ok(()) => Ok(()),
            Err(e) if UNUSABLE.contains(&e.code()) => Err(Error::refused(UNAVAILABLE)),
            Err(e) => Err(failed("store", e)),
        }
    }

    pub fn delete_secret(account: &str) -> Result<bool> {
        match security_framework::passwords::delete_generic_password(SERVICE, account) {
            Ok(()) => Ok(true),
            Err(e) if e.code() == NOT_FOUND => Ok(false),
            Err(e) => Err(failed("delete", e)),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use security_framework::passwords::delete_generic_password;

        struct Item(String);

        impl Drop for Item {
            fn drop(&mut self) {
                let _ = delete_generic_password(SERVICE, &self.0);
            }
        }

        #[test]
        fn migrates_a_token_file_once_then_reads_the_keychain() {
            let dir = std::env::temp_dir().join(format!("loom-keychain-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let legacy = dir.join("serve.token");
            let item = Item(format!("{}/loom-test-{}.db", dir.display(), std::process::id()));
            let old = "ab".repeat(32);
            std::fs::write(&legacy, &old).unwrap();

            let Some(first) = load_or_migrate(&item.0, &legacy).unwrap() else {
                eprintln!("no usable Keychain here; skipping");
                return;
            };
            assert_eq!(first, old, "the file's token moved into the Keychain");
            assert!(!legacy.exists(), "the token file is deleted after the move");
            assert_eq!(get_generic_password(SERVICE, &item.0).unwrap(), old.as_bytes());

            let again = load_or_migrate(&item.0, &legacy).unwrap().unwrap();
            assert_eq!(again, old, "later calls read the Keychain");
            assert!(!legacy.exists(), "and create no file");
            let _ = std::fs::remove_dir_all(&dir);
        }

        #[test]
        fn creates_a_token_when_there_is_none() {
            let dir = std::env::temp_dir().join(format!("loom-keychain-new-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let item = Item(format!("{}/loom-test-new-{}.db", dir.display(), std::process::id()));
            let Some(token) = load_or_migrate(&item.0, &dir.join("serve.token")).unwrap() else { return };
            assert!(valid(&token));
            assert_eq!(load_or_migrate(&item.0, &dir.join("serve.token")).unwrap().unwrap(), token);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}

/// Deletes the old token file once the token is in the system's store.
fn remove(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

/// The token the store holds, or the old file's moved into it, or a new one; `None` when the store can't be used.
/// `read` is `Ok(None)` when the store has no token and `Err(None)` when it can't be used. (macOS keeps its own
/// Keychain flow; tests use this one everywhere.)
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn migrate(
    read: impl Fn() -> std::result::Result<Option<String>, Option<Error>>,
    write: impl Fn(&str) -> std::result::Result<(), Option<Error>>,
    legacy: &Path,
) -> Result<Option<String>> {
    match read() {
        Ok(Some(token)) if valid(&token) => {
            remove(legacy)?;
            return Ok(Some(token));
        }
        Ok(_) => {}
        Err(None) => return Ok(None),
        Err(Some(e)) => return Err(e),
    }
    let token = match read_file(legacy)? {
        Some(t) => t,
        None => new_token()?,
    };
    match write(&token) {
        Ok(()) => {}
        Err(None) => return Ok(None),
        Err(Some(e)) => return Err(e),
    }
    match read() {
        Ok(Some(stored)) if stored == token => {
            remove(legacy)?;
            Ok(Some(token))
        }
        Ok(_) => Err(Error::internal("the system's store did not keep the board's token")),
        Err(None) => Ok(None),
        Err(Some(e)) => Err(e),
    }
}

/// Linux: the Secret Service through `secret-tool` (libsecret), at its fixed path with a clean environment apart
/// from the session bus it must reach.
#[cfg(target_os = "linux")]
mod secret_service {
    use std::io::Write;
    use std::path::Path;
    use std::process::{Command, Stdio};

    use crate::error::{Error, Result};

    pub const SECRET_TOOL: &str = "/usr/bin/secret-tool";
    pub const UNAVAILABLE: &str = "this Linux has no Secret Service loom can use (install libsecret-tools and a \
        keyring such as GNOME Keyring or KWallet, and run the board from your desktop session)";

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

    fn read(account: &str) -> std::result::Result<Option<String>, Option<Error>> {
        if !Path::new(SECRET_TOOL).is_file() {
            return Err(None);
        }
        let out = tool(&["lookup", "service", super::keychain_service(), "account", account])
            .stdin(Stdio::null())
            .output()
            .map_err(|_| None)?;
        // `lookup` exits 1 both for no such secret (silently) and for no Secret Service (saying why).
        match (out.status.success(), out.stderr.is_empty()) {
            (true, _) => Ok(Some(String::from_utf8_lossy(&out.stdout).trim().to_string())),
            (false, true) => Ok(None),
            (false, false) => Err(None),
        }
    }

    fn write(account: &str, token: &str, label: &str) -> std::result::Result<(), Option<Error>> {
        let mut child = tool(&["store", "--label", label, "service", super::keychain_service(), "account", account])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| None)?;
        let wrote = child.stdin.take().map(|mut i| i.write_all(token.as_bytes()));
        let ok = child.wait().map_err(|_| None)?.success();
        if ok && matches!(wrote, Some(Ok(()))) { Ok(()) } else { Err(None) }
    }

    pub fn load_or_migrate(account: &str, legacy: &Path) -> Result<Option<String>> {
        super::migrate(|| read(account), |t| write(account, t, "loom board"), legacy)
    }

    pub fn get_secret(account: &str) -> Result<Option<String>> {
        read(account).map(|v| v.filter(|v| !v.is_empty())).map_err(|e| e.unwrap_or_else(|| Error::refused(UNAVAILABLE)))
    }

    pub fn put_secret(account: &str, value: &str, label: &str) -> Result<()> {
        write(account, value, label).map_err(|e| e.unwrap_or_else(|| Error::refused(UNAVAILABLE)))
    }

    pub fn delete_secret(account: &str) -> Result<bool> {
        let had = get_secret(account)?.is_some();
        let out = tool(&["clear", "service", super::keychain_service(), "account", account])
            .stdin(Stdio::null())
            .output()
            .map_err(|_| Error::refused(UNAVAILABLE))?;
        if !out.status.success() && had {
            return Err(Error::internal("the Secret Service did not delete the item"));
        }
        Ok(had)
    }
}

/// Windows: a generic credential in the Credential Manager.
#[cfg(windows)]
mod credentials {
    use std::path::Path;

    use windows::Win32::Foundation::{ERROR_NOT_FOUND, FILETIME};
    use windows::Win32::Security::Credentials::{
        CRED_FLAGS, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree, CredReadW,
        CredWriteW,
    };
    use windows::core::{HSTRING, PWSTR};

    use crate::error::{Error, Result};

    pub const UNAVAILABLE: &str = "the Windows Credential Manager can't be used in this session (sign in to Windows \
        and start the board from your own desktop)";

    fn target(account: &str) -> HSTRING {
        HSTRING::from(format!("{}:{account}", super::keychain_service()))
    }

    fn read(account: &str) -> std::result::Result<Option<String>, Option<Error>> {
        let name = target(account);
        let mut cred: *mut CREDENTIALW = std::ptr::null_mut();
        // SAFETY: CredReadW fills `cred` with a buffer we free with CredFree once its blob is copied.
        match unsafe { CredReadW(&name, CRED_TYPE_GENERIC, None, &mut cred) } {
            Ok(()) => {
                let token = unsafe {
                    let c = &*cred;
                    let blob = std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize);
                    let t = String::from_utf8_lossy(blob).to_string();
                    CredFree(cred as *const _);
                    t
                };
                Ok(Some(token))
            }
            Err(e) if e.code() == ERROR_NOT_FOUND.to_hresult() => Ok(None),
            Err(_) => Err(None),
        }
    }

    fn write(account: &str, token: &str) -> std::result::Result<(), Option<Error>> {
        let mut name: Vec<u16> = format!("{}:{account}", super::keychain_service()).encode_utf16().chain([0]).collect();
        let mut user: Vec<u16> = "loom".encode_utf16().chain([0]).collect();
        let mut blob = token.as_bytes().to_vec();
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

    pub fn load_or_migrate(account: &str, legacy: &Path) -> Result<Option<String>> {
        super::migrate(|| read(account), |t| write(account, t), legacy)
    }

    pub fn get_secret(account: &str) -> Result<Option<String>> {
        read(account).map_err(|e| e.unwrap_or_else(|| Error::refused(UNAVAILABLE)))
    }

    pub fn put_secret(account: &str, value: &str, _label: &str) -> Result<()> {
        write(account, value).map_err(|e| e.unwrap_or_else(|| Error::refused(UNAVAILABLE)))
    }

    pub fn delete_secret(account: &str) -> Result<bool> {
        // SAFETY: the target name is a valid wide string for the call.
        match unsafe { CredDeleteW(&target(account), CRED_TYPE_GENERIC, None) } {
            Ok(()) => Ok(true),
            Err(e) if e.code() == ERROR_NOT_FOUND.to_hresult() => Ok(false),
            Err(_) => Err(Error::refused(UNAVAILABLE)),
        }
    }
}

/// Any other system: no store loom knows.
#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
mod none {
    use std::path::Path;

    use crate::error::Result;

    pub const UNAVAILABLE: &str = "this system has no secure store loom knows";

    pub fn load_or_migrate(_account: &str, _legacy: &Path) -> Result<Option<String>> {
        Ok(None)
    }

    pub fn get_secret(_account: &str) -> Result<Option<String>> {
        Ok(None)
    }

    pub fn put_secret(_account: &str, _value: &str, _label: &str) -> Result<()> {
        Err(crate::error::Error::refused(UNAVAILABLE))
    }

    pub fn delete_secret(_account: &str) -> Result<bool> {
        Ok(false)
    }
}

/// CER-783: another secret loom keeps in the same system store as the board token, under the same service and its
/// own account (`github:<host>` for a GitHub sign-in). Never a file: without a usable store, `put` is refused.
pub mod secret {
    use crate::error::Result;

    pub fn get(account: &str) -> Result<Option<String>> {
        super::system::get_secret(account)
    }

    pub fn put(account: &str, value: &str, label: &str) -> Result<()> {
        super::system::put_secret(account, value, label)
    }

    pub fn delete(account: &str) -> Result<bool> {
        super::system::delete_secret(account)
    }
}

/// The store's service name, the same on every system.
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn keychain_service() -> &'static str {
    "loom"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn a_handed_over_token_is_read_once_from_its_pipe() {
        let token = "cd".repeat(32);
        let fd = handoff(&token).unwrap();
        unsafe { std::env::set_var(HANDOFF_FD, fd.to_string()) };
        assert_eq!(inherited().as_deref(), Some(token.as_str()));
        assert!(std::env::var(HANDOFF_FD).is_err(), "cleared, so a later exec never reuses it");
        assert_eq!(inherited(), None);
    }

    /// CER-647: a real database never gets a token file, whatever `LOOM_TOKEN_STORE` says.
    #[test]
    fn a_real_database_never_gets_a_token_file() {
        let dir = std::env::temp_dir().join(format!("loom-token-real-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let db = dir.join("loom.db");
        let refused = load_or_create_for(&db, false, "file").unwrap_err();
        assert_eq!(refused.code, crate::error::ErrorCode::Refused);
        assert!(refused.message.contains("only for test databases"), "{}", refused.message);
        assert!(!dir.join(FILE_NAME).exists(), "no token file was written");
        assert!(load_or_create_for(&db, true, "file").is_ok(), "a test database may keep one");
        assert!(dir.join(FILE_NAME).exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn migrate_moves_an_old_file_into_the_store_and_deletes_it() {
        use std::cell::RefCell;
        let dir = std::env::temp_dir().join(format!("loom-token-migrate-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let legacy = dir.join(FILE_NAME);
        let old = "ab".repeat(32);
        fs::write(&legacy, &old).unwrap();
        let store: RefCell<Option<String>> = RefCell::new(None);
        let read = || Ok(store.borrow().clone());
        let write = |t: &str| {
            *store.borrow_mut() = Some(t.to_string());
            Ok(())
        };
        assert_eq!(migrate(read, write, &legacy).unwrap(), Some(old.clone()));
        assert!(!legacy.exists(), "the old file is gone");
        assert_eq!(store.borrow().as_deref(), Some(old.as_str()));
        // Later: read from the store, no file appears.
        assert_eq!(migrate(read, write, &legacy).unwrap(), Some(old));
        assert!(!legacy.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unusable_store_gives_no_token_and_keeps_the_old_file() {
        let dir = std::env::temp_dir().join(format!("loom-token-none-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let legacy = dir.join(FILE_NAME);
        fs::write(&legacy, "cd".repeat(32)).unwrap();
        assert_eq!(migrate(|| Err(None), |_| Ok(()), &legacy).unwrap(), None, "a store that can't be read");
        assert_eq!(migrate(|| Ok(None), |_| Err(None), &legacy).unwrap(), None, "a store that can't be written");
        assert!(legacy.exists(), "nothing is lost while the store is away");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_file_store_creates_a_0600_token_and_reuses_it() {
        let dir = std::env::temp_dir().join(format!("loom-token-file-{}", std::process::id()));
        let path = dir.join(FILE_NAME);
        let token = file_store(&path).unwrap();
        assert!(valid(&token));
        if cfg!(unix) {
            assert_eq!(crate::sys::mode(&fs::metadata(&path).unwrap()), Some(0o600));
        }
        assert_eq!(file_store(&path).unwrap(), token);
        let _ = fs::remove_dir_all(&dir);
    }
}
