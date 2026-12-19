//! The caller's own file, read the way git would record it and nothing more. On unix the path is walked one folder
//! at a time from the worktree top's own handle, each folder opened without following a link, so a folder swapped
//! for a symlink while it is read stops the read instead of leading it outside; the file itself is looked at and
//! opened through its folder's handle without following a link, and checked to be the one looked at. A symlink is
//! its target text, as git stores it. Anything else (a FIFO, a device, a folder, a symlinked folder on the way) can't
//! be judged. No other session's worktree is ever read: rivals are git objects their reservations name.

use std::io::Read;
use std::path::{Component, Path, PathBuf};

/// What the caller's worktree holds at a path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Own {
    Missing,
    /// A regular file: its bytes and git mode (`100644` or `100755`).
    File {
        bytes: Vec<u8>,
        mode: &'static str,
    },
    /// A symlink: its target, which git stores as the blob of mode `120000`.
    Link {
        target: Vec<u8>,
    },
    /// Not something git records as one file, too large, or a path leaving the worktree.
    Unjudgeable(&'static str),
}

pub const FILE_MODE: &str = "100644";
pub const EXEC_MODE: &str = "100755";
pub const LINK_MODE: &str = "120000";

const OUTSIDE: Own = Own::Unjudgeable("a path outside the worktree");
const UNREADABLE: Own = Own::Unjudgeable("a path that can't be read");

/// `rel` (a path inside the worktree `top`, which is canonical) read for judging, at most `max` bytes.
pub fn read(top: &Path, rel: &str, max: u64) -> Own {
    let Some(parts) = names(rel) else { return OUTSIDE };
    walk::read(top, &parts, max)
}

/// The git mode of the regular file at `rel`, from its metadata alone; `None` when it is not one.
pub fn mode(top: &Path, rel: &str) -> Option<&'static str> {
    walk::mode(top, &names(rel)?)
}

/// The file `rel` names under `top`, when every component is a plain name and no folder on the way is a symlink:
/// where a tool's path lands, checked before anything is read.
pub fn beneath(top: &Path, rel: &str) -> Option<PathBuf> {
    let parts = names(rel)?;
    let mut at = top.to_path_buf();
    for (i, name) in parts.iter().enumerate() {
        at.push(name);
        if i + 1 < parts.len() {
            match std::fs::symlink_metadata(&at) {
                Ok(m) if m.file_type().is_dir() => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                _ => return None,
            }
        }
    }
    Some(at)
}

/// The plain names of `rel`, in order; `None` for an empty path or one with `..`, a root or a prefix.
fn names(rel: &str) -> Option<Vec<&std::ffi::OsStr>> {
    let parts: Vec<_> = Path::new(rel)
        .components()
        .map(|c| match c {
            Component::Normal(n) => Some(n),
            _ => None,
        })
        .collect::<Option<_>>()?;
    (!parts.is_empty()).then_some(parts)
}

/// Whether this process's user owns what `meta` describes.
pub fn owned_by_me(meta: &std::fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: getuid has no preconditions and can't fail.
        meta.uid() == unsafe { libc::getuid() }
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        true
    }
}

/// The bytes of `f` up to `max`; `None` past it or on a read error.
fn capped(mut f: impl Read, max: u64) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    (&mut f).take(max + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= max).then_some(bytes)
}

#[cfg(unix)]
mod walk {
    use std::ffi::{CString, OsStr};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    use super::{EXEC_MODE, FILE_MODE, OUTSIDE, Own, UNREADABLE, capped};

    /// The last name's folder, opened by walking from `top`; `Err` with what the walk found instead.
    fn parent(top: &Path, parts: &[&OsStr]) -> Result<OwnedFd, Own> {
        let top = CString::new(top.as_os_str().as_bytes()).map_err(|_| OUTSIDE)?;
        // SAFETY: a NUL-terminated path; the returned descriptor is owned below.
        let fd = unsafe { libc::open(top.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC) };
        if fd < 0 {
            return Err(UNREADABLE);
        }
        // SAFETY: `fd` is a fresh descriptor nothing else owns.
        let mut dir = unsafe { OwnedFd::from_raw_fd(fd) };
        for name in &parts[..parts.len() - 1] {
            let c = CString::new(name.as_bytes()).map_err(|_| OUTSIDE)?;
            let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
            // SAFETY: a valid directory descriptor and a NUL-terminated name.
            let fd = unsafe { libc::openat(dir.as_raw_fd(), c.as_ptr(), flags) };
            if fd < 0 {
                return Err(match std::io::Error::last_os_error().raw_os_error() {
                    Some(libc::ENOENT) => Own::Missing,
                    Some(libc::ELOOP | libc::ENOTDIR) => Own::Unjudgeable("a path through a symlinked folder"),
                    _ => UNREADABLE,
                });
            }
            // SAFETY: as above.
            dir = unsafe { OwnedFd::from_raw_fd(fd) };
        }
        Ok(dir)
    }

    fn stat_at(dir: &OwnedFd, name: &CString) -> Result<libc::stat, Own> {
        // SAFETY: a zeroed stat is a valid out-buffer for fstatat.
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: a valid directory descriptor, a NUL-terminated name and an out-buffer.
        if unsafe { libc::fstatat(dir.as_raw_fd(), name.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) } != 0 {
            return Err(match std::io::Error::last_os_error().raw_os_error() {
                Some(libc::ENOENT) => Own::Missing,
                _ => UNREADABLE,
            });
        }
        Ok(st)
    }

    fn kind(st: &libc::stat) -> libc::mode_t {
        st.st_mode & libc::S_IFMT
    }

    fn git_mode(st: &libc::stat) -> &'static str {
        if st.st_mode & 0o111 != 0 { EXEC_MODE } else { FILE_MODE }
    }

    pub fn read(top: &Path, parts: &[&OsStr], max: u64) -> Own {
        let dir = match parent(top, parts) {
            Ok(d) => d,
            Err(own) => return own,
        };
        let Ok(name) = CString::new(parts[parts.len() - 1].as_bytes()) else { return OUTSIDE };
        let st = match stat_at(&dir, &name) {
            Ok(st) => st,
            Err(own) => return own,
        };
        if kind(&st) == libc::S_IFLNK {
            let mut buf = vec![0u8; 4096];
            // SAFETY: a valid directory descriptor, a NUL-terminated name and a buffer of the length given.
            let n = unsafe { libc::readlinkat(dir.as_raw_fd(), name.as_ptr(), buf.as_mut_ptr().cast(), buf.len()) };
            if n < 0 || n as usize >= buf.len() {
                return Own::Unjudgeable("a link that can't be read");
            }
            buf.truncate(n as usize);
            return Own::Link { target: buf };
        }
        if kind(&st) != libc::S_IFREG {
            return Own::Unjudgeable("not a regular file");
        }
        if st.st_size as u64 > max {
            return Own::Unjudgeable("a file too large to judge");
        }
        let flags = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC;
        // SAFETY: a valid directory descriptor and a NUL-terminated name.
        let fd = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), flags) };
        if fd < 0 {
            return Own::Unjudgeable("a file that can't be opened");
        }
        // SAFETY: `fd` is a fresh descriptor nothing else owns.
        let file = std::fs::File::from(unsafe { OwnedFd::from_raw_fd(fd) });
        // SAFETY: a zeroed stat is a valid out-buffer for fstat.
        let mut opened: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: a valid descriptor and an out-buffer.
        if unsafe { libc::fstat(file.as_raw_fd(), &mut opened) } != 0
            || kind(&opened) != libc::S_IFREG
            || (opened.st_dev, opened.st_ino) != (st.st_dev, st.st_ino)
        {
            return Own::Unjudgeable("a file replaced while it was read");
        }
        match capped(file, max) {
            Some(bytes) => Own::File { bytes, mode: git_mode(&opened) },
            None => Own::Unjudgeable("a file too large to judge"),
        }
    }

    pub fn mode(top: &Path, parts: &[&OsStr]) -> Option<&'static str> {
        let dir = parent(top, parts).ok()?;
        let name = CString::new(parts[parts.len() - 1].as_bytes()).ok()?;
        let st = stat_at(&dir, &name).ok()?;
        (kind(&st) == libc::S_IFREG).then(|| git_mode(&st))
    }
}

#[cfg(not(unix))]
mod walk {
    use std::ffi::OsStr;
    use std::path::{Path, PathBuf};

    use super::{FILE_MODE, OUTSIDE, Own, UNREADABLE, capped};

    fn file(top: &Path, parts: &[&OsStr]) -> Option<PathBuf> {
        super::beneath(top, &parts.iter().collect::<PathBuf>().to_string_lossy())
    }

    pub fn read(top: &Path, parts: &[&OsStr], max: u64) -> Own {
        let Some(file) = file(top, parts) else { return OUTSIDE };
        let meta = match std::fs::symlink_metadata(&file) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Own::Missing,
            Err(_) => return UNREADABLE,
        };
        if meta.file_type().is_symlink() {
            return match std::fs::read_link(&file) {
                Ok(t) => Own::Link { target: t.to_string_lossy().replace('\\', "/").into_bytes() },
                Err(_) => Own::Unjudgeable("a link that can't be read"),
            };
        }
        if !meta.file_type().is_file() {
            return Own::Unjudgeable("not a regular file");
        }
        if meta.len() > max {
            return Own::Unjudgeable("a file too large to judge");
        }
        match std::fs::File::open(&file).ok().and_then(|f| capped(f, max)) {
            Some(bytes) => Own::File { bytes, mode: FILE_MODE },
            None => Own::Unjudgeable("a file too large to judge"),
        }
    }

    pub fn mode(top: &Path, parts: &[&OsStr]) -> Option<&'static str> {
        std::fs::symlink_metadata(file(top, parts)?).ok().filter(|m| m.file_type().is_file()).map(|_| FILE_MODE)
    }
}
