//! loom's data directory, which holds the board's token, and whether a path a command or a tool names reaches it.
//! The database (`loom.db*`) is the exception: reading it is fine, and sqlite writes are denied apart. The user
//! config directory is guarded whole: a file written there would replace the built-in config, as `LOOM_CONFIG` does.

pub struct Paths {
    data_dir: Vec<String>,
    /// The database's file name (`[store] path`'s, `loom.db` by default): it and its `-wal`/`-shm` may be read.
    pub db_file: String,
    config_dir: Option<Vec<String>>,
    home: String,
}

impl Paths {
    /// `data_dir` is the directory of the database loom opens (`LOOM_DB`, else `[store] path`).
    pub fn new(data_dir: &str, home: &str) -> Paths {
        Paths {
            data_dir: components(&normalize(data_dir)),
            db_file: "loom.db".into(),
            config_dir: None,
            home: home.trim_end_matches('/').to_string(),
        }
    }

    pub fn with_db_file(mut self, name: &str) -> Paths {
        if !name.is_empty() {
            self.db_file = name.to_string();
        }
        self
    }

    pub fn with_config_dir(mut self, dir: &str) -> Paths {
        self.config_dir = Some(components(&normalize(dir)));
        self
    }

    /// `word` as an absolute path: `~` and `$HOME` expanded, a relative one taken from `cwd`, `.` and `..` folded.
    pub fn resolve(&self, cwd: &str, word: &str) -> String {
        let home = self.home.as_str();
        let expanded = if let Some(rest) = word.strip_prefix("~/") {
            format!("{home}/{rest}")
        } else if word == "~" {
            home.to_string()
        } else if let Some(rest) = word.strip_prefix("$HOME").or_else(|| word.strip_prefix("${HOME}")) {
            format!("{home}{rest}")
        } else if word.starts_with('/') {
            word.to_string()
        } else {
            format!("{}/{word}", cwd.trim_end_matches('/'))
        };
        normalize(&expanded)
    }

    /// The data directory itself, or anything in it or below that is not the database. Glob characters in any
    /// component count as matching whatever they could match.
    pub fn is_guarded(&self, path: &str) -> bool {
        let parts = components(path);
        within(&parts, &self.data_dir, Some(&self.db_file))
            || self.config_dir.as_ref().is_some_and(|d| within(&parts, d, None))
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
        let dir = std::path::PathBuf::from(format!("/{}/artefacts", self.data_dir.join("/")));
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
/// match.
fn within(parts: &[String], dir: &[String], db_exempt: Option<&str>) -> bool {
    let n = dir.len();
    for (i, part) in parts.iter().enumerate() {
        if part == "**" {
            return true;
        }
        if i == n {
            return !db_exempt.is_some_and(|db| part.starts_with(db));
        }
        if !glob_match(part, &dir[i]) {
            return false;
        }
    }
    parts.len() == n
}

fn components(path: &str) -> Vec<String> {
    path.split('/').filter(|c| !c.is_empty()).map(str::to_string).collect()
}

fn normalize(path: &str) -> String {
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
