//! `loom serve` restarts itself when its binary is replaced (`make install`), so a running server never keeps
//! syncing with the code and the built-in config of an older loom.

use std::path::{Path, PathBuf};
use std::time::Duration;

const CHECK_EVERY: Duration = Duration::from_secs(10);

/// What tells one binary from the next at the same path.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stamp {
    ino: u64,
    mtime: i64,
    mtime_nsec: i64,
    len: u64,
}

fn stamp(path: &Path) -> Option<Stamp> {
    let m = std::fs::metadata(path).ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some(Stamp { ino: m.ino(), mtime: m.mtime(), mtime_nsec: m.mtime_nsec(), len: m.len() })
    }
    #[cfg(not(unix))]
    {
        let t = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
        Some(Stamp { ino: 0, mtime: t.as_secs() as i64, mtime_nsec: i64::from(t.subsec_nanos()), len: m.len() })
    }
}

/// Restart once the binary differs from the one started and has stayed the same for a whole check, so a copy
/// still being written is never run.
pub fn settled_change(started: Option<Stamp>, last: Option<Stamp>, now: Option<Stamp>) -> bool {
    now.is_some() && now != started && now == last
}

/// Linux names a replaced binary `<path> (deleted)`.
fn exe_path() -> std::io::Result<PathBuf> {
    let exe = std::env::current_exe()?;
    let s = exe.to_string_lossy();
    Ok(s.strip_suffix(" (deleted)").map(PathBuf::from).unwrap_or(exe))
}

/// Windows can't replace a running program in place (CER-652): the board keeps running the binary it started on
/// until it is started again.
#[cfg(not(unix))]
pub fn watch(_token: String) -> std::io::Result<()> {
    let _ = (exe_path, stamp, settled_change, CHECK_EVERY);
    Ok(())
}

/// Watches the binary from a thread and execs the new one with the same arguments, handing it the board token
/// (see `token::handoff`). An exec that fails leaves this server running.
#[cfg(unix)]
pub fn watch(token: String) -> std::io::Result<()> {
    use std::os::unix::process::CommandExt;
    use std::process::Command;
    let exe = exe_path()?;
    let mut started = stamp(&exe);
    std::thread::Builder::new().name("loom-reexec".into()).spawn(move || {
        let mut last = started;
        loop {
            std::thread::sleep(CHECK_EVERY);
            let now = stamp(&exe);
            if settled_change(started, last, now) {
                eprintln!("loom serve: {} was replaced; restarting on it", exe.display());
                let mut cmd = Command::new(&exe);
                cmd.args(std::env::args_os().skip(1));
                let fd = super::token::handoff(&token).ok();
                if let Some(fd) = fd {
                    cmd.env(super::token::HANDOFF_FD, fd.to_string());
                }
                let err = cmd.exec();
                if let Some(fd) = fd {
                    unsafe { libc::close(fd) };
                }
                eprintln!("loom serve: restart failed ({err}); still running the old binary");
                started = now;
            }
            last = now;
        }
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restarts_only_on_a_settled_new_binary() {
        let s = |ino, len| Some(Stamp { ino, mtime: 1, mtime_nsec: 0, len });
        assert!(!settled_change(s(1, 10), s(1, 10), s(1, 10)), "unchanged");
        assert!(!settled_change(s(1, 10), s(1, 10), s(2, 5)), "still being written");
        assert!(settled_change(s(1, 10), s(2, 20), s(2, 20)));
        assert!(!settled_change(s(1, 10), s(2, 20), None), "gone mid-install");
        assert!(settled_change(None, s(2, 20), s(2, 20)), "unreadable at start, there now");
    }

    #[test]
    fn a_replaced_file_has_a_new_stamp() {
        let dir = std::env::temp_dir().join(format!("loom-reexec-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("bin");
        std::fs::write(&f, b"one").unwrap();
        let first = stamp(&f);
        std::fs::remove_file(&f).unwrap();
        std::fs::write(&f, b"second").unwrap();
        assert_ne!(first, stamp(&f));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
