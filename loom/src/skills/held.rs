//! A folder held open by handle, so what is done inside it stays inside it. The folder is found once, by resolving
//! the path the owner chose; from then on every step down opens the next folder without following a link, and files
//! are created, read, renamed and removed by name relative to the handle. A link swapped in after a check can't
//! redirect anything: nothing is looked up by path again.

use std::io;
use std::path::{Path, PathBuf};

/// What a name in a held folder is, without following it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Dir,
    File,
    Link,
    Other,
}

#[derive(Debug)]
pub struct HeldDir {
    path: PathBuf,
    #[cfg(unix)]
    fd: std::os::fd::OwnedFd,
}

/// `name` is one plain path component: not empty, `.` or `..`, and without a separator.
fn component(name: &str) -> io::Result<&str> {
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\', '\0']) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("{name:?} is not one folder name")));
    }
    Ok(name)
}

fn refused_link(path: &Path) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, format!("{} is a link; nothing here goes through one", path.display()))
}

impl HeldDir {
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The path a name in this folder has, for messages and records.
    pub fn join(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }
}

#[cfg(unix)]
mod imp {
    use std::ffi::CString;
    use std::io::{self, Read, Write};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::path::{Component, Path};

    use super::{HeldDir, Kind, component, refused_link};

    const DIR_FLAGS: libc::c_int = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;

    fn c(name: &str) -> io::Result<CString> {
        CString::new(component(name)?).map_err(io::Error::other)
    }

    fn check(r: libc::c_int) -> io::Result<libc::c_int> {
        if r < 0 { Err(io::Error::last_os_error()) } else { Ok(r) }
    }

    impl HeldDir {
        /// Resolves `path` once, then opens it one component at a time from `/` without following links: a link put
        /// on the way after resolving is refused.
        pub fn open(path: &Path) -> io::Result<HeldDir> {
            let real = std::fs::canonicalize(path)?;
            let root = CString::new("/").expect("no NUL");
            // SAFETY: a NUL-terminated path; the result is checked before use.
            let fd = check(unsafe { libc::open(root.as_ptr(), DIR_FLAGS) })?;
            // SAFETY: `fd` is a descriptor this call just opened and owns.
            let mut dir = HeldDir { path: "/".into(), fd: unsafe { OwnedFd::from_raw_fd(fd) } };
            for part in real.components() {
                if let Component::Normal(name) = part {
                    let name = name.to_str().ok_or_else(|| io::Error::other("a folder name that is not UTF-8"))?;
                    dir = dir.child(name)?;
                }
            }
            Ok(dir)
        }

        /// The folder `name` in this one; a link there is refused.
        pub fn child(&self, name: &str) -> io::Result<HeldDir> {
            let n = c(name)?;
            // SAFETY: a valid directory descriptor and a NUL-terminated single name.
            match check(unsafe { libc::openat(self.fd.as_raw_fd(), n.as_ptr(), DIR_FLAGS) }) {
                // SAFETY: a descriptor this call just opened and owns.
                Ok(fd) => Ok(HeldDir { path: self.join(name), fd: unsafe { OwnedFd::from_raw_fd(fd) } }),
                Err(_) if self.kind(name).ok().flatten() == Some(Kind::Link) => Err(refused_link(&self.join(name))),
                Err(e) => Err(e),
            }
        }

        /// Makes the folder `name`, which must not exist, and holds it.
        pub fn new_child(&self, name: &str) -> io::Result<HeldDir> {
            let n = c(name)?;
            // SAFETY: as in `child`.
            check(unsafe { libc::mkdirat(self.fd.as_raw_fd(), n.as_ptr(), 0o755) })?;
            self.child(name)
        }

        /// The folder `name`, made when missing.
        pub fn child_or_new(&self, name: &str) -> io::Result<HeldDir> {
            match self.new_child(name) {
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => self.child(name),
                other => other,
            }
        }

        /// What `name` is here, not following a link; `None` when nothing is.
        pub fn kind(&self, name: &str) -> io::Result<Option<Kind>> {
            let n = c(name)?;
            // SAFETY: an all-zero `stat` is a valid value for the call to fill.
            let mut st: libc::stat = unsafe { std::mem::zeroed() };
            // SAFETY: a valid descriptor, a NUL-terminated name and a `stat` to fill.
            let r = unsafe { libc::fstatat(self.fd.as_raw_fd(), n.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) };
            if r < 0 {
                let e = io::Error::last_os_error();
                return if e.kind() == io::ErrorKind::NotFound { Ok(None) } else { Err(e) };
            }
            Ok(Some(match st.st_mode & libc::S_IFMT {
                libc::S_IFDIR => Kind::Dir,
                libc::S_IFREG => Kind::File,
                libc::S_IFLNK => Kind::Link,
                _ => Kind::Other,
            }))
        }

        /// Writes `bytes` to the new file `name` and syncs it; an existing file or a link is refused.
        pub fn write_new(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
            let n = c(name)?;
            let flags = libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC;
            // SAFETY: as in `child`; the mode is passed as the variadic argument `O_CREAT` reads.
            let fd = check(unsafe { libc::openat(self.fd.as_raw_fd(), n.as_ptr(), flags, 0o644 as libc::c_uint) })?;
            // SAFETY: a descriptor this call just opened and owns.
            let mut f = std::fs::File::from(unsafe { OwnedFd::from_raw_fd(fd) });
            f.write_all(bytes)?;
            f.sync_all()
        }

        /// The text of the plain file `name`, up to `limit` bytes; a link, a pipe or a device is refused.
        pub fn read(&self, name: &str, limit: u64) -> io::Result<String> {
            let n = c(name)?;
            let flags = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC;
            // SAFETY: as in `child`.
            let fd = check(unsafe { libc::openat(self.fd.as_raw_fd(), n.as_ptr(), flags) })?;
            // SAFETY: a descriptor this call just opened and owns.
            let f = std::fs::File::from(unsafe { OwnedFd::from_raw_fd(fd) });
            if !f.metadata()?.is_file() {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("{name} is not a plain file")));
            }
            let mut text = String::new();
            f.take(limit).read_to_string(&mut text)?;
            Ok(text)
        }

        /// Moves `name` (a link moves as the link) to `to_name` in `to`, only when nothing is there.
        pub fn rename_new(&self, name: &str, to: &HeldDir, to_name: &str) -> io::Result<()> {
            let (f, t) = (c(name)?, c(to_name)?);
            let (fd, tfd) = (self.fd.as_raw_fd(), to.fd.as_raw_fd());
            // SAFETY: valid descriptors and NUL-terminated single names.
            #[cfg(target_os = "macos")]
            let r = unsafe { libc::renameatx_np(fd, f.as_ptr(), tfd, t.as_ptr(), libc::RENAME_EXCL) };
            // SAFETY: as above.
            #[cfg(target_os = "linux")]
            let r = unsafe { libc::renameat2(fd, f.as_ptr(), tfd, t.as_ptr(), libc::RENAME_NOREPLACE) };
            #[cfg(not(any(target_os = "macos", target_os = "linux")))]
            let r = {
                if to.kind(to_name)?.is_some() {
                    return Err(io::ErrorKind::AlreadyExists.into());
                }
                // SAFETY: as above.
                unsafe { libc::renameat(fd, f.as_ptr(), tfd, t.as_ptr()) }
            };
            check(r).map(drop)
        }

        /// Removes the file `name` (a link is removed as the link, never what it points to).
        pub fn remove_file(&self, name: &str) -> io::Result<()> {
            let n = c(name)?;
            // SAFETY: as in `child`.
            check(unsafe { libc::unlinkat(self.fd.as_raw_fd(), n.as_ptr(), 0) }).map(drop)
        }

        /// Removes the folder `name` when it is empty.
        pub fn remove_empty_dir(&self, name: &str) -> io::Result<()> {
            let n = c(name)?;
            // SAFETY: as in `child`.
            check(unsafe { libc::unlinkat(self.fd.as_raw_fd(), n.as_ptr(), libc::AT_REMOVEDIR) }).map(drop)
        }

        /// The names in this folder, sorted.
        pub fn names(&self) -> io::Result<Vec<String>> {
            // SAFETY: duplicating a valid descriptor; `fdopendir` takes the copy and `closedir` closes it.
            let copy = check(unsafe { libc::dup(self.fd.as_raw_fd()) })?;
            // SAFETY: `copy` is a directory descriptor this call owns.
            let dir = unsafe { libc::fdopendir(copy) };
            if dir.is_null() {
                let e = io::Error::last_os_error();
                // SAFETY: `fdopendir` failed, so `copy` is still this call's to close.
                unsafe { libc::close(copy) };
                return Err(e);
            }
            let mut out = Vec::new();
            loop {
                // SAFETY: `dir` is open until `closedir` below.
                let entry = unsafe { libc::readdir(dir) };
                if entry.is_null() {
                    break;
                }
                // SAFETY: `readdir` returned an entry whose name is NUL-terminated.
                let name = unsafe { std::ffi::CStr::from_ptr((*entry).d_name.as_ptr()) };
                if let Ok(n) = name.to_str()
                    && n != "."
                    && n != ".."
                {
                    out.push(n.to_string());
                }
            }
            // SAFETY: `dir` came from `fdopendir` and is closed once.
            unsafe { libc::closedir(dir) };
            out.sort();
            Ok(out)
        }
    }
}

#[cfg(not(unix))]
mod imp {
    use std::io::{self, Write};
    use std::path::Path;

    use super::{HeldDir, Kind, component, refused_link};

    /// Without directory handles, each step checks the path it acts on is no link first.
    impl HeldDir {
        pub fn open(path: &Path) -> io::Result<HeldDir> {
            let real = std::fs::canonicalize(path)?;
            if !real.is_dir() {
                return Err(io::ErrorKind::NotADirectory.into());
            }
            Ok(HeldDir { path: real })
        }

        pub fn child(&self, name: &str) -> io::Result<HeldDir> {
            match self.kind(name)? {
                Some(Kind::Dir) => Ok(HeldDir { path: self.join(component(name)?) }),
                Some(Kind::Link) => Err(refused_link(&self.join(name))),
                Some(_) => Err(io::ErrorKind::NotADirectory.into()),
                None => Err(io::ErrorKind::NotFound.into()),
            }
        }

        pub fn new_child(&self, name: &str) -> io::Result<HeldDir> {
            std::fs::create_dir(self.join(component(name)?))?;
            self.child(name)
        }

        pub fn child_or_new(&self, name: &str) -> io::Result<HeldDir> {
            match self.new_child(name) {
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => self.child(name),
                other => other,
            }
        }

        pub fn kind(&self, name: &str) -> io::Result<Option<Kind>> {
            match std::fs::symlink_metadata(self.join(component(name)?)) {
                Ok(m) if m.file_type().is_symlink() => Ok(Some(Kind::Link)),
                Ok(m) if m.is_dir() => Ok(Some(Kind::Dir)),
                Ok(m) if m.is_file() => Ok(Some(Kind::File)),
                Ok(_) => Ok(Some(Kind::Other)),
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(e),
            }
        }

        pub fn write_new(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
            let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(self.join(component(name)?))?;
            f.write_all(bytes)?;
            f.sync_all()
        }

        pub fn read(&self, name: &str, limit: u64) -> io::Result<String> {
            use std::io::Read;
            match self.kind(name)? {
                Some(Kind::File) => {
                    let mut text = String::new();
                    std::fs::File::open(self.join(name))?.take(limit).read_to_string(&mut text)?;
                    Ok(text)
                }
                Some(Kind::Link) => Err(refused_link(&self.join(name))),
                _ => Err(io::ErrorKind::NotFound.into()),
            }
        }

        pub fn rename_new(&self, name: &str, to: &HeldDir, to_name: &str) -> io::Result<()> {
            if to.kind(to_name)?.is_some() {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            std::fs::rename(self.join(component(name)?), to.join(component(to_name)?))
        }

        pub fn remove_file(&self, name: &str) -> io::Result<()> {
            std::fs::remove_file(self.join(component(name)?))
        }

        pub fn remove_empty_dir(&self, name: &str) -> io::Result<()> {
            std::fs::remove_dir(self.join(component(name)?))
        }

        pub fn names(&self) -> io::Result<Vec<String>> {
            let mut out: Vec<String> = std::fs::read_dir(&self.path)?
                .flatten()
                .filter_map(|e| e.file_name().to_str().map(str::to_string))
                .collect();
            out.sort();
            Ok(out)
        }
    }
}
