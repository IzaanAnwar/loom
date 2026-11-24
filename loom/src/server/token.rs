//! The board token. On macOS it lives in the Keychain (generic password, service "loom", account = the
//! database path); macOS asks before any other program reads it, so an agent can't just `cat` it.
//! Elsewhere, or where this Mac has no usable Keychain, it is a 0600 file next to the database.
//! `LOOM_TOKEN_STORE=file` forces the file.

use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use crate::error::{Error, Result};

pub const FILE_NAME: &str = "serve.token";
/// A re-exec hands the token to the new binary on this inherited pipe, so it never asks the Keychain again (a new
/// binary has a new code signature, and macOS would prompt before the board and search could start).
pub const HANDOFF_FD: &str = "LOOM_SERVE_TOKEN_FD";

/// A pipe's read end holding `token`, left open across exec; the caller closes it if the exec fails.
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

/// The token an old serve handed over before exec'ing this one; the fd is closed and the variable cleared.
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
    let file = db.parent().map(|d| d.join(FILE_NAME)).unwrap_or_else(|| PathBuf::from(FILE_NAME));
    match std::env::var("LOOM_TOKEN_STORE").unwrap_or_default().as_str() {
        "file" => return file_store(&file),
        "" | "keychain" => {}
        other => return Err(Error::usage(format!("LOOM_TOKEN_STORE is keychain or file, not {other:?}"))),
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(token) = keychain::load_or_migrate(&account(db), &file)? {
            return Ok(token);
        }
        eprintln!(
            "loom: the Keychain is locked or unavailable; using a temporary token file {} that is replaced \
             (and browsers signed out) once the Keychain can be read again",
            file.display()
        );
    }
    file_store(&file)
}

#[cfg(target_os = "macos")]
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
    fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn new_token() -> Result<String> {
    random_hex(32)
}

fn file_store(path: &Path) -> Result<String> {
    if let Some(token) = read_file(path)? {
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
        return Ok(token);
    }
    let token = new_token()?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut f = OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    f.write_all(token.as_bytes())?;
    Ok(token)
}

#[cfg(target_os = "macos")]
mod keychain {
    use std::path::Path;

    use security_framework::base::Error as SecError;
    use security_framework::passwords::{get_generic_password, set_generic_password};

    use super::{new_token, read_file, valid};
    use crate::error::{Error, Result};

    pub const SERVICE: &str = "loom";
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

    fn remove(path: &Path) -> Result<()> {
        match std::fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_handed_over_token_is_read_once_from_its_pipe() {
        let token = "cd".repeat(32);
        let fd = handoff(&token).unwrap();
        unsafe { std::env::set_var(HANDOFF_FD, fd.to_string()) };
        assert_eq!(inherited().as_deref(), Some(token.as_str()));
        assert!(std::env::var(HANDOFF_FD).is_err(), "cleared, so a later exec never reuses it");
        assert_eq!(inherited(), None);
    }

    #[test]
    fn the_file_store_creates_a_0600_token_and_reuses_it() {
        let dir = std::env::temp_dir().join(format!("loom-token-file-{}", std::process::id()));
        let path = dir.join(FILE_NAME);
        let token = file_store(&path).unwrap();
        assert!(valid(&token));
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(file_store(&path).unwrap(), token);
        let _ = fs::remove_dir_all(&dir);
    }
}
