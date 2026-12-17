//! The board token: the board acts as the owner, so it lives only where the system guards it (CER-647): the
//! system's credential store (`system_store`), item service "loom", account = the database path.
//!
//! Never a readable file: without a usable store the board refuses to start and says how to fix it. An old token
//! file is moved into the store and deleted. Only a test database (born with `LOOM_OWNER_PROOF=off`, D-648) may keep
//! it in a 0600 file next to the database, with the store unavailable or `LOOM_TOKEN_STORE=file`.

#[cfg(unix)]
use std::fs;
#[cfg(unix)]
use std::io::{Read, Write};
use std::path::Path;

use crate::error::{Error, Result};
use crate::system_store::{self, Secret, System};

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
    let secret = Secret::board(db, FILE_NAME, "the board's token", valid);
    match store {
        "file" if test_db => return file_store(&secret),
        "file" => return Err(Error::refused(FILE_REFUSED)),
        "" | "keychain" | "system" => {}
        other => return Err(Error::usage(format!("LOOM_TOKEN_STORE is system or file, not {other:?}"))),
    }
    match system_store::load_or_create(&System, &secret, new_token)? {
        Some(token) => Ok(token),
        None if test_db => file_store(&secret),
        None => Err(Error::refused(format!(
            "the board's token can't be kept safe here: {}, then start the board again. loom never keeps it in a \
             file another program could read, so the board did not start.",
            system_store::UNAVAILABLE
        ))),
    }
}

/// Why `LOOM_TOKEN_STORE=file` is refused on a real database.
const FILE_REFUSED: &str = "LOOM_TOKEN_STORE=file would keep the board's token in a file any program of yours could \
    read and then act as the owner on the board; loom allows it only for test databases. Unset it to use the \
    system's store.";

fn valid(t: &str) -> bool {
    t.len() >= 32 && t.bytes().all(|b| b.is_ascii_hexdigit())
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

fn file_store(secret: &Secret) -> Result<String> {
    if let Some(token) = secret.read_file()? {
        crate::sys::make_private(&secret.file)?;
        return Ok(token);
    }
    let token = new_token()?;
    secret.write_file(&token)?;
    Ok(token)
}

/// CER-783: another secret loom keeps in the system's store under its own account (`github:<host>` for a GitHub
/// sign-in). Never a file: without a usable store, `put` is refused.
pub mod secret {
    use crate::error::{Error, Result};
    use crate::system_store::{Store, System, UNAVAILABLE};

    fn answer<T>(reply: crate::system_store::Reply<T>) -> Result<T> {
        reply.map_err(|e| e.unwrap_or_else(|| Error::refused(UNAVAILABLE)))
    }

    pub fn get(account: &str) -> Result<Option<String>> {
        answer(System.read(account))
    }

    pub fn put(account: &str, value: &str, label: &str) -> Result<()> {
        answer(System.write(account, label, value))
    }

    /// Whether there was one to delete; the item is never read first.
    pub fn delete(account: &str) -> Result<bool> {
        delete_from(&System, account)
    }

    fn delete_from(store: &dyn Store, account: &str) -> Result<bool> {
        answer(store.delete(account))
    }

    #[cfg(test)]
    mod tests {
        use crate::system_store::Store;
        use crate::system_store::fake::Fake;

        /// Deleting a sign-in says whether there was one without reading it first: a read can show the Keychain's
        /// prompt for an item another loom binary made.
        #[test]
        fn a_delete_never_reads_the_item() {
            let store = Fake::default();
            store.write("github:github.com", "loom GitHub sign-in", "gho_x").unwrap();
            assert!(super::delete_from(&store, "github:github.com").unwrap());
            assert!(!super::delete_from(&store, "github:github.com").unwrap(), "nothing left");
            assert_eq!(store.reads.get(), 0, "no read");
        }
    }
}
#[cfg(test)]
mod tests {
    use std::fs;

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
        assert!(!dir.join("vault").join(FILE_NAME).exists() && !dir.join(FILE_NAME).exists(), "no token file was written");
        assert!(load_or_create_for(&db, true, "file").is_ok(), "a test database may keep one");
        assert!(dir.join("vault").join(FILE_NAME).exists(), "in the vault folder");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_file_store_creates_a_0600_token_and_reuses_it() {
        let dir = std::env::temp_dir().join(format!("loom-token-file-{}", std::process::id()));
        let secret = Secret::board(&dir.join("loom.db"), FILE_NAME, "the board's token", valid);
        let token = file_store(&secret).unwrap();
        assert!(valid(&token));
        if cfg!(unix) {
            assert_eq!(crate::sys::mode(&fs::metadata(&secret.file).unwrap()), Some(0o600));
        }
        assert_eq!(file_store(&secret).unwrap(), token);
        let _ = fs::remove_dir_all(&dir);
    }
}
