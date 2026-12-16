//! loom's data directory, which holds the board's token, and whether a path a command or a tool names reaches it.
//! The database (`loom.db*`) is the exception: reading it is fine, and sqlite writes are denied apart. The user
//! config directory is guarded whole: a file written there would replace the built-in config, as `LOOM_CONFIG` does.

pub struct Paths {
    data_dir: Vec<String>,
    /// The database's file name (`[store] path`'s, `loom.db` by default): it and its `-wal`/`-shm` may be read.
    pub db_file: String,
    config_dir: Option<Vec<String>>,
    home: String,
    /// Windows path rules (`windows_form`): every spelling of a path reads the same, letter case aside.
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

    /// `word` as an absolute path: `~` and `$HOME` expanded, a relative one taken from `cwd`, `.` and `..` folded.
    /// On Windows a root-relative path (`\Users\…`) is on `cwd`'s drive, and a drive-relative one (`C:x`) is in
    /// `cwd` when that is on the same drive; on another drive it could be anywhere there (`d:/**/x`).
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
        let here = normalize(cwd, true);
        let here_drive = components(&here).into_iter().next().filter(|d| drive(d));
        let w = windows_form(&word);
        let b = w.as_bytes();
        let expanded = if drive(&w) || w.starts_with("//") {
            w
        } else if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
            let letter = w[..2].to_lowercase();
            match &here_drive {
                Some(d) if *d == letter => format!("{here}/{}", &w[2..]),
                // Windows remembers a working directory per drive, which the hook can't know: the path could be
                // anywhere on that drive, so it reads as below every folder there.
                _ => format!("{letter}/**/{}", &w[2..]),
            }
        } else if w.starts_with('/') {
            format!("{}{w}", here_drive.unwrap_or_default())
        } else {
            format!("{here}/{w}")
        };
        normalize(&expanded, true)
    }

    /// The data directory itself, or anything in it or below that is not the database. Glob characters in any
    /// component count as matching whatever they could match, and on Windows so does a short (8.3) name.
    pub fn is_guarded(&self, path: &str) -> bool {
        let parts = components(path);
        within(&parts, &self.data_dir, Some(&self.db_file), self.windows)
            || self.config_dir.as_ref().is_some_and(|d| within(&parts, d, None, self.windows))
    }

    /// A file loom keeps for a message or a task (`<data dir>/artefacts/<sha256>.<ext>`, CER-316): the receiving
    /// session reads it with the Read tool. Only that exact name, as a regular file that is no symlink, in an
    /// artefacts directory that is no symlink, whose real path is the real artefacts directory: a hash-named link
    /// to the token, or a linked folder, is not a kept file (review S1).
    pub fn is_artefact_file(&self, path: &str) -> bool {
        let parts = components(path);
        let n = self.data_dir.len();
        let shaped = parts.len() == n + 2
            && parts[..n] == self.data_dir[..]
            && parts[n] == "artefacts"
            && crate::domain::ops::artefact::is_kept_name(&parts[n + 1]);
        if !shaped {
            return false;
        }
        let dir = std::path::PathBuf::from(format!("{}/artefacts", on_disk(&self.data_dir, self.windows)));
        let file = dir.join(&parts[n + 1]);
        let plain = |p: &std::path::Path, want_dir: bool| {
            std::fs::symlink_metadata(p)
                .is_ok_and(|m| !m.file_type().is_symlink() && if want_dir { m.is_dir() } else { m.is_file() })
        };
        if !plain(&dir, true) || !plain(&file, false) {
            return false;
        }
        match (std::fs::canonicalize(&dir), std::fs::canonicalize(&file)) {
            (Ok(real_dir), Ok(real_file)) => real_file.parent() == Some(real_dir.as_path()),
            _ => false,
        }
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

/// CER-659: one spelling for every way Windows names a path, so the same checks hold: `\\` as `/`; the device and
/// long-path prefixes (`\\?\C:\…`, `\\.\C:\…`, `\\?\UNC\host\share`) dropped; a drive's admin share on any host
/// (`\\host\C$\…`) as that drive; Git Bash's and Cygwin's drives (`/c/…`, `/cygdrive/c/…`) as `C:/…`. A path that
/// starts with one backslash is root-relative, never a Git Bash drive. Letter case is folded later (`normalize`).
fn windows_form(path: &str) -> String {
    let root_relative = path.starts_with('\\') && !path.starts_with("\\\\");
    let mut p = path.replace('\\', "/");
    for device in ["//?/", "//./"] {
        if let Some(rest) = p.strip_prefix(device) {
            p = match rest.strip_prefix("UNC/").or_else(|| rest.strip_prefix("unc/")) {
                Some(share) => format!("//{share}"),
                None => rest.to_string(),
            };
        }
    }
    if let Some(unc) = p.strip_prefix("//") {
        let mut parts = unc.splitn(3, '/');
        let (_host, share, rest) = (parts.next(), parts.next().unwrap_or(""), parts.next().unwrap_or(""));
        let b = share.as_bytes();
        if b.len() == 2 && b[0].is_ascii_alphabetic() && b[1] == b'$' {
            p = format!("{}:/{rest}", b[0] as char);
        }
    }
    let unix_drive = p.strip_prefix("/cygdrive/").or_else(|| p.strip_prefix('/').filter(|_| !root_relative));
    if let Some(rest) = unix_drive {
        let b = rest.as_bytes();
        if !b.is_empty() && b[0].is_ascii_alphabetic() && (b.len() == 1 || b[1] == b'/') {
            p = format!("{}:/{}", b[0] as char, rest.get(2..).unwrap_or(""));
        } else if drive(rest) {
            // loom's own form of an absolute path, `/c:/…`.
            p = rest.to_string();
        }
    }
    p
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

/// A Windows path from a drive's root (`c:/…`).
fn drive(path: &str) -> bool {
    let b = path.as_bytes();
    b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b.len() == 2 || b[2] == b'/')
}

/// The components back as a path the system opens: `/a/b`, or `c:/a/b` on Windows.
fn on_disk(parts: &[String], windows: bool) -> String {
    match parts.first() {
        Some(first) if windows && drive(first) => parts.join("/"),
        _ => format!("/{}", parts.join("/")),
    }
}

fn normalize(path: &str, windows: bool) -> String {
    let path = if windows { windows_form(path).to_lowercase() } else { path.to_string() };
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
    fn the_token_and_the_directory_are_guarded_and_the_database_is_not() {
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
        use crate::cli::hook::policy::{deny, read_denied};
        let cfg = crate::config::Config::parse(crate::config::BUILT_IN, "built-in").unwrap();
        let p = paths();
        let bash = |cmd: &str, cwd: &str| deny(&cfg, cmd, &Nobody, &p, cwd).is_some();
        let read = |file: &str, cwd: &str| read_denied("Read", &serde_json::json!({"file_path": file}), &p, cwd);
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

    /// Unix rules on Windows-looking words: nothing is rewritten.
    #[test]
    fn unix_rules_leave_windows_spellings_alone() {
        let p = Paths::for_system("/home/me/.local/share/loom", "/home/me", false);
        assert!(!p.guarded_word("/x", "/c/home/me/.local/share/loom/serve.token"));
        assert!(p.guarded_word("/x", "/home/me/.local/share/loom/serve.token"));
    }
}
