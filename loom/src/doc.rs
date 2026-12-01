//! CER-351: the documents the board's reader shows (`loom doc open`, `/docs?path=`). A document is a regular file
//! of a known type whose real path lies under an allowed root: the clones directory, the agents' scratch folder
//! (`/tmp/claude-<uid>`) and `[doc] roots`. Never a file beside loom's database (the board's token), anything in the
//! user config directory, a dotfile or anything in `.git`.

use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::Config;
use crate::error::{Error, Result};

/// Read into memory to render; larger text files are refused (raw files stream up to `MAX_RAW`).
pub const MAX_TEXT: u64 = 4 * 1024 * 1024;
pub const MAX_RAW: u64 = 64 * 1024 * 1024;

#[derive(Clone, Debug, Default, Deserialize)]
pub struct DocConfig {
    /// Extra folders the reader may show files from (`~/` allowed).
    #[serde(default)]
    pub roots: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Markdown,
    Text,
    Code,
    Csv,
    Tsv,
    Image,
    Pdf,
    Html,
}

const CODE: &[&str] = &[
    "rs", "ts", "tsx", "js", "mjs", "cjs", "jsx", "svelte", "vue", "py", "go", "java", "kt", "kts", "swift", "rb", "c",
    "h", "cc", "cpp", "hpp", "cs", "sh", "bash", "zsh", "sql", "json", "jsonl", "yaml", "yml", "toml", "xml", "css",
    "scss", "tf", "hcl", "ini", "conf", "diff", "patch", "graphql", "proto", "mk", "gradle", "lua", "php",
];

impl Kind {
    pub fn of(path: &Path) -> Option<Kind> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        Some(match ext.as_str() {
            "md" | "markdown" | "mdx" => Kind::Markdown,
            "txt" | "text" | "log" => Kind::Text,
            "csv" => Kind::Csv,
            "tsv" => Kind::Tsv,
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "avif" => Kind::Image,
            "pdf" => Kind::Pdf,
            "html" | "htm" => Kind::Html,
            e if CODE.contains(&e) => Kind::Code,
            _ => return None,
        })
    }

    /// Rendered from text the server reads (the rest the browser loads from the raw file).
    pub fn is_text(self) -> bool {
        matches!(self, Kind::Markdown | Kind::Text | Kind::Code | Kind::Csv | Kind::Tsv)
    }
}

/// A file the reader may show: its real path, type and size.
#[derive(Clone, Debug, PartialEq)]
pub struct Doc {
    pub path: PathBuf,
    pub kind: Kind,
    pub size: u64,
}

/// The allowed and denied folders. Each is resolved to its real path at every check, so a root created later (the
/// scratch folder) or moved behind a link still matches.
#[derive(Clone, Debug)]
pub struct Roots {
    allowed: Vec<PathBuf>,
    /// Folders whose own files are never served (the database's).
    beside: Vec<PathBuf>,
    /// Folders nothing under is served.
    denied: Vec<PathBuf>,
}

impl Roots {
    pub fn new(allowed: Vec<PathBuf>, beside: Vec<PathBuf>, denied: Vec<PathBuf>) -> Roots {
        Roots { allowed, beside, denied }
    }

    pub fn from_config(cfg: &Config, db: &Path) -> Roots {
        let mut allowed: Vec<PathBuf> = cfg.doc.roots.iter().map(|r| home(r)).collect();
        if let Some(c) = &cfg.gh.clones {
            allowed.push(home(c));
        }
        allowed.extend(crate::sys::agent_scratch());
        let beside = db.parent().map(Path::to_path_buf).into_iter().collect();
        Roots::new(allowed, beside, Config::user_dir().into_iter().collect())
    }

    /// The roots that exist, as real paths, for messages and the board.
    pub fn allowed(&self) -> Vec<PathBuf> {
        self.allowed.iter().filter_map(|r| std::fs::canonicalize(r).ok()).collect()
    }

    /// `path` (absolute) as a document, or why not. Symlinks are followed to the real file, which must itself be
    /// under a root: a link inside a root that points out of it is refused.
    pub fn resolve(&self, path: &Path) -> Result<Doc> {
        if !path.is_absolute() {
            return Err(Error::usage(format!("{} is not an absolute path", path.display())));
        }
        let shown = path.display().to_string();
        let real = std::fs::canonicalize(path).map_err(|_| Error::not_found("file", &shown))?;
        let refuse = || {
            let roots: Vec<String> = self.allowed().iter().map(|r| r.display().to_string()).collect();
            Error::refused(format!("{shown} is outside the folders the doc reader serves ({})", roots.join(", ")))
        };
        let real_allowed = self.allowed();
        if !real_allowed.iter().any(|r| real.starts_with(r)) {
            return Err(refuse());
        }
        let real_dir = |d: &PathBuf| std::fs::canonicalize(d).ok();
        let beside = self.beside.iter().filter_map(real_dir).any(|d| real.parent() == Some(d.as_path()));
        let under = self.denied.iter().filter_map(real_dir).any(|d| real.starts_with(&d));
        if beside || under || hidden(&real) {
            return Err(refuse());
        }
        let meta = std::fs::metadata(&real).map_err(|_| Error::not_found("file", &shown))?;
        if !meta.is_file() {
            return Err(Error::usage(format!("{shown} is not a file")));
        }
        let kind = Kind::of(&real).ok_or_else(|| {
            Error::usage(format!("{shown}: the doc reader shows markdown, text, code, CSV/TSV, images, PDF and HTML"))
        })?;
        Ok(Doc { path: real, kind, size: meta.len() })
    }

    /// `resolve`, then the file's text, refused when it is larger than `MAX_TEXT`.
    pub fn read_text(&self, path: &Path) -> Result<(Doc, String)> {
        let doc = self.resolve(path)?;
        if doc.size > MAX_TEXT {
            return Err(Error::refused(format!("{} is over {} MB", path.display(), MAX_TEXT / (1024 * 1024))));
        }
        let bytes = std::fs::read(&doc.path)?;
        Ok((doc, String::from_utf8_lossy(&bytes).into_owned()))
    }
}

fn home(p: &str) -> PathBuf {
    match p.strip_prefix("~/") {
        Some(rest) => PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(rest),
        None => PathBuf::from(p),
    }
}

/// A dotfile (`.env`), or a file inside `.git`.
fn hidden(real: &Path) -> bool {
    let dotfile = real.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with('.'));
    dotfile || real.components().any(|c| c == Component::Normal(".git".as_ref()))
}

/// `target` (a link in a document) joined to the document's folder, with `.` and `..` folded lexically; the result
/// is checked by `resolve` when it is opened.
pub fn join(base_dir: &Path, target: &str) -> PathBuf {
    let raw =
        if let Some(rest) = target.strip_prefix("~/") { home(&format!("~/{rest}")) } else { base_dir.join(target) };
    let mut out = PathBuf::new();
    for c in raw.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            c => out.push(c),
        }
    }
    out
}

/// A CSV or TSV file as rows of cells, at most `max` rows; `true` when rows were left out.
pub fn table(text: &str, tab: bool, max: usize) -> Result<(Vec<Vec<String>>, bool)> {
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .delimiter(if tab { b'\t' } else { b',' })
        .from_reader(text.as_bytes());
    let mut rows = Vec::new();
    for rec in reader.records() {
        if rows.len() == max {
            return Ok((rows, true));
        }
        let rec = rec.map_err(|e| Error::usage(format!("not a well-formed table: {e}")))?;
        rows.push(rec.iter().map(str::to_string).collect());
    }
    Ok((rows, false))
}

// The roots are tested with symlinks, which Windows only lets an administrator make.
#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    struct Tree {
        _tmp: TempDir,
        root: PathBuf,
        outside: PathBuf,
        data: PathBuf,
    }

    struct TempDir(PathBuf);
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn tree(name: &str) -> (Tree, Roots) {
        let base = std::env::temp_dir().join(format!("loom-doc-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("work");
        let outside = base.join("outside");
        let data = root.join("data");
        for d in [&root, &outside, &data, &root.join("docs"), &root.join(".git")] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(root.join("docs/plan.md"), "# Plan").unwrap();
        std::fs::write(root.join("docs/.env"), "SECRET=1").unwrap();
        std::fs::write(root.join(".git/notes.md"), "x").unwrap();
        std::fs::write(root.join("docs/tool.exe"), "x").unwrap();
        std::fs::write(outside.join("secret.md"), "secret").unwrap();
        std::fs::write(data.join("token.md"), "t").unwrap();
        std::fs::create_dir_all(data.join("notes")).unwrap();
        std::fs::write(data.join("notes/ok.md"), "ok").unwrap();
        std::fs::create_dir_all(root.join("cfg")).unwrap();
        std::fs::write(root.join("cfg/owner.md"), "o").unwrap();
        let roots = Roots::new(vec![root.clone()], vec![data.clone()], vec![root.join("cfg")]);
        (Tree { _tmp: TempDir(base), root, outside, data }, roots)
    }

    #[test]
    fn a_file_under_a_root_is_a_doc() {
        let (t, roots) = tree("ok");
        let d = roots.resolve(&t.root.join("docs/plan.md")).unwrap();
        assert_eq!((d.kind, d.size), (Kind::Markdown, 6));
        assert_eq!(d.path, std::fs::canonicalize(t.root.join("docs/plan.md")).unwrap());
        let dotted = t.root.join("docs/../docs/./plan.md");
        assert_eq!(roots.resolve(&dotted).unwrap().path, d.path);
    }

    #[test]
    fn outside_paths_and_escaping_links_are_refused() {
        let (t, roots) = tree("out");
        let code = |p: &Path| roots.resolve(p).unwrap_err().exit;
        assert_eq!(code(&t.outside.join("secret.md")), 3);
        assert_eq!(code(&t.root.join("../outside/secret.md")), 3);
        symlink(t.outside.join("secret.md"), t.root.join("docs/link.md")).unwrap();
        assert_eq!(code(&t.root.join("docs/link.md")), 3);
        symlink(&t.outside, t.root.join("docs/dir")).unwrap();
        assert_eq!(code(&t.root.join("docs/dir/secret.md")), 3);
        symlink(t.root.join("docs/plan.md"), t.root.join("docs/inside.md")).unwrap();
        assert_eq!(roots.resolve(&t.root.join("docs/inside.md")).unwrap().kind, Kind::Markdown);
    }

    #[test]
    fn denied_folders_dotfiles_git_and_unknown_types_are_refused() {
        let (t, roots) = tree("deny");
        let err = |p: &Path| roots.resolve(p).unwrap_err();
        assert_eq!(err(&t.data.join("token.md")).exit, 3);
        assert_eq!(err(&t.root.join("cfg/owner.md")).exit, 3);
        assert_eq!(roots.resolve(&t.data.join("notes/ok.md")).unwrap().kind, Kind::Markdown);
        assert_eq!(err(&t.root.join("docs/.env")).exit, 3);
        assert_eq!(err(&t.root.join(".git/notes.md")).exit, 3);
        assert_eq!(err(&t.root.join("docs/tool.exe")).exit, 2);
        assert_eq!(err(&t.root.join("docs")).exit, 2);
        assert_eq!(err(&t.root.join("docs/missing.md")).exit, 2);
        assert_eq!(err(Path::new("docs/plan.md")).exit, 2);
    }

    #[test]
    fn links_join_lexically() {
        let base = Path::new("/w/repo/docs");
        assert_eq!(join(base, "../README.md"), PathBuf::from("/w/repo/README.md"));
        assert_eq!(join(base, "./a/b.md"), PathBuf::from("/w/repo/docs/a/b.md"));
        assert_eq!(join(base, "/abs/x.md"), PathBuf::from("/abs/x.md"));
        assert_eq!(join(base, "../../../../x.md"), PathBuf::from("/x.md"));
    }

    #[test]
    fn tables_parse_quotes_and_stop_at_max() {
        let (rows, cut) = table("a,b\n\"1,5\",\"say \"\"hi\"\"\"\n", false, 10).unwrap();
        assert_eq!(rows, vec![vec!["a", "b"], vec!["1,5", "say \"hi\""]]);
        assert!(!cut);
        let (rows, cut) = table("a\tb\n1\t2\n3\t4\n", true, 2).unwrap();
        assert_eq!((rows.len(), cut), (2, true));
    }
}
