//! loom's data directory and user config directory, and whether a path a command or a tool names reaches them.
//! No shell command may name either and no file tool may write there, the database (`loom.db*`) aside, whose sqlite
//! writes are denied apart. The file tools read only the places there that hold no secret: the kept files
//! (`artefacts/`) and the user config file. A file written in the config directory would replace the built-in
//! config, as `LOOM_CONFIG` does.

use std::path::{Path, PathBuf};

/// The folder of the data directory the file tools may read: the files loom keeps for messages and tasks.
const KEPT: &str = "artefacts";

/// Where a path a file tool names leads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reach {
    /// Not into loom's folders.
    Outside,
    /// Into a place there the file tools may read.
    Kept,
    /// Anywhere else there, or somewhere that can't be told.
    Refused,
}

pub struct Paths {
    /// The data directory as it is spelled and, where it exists, as its links resolve: a path is compared with both.
    data_dir: Vec<Vec<String>>,
    /// The database's file name (`[store] path`'s, `loom.db` by default): it and its `-wal`/`-shm` may be read.
    pub db_file: String,
    /// The user config directory, likewise.
    config_dir: Vec<Vec<String>>,
    /// The user config file, as its links resolve.
    config_file: Option<String>,
    home: String,
    /// Temporary folders as their links resolve, where `LOOM_DB` and `LOOM_CONFIG` may point for a loom built from
    /// source.
    scratch: Vec<Vec<String>>,
    /// The installed `loom` binaries, by path.
    installed: Vec<String>,
    /// Windows path rules (`WinPath`): every spelling of a path reads the same, letter case aside.
    windows: bool,
}

impl Paths {
    /// `data_dir` is the directory of the database loom opens (`LOOM_DB`, else `[store] path`).
    pub fn new(data_dir: &str, home: &str) -> Paths {
        Paths::for_system(data_dir, home, cfg!(windows))
    }

    /// `new` with Windows path rules or Unix ones, whatever this system is.
    pub fn for_system(data_dir: &str, home: &str, windows: bool) -> Paths {
        Paths {
            data_dir: spellings(data_dir, windows),
            db_file: "loom.db".into(),
            config_dir: Vec::new(),
            config_file: None,
            home: normalize(home, windows).trim_end_matches('/').to_string(),
            scratch: Vec::new(),
            installed: Vec::new(),
            windows,
        }
    }

    pub fn with_db_file(mut self, name: &str) -> Paths {
        if !name.is_empty() {
            self.db_file = if self.windows { name.to_lowercase() } else { name.to_string() };
        }
        self
    }

    pub fn with_config_dir(mut self, dir: &str) -> Paths {
        self.config_dir = spellings(dir, self.windows);
        self.config_file = real(&Path::new(dir).join("loom.toml"), self.windows);
        self
    }

    pub fn with_scratch<S: AsRef<str>>(mut self, dirs: &[S]) -> Paths {
        let resolved = dirs.iter().filter_map(|d| real(Path::new(d.as_ref()), self.windows));
        self.scratch = resolved.map(|d| components(&d)).collect();
        self
    }

    pub fn with_installed<S: AsRef<str>>(mut self, binaries: &[S]) -> Paths {
        self.installed = binaries.iter().map(|b| normalize(b.as_ref(), self.windows)).collect();
        self
    }

    /// `word` as an absolute path: `~` and `$HOME` expanded, a relative one taken from `cwd`, `.` and `..` folded.
    /// On Windows (`WinPath`) a root-relative path (`\Users\…`) is on `cwd`'s drive, and a drive-relative one (`C:x`)
    /// is in `cwd` when that is on the same drive; on another drive it could be anywhere there (`c:/**/x`), so it is
    /// guarded when that drive holds a guarded folder.
    pub fn resolve(&self, cwd: &str, word: &str) -> String {
        let word = self.expand(word);
        if !self.windows {
            let expanded = if word.starts_with('/') {
                word
            } else {
                format!("{}/{word}", normalize(cwd, false).trim_end_matches('/'))
            };
            return normalize(&expanded, false);
        }
        win_text(&win_resolve(&win_parse(cwd), win_parse(&word)))
    }

    /// `word` with a leading `~` or `$HOME` expanded.
    fn expand(&self, word: &str) -> String {
        let rest = |lead: &str| {
            let after = word.strip_prefix(lead)?;
            (after.is_empty() || after.starts_with('/') || (self.windows && after.starts_with('\\'))).then_some(after)
        };
        match rest("~").or_else(|| rest("$HOME")).or_else(|| rest("${HOME}")) {
            Some(after) => format!("{}{after}", self.home),
            None => word.to_string(),
        }
    }

    /// `word` from `cwd` as the system opens it: expanded, its `..` left for the filesystem, which follows a link
    /// before it goes up.
    pub fn named(&self, cwd: &str, word: &str) -> PathBuf {
        Path::new(cwd).join(self.expand(word))
    }

    /// The data directory itself, or anything in it or below that is not the database, or the config directory or
    /// anything in it: what no shell command may name and no file tool may write. Glob characters in any component
    /// count as matching whatever they could match, and on Windows so does a short (8.3) name.
    pub fn is_guarded(&self, path: &str) -> bool {
        self.holds(path, Some(&self.db_file))
    }

    fn holds(&self, path: &str, db_exempt: Option<&str>) -> bool {
        let parts = components(path);
        self.data_dir.iter().any(|d| within(&parts, d, db_exempt, self.windows))
            || self.config_dir.iter().any(|d| within(&parts, d, None, self.windows))
    }

    /// Where `word`, a path a file tool names from `cwd`, leads: what its spelling says, and what the filesystem opens
    /// for it, with its `..` folded before its links are followed and after (a tool may do either). One that could be
    /// in loom's folders and isn't there is refused.
    pub fn reach(&self, cwd: &str, word: &str) -> Reach {
        let spelled = self.resolve(cwd, word);
        let mut opens = vec![self.named(cwd, word)];
        if !self.windows {
            opens.push(PathBuf::from(&spelled));
        }
        let lands = |p: &PathBuf| landing(p, self.windows).is_some_and(|p| self.is_guarded(&p));
        if !self.is_guarded(&spelled) && !opens.iter().any(lands) {
            return Reach::Outside;
        }
        let anywhere = components(&spelled).iter().any(|c| c == ANYWHERE);
        let kept = |p: &PathBuf| real(p, self.windows).is_some_and(|p| self.is_kept(&p));
        if !anywhere && opens.iter().all(kept) { Reach::Kept } else { Reach::Refused }
    }

    /// `path`, with its links resolved, is in the kept files' folder or is the user config file.
    fn is_kept(&self, path: &str) -> bool {
        let parts = components(path);
        let in_kept =
            |d: &Vec<String>| parts.strip_prefix(d.as_slice()).is_some_and(|r| r.first().is_some_and(|c| c == KEPT));
        self.config_file.as_deref() == Some(path) || self.data_dir.last().is_some_and(in_kept)
    }

    /// A search of every folder below `word` would walk into the data directory: a folder between it and home. Home
    /// and the folders above it are left out, so a session started there can still search.
    pub fn walks_in(&self, cwd: &str, word: &str) -> bool {
        let roots = [Some(self.resolve(cwd, word)), real(&self.named(cwd, word), self.windows)];
        let homes = spellings(&self.home, self.windows);
        roots.iter().flatten().map(|r| components(r)).any(|root| {
            self.data_dir.iter().any(|d| d.starts_with(&root)) && !homes.iter().any(|h| h.starts_with(&root))
        })
    }

    /// A file tool may write `word`: not in loom's folders by its spelling, nor where its links lead.
    pub fn may_write(&self, cwd: &str, word: &str) -> bool {
        let spelled = self.resolve(cwd, word);
        let named = self.named(cwd, word);
        let folded = if self.windows { named.clone() } else { PathBuf::from(&spelled) };
        !self.is_guarded(&spelled)
            && landing(&folded, self.windows).is_some_and(|p| !self.is_guarded(&p))
            && landing(&named, self.windows).is_none_or(|p| !self.is_guarded(&p))
    }

    /// `word` is a full path that lands in a temporary folder and not in loom's data or config directory, every one
    /// as its links resolve. A relative one depends on the directory the command is in by then.
    pub fn is_scratch(&self, word: &str) -> bool {
        let full = if self.windows { win_parse(word).root } else { word.starts_with('/') };
        if !full || word.contains(['$', '`', '*', '?', '[']) {
            return false;
        }
        landing(Path::new(word), self.windows).is_some_and(|path| {
            let parts = components(&path);
            !self.holds(&path, None) && self.scratch.iter().any(|d| parts.len() > d.len() && parts.starts_with(d))
        })
    }

    /// `word`, a program a command runs, is the installed `loom`: a bare `loom` (found on PATH) or the path of an
    /// installed binary.
    pub fn is_installed_loom(&self, cwd: &str, word: &str) -> bool {
        if word == "loom" {
            return true;
        }
        let path = self.resolve(cwd, word);
        let resolved = real(Path::new(&path), self.windows);
        self.installed.iter().any(|b| *b == path || resolved.as_ref() == Some(b))
    }

    /// A command word that names a guarded path, as itself, after `=` (`--file=…`) or `@` (curl's `-d @file`), or
    /// with a redirection's `<` and `>` taken off.
    pub fn guarded_word(&self, cwd: &str, word: &str) -> bool {
        let bare = word.trim_start_matches(|c: char| c.is_ascii_digit() || c == '<' || c == '>' || c == '&');
        let mut candidates = vec![bare];
        if let Some((_, v)) = bare.split_once('=') {
            candidates.push(v);
        }
        if let Some((_, v)) = bare.split_once('@') {
            candidates.push(v);
        }
        candidates
            .into_iter()
            .filter(|c| !c.is_empty() && !c.starts_with('-'))
            .any(|c| self.is_guarded(&self.resolve(cwd, c)))
    }
}

/// `path` with every link followed, as the guard compares paths; `None` when it isn't there or can't be resolved.
fn real(path: &Path, windows: bool) -> Option<String> {
    std::fs::canonicalize(path).ok().map(|p| normalize(&p.display().to_string(), windows))
}

/// Where a file at `path` is, or would be made: the deepest part that exists with its links followed, then the rest.
/// `None` for what can't be told: a link to nothing, or `..` below a folder that isn't there.
fn landing(path: &Path, windows: bool) -> Option<String> {
    let mut rest = Vec::new();
    let mut at = path;
    loop {
        match std::fs::canonicalize(at) {
            Ok(there) => {
                let full = rest.iter().rev().fold(there, |p, name| p.join(name));
                return Some(normalize(&full.display().to_string(), windows));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && at.symlink_metadata().is_err() => {
                rest.push(at.file_name()?);
                at = at.parent()?;
            }
            Err(_) => return None,
        }
    }
}

/// A directory's components as it is spelled, then as its links resolve.
fn spellings(dir: &str, windows: bool) -> Vec<Vec<String>> {
    let mut out = vec![components(&normalize(dir, windows))];
    out.extend(real(Path::new(dir), windows).map(|d| components(&d)));
    out
}

/// `parts` is `dir` or below it, but not the database file `db_exempt` names. Glob characters match what they could
/// match; on Windows a short name (`PROGRA~1`) matches every name it could stand for.
fn within(parts: &[String], dir: &[String], db_exempt: Option<&str>, windows: bool) -> bool {
    let n = dir.len();
    for (i, part) in parts.iter().enumerate() {
        if part == "**" {
            return true;
        }
        if i == n {
            return !db_exempt.is_some_and(|db| part.starts_with(db));
        }
        if !glob_match(part, &dir[i]) && !(windows && short_name_of(part, &dir[i])) {
            return false;
        }
    }
    parts.len() == n
}

fn components(path: &str) -> Vec<String> {
    path.split('/').filter(|c| !c.is_empty()).map(str::to_string).collect()
}

/// A Windows path as Windows reads it: its prefix, whether it starts at the root, and its components.
#[derive(Clone, Debug, PartialEq)]
struct WinPath {
    prefix: WinPrefix,
    root: bool,
    parts: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
enum WinPrefix {
    None,
    /// A drive letter, lower case.
    Drive(char),
    /// `\\host\share`, lower case.
    Unc(String, String),
}

/// Anywhere below this point: a part `within` matches whatever follows.
const ANYWHERE: &str = "**";

/// Every spelling Windows accepts, read into one `WinPath`: `\\` as `/`; the device and long-path prefixes
/// (`\\?\C:\…`, `\\.\C:\…`, `\\?\UNC\host\share\…`); a drive's admin share on any host (`\\host\C$\…`) as that
/// drive; Git Bash's and Cygwin's drives (`/c/…`, `/cygdrive/c/…`, after Git Bash's own `..` folding, so `/c/../c/x`
/// is `/c/x`), and loom's own `/c:/…`; `C:\x` from the drive's root and `C:x` relative to it. A path that starts with
/// one backslash is root-relative, never a Git Bash drive. Trailing dots and spaces leave every component, as Win32
/// drops them (`loom.\` and `loom \` are `loom`), except in a `\\?\` path, which Win32 passes on as written. `.` and
/// `..` stay for `win_resolve`.
fn win_parse(raw: &str) -> WinPath {
    let backslash_root = raw.starts_with('\\') && !raw.starts_with("\\\\");
    let mut p = raw.replace('\\', "/");
    let as_written = p.starts_with("//?/");
    for device in ["//?/", "//./"] {
        if let Some(rest) = p.strip_prefix(device) {
            p = match rest.strip_prefix("UNC/").or_else(|| rest.strip_prefix("unc/")) {
                Some(share) => format!("//{share}"),
                None => rest.to_string(),
            };
        }
    }
    let split = |rest: &str| -> Vec<String> {
        let parts = rest.split('/').filter(|c| !c.is_empty() && *c != ".");
        parts.map(|c| if as_written { c } else { win32_trim(c) }).map(str::to_lowercase).collect()
    };
    let letter = |s: &str| {
        let b = s.as_bytes();
        (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':').then(|| (b[0] as char).to_ascii_lowercase())
    };
    if let Some(unc) = p.strip_prefix("//") {
        let mut it = unc.splitn(3, '/');
        let (host, share, rest) = (it.next().unwrap_or(""), it.next().unwrap_or(""), it.next().unwrap_or(""));
        let b = share.as_bytes();
        let prefix = if b.len() == 2 && b[0].is_ascii_alphabetic() && b[1] == b'$' {
            WinPrefix::Drive((b[0] as char).to_ascii_lowercase())
        } else {
            WinPrefix::Unc(host.to_lowercase(), share.to_lowercase())
        };
        return WinPath { prefix, root: true, parts: split(rest) };
    }
    if let Some(d) = letter(&p) {
        let rest = &p[2..];
        return WinPath { prefix: WinPrefix::Drive(d), root: rest.starts_with('/'), parts: split(rest) };
    }
    if p.starts_with('/') && !backslash_root {
        // Git Bash folds `..` in its own path first; then a single letter (or `cygdrive/<letter>`) is the drive.
        let mut folded: Vec<&str> = Vec::new();
        for c in p.split('/').filter(|c| !c.is_empty() && *c != ".") {
            if c == ".." {
                folded.pop();
            } else {
                folded.push(c);
            }
        }
        let rest = match folded.as_slice() {
            ["cygdrive", d, rest @ ..] | [d, rest @ ..] if d.len() == 1 && d.as_bytes()[0].is_ascii_alphabetic() => {
                Some((d.chars().next().unwrap_or('c').to_ascii_lowercase(), rest.join("/")))
            }
            [d, rest @ ..] if letter(d).is_some_and(|_| d.len() == 2) => {
                Some((d.chars().next().unwrap_or('c').to_ascii_lowercase(), rest.join("/")))
            }
            _ => None,
        };
        if let Some((d, rest)) = rest {
            return WinPath { prefix: WinPrefix::Drive(d), root: true, parts: split(&rest) };
        }
        return WinPath { prefix: WinPrefix::None, root: true, parts: split(&folded.join("/")) };
    }
    WinPath { prefix: WinPrefix::None, root: backslash_root, parts: split(&p) }
}

/// A component without its trailing dots and spaces; one made only of dots and spaces (`..` among them) as it is.
fn win32_trim(c: &str) -> &str {
    match c.trim_end_matches(['.', ' ']) {
        "" => c,
        t => t,
    }
}

/// `p` resolved from `cwd`, `.` and `..` folded as Windows does: `..` stops at the root and never climbs past the
/// drive or share, nor out of "anywhere" (`**`). A root-relative path takes `cwd`'s drive; a drive-relative one is
/// in `cwd` on the same drive, else anywhere on its drive, since Windows keeps a working directory per drive the hook
/// can't know.
fn win_resolve(cwd: &WinPath, p: WinPath) -> WinPath {
    let (prefix, parts) = match (&p.prefix, p.root) {
        (WinPrefix::None, false) => (cwd.prefix.clone(), [cwd.parts.clone(), p.parts].concat()),
        (WinPrefix::None, true) => (cwd.prefix.clone(), p.parts),
        (d @ WinPrefix::Drive(_), false) if *d == cwd.prefix => (d.clone(), [cwd.parts.clone(), p.parts].concat()),
        (d @ WinPrefix::Drive(_), false) => (d.clone(), [vec![ANYWHERE.to_string()], p.parts].concat()),
        (prefix, _) => (prefix.clone(), p.parts),
    };
    win_fold(prefix, parts)
}

/// `parts` from the root of `prefix`, `.` and `..` folded: `..` stops at the root and never leaves "anywhere".
fn win_fold(prefix: WinPrefix, parts: Vec<String>) -> WinPath {
    let mut out: Vec<String> = Vec::new();
    for part in parts {
        match part.as_str() {
            "." => {}
            ".." if out.last().is_some_and(|l| l != ANYWHERE) => {
                out.pop();
            }
            ".." => {}
            _ => out.push(part),
        }
    }
    WinPath { prefix, root: true, parts: out }
}

/// The path as the guard compares it: `/c:/users/me`, `/unc:host/share/…`, or `/users/me` with no prefix known.
fn win_text(p: &WinPath) -> String {
    let head = match &p.prefix {
        WinPrefix::None => None,
        WinPrefix::Drive(d) => Some(format!("{d}:")),
        WinPrefix::Unc(host, share) => Some(format!("unc:{host}/{share}")),
    };
    let all: Vec<String> = head.into_iter().chain(p.parts.iter().cloned()).collect();
    format!("/{}", all.join("/"))
}

/// A short (8.3) name such as `progra~1` or `appdat~2.tmp` that `name` could have: Windows makes one from the first
/// letters of the long name, spaces and dots taken out, then `~` and a number.
fn short_name_of(short: &str, name: &str) -> bool {
    let (stem, ext) = short.split_once('.').unwrap_or((short, ""));
    let Some((head, num)) = stem.split_once('~') else { return false };
    if head.is_empty() || head.len() > 6 || num.is_empty() || !num.chars().all(|c| c.is_ascii_digit()) || ext.len() > 3
    {
        return false;
    }
    let long: String = name.chars().filter(|c| !matches!(c, ' ' | '.')).collect::<String>().to_lowercase();
    let long_ext = name.rsplit_once('.').map(|(_, e)| e.to_lowercase()).unwrap_or_default();
    long.starts_with(&head.to_lowercase()) && (ext.is_empty() || long_ext.starts_with(&ext.to_lowercase()))
}

fn normalize(path: &str, windows: bool) -> String {
    if windows {
        let p = win_parse(path);
        return win_text(&win_fold(p.prefix, p.parts));
    }
    let path = path.to_string();
    let mut out: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            p => out.push(p),
        }
    }
    format!("/{}", out.join("/"))
}

/// Shell globbing for one path component: `*`, `?` and `[…]` classes.
fn glob_match(pattern: &str, name: &str) -> bool {
    fn go(p: &[char], n: &[char]) -> bool {
        match p.first() {
            None => n.is_empty(),
            Some('*') => (0..=n.len()).any(|k| go(&p[1..], &n[k..])),
            Some('?') => !n.is_empty() && go(&p[1..], &n[1..]),
            Some('[') => match p.iter().position(|c| *c == ']') {
                Some(end) if !n.is_empty() => {
                    let class = &p[1..end];
                    let (negate, class) = match class.first() {
                        Some('!' | '^') => (true, &class[1..]),
                        _ => (false, class),
                    };
                    (class.contains(&n[0]) != negate) && go(&p[end + 1..], &n[1..])
                }
                _ => !n.is_empty() && n[0] == '[' && go(&p[1..], &n[1..]),
            },
            Some(c) => n.first() == Some(c) && go(&p[1..], &n[1..]),
        }
    }
    let p: Vec<char> = pattern.chars().collect();
    let n: Vec<char> = name.chars().collect();
    go(&p, &n)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths() -> Paths {
        Paths::new("/Users/me/.local/share/acme", "/Users/me")
    }

    #[cfg(unix)] // Unix spellings; the Windows ones are tested in `windows_tests`
    #[test]
    fn the_directory_is_guarded_and_the_database_is_not() {
        let p = paths();
        for path in [
            "/Users/me/.local/share/acme/serve.token",
            "/Users/me/.local/share/acme",
            "/Users/me/.local/share/acme/serve.tok*",
            "/Users/me/.local/share/acme/*",
            "/Users/me/.local/share/*/serve.token",
            "/Users/me/.local/**/serve.token",
            "/Users/me/.local/share/ac[m]e/x",
        ] {
            assert!(p.is_guarded(path), "{path}");
        }
        for path in [
            "/Users/me/.local/share/acme/loom.db",
            "/Users/me/.local/share/acme/loom.db-wal",
            "/Users/me/.local/share",
            "/Users/me/Work/loom/src/serve.token",
            "/Users/me/.local/share/other/serve.token",
        ] {
            assert!(!p.is_guarded(path), "{path}");
        }
    }

    #[cfg(unix)] // Unix spellings; the Windows ones are tested in `windows_tests`
    #[test]
    fn words_resolve_from_home_and_the_working_directory() {
        let p = paths();
        let dir = "/Users/me/.local/share/acme";
        assert!(p.guarded_word("/x", "~/.local/share/acme/serve.token"));
        assert!(p.guarded_word("/x", "$HOME/.local/share/acme/serve.token"));
        assert!(p.guarded_word(dir, "serve.token"));
        assert!(p.guarded_word(dir, "*.token"));
        assert!(p.guarded_word("/Users/me", "../me/.local/share/acme/serve.token"));
        assert!(p.guarded_word("/x", "--data=@/Users/me/.local/share/acme/serve.token"));
        assert!(p.guarded_word("/x", "</Users/me/.local/share/acme/serve.token"));
        assert!(!p.guarded_word("/Users/me/Work/loom", "serve.token"));
        assert!(!p.guarded_word("/x", "web: read serve.token once"));
        assert!(!p.guarded_word(dir, "loom.db"));
    }

    #[cfg(unix)] // Unix spellings; the Windows ones are tested in `windows_tests`
    #[test]
    fn the_user_config_directory_is_guarded_whole() {
        let p = paths().with_config_dir("/Users/me/.config/loom");
        for path in ["/Users/me/.config/loom", "/Users/me/.config/loom/loom.toml", "/Users/me/.config/loom/loom.db"] {
            assert!(p.is_guarded(path), "{path}");
        }
        assert!(p.guarded_word("/Users/me/.config", "loom/loom.toml"));
        assert!(!p.is_guarded("/Users/me/.config/other/loom.toml"));
        assert!(!paths().is_guarded("/Users/me/.config/loom/loom.toml"), "only when given");
    }

    /// A live data directory, a config directory and a temporary folder on disk, each also reachable through a link.
    #[cfg(unix)]
    struct Disk {
        dir: PathBuf,
        paths: Paths,
    }

    #[cfg(unix)]
    impl Disk {
        fn new(name: &str) -> Disk {
            let dir = std::env::temp_dir().join(format!("loom-paths-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            for d in ["home/share/live/artefacts/sub", "home/share/live/vault", "home/config", "home/repo", "tmp"] {
                std::fs::create_dir_all(dir.join(d)).unwrap();
            }
            for f in [
                "home/share/live/loom.db",
                "home/share/live/serve.token",
                "home/share/live/hub.token.new.1.ab",
                "home/share/live/notes.md",
                "home/share/live/vault/KEY",
                "home/share/live/artefacts/a.md",
                "home/share/live/artefacts/sub/b.md",
                "home/config/loom.toml",
                "home/config/other.toml",
                "home/repo/x.md",
                "tmp/own.db",
            ] {
                std::fs::write(dir.join(f), "x").unwrap();
            }
            let dir = std::fs::canonicalize(&dir).unwrap();
            for name in ["alias", "other"] {
                std::os::unix::fs::symlink(&dir, dir.join(name)).unwrap();
            }
            // Configured through the link: the same folders under another name.
            let at = |name: &str| dir.join("alias").join(name).display().to_string();
            let paths = Paths::new(&at("home/share/live"), &at("home"))
                .with_config_dir(&at("home/config"))
                .with_scratch(&[at("tmp")]);
            Disk { dir, paths }
        }

        fn at(&self, name: &str) -> String {
            self.dir.join(name).display().to_string()
        }

        fn link(&self, to: &str, name: &str) {
            std::os::unix::fs::symlink(self.dir.join(to), self.dir.join(name)).unwrap();
        }

        fn refused(&self, tool: &str, input: serde_json::Value) -> bool {
            crate::cli::hook::policy::file_tool_denied(tool, &input, &self.paths, &self.at("home/repo")).is_some()
        }
    }

    #[cfg(unix)]
    impl Drop for Disk {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    /// The scratch check compares where paths really are: the live folder under another name, through a link or with
    /// `..` after one is not scratch, and a path that can't be resolved isn't either.
    #[cfg(unix)]
    #[test]
    fn a_scratch_path_lands_in_a_temporary_folder_outside_looms_own() {
        let d = Disk::new("scratch");
        std::fs::create_dir_all(d.dir.join("tmp/live/deep")).unwrap();
        let live = Paths::new(&d.at("alias/tmp/live"), "/Users/me").with_scratch(&[d.at("tmp")]);
        d.link("tmp/live/loom.db", "tmp/to-live.db");
        d.link("tmp/nowhere.db", "tmp/to-nothing.db");
        d.link("tmp/live/deep", "tmp/deep");
        for word in ["tmp/own.db", "tmp/new.db", "tmp/new/folder/loom.db", "alias/tmp/new.db"] {
            assert!(live.is_scratch(&d.at(word)), "{word}");
        }
        for word in [
            "tmp/live/loom.db",
            "alias/tmp/live/loom.db",
            "tmp/to-live.db",
            "tmp/to-nothing.db",
            "tmp/deep/../loom.db",
            "tmp/new/../live/loom.db",
            "tmp",
            "home/x.db",
            "tmp/../home/x.db",
            "tmp/*.db",
        ] {
            assert!(!live.is_scratch(&d.at(word)), "{word}");
        }
        for word in ["$T/loom.db", "", "own.db"] {
            assert!(!live.is_scratch(word), "{word}");
        }
    }

    /// The file tools read in loom's folders only what holds no secret: the kept files, the user config file and, as
    /// ever, the database. Where a path leads decides, not how it is spelled.
    #[cfg(unix)]
    #[test]
    fn the_file_tools_read_only_the_kept_files_the_config_file_and_the_database() {
        let d = Disk::new("reads");
        d.link("home/share/live", "home/repo/data");
        d.link("home/share/live/artefacts/sub", "home/repo/sub");
        d.link("home/share/live/hub.token.new.1.ab", "home/share/live/artefacts/out.md");
        d.link("home/repo", "home/share/live/artefacts/away");
        d.link("home/share/live", "home/share/live/loop");
        d.link("home/share", "home/repo/up");
        let read = |path: &str| d.refused("Read", serde_json::json!({"file_path": d.at(path)}));
        // The folders' real name, the one they are configured by, and one loom is never told.
        for top in ["", "alias/", "other/"] {
            for path in [
                "home/share/live/artefacts/a.md",
                "home/share/live/artefacts/sub/b.md",
                "home/share/live/loom.db",
                "home/config/loom.toml",
                "home/repo/x.md",
                "home/repo/sub/b.md",
                "home/repo/nothing.md",
            ] {
                assert!(!read(&format!("{top}{path}")), "{top}{path}");
            }
            for path in [
                "home/share/live/serve.token",
                "home/share/live/hub.token.new.1.ab",
                "home/share/live/notes.md",
                "home/share/live/vault/KEY",
                "home/share/live/nothing.md",
                "home/share/live/artefacts/nothing.md",
                "home/config/other.toml",
                "home/repo/data/serve.token",
                // Out of the kept folder: by a link in it, and by `..` after a link, which the system follows first.
                "home/share/live/artefacts/out.md",
                "home/share/live/artefacts/../serve.token",
                "home/repo/sub/../../serve.token",
            ] {
                assert!(read(&format!("{top}{path}")), "{top}{path}");
            }
        }
        for away in ["home/share/live/artefacts/away/x.md", "alias/home/share/live/artefacts/away/x.md"] {
            assert!(read(away), "{away}");
        }

        let search = |tool: &str, path: &str, pattern: &str| {
            let mut input = serde_json::json!({"path": d.at(path), "pattern": pattern});
            if tool == "Grep" {
                input["glob"] = pattern.into();
            }
            d.refused(tool, input)
        };
        for tool in ["Grep", "Glob"] {
            for (root, pattern) in [
                ("home/share/live/artefacts", "*.md"),
                ("home/share/live/artefacts/sub", "**/*.md"),
                ("home/repo", "*.md"),
                ("home/repo/sub", "b.md"),
            ] {
                assert!(!search(tool, root, pattern), "{tool} {root} {pattern}");
            }
            for (root, pattern) in [
                ("home/share/live", "*.new.*"),
                ("home/share/live", "*.md"),
                ("home/repo/data", "*.md"),
                ("home/share/live/loop", "*.md"),
                ("home/share/live/vault", "*"),
                ("home/share", "live/*.new.*"),
                ("home/share/live/artefacts", "../*.new.*"),
                ("home/share/live/artefacts", "{a,../serve}*"),
                ("home/share/live/artefacts", &d.at("home/share/live/*")),
                ("home/share/live/nothing", "*"),
                ("home/repo", &d.at("home/share/live/*.new.*")),
                ("home/repo", "../share/live/*.new.*"),
            ] {
                assert!(search(tool, root, pattern), "{tool} {root} {pattern}");
            }
        }
        // A disk that ignores letter case opens these, so they are the same files.
        if d.dir.join("home/share/LIVE").exists() {
            assert!(read("home/share/LIVE/serve.token") && search("Grep", "home/share/LIVE", "*"));
            assert!(!read("home/share/LIVE/artefacts/a.md"));
        }
        assert!(search("Glob", "home/share/live/artefacts", "away/*"), "through a link that leads out");
        assert!(search("Glob", "home/repo", "data/*.new.*"), "through a link that leads in");
        for root in ["home/share", "home/repo/up"] {
            assert!(search("Grep", root, "*.md"), "{root}: it would walk into the data directory");
        }
        assert!(!search("Grep", "home", "*.md"), "home can be searched");
        assert!(!d.refused("Grep", serde_json::json!({"pattern": "id", "path": d.at("home/config/loom.toml")})));
    }

    /// A write goes where its links lead, a file that isn't there yet included.
    #[cfg(unix)]
    #[test]
    fn a_write_through_a_link_into_looms_folders_is_refused() {
        let d = Disk::new("writes");
        d.link("home/share/live", "home/repo/data");
        d.link("home/config/new.toml", "home/repo/to-new.toml");
        let write = |path: &str| d.refused("Write", serde_json::json!({"file_path": d.at(path), "content": "x"}));
        for path in ["home/repo/x.md", "home/repo/new/folder/y.md", "tmp/z.md"] {
            assert!(!write(path), "{path}");
        }
        for path in [
            "home/share/live/artefacts/a.md",
            "home/config/loom.toml",
            "home/repo/data/new.md",
            "home/repo/to-new.toml",
            "alias/home/config/new.toml",
        ] {
            assert!(write(path), "{path}");
        }
    }

    #[cfg(unix)] // Unix spellings; the Windows ones are tested in `windows_tests`
    #[test]
    fn the_installed_loom_is_a_bare_loom_or_an_installed_path() {
        let p = paths().with_installed(&["/Users/me/.local/bin/loom"]);
        assert!(p.is_installed_loom("/x", "loom"));
        assert!(p.is_installed_loom("/Users/me", ".local/bin/loom"));
        assert!(p.is_installed_loom("/x", "~/.local/bin/loom"));
        assert!(!p.is_installed_loom("/x", "./target/debug/loom"));
        assert!(!p.is_installed_loom("/x", "/tmp/loom"));
    }

    #[cfg(unix)] // Unix spellings; the Windows ones are tested in `windows_tests`
    #[test]
    fn the_exempt_database_is_the_configured_file() {
        let p = Paths::new("/Users/me/data", "/Users/me").with_db_file("work.db");
        assert!(!p.is_guarded("/Users/me/data/work.db") && !p.is_guarded("/Users/me/data/work.db-wal"));
        assert!(p.is_guarded("/Users/me/data/loom.db"), "another file there is guarded like the token");
    }

    #[test]
    fn globs() {
        assert!(glob_match("serve.tok*", "serve.token"));
        assert!(glob_match("*", "acme"));
        assert!(glob_match("ac?e", "acme"));
        assert!(glob_match("[a]*", "acme") && !glob_match("[!a]*", "acme"));
        assert!(!glob_match("loom.db*", "serve.token"));
    }
}

#[cfg(test)]
mod windows_tests {
    use super::Paths;

    fn paths() -> Paths {
        Paths::for_system(r"C:\Users\me\AppData\Local\loom", r"C:\Users\me", true)
    }

    /// A Windows path, with backslashes or a drive, reaches the data directory as a Unix one does.
    #[test]
    fn windows_paths_are_guarded_like_unix_ones() {
        let p = paths();
        assert!(p.is_guarded(&p.resolve(r"C:\work", r"C:\Users\me\AppData\Local\loom\serve.token")));
        assert!(p.is_guarded(&p.resolve(r"C:\Users\me\AppData\Local", r"loom\x")));
        assert!(p.is_guarded(&p.resolve(r"C:\work", "~/AppData/Local/loom/serve.token")));
        assert!(!p.is_guarded(&p.resolve(r"C:\work", r"C:\Users\me\AppData\Local\loom\loom.db")), "the database");
        assert!(!p.is_guarded(&p.resolve(r"C:\work", r"C:\work\README.md")));
    }

    /// Every spelling Windows accepts for the token reaches the guard.
    #[test]
    fn every_windows_spelling_of_a_guarded_path_is_guarded() {
        let p = paths();
        for word in [
            "/c/Users/me/AppData/Local/loom/serve.token",
            "/cygdrive/c/Users/me/AppData/Local/loom/serve.token",
            r"c:\users\ME\appdata\local\LOOM\serve.token",
            r"\\?\C:\Users\me\AppData\Local\loom\serve.token",
            r"\\.\C:\Users\me\AppData\Local\loom\serve.token",
            r"\\localhost\C$\Users\me\AppData\Local\loom\serve.token",
            r"\\?\UNC\127.0.0.1\c$\Users\me\AppData\Local\loom\serve.token",
            r"C:\Users\me\APPDAT~1\Local\loom\serve.token",
            r"C:\PROGRA~1\..\Users\me\AppData\Local\loom\serve.token",
            r"C:\Users\me\AppData\Local\loom\SERVE~1.TOK",
            "~/AppData/Local/loom/serve.token",
            r"C:\Users\me\AppData\Local\loom.\serve.token",
            r"C:\Users\me\AppData\Local\loom \serve.token",
            r"C:\Users\me\AppData.\Local\loom\serve.token",
            r"C:\Users\me\AppData\Local\loom\serve.token. ",
            r"\\.\C:\Users\me\AppData\Local\loom..\serve.token",
            "/c/Users/me/AppData/Local/loom ./serve.token",
        ] {
            assert!(p.guarded_word(r"C:\work", word), "{word}");
        }
        let git_bash_home = Paths::for_system("/c/Users/me/AppData/Local/loom", "/c/Users/me", true);
        assert!(git_bash_home.guarded_word("/c/work", "~/AppData/Local/loom/serve.token"));
        assert!(git_bash_home.guarded_word("/c/work", r"C:\Users\me\AppData\Local\loom\serve.token"));
        for word in [
            r"\\?\C:\Users\me\AppData\Local\loom\LOOM.DB",
            r"C:\Users\me\AppData\Local\other\serve.token",
            r"\\fileserver\share\Users\me\AppData\Local\loom\serve.token",
            r"C:\Users\me\OTHERD~1\Local\loom\serve.token",
            r"\\?\C:\Users\me\AppData\Local\loom.\serve.token",
            r"C:\Users\me\AppData\Local\loom\loom.db.",
        ] {
            assert!(!p.guarded_word(r"C:\work", word), "{word}");
        }
    }

    struct Nobody;
    impl crate::cli::hook::policy::Authors for Nobody {
        fn is_mine(&self, _: &crate::cli::hook::shell::PrRef) -> Option<(bool, String)> {
            None
        }
    }

    /// Through the hook's own checks (a Bash command, a Read): root-relative and drive-relative paths take the working
    /// directory's drive, and `$HOME` expands before letter case is folded.
    #[test]
    fn the_hooks_entry_points_guard_every_windows_spelling() {
        use crate::cli::hook::policy::{deny, file_tool_denied};
        let cfg = crate::config::Config::parse(crate::config::BUILT_IN, "built-in").unwrap();
        let p = paths();
        let bash = |cmd: &str, cwd: &str| deny(&cfg, cmd, &Nobody, &p, cwd).is_some();
        let read = |file: &str, cwd: &str| {
            file_tool_denied("Read", &serde_json::json!({"file_path": file}), &p, cwd).is_some()
        };
        assert!(read(r"\Users\me\AppData\Local\loom\serve.token", r"C:\work"), "root-relative, on C:");
        assert!(!read(r"\Users\me\AppData\Local\loom\serve.token", r"D:\work"), "root-relative, on D:");
        assert!(read("C:serve.token", r"C:\Users\me\AppData\Local\loom"), "drive-relative in the working dir");
        assert!(read("c:serve.token", r"D:\work"), "another drive's working directory is unknown: refused");
        assert!(!read("d:serve.token", r"C:\work"), "nothing of loom's is on D:");
        assert!(bash("cat '/c/Users/me/AppData/Local/loom/serve.token'", "/c/work"));
        assert!(bash("cat \"$HOME/AppData/Local/loom/serve.token\"", "/c/work"));
        assert!(bash("cat \"${HOME}/AppData/Local/loom/serve.token\"", "/c/work"));
        assert!(bash("cat '\\\\?\\C:\\Users\\me\\APPDAT~1\\Local\\loom\\serve.token'", "/c/work"));
        assert!(!bash("cat '/c/Users/me/AppData/Local/loom/loom.db'", "/c/work"), "the database may be read");
        let git_bash = Paths::for_system("/c/Users/me/AppData/Local/loom", "/c/Users/me", true);
        assert!(deny(&cfg, "cat \"$HOME/AppData/Local/loom/serve.token\"", &Nobody, &git_bash, "/c/work").is_some());
    }

    /// The spellings the review found, each through both entry points: `..` never climbs past a drive's root, nor out
    /// of "anywhere on that drive".
    #[test]
    fn dot_dot_stops_at_the_root_and_never_leaves_anywhere() {
        use crate::cli::hook::policy::{deny, file_tool_denied};
        let cfg = crate::config::Config::parse(crate::config::BUILT_IN, "built-in").unwrap();
        let p = paths();
        let read = |file: &str, cwd: &str| {
            file_tool_denied("Read", &serde_json::json!({"file_path": file}), &p, cwd).is_some()
        };
        assert!(read(r"..\..\..\Users\me\AppData\Local\loom\serve.token", r"C:\work"));
        assert!(read(r"C:\..\Users\me\AppData\Local\loom\serve.token", r"C:\work"));
        assert!(read(r"C:..\..\Users\me\AppData\Local\loom\serve.token", r"D:\work"));
        assert!(read(r"C:..\loom\serve.token", r"D:\work"), "still anywhere on C:, so possibly loom's folder");
        assert!(read(r"C:\Users\me\AppData\Local\loom.\serve.token", r"C:\work"), "Win32 drops a trailing dot");
        assert!(read(r"C:\Users\me\AppData \Local\loom\serve.token", r"C:\work"), "and a trailing space");
        let bash = |cmd: &str, cwd: &str| deny(&cfg, cmd, &Nobody, &p, cwd).is_some();
        assert!(bash("cat ../../../Users/me/AppData/Local/loom/serve.token", "/c/work"));
        assert!(bash(r"cat '..\..\..\Users\me\AppData\Local\loom\serve.token'", r"C:\work"));
        assert!(bash("cat /c/../c/Users/me/AppData/Local/loom/serve.token", "/c/work"));
        assert!(bash(r"cat 'C:\Users\me\AppData\Local\loom \serve.token'", r"C:\work"));
        assert!(bash("cat /c/Users/me/AppData./Local/loom/serve.token", "/c/work"));
    }

    /// A seeded generator: random spellings of the token's path (slashes, case, `.` and `x\..` runs, drive and
    /// root-relative forms, `..` past the root, device and UNC prefixes, Git Bash and Cygwin, 8.3 names, trailing
    /// dots and spaces outside `\\?\` paths) are all refused through `file_tool_denied` and `deny`; spellings of harmless
    /// paths are all allowed.
    #[test]
    fn every_generated_spelling_of_the_token_is_refused() {
        use crate::cli::hook::policy::{deny, file_tool_denied};
        let cfg = crate::config::Config::parse(crate::config::BUILT_IN, "built-in").unwrap();
        let p = paths();
        let mut seed: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let spell = |parts: &[&str], as_written: bool, next: &mut dyn FnMut() -> u64| -> String {
            let mut out = Vec::new();
            for part in parts {
                for _ in 0..(next() % 2) {
                    out.push(if next() % 2 == 0 { ".".to_string() } else { "junk\\..".to_string() });
                }
                let mut word: String = part
                    .chars()
                    .map(|c| if next() % 2 == 0 { c.to_ascii_uppercase() } else { c.to_ascii_lowercase() })
                    .collect();
                if part.eq_ignore_ascii_case("appdata") && next() % 3 == 0 {
                    word = "APPDAT~1".into();
                }
                if !as_written && next() % 3 == 0 {
                    word.push_str([".", " ", "..", ". "][(next() % 4) as usize]);
                }
                out.push(word);
            }
            let sep = if next() % 2 == 0 { "\\" } else { "/" };
            out.join(sep).replace("\\..", &format!("{sep}.."))
        };
        let token = ["Users", "me", "AppData", "Local", "loom", "serve.token"];
        for _ in 0..2_000 {
            let (cwd, prefix, parts): (&str, String, &[&str]) = match next() % 12 {
                0 => (r"C:\work", "C:\\".into(), &token),
                1 => (r"D:\work", "c:/".into(), &token),
                2 => (r"C:\work", r"\\?\C:\".into(), &token),
                3 => (r"C:\work", r"\\.\c:\".into(), &token),
                4 => (r"D:\work", r"\\localhost\C$\".into(), &token),
                5 => (r"D:\work", r"\\?\UNC\host\c$\".into(), &token),
                6 => ("/c/work", "/c/".into(), &token),
                7 => ("/d/work", "/cygdrive/c/".into(), &token),
                8 => (r"C:\work\a\b", "\\".into(), &token),
                9 => (r"C:\work", "..\\..\\..\\..\\".into(), &token),
                10 => (r"C:\Users\me", "".into(), &token[2..]),
                _ => (r"D:\work", "C:".into(), &token[3..]),
            };
            let path = format!("{prefix}{}", spell(parts, prefix.starts_with(r"\\?\"), &mut next));
            for tool in ["Read", "Write"] {
                let denied = file_tool_denied(tool, &serde_json::json!({"file_path": path}), &p, cwd);
                assert!(denied.is_some(), "{tool} {path} from {cwd}");
            }
            assert!(deny(&cfg, &format!("cat '{path}'"), &Nobody, &p, cwd).is_some(), "cat {path} from {cwd}");
        }
        for (cwd, path) in [
            (r"C:\work", r"C:\work\README.md"),
            (r"C:\work", r"D:\Users\me\AppData\Local\loom\serve.token"),
            (r"C:\work", r"C:\Users\me\AppData\Local\other\serve.token"),
            (r"C:\work", r"C:\Users\me\AppData\Local\loom\loom.db"),
            (r"C:\work", r"\\fileserver\share\Users\me\AppData\Local\loom\serve.token"),
            (r"C:\work", r"..\..\..\Users\me\AppData\Local\other\x"),
            ("/c/work", "/d/Users/me/AppData/Local/loom/serve.token"),
            (r"C:\work", "README.md"),
            (r"C:\work", r"D:x\serve.token"),
            (r"C:\work", r"\\?\C:\Users\me\AppData\Local\loom.\serve.token"),
        ] {
            let read = file_tool_denied("Read", &serde_json::json!({"file_path": path}), &p, cwd);
            assert!(read.is_none(), "Read {path}");
            assert!(deny(&cfg, &format!("cat '{path}'"), &Nobody, &p, cwd).is_none(), "cat {path}");
        }
    }

    /// Unix rules on Windows-looking words: nothing is rewritten.
    #[test]
    fn unix_rules_leave_windows_spellings_alone() {
        let p = Paths::for_system("/home/me/.local/share/loom", "/home/me", false);
        assert!(!p.guarded_word("/x", "/c/home/me/.local/share/loom/serve.token"));
        assert!(p.guarded_word("/x", "/home/me/.local/share/loom/serve.token"));
    }
}
