//! loom's data directory and user config directory, and whether a path a command or a tool names reaches them.
//! No shell command may name either and no file tool may write there, the database (`loom.db*`) aside, whose sqlite
//! writes are denied apart; the file tools may read both.
//! A file written in the config directory would replace the built-in config, as `LOOM_CONFIG` does. The secrets
//! vault (`vault/` in the data directory) and the files a secret falls back to where the system's credential store
//! can't be used (`SECRET_FILES`) are not read either.

/// The files beside the database that hold a secret where the system's store can't be used (the board's token, the
/// hub token and the team key), each 0600 as loom has always written them, and every temporary copy a write of one
/// makes (`hub.token.new.<pid>.<tag>`, `.team.key.<pid>.<tag>`): any file there whose name starts with one of these.
/// A fixed list of loom's own names. Refusing agents' reads of them is a tripwire, not the protection: the file mode
/// is what protects them at rest.
const SECRET_FILES: &[&str] = &["serve.token", "hub.token", "team.key", ".team.key"];

pub struct Paths {
    data_dir: Vec<String>,
    /// The database's file name (`[store] path`'s, `loom.db` by default): it and its `-wal`/`-shm` may be read.
    pub db_file: String,
    config_dir: Option<Vec<String>>,
    home: String,
    /// Temporary folders, where `LOOM_DB` and `LOOM_CONFIG` may point for a loom built from source.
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
            data_dir: components(&normalize(data_dir, windows)),
            db_file: "loom.db".into(),
            config_dir: None,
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
        self.config_dir = Some(components(&normalize(dir, self.windows)));
        self
    }

    pub fn with_scratch<S: AsRef<str>>(mut self, dirs: &[S]) -> Paths {
        self.scratch = dirs.iter().map(|d| components(&normalize(d.as_ref(), self.windows))).collect();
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
        let home = self.home.as_str();
        let windows = self.windows;
        let rest = |lead: &str| {
            word.strip_prefix(lead).filter(|r| r.is_empty() || r.starts_with('/') || (windows && r.starts_with('\\')))
        };
        let word = if let Some(r) = rest("~").or_else(|| rest("$HOME")).or_else(|| rest("${HOME}")) {
            format!("{home}{r}")
        } else {
            word.to_string()
        };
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

    /// The data directory itself, or anything in it or below that is not the database, or the config directory or
    /// anything in it: what no shell command may name and no file tool may write. Glob characters in any component
    /// count as matching whatever they could match, and on Windows so does a short (8.3) name.
    pub fn is_guarded(&self, path: &str) -> bool {
        let parts = components(path);
        within(&parts, &self.data_dir, Some(&self.db_file), self.windows)
            || self.config_dir.as_ref().is_some_and(|d| within(&parts, d, None, self.windows))
    }

    /// The secrets vault's folder or a file in it (`<data dir>/vault/…`), a secret's fallback file or a temporary copy
    /// of one (a name in the data directory that starts with one of `SECRET_FILES`), or a glob or `**` that could name
    /// one.
    pub fn is_secret(&self, path: &str) -> bool {
        let parts = components(path);
        let staged = parts.get(self.data_dir.len()).filter(|name| SECRET_FILES.iter().any(|f| name.starts_with(f)));
        ["vault"].iter().chain(SECRET_FILES).map(|n| n.to_string()).chain(staged.cloned()).any(|name| {
            let mut secret = self.data_dir.clone();
            secret.push(name);
            within(&parts, &secret, None, self.windows)
        })
    }

    /// A folder a recursive search rooted at `path` would walk into the vault or a secret's file from: the data
    /// directory, or a folder between it and the home folder. Home and the folders above it are left out, so a
    /// session started there can still search; the check is a tripwire, not a boundary.
    pub fn holds_secrets(&self, path: &str) -> bool {
        let parts = components(path);
        let home = components(&self.home);
        let leads_to = |dir: &[String]| parts.len() <= dir.len() && within(&parts, &dir[..parts.len()], None, self.windows);
        leads_to(&self.data_dir) && !leads_to(&home)
    }

    /// Where `path` really is once its links are followed, when that is in the data directory.
    pub fn linked(&self, path: &str) -> Option<String> {
        let dir = self.data_dir.join("/");
        let dir = if self.windows { dir } else { format!("/{dir}") };
        let real = std::fs::canonicalize(path).ok()?;
        let inside = real.strip_prefix(std::fs::canonicalize(&dir).ok()?).ok()?;
        Some(normalize(&format!("{dir}/{}", inside.display()), self.windows))
    }

    /// `word` is a full path in a temporary folder and not in loom's data or config directory, and so is what it
    /// links to, if it is there. A relative one depends on the directory the command is in by then.
    pub fn is_scratch(&self, cwd: &str, word: &str) -> bool {
        let full = if self.windows { win_parse(word).root } else { word.starts_with('/') };
        if !full || word.contains(['$', '`', '*', '?', '[']) {
            return false;
        }
        let path = self.resolve(cwd, word);
        let real = std::fs::canonicalize(&path).map(|p| normalize(&p.display().to_string(), self.windows));
        self.in_scratch(&path) && real.ok().is_none_or(|r| self.in_scratch(&r))
    }

    fn in_scratch(&self, path: &str) -> bool {
        let parts = components(path);
        let mine = within(&parts, &self.data_dir, None, self.windows)
            || self.config_dir.as_ref().is_some_and(|d| within(&parts, d, None, self.windows));
        !mine && self.scratch.iter().any(|d| parts.len() > d.len() && parts[..d.len()] == d[..])
    }

    /// `word`, a program a command runs, is the installed `loom`: a bare `loom` (found on PATH) or the path of an
    /// installed binary.
    pub fn is_installed_loom(&self, cwd: &str, word: &str) -> bool {
        if word == "loom" {
            return true;
        }
        let path = self.resolve(cwd, word);
        let real = std::fs::canonicalize(&path).map(|p| normalize(&p.display().to_string(), self.windows));
        self.installed.iter().any(|b| *b == path || real.as_ref().is_ok_and(|r| r == b))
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

/// CER-659: a Windows path as Windows reads it: its prefix, whether it starts at the root, and its components.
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

    #[test]
    fn the_vaults_files_are_secret_and_the_rest_is_not() {
        let p = paths();
        for path in [
            "/Users/me/.local/share/acme/vault/API_KEY",
            "/Users/me/.local/share/acme/*/API_KEY",
            "/Users/me/.local/share/acme/v*/*",
            "/Users/me/.local/**",
            "/Users/me/.local/share/acme/vault",
            "/Users/me/.local/share/acme/*",
            "/Users/me/.local/share/acme/hub.token",
            "/Users/me/.local/share/acme/team.key",
            "/Users/me/.local/share/acme/serve.token",
            "/Users/me/.local/share/acme/*.token",
            // The temporary copies a write of one makes, and an older build's leftovers.
            "/Users/me/.local/share/acme/hub.token.new.4242.ab12",
            "/Users/me/.local/share/acme/hub.token.new",
            "/Users/me/.local/share/acme/.team.key.4242.ab12",
            "/Users/me/.local/share/acme/serve.token.old",
        ] {
            assert!(p.is_secret(path), "{path}");
        }
        for path in [
            "/Users/me/.local/share/acme/notes.md",
            "/Users/me/.local/share/acme/loom.db",
            "/Users/me/.local/share/acme/artefacts/*",
            "/Users/me/.local/share/other/vault/API_KEY",
            "/Users/me/Work/repo/team.key",
            "/Users/me/Work/repo/hub.token.new.1.ab",
            "/Users/me/.local/share/acme/artefacts/hub.token.new.1.ab",
            "/Users/me/.local/share/acme/my-hub.token",
        ] {
            assert!(!p.is_secret(path), "{path}");
        }
        for path in ["/Users/me/.local/share/acme", "/Users/me/.local/share", "/Users/me/.local"] {
            assert!(p.holds_secrets(path), "{path}");
        }
        for path in ["/Users/me", "/", "/Users/me/.local/share/acme/artefacts", "/Users/me/Work"] {
            assert!(!p.holds_secrets(path), "{path}");
        }
    }

    #[test]
    fn a_scratch_path_is_in_a_temporary_folder_outside_looms_own() {
        let p = Paths::new("/tmp/live", "/Users/me").with_config_dir("/Users/me/.config/loom").with_scratch(&["/tmp"]);
        assert!(p.is_scratch("/x", "/tmp/s/loom.db"));
        for word in ["/tmp/live/loom.db", "/tmp", "/tmp/../Users/me/x.db", "$T/loom.db", "/tmp/*.db", "", "s/loom.db"] {
            assert!(!p.is_scratch("/tmp", word), "{word}");
        }
    }

    /// A link in a temporary folder is what it points to: the live database is not scratch, and a secret is not read
    /// through another name.
    #[cfg(unix)]
    #[test]
    fn a_link_is_what_it_points_to() {
        let dir = std::env::temp_dir().join(format!("loom-links-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for d in ["live/artefacts", "tmp"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        for f in ["live/loom.db", "live/hub.token", "live/artefacts/note.md", "tmp/own.db"] {
            std::fs::write(dir.join(f), "x").unwrap();
        }
        let at = |name: &str| dir.join(name).display().to_string();
        let link = |to: &str, name: &str| std::os::unix::fs::symlink(dir.join(to), dir.join(name)).unwrap();
        link("live/loom.db", "tmp/loom.db");
        link("live/hub.token", "live/artefacts/kept.md");
        let tmp = [at("tmp"), std::fs::canonicalize(dir.join("tmp")).unwrap().display().to_string()];
        let p = Paths::new(&at("live"), "/Users/me").with_scratch(&tmp);
        assert!(p.is_scratch("/", &at("tmp/own.db")) && p.is_scratch("/", &at("tmp/new.db")));
        assert!(!p.is_scratch("/", &at("tmp/loom.db")));
        let read = |name: &str| {
            crate::cli::hook::policy::file_tool_denied("Read", &serde_json::json!({"file_path": at(name)}), &p, "/")
        };
        assert!(read("live/artefacts/kept.md").is_some());
        assert_eq!(read("live/artefacts/note.md"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_installed_loom_is_a_bare_loom_or_an_installed_path() {
        let p = paths().with_installed(&["/Users/me/.local/bin/loom"]);
        assert!(p.is_installed_loom("/x", "loom"));
        assert!(p.is_installed_loom("/Users/me", ".local/bin/loom"));
        assert!(p.is_installed_loom("/x", "~/.local/bin/loom"));
        assert!(!p.is_installed_loom("/x", "./target/debug/loom"));
        assert!(!p.is_installed_loom("/x", "/tmp/loom"));
    }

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

    /// CER-652: a Windows path, with backslashes or a drive, reaches the data directory as a Unix one does.
    #[test]
    fn windows_paths_are_guarded_like_unix_ones() {
        let p = paths();
        assert!(p.is_guarded(&p.resolve(r"C:\work", r"C:\Users\me\AppData\Local\loom\serve.token")));
        assert!(p.is_guarded(&p.resolve(r"C:\Users\me\AppData\Local", r"loom\x")));
        assert!(p.is_guarded(&p.resolve(r"C:\work", "~/AppData/Local/loom/serve.token")));
        assert!(!p.is_guarded(&p.resolve(r"C:\work", r"C:\Users\me\AppData\Local\loom\loom.db")), "the database");
        assert!(!p.is_guarded(&p.resolve(r"C:\work", r"C:\work\README.md")));
    }

    /// CER-659: every spelling Windows accepts for the token reaches the guard.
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
