//! The machine side of heavy runs and builders: which repo and folder a heavy command builds in, what the running
//! ones keep reserved, and how many more builders the machine has room for. Measured here, kept by `ops::heavy`,
//! judged by `domain::admission`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::cli::app::App;
use crate::domain::admission::{self, Running};
use crate::domain::build_cost::BuildCost;
use crate::domain::health::Verdict;
use crate::domain::model::Source;
use crate::domain::ops::heavy;
use crate::error::Result;

/// Where a heavy command builds: the command, the folder it runs in, its worktree, the Cargo target folder loom set or
/// was given, and what the command itself does with Cargo's folder.
#[derive(Clone, Debug, Default)]
pub struct Build {
    pub argv: Vec<String>,
    pub dir: PathBuf,
    pub worktree: Option<String>,
    /// `CARGO_TARGET_DIR` as loom hands it to the command: the folder it was given (`CARGO_TARGET_DIR=X loom lock run
    /// heavy -- …`) or the repo's shared one it set.
    pub target: Option<PathBuf>,
    /// The repo's name when the caller knows it better than the folder's git does (`pr prove` runs in an export).
    pub repo: Option<String>,
    pub folder: Folder,
    /// `target` is a folder the repo's worktrees share: loom's own, or a given one outside the worktree or noted by
    /// another worktree.
    pub shared: bool,
    pub kinds: Kinds,
    /// The worktree the command's Cargo calls build (`source_tree`), when loom can tell.
    pub source: Option<PathBuf>,
}

/// What a command's Cargo runs build, to tell a warm folder from a cold one: per Cargo call its profile, what it makes
/// (`check` metadata, a `build`, a `test` build), its features and target platform, and a hash of the flags the
/// environment gives the compiler (`RUSTFLAGS`, `CARGO_PROFILE_*`), as `release test features=a,b env=0a1b2c3d`; and
/// the toolchain the command picks (`cargo +nightly`, an assigned `RUSTUP_TOOLCHAIN`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Kinds {
    pub builds: Vec<String>,
    pub plus: Option<String>,
    pub rustup_toolchain: Option<String>,
    /// A Cargo call may build profiles its words don't name: an alias, `xtask` or a plugin, or a profile loom can't
    /// read (`--profile "$P"`).
    pub every_profile: bool,
}

/// Reads `Kinds` from the command and loom's environment, which the command inherits.
pub fn kinds(argv: &[String]) -> Kinds {
    let env: Vec<(String, String)> = std::env::vars().filter(|(n, _)| compiler_env(n)).collect();
    kinds_in(argv, &env)
}

/// Variables that change what the compiler makes, so a build under other values is another kind.
fn compiler_env(name: &str) -> bool {
    matches!(name, "RUSTFLAGS" | "CARGO_ENCODED_RUSTFLAGS" | "CARGO_BUILD_RUSTFLAGS" | "RUSTDOCFLAGS")
        || name.starts_with("CARGO_PROFILE_")
        || (name.starts_with("CARGO_TARGET_") && name.ends_with("_RUSTFLAGS"))
}

/// Cargo's own subcommands that build into the target folder; the profile they build is in their words.
const BUILDS: &[&str] = &[
    "build", "b", "check", "c", "clippy", "fix", "doc", "d", "rustdoc", "test", "t", "bench", "nextest", "run", "r",
    "rustc",
];
/// Cargo's own subcommands that build nothing in the target folder.
const BUILDS_NOTHING: &[&str] = &[
    "fmt",
    "metadata",
    "tree",
    "clean",
    "update",
    "fetch",
    "version",
    "help",
    "locate-project",
    "pkgid",
    "search",
    "add",
    "remove",
    "new",
    "init",
    "generate-lockfile",
    "vendor",
    "verify-project",
    "read-manifest",
    "config",
    "info",
    "report",
];

/// What a Cargo subcommand makes: `check` (metadata only), `doc`, a `test` build or a plain `build`.
fn mode(program: &str, subcommand: Option<&str>) -> String {
    if program == "cargo-nextest" {
        return "test".into();
    }
    match subcommand.unwrap_or_default() {
        "check" | "c" | "clippy" | "fix" => "check",
        "doc" | "d" | "rustdoc" => "doc",
        "test" | "t" | "bench" | "nextest" => "test",
        "build" | "b" | "run" | "r" | "rustc" => "build",
        other => other,
    }
    .to_string()
}

/// `Kinds` with `env` as the environment the command starts with.
fn kinds_in(argv: &[String], env: &[(String, String)]) -> Kinds {
    let mut k = Kinds::default();
    let mut vars: BTreeMap<String, String> = env.iter().filter(|(n, _)| compiler_env(n)).cloned().collect();
    for r in crate::cli::hook::ran(argv) {
        if let Some(t) = r.assigned.iter().find(|(n, _)| n == "RUSTUP_TOOLCHAIN").and_then(|(_, v)| v.clone()) {
            k.rustup_toolchain = Some(t);
        }
        if r.clears_env {
            vars.clear();
        }
        for u in &r.unset {
            vars.remove(u);
        }
        for (n, v) in r.assigned.iter().filter(|(n, _)| compiler_env(n)) {
            match v {
                Some(v) => vars.insert(n.clone(), v.clone()),
                None => vars.remove(n),
            };
        }
        if !CARGO.contains(&r.program.as_str()) {
            continue;
        }
        let mut args = r.args.iter().peekable();
        if let Some(plus) = args.peek().and_then(|a| a.strip_prefix('+')) {
            k.plus = Some(plus.to_string());
            args.next();
        }
        let mut profile = None;
        let (mut features, mut flags, mut platform) = (Vec::<String>::new(), Vec::<&str>::new(), None);
        let mut subcommand = None;
        while let Some(a) = args.next() {
            let a = a.as_str();
            if a == "--" {
                break;
            }
            let value = |flag: &str, args: &mut std::iter::Peekable<std::slice::Iter<String>>| -> Option<String> {
                match a.strip_prefix(flag) {
                    Some("") => args.next().cloned(),
                    Some(v) => {
                        v.strip_prefix('=').map(str::to_string).or_else(|| (flag == "-F").then(|| v.to_string()))
                    }
                    None => None,
                }
            };
            if a == "--release" || a == "-r" {
                profile = Some("release".to_string());
            } else if let Some(p) = value("--profile", &mut args) {
                k.every_profile |= p.is_empty() || p.contains(['$', '`']);
                profile = Some(p);
            } else if let Some(f) = value("--features", &mut args).or_else(|| value("-F", &mut args)) {
                features.extend(f.split([',', ' ']).filter(|f| !f.is_empty()).map(str::to_string));
            } else if a == "--all-features" || a == "--no-default-features" {
                flags.push(a);
            } else if let Some(t) = value("--target", &mut args) {
                platform = Some(t);
            } else if !a.starts_with('-') && subcommand.is_none() {
                subcommand = Some(a);
            }
        }
        let known = |s: &str| BUILDS.contains(&s) || BUILDS_NOTHING.contains(&s);
        k.every_profile |= r.program == "cargo" && !subcommand.is_none_or(known);
        let profile = profile.unwrap_or_else(|| if subcommand == Some("bench") { "bench" } else { "dev" }.to_string());
        features.sort();
        features.dedup();
        let mut key = profile;
        let mode = mode(&r.program, subcommand);
        if !mode.is_empty() {
            key += &format!(" {mode}");
        }
        if !features.is_empty() {
            key += &format!(" features={}", features.join(","));
        }
        flags.sort();
        for f in flags {
            key += &format!(" {}", f.trim_start_matches('-'));
        }
        if let Some(t) = platform {
            key += &format!(" target={t}");
        }
        if !vars.is_empty() {
            let text: Vec<String> = vars.iter().map(|(n, v)| format!("{n}={v}")).collect();
            key += &format!(" env={:08x}", super::shared_target::fnv(text.join("\n").as_bytes()) as u32);
        }
        if !k.builds.contains(&key) {
            k.builds.push(key);
        }
    }
    k
}

/// The profile folders a build kind writes (`dev` and `test` build into `debug`, `release` and `bench` into
/// `release`), with its target platform's folder.
fn profile_dirs(kind: &str) -> Vec<String> {
    let mut words = kind.split(' ');
    let dir = match words.next().unwrap_or_default() {
        "dev" | "test" => "debug",
        "release" | "bench" => "release",
        p => p,
    };
    let mut out = vec![dir.to_string()];
    if let Some(t) = kind.split(' ').find_map(|w| w.strip_prefix("target=")) {
        out.push(format!("{t}/{dir}"));
    }
    out
}

/// What a heavy command does with Cargo's target folder, read from the command alone.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Folder {
    /// The folder the command names itself (a `CARGO_TARGET_DIR` assignment or export, `--target-dir`), when it is not
    /// the one loom hands it; `Some(None)` when it names one loom can't resolve (`$TARGET`).
    pub named: Option<Option<PathBuf>>,
    /// It may not write the folder loom hands it: it names another, or takes `CARGO_TARGET_DIR` away (`env -u`,
    /// `env -i`, `unset`).
    pub overrides: bool,
    /// Every program is Cargo, `cargo-nextest` or shell plumbing, and one is Cargo.
    pub only_cargo: bool,
    /// Every program, plumbing aside, can't reach a Cargo folder (`go`, `gotestsum`, `tsc`), and there is one.
    pub never_cargo: bool,
}

/// Programs that build with Cargo into its target folder.
const CARGO: &[&str] = &["cargo", "cargo-nextest"];
/// Programs that can't build into or run from a Cargo target folder (a test runner such as playwright runs the folder's
/// binaries, docker can mount it, and a package runner, `make`, `python`, `swift` or `xcodebuild` may
/// run Cargo through a project script; they all take turns).
const NOT_CARGO: &[&str] = &["go", "gotestsum", "tsc"];
/// Shell plumbing around a command: neither Cargo nor a reason to think it isn't. A shell counts only when loom read
/// its script (`sh -c '…'`); `bash script.sh` runs a script loom can't see.
/// Not `sed` or `awk`: they can run commands of their own.
const PLUMBING: &[&str] = &[
    "", "cd", "echo", "printf", "true", "false", "test", "[", "tail", "head", "tee", "grep", "cat", "wc", "sort",
    "uniq", "exit", "export", "set", "unset", "declare", "typeset", "readonly", "local",
];
const SHELLS: &[&str] = &["sh", "bash", "zsh", "dash", "eval"];

fn plumbing(r: &crate::cli::hook::Ran) -> bool {
    PLUMBING.contains(&r.program.as_str()) || (SHELLS.contains(&r.program.as_str()) && r.script_read)
}

/// `~/x`, `$HOME/x` and `${HOME}/x` made absolute, a relative path joined to `dir`; None for any other `$`.
fn resolve(value: &str, dir: &Path) -> Option<PathBuf> {
    let home = || std::env::var_os("HOME").map(PathBuf::from);
    let rest = |p: &str| p.trim_start_matches('/').to_string();
    let path = if let Some(r) = value.strip_prefix("~/") {
        home()?.join(r)
    } else if let Some(r) = value.strip_prefix("${HOME}").or_else(|| value.strip_prefix("$HOME")) {
        home()?.join(rest(r))
    } else if value.contains('$') || value.contains('`') || value.is_empty() {
        return None;
    } else {
        dir.join(value)
    };
    Some(std::fs::canonicalize(&path).unwrap_or(path))
}

/// The worktree `argv`'s Cargo calls build, run in `dir` (in `worktree`), when loom can follow it: every program is
/// Cargo or plumbing, the folder changes only by a plain `cd <path>` in the shell that runs Cargo, and every Cargo call
/// builds the worktree it runs in. None for anything else: `pushd`, `env -C`, `cargo -C`, `--manifest-path`, a
/// subshell or `$(…)`, a variable, a `cd` in a pipeline or `eval`, a script, or Cargo calls in two worktrees.
pub fn source_tree(argv: &[String], dir: &Path, worktree: Option<&str>) -> Option<PathBuf> {
    if !read_folder(argv, dir, None).only_cargo {
        return None;
    }
    let line = argv.iter().map(|w| crate::cli::hook::shell::quote(w)).collect::<Vec<_>>().join(" ");
    let mut builds: Vec<PathBuf> = Vec::new();
    let start = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    follow(&line, start.clone(), &mut builds, 0)?;
    let [only] = builds.as_slice() else { return None };
    if worktree.is_some() && *only == start {
        return worktree.map(PathBuf::from);
    }
    let out = std::process::Command::new("git")
        .args(["rev-parse", "--show-toplevel"])
        .current_dir(only)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    let top = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!top.is_empty()).then(|| PathBuf::from(top))
}

/// Follows `line` from `cwd`, noting the folder each Cargo call runs in; None as soon as anything could move a Cargo
/// call where loom can't see.
fn follow(line: &str, mut cwd: PathBuf, builds: &mut Vec<PathBuf>, depth: usize) -> Option<()> {
    use crate::cli::hook::shell;
    if depth > 4 {
        return None;
    }
    // A pipeline's commands and a backgrounded one run in subshells: a `cd` there moves nothing after it.
    let apart = |op: &str| {
        let op: String = op.chars().filter(|c| !c.is_whitespace() && *c != ';').collect();
        op == "|" || op == "|&" || op == "&"
    };
    for piece in shell::pieces(line) {
        if piece.before.contains(['(', ')']) || piece.after.contains(['(', ')']) {
            return None;
        }
        let p = shell::prefix(&piece.words);
        if p.moves {
            return None;
        }
        let Some((head, args)) = p.program.split_first() else { continue };
        let program = shell::basename(head);
        let program = program.strip_suffix(".exe").unwrap_or(program);
        if program == "eval" {
            return None;
        }
        if let Some(script) = shell::inner_script(&piece.words) {
            follow(&script, cwd.clone(), builds, depth + 1)?;
            continue;
        }
        if program == "cd" {
            let [to] = args else { return None };
            let plain = !to.is_empty() && !to.starts_with('-') && !to.contains(['$', '`', '~', '*', '?', '[', '{']);
            if !plain || apart(&piece.before) || apart(&piece.after) {
                return None;
            }
            cwd = std::fs::canonicalize(cwd.join(to)).ok()?;
        } else if CARGO.contains(&program) {
            if args.iter().take_while(|a| *a != "--").any(|a| a.starts_with("--manifest-path") || a.starts_with("-C")) {
                return None;
            }
            if !builds.contains(&cwd) {
                builds.push(cwd.clone());
            }
        }
    }
    Some(())
}

/// Every worktree or source folder `argv`, run in `dir`, names for Cargo: where each Cargo call runs, following `cd`
/// and `pushd` in the order they are written, and each folder a `cd`, `pushd`, `env -C`, `cargo -C` or
/// `--manifest-path` names. A folder counts by its git worktree, else by the nearest folder with a `Cargo.toml`; one in
/// neither is no source. Read loosely, so a command that names two is never taken for one.
pub fn named_trees(argv: &[String], dir: &Path) -> Vec<PathBuf> {
    let line = argv.iter().map(|w| crate::cli::hook::shell::quote(w)).collect::<Vec<_>>().join(" ");
    let start = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let mut dirs: Vec<PathBuf> = Vec::new();
    name_dirs(&line, Some(start), &mut dirs, 0);
    let mut trees: Vec<PathBuf> = Vec::new();
    for d in dirs {
        if let Some(t) = tree_of_dir(&d)
            && !trees.contains(&t)
        {
            trees.push(t);
        }
    }
    trees
}

/// Notes in `dirs` each folder `line` names for Cargo or moves to, from `cwd` (None once loom can't tell).
fn name_dirs(line: &str, mut cwd: Option<PathBuf>, dirs: &mut Vec<PathBuf>, depth: usize) {
    use crate::cli::hook::shell;
    if depth > 4 {
        return;
    }
    let (mut saved, mut pushed): (Vec<Option<PathBuf>>, Vec<Option<PathBuf>>) = (Vec::new(), Vec::new());
    let to = |cwd: &Option<PathBuf>, path: &str| -> Option<PathBuf> {
        let base = cwd.clone().unwrap_or_default();
        let p = resolve(path, &base)?;
        (p.is_absolute() && (Path::new(path).is_absolute() || path.starts_with('~') || cwd.is_some())).then_some(p)
    };
    let note = |dirs: &mut Vec<PathBuf>, d: Option<PathBuf>| {
        if let Some(d) = d
            && !dirs.contains(&d)
        {
            dirs.push(d);
        }
    };
    for piece in shell::pieces(line) {
        for _ in piece.before.matches('(') {
            saved.push(cwd.clone());
        }
        let words = &piece.words;
        let mut here = cwd.clone();
        // `env -C <dir>` and `env --chdir <dir>` run the program there.
        if let Some(i) = words.iter().position(|w| shell::basename(w) == "env") {
            let mut rest = words[i + 1..].iter();
            while let Some(w) = rest.next() {
                let named = match w.as_str() {
                    "-C" | "--chdir" => rest.next().cloned(),
                    w if w.starts_with("--chdir=") => Some(w["--chdir=".len()..].to_string()),
                    w if w.starts_with("-C") && w.len() > 2 => Some(w[2..].to_string()),
                    w if w.starts_with('-') => continue,
                    _ => break,
                };
                if let Some(d) = named {
                    here = to(&cwd, &d);
                    note(dirs, here.clone());
                }
            }
        }
        let p = shell::prefix(words);
        if let Some(script) = shell::inner_script(words) {
            name_dirs(&script, here.clone(), dirs, depth + 1);
        } else if let Some((head, args)) = p.program.split_first() {
            let program = shell::basename(head);
            let program = program.strip_suffix(".exe").unwrap_or(program);
            match program {
                "cd" | "pushd" => {
                    if program == "pushd" {
                        pushed.push(cwd.clone());
                    }
                    let arg = args.iter().find(|a| !a.starts_with('-'));
                    cwd = arg.and_then(|a| to(&cwd, a));
                    note(dirs, cwd.clone());
                }
                "popd" => cwd = pushed.pop().flatten(),
                _ if CARGO.contains(&program) => {
                    let mut built = here.clone();
                    let manifest = |m: &str| to(&here, m).and_then(|m| m.parent().map(Path::to_path_buf));
                    let mut args = args.iter().take_while(|a| *a != "--");
                    while let Some(a) = args.next() {
                        built = match a.as_str() {
                            "-C" => args.next().and_then(|d| to(&here, d)),
                            a if a.starts_with("-C") => to(&here, &a[2..]),
                            "--manifest-path" => args.next().and_then(|m| manifest(m)),
                            a if a.starts_with("--manifest-path=") => manifest(&a["--manifest-path=".len()..]),
                            _ => continue,
                        };
                    }
                    note(dirs, built);
                }
                _ => {}
            }
        }
        for _ in piece.after.matches(')') {
            if let Some(c) = saved.pop() {
                cwd = c;
            }
        }
    }
}

/// The source tree `dir` is in: its git worktree, else the nearest folder with a `Cargo.toml`; None for neither.
fn tree_of_dir(dir: &Path) -> Option<PathBuf> {
    let out = std::process::Command::new("git")
        .args(["rev-parse", "--show-toplevel"])
        .current_dir(dir)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success());
    if let Some(top) = out.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).filter(|t| !t.is_empty()) {
        return Some(std::fs::canonicalize(&top).unwrap_or_else(|_| PathBuf::from(top)));
    }
    dir.ancestors().find(|d| d.join("Cargo.toml").is_file()).map(Path::to_path_buf)
}

/// Reads what `argv`, run in `dir`, does with Cargo's target folder; `target` is the folder loom hands it.
pub fn read_folder(argv: &[String], dir: &Path, target: Option<&Path>) -> Folder {
    let ran = crate::cli::hook::ran(argv);
    let mut f = Folder::default();
    let mut names: Vec<&str> = Vec::new();
    for r in &ran {
        for (var, value) in &r.assigned {
            match (var.as_str(), value) {
                ("CARGO_TARGET_DIR", Some(v)) => names.push(v),
                // `CARGO_BUILD_TARGET_DIR` (`build.target-dir`) yields to `CARGO_TARGET_DIR`, which loom sets.
                ("CARGO_TARGET_DIR", None) => f.overrides = true,
                _ => {}
            }
        }
        if r.clears_env || r.unset.iter().any(|u| u == "CARGO_TARGET_DIR") {
            f.overrides = true;
        }
        if CARGO.contains(&r.program.as_str()) {
            let mut args = r.args.iter();
            while let Some(a) = args.next() {
                if a == "--" {
                    break;
                }
                if a == "--target-dir" {
                    match args.next() {
                        Some(v) => names.push(v),
                        None => f.overrides = true,
                    }
                } else if let Some(v) = a.strip_prefix("--target-dir=") {
                    names.push(v);
                }
            }
        }
    }
    for value in names {
        let path = resolve(value, dir);
        if target.is_none() || path.as_deref() != target {
            f.overrides = true;
            if f.named.is_none() {
                f.named = Some(path);
            }
        }
    }
    let is = |list: &[&str], r: &crate::cli::hook::Ran| list.contains(&r.program.as_str());
    let cargo = ran.iter().any(|r| is(CARGO, r));
    f.only_cargo = cargo && ran.iter().all(|r| plumbing(r) || is(CARGO, r));
    let none = ran.iter().any(|r| is(NOT_CARGO, r));
    f.never_cargo = none && ran.iter().all(|r| plumbing(r) || is(NOT_CARGO, r));
    f
}

impl Build {
    /// `target` is the folder loom hands the command as `CARGO_TARGET_DIR`, else none.
    pub fn new(
        argv: Vec<String>,
        dir: PathBuf,
        worktree: Option<String>,
        target: Option<PathBuf>,
        repo: Option<String>,
    ) -> Build {
        let target = target.map(|t| std::fs::canonicalize(&t).unwrap_or(t));
        let folder = read_folder(&argv, &dir, target.as_deref());
        let kinds = kinds(&argv);
        let source = source_tree(&argv, &dir, worktree.as_deref());
        Build { argv, dir, worktree, target, repo, folder, shared: false, kinds, source }
    }

    /// Before a held run in a folder worktrees share: notes the workspace's crates, and in each profile this run builds
    /// that was last built from another worktree, or from sources loom can't name, drops the workspace crates'
    /// fingerprints so Cargo builds them again from this run's worktree. Cargo calls a unit fresh when no source file
    /// is newer than its last build, and another worktree's file can be older than that build and still differ; even
    /// with the same files a workspace build carries its worktree's path. Third-party builds stay. An error means the
    /// command must not run.
    pub fn hand_over(&self, target: &Path) -> std::result::Result<(), String> {
        let cant = |e: &dyn std::fmt::Display| format!("loom can't hand {} to this run: {e}", target.display());
        let tree = self.source.as_deref().or(self.worktree.as_deref().map(Path::new));
        if let Some(tree) = tree {
            let crates = super::clean::units::workspace_crates(tree, &self.dir);
            super::clean::units::note_crates(target, &crates).map_err(|e| cant(&e))?;
        }
        let source = self.source.as_deref().map(|tree| tree.display().to_string());
        let profiles = self.profiles();
        let (from, n) =
            super::clean::units::hand_over(target, source.as_deref(), profiles.as_deref()).map_err(|e| cant(&e))?;
        if n > 0 {
            let from = if from.is_empty() { "sources loom can't name".to_string() } else { from.join(", ") };
            crate::errln!(
                "loom: {} was last built from {from}; its {n} workspace builds are built again from this run's sources",
                target.display()
            );
        }
        Ok(())
    }

    /// The profile folders this run's Cargo calls write, when loom read them all and knows its worktree.
    fn profiles(&self) -> Option<Vec<String>> {
        let mut out: Vec<String> = Vec::new();
        for dir in self.kinds.builds.iter().flat_map(|k| profile_dirs(k)) {
            if !out.contains(&dir) {
                out.push(dir);
            }
        }
        (!out.is_empty() && self.source.is_some() && !self.kinds.every_profile).then_some(out)
    }

    /// The folder the command writes, so its turn is taken there: the one it names, else the one loom
    /// hands it. None when it can't reach a Cargo folder, takes `CARGO_TARGET_DIR` away, or names one loom can't
    /// resolve. A script that exports its own folder writes one loom can't see: a shared folder is given to loom
    /// (`CARGO_TARGET_DIR=X loom lock run heavy -- …`), never set inside the command.
    pub fn turn_folder(&self) -> Option<PathBuf> {
        if self.folder.never_cargo {
            return None;
        }
        match &self.folder.named {
            Some(named) => named.clone(),
            None if self.folder.overrides => None,
            None => self.target.clone(),
        }
    }

    /// Whether the command takes turns in a target folder with other worktrees' runs.
    pub fn takes_turns(&self) -> bool {
        self.turn_folder().is_some()
    }

    /// The shared folder this run is priced by: the repo's shared folder it builds into, when every program is Cargo or
    /// plumbing, nothing points Cargo elsewhere, and the folder already built every kind this run builds (profile,
    /// features, target platform; the folder is per toolchain). Such a run takes only the folder's growth; anything
    /// else (a new profile or feature set, a script, a package runner) is priced as a fresh build.
    pub fn shared_key(&self) -> Option<String> {
        let target =
            self.target.as_deref().filter(|_| self.shared && self.folder.only_cargo && !self.folder.overrides)?;
        let built = super::clean::units::noted_builds(target);
        let warm = !self.kinds.builds.is_empty() && self.kinds.builds.iter().all(|k| built.contains(k));
        warm.then(|| target.display().to_string())
    }

    /// Whether this run is nested in the heavy run that holds its folder (`inherited`): it runs in that run's slot,
    /// reservation and measurement.
    pub fn nested(&self) -> bool {
        self.turn_folder().is_some_and(|t| inherited(&std::fs::canonicalize(&t).unwrap_or(t)))
    }

    /// The folder's hold, tried once (`hold_target`); Ok(None) when the command takes no turns. A shared folder must
    /// be held.
    pub fn take_target(&self) -> std::result::Result<Option<TargetHold>, NoHold> {
        match self.turn_folder() {
            Some(t) => {
                let who = format!("{} (pid {})", self.worktree.as_deref().unwrap_or("no worktree"), std::process::id());
                hold_target(&t, &who, self.shared)
            }
            None => Ok(None),
        }
    }

    /// Why this run must not go in a shared folder: its words build more than one worktree. A folder is handed to one
    /// worktree before the command, so a later build in it could be fresh on the earlier one's units.
    pub fn mixed_sources(&self) -> Option<String> {
        if !self.shared {
            return None;
        }
        let trees = named_trees(&self.argv, &self.dir);
        if trees.len() < 2 {
            return None;
        }
        let names: Vec<String> = trees.iter().map(|t| t.display().to_string()).collect();
        Some(format!(
            "this command builds more than one worktree ({}) in the shared Cargo folder {}; run one worktree per \
             command, each under its own `loom lock run heavy`: `cargo …`, `cd <folder in the worktree> && \
             cargo …`, or `cargo --manifest-path <its Cargo.toml> …`",
            names.join(", "),
            self.target.as_deref().unwrap_or(Path::new("")).display()
        ))
    }

    /// After the run, the units it built for this worktree go into the ledger of the folder it held, so reclaim knows
    /// whose they are. The crates are every Cargo workspace's in the worktree. Only a run that held its folder (`held`)
    /// notes units: one that took no turns may have gone beside another worktree's build, and would note that build's
    /// units as its own.
    pub fn note_units(&self, since: std::time::SystemTime, held: Option<&Path>) {
        let (Some(worktree), Some(target)) = (&self.worktree, held) else { return };
        let crates = super::clean::units::workspace_crates(Path::new(worktree), &self.dir);
        let noted = super::clean::units::note_built(target, worktree, &crates, since)
            .and_then(|_| super::clean::units::note_builds(target, &self.kinds.builds));
        if let Err(e) = noted {
            crate::errln!("loom: could not note the built units in {}: {e}", target.display());
        }
    }

    /// Said before the run when the command points Cargo at a folder of its own: loom can take turns there only when
    /// it sees it.
    pub fn folder_note(&self) -> Option<String> {
        if !self.folder.overrides || self.folder.never_cargo {
            return None;
        }
        let what = match &self.folder.named {
            Some(Some(p)) => format!("this command sets its own Cargo folder ({})", p.display()),
            Some(None) => "this command sets a Cargo folder loom can't resolve".to_string(),
            None => "this command changes Cargo's folder".to_string(),
        };
        Some(format!(
            "loom: {what}; it is priced as a fresh build. Give the folder to loom instead, or none and loom shares the \
             repo's: `CARGO_TARGET_DIR=<folder> loom lock run heavy -- <command>`"
        ))
    }
}

/// The repo a run builds: the name the caller gave, else the main clone's folder name.
pub fn repo_of(build: &Build) -> String {
    build.repo.clone().or_else(|| repo_name(&build.dir)).unwrap_or_else(|| "no repo".into())
}

/// The main clone's folder name: every worktree of a repo shares it.
pub fn repo_name(dir: &Path) -> Option<String> {
    let common = git_common_dir(dir)?;
    let repo = if common.file_name().is_some_and(|n| n == ".git") { common.parent()?.to_path_buf() } else { common };
    Some(repo.file_name()?.to_string_lossy().into_owned())
}

/// The repo's git folder, which every worktree of it shares.
pub fn git_common_dir(dir: &Path) -> Option<PathBuf> {
    let out = std::process::Command::new("git")
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .current_dir(dir)
        .stderr(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    Some(PathBuf::from(String::from_utf8_lossy(&out.stdout).trim()))
}

const TARGET_LOCK: &str = ".loom-heavy.lock";
const TARGET_GATE: &str = ".loom-heavy.gate";
/// Who holds the folder, for the message a waiter gets: a file of its own, since Windows' locks are mandatory and a
/// locked file can't be read.
pub(super) const TARGET_WHO: &str = ".loom-heavy.who";
/// Names the hold a heavy run's command inherited (`<fd> <folder>`), so a heavy run nested in it builds in the same
/// folder without waiting for itself.
pub const HELD_ENV: &str = "LOOM_TARGET_HELD";

/// One heavy run at a time in a Cargo target folder: Cargo locks the folder only while it builds, not while the tests
/// it built run, so a second run's build would replace the binaries the first is running, whichever worktree either
/// builds. The command inherits the lock (`inherit`), so it lasts as long as any of the command's processes does, even
/// one it leaves running or when loom itself is killed; a heavy run nested in the command finds it through `HELD_ENV`
/// and builds inside it. Dropping the hold only closes loom's descriptor, never unlocks it. A hold older than
/// `COMMAND_CEILING` can be taken over (`lock_opened`).
#[derive(Debug)]
pub struct TargetHold {
    file: Option<std::fs::File>,
    folder: PathBuf,
    /// When the folder was last used before this hold took it (`units::last_held`); cleanup's holds only.
    used: Option<std::time::SystemTime>,
}

/// Why a run has no hold on its folder.
#[derive(Debug)]
pub enum NoHold {
    /// Another run, or what its command left running, holds it: wait.
    Busy(String),
    /// A shared folder loom can't lock: the run must not go.
    Cannot(String),
}

impl NoHold {
    pub fn why(&self) -> &str {
        match self {
            NoHold::Busy(w) | NoHold::Cannot(w) => w,
        }
    }
}

impl TargetHold {
    /// Whether this run took the hold itself, not inside a holder's command.
    pub fn owned(&self) -> bool {
        self.file.is_some()
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// When the folder was last used before this hold took it.
    pub fn last_used(&self) -> Option<std::time::SystemTime> {
        self.used
    }

    /// The marker the command gets in `HELD_ENV`, and the lock's descriptor the command must inherit (Unix only); None
    /// for a hold this run itself inherited (its command has it already).
    pub fn inherit(&self) -> Option<(String, Option<i32>)> {
        let file = self.file.as_ref()?;
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            let fd = file.as_raw_fd();
            Some((format!("{fd} {}", self.folder.display()), Some(fd)))
        }
        #[cfg(not(unix))]
        {
            let _ = file;
            Some((format!("- {}", self.folder.display()), None))
        }
    }

    /// Removes the folder whole while this hold keeps every run out: under its gate it is renamed out of the way, so a
    /// run that opened the old lock file sees it moved (`try_hold`) and takes a new folder's, then it is deleted.
    pub fn remove(self) -> std::io::Result<()> {
        let gate = std::fs::File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.folder.join(TARGET_GATE))?;
        gate.lock()?;
        let name = self.folder.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let tomb = self.folder.with_file_name(format!("{TOMB}{name}-{}-{secs}", std::process::id()));
        let moved = std::fs::rename(&self.folder, &tomb);
        let _ = gate.unlock();
        drop(gate);
        drop(self);
        moved?;
        std::fs::remove_dir_all(&tomb)
    }
}

/// A folder being removed is renamed to `<TOMB><name>-<pid>-<unix secs>` first.
pub const TOMB: &str = ".loom-removing-";

/// Deletes what removals under `root` left behind when they were stopped: tombs over an hour old. The bytes freed.
pub fn collect_tombs(root: &Path, now: std::time::SystemTime) -> u64 {
    let now = now.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let mut freed = 0;
    for entry in std::fs::read_dir(root).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(rest) = name.strip_prefix(TOMB) else { continue };
        let Some(at) = rest.rsplit('-').next().and_then(|s| s.parse::<u64>().ok()) else { continue };
        let real = std::fs::symlink_metadata(entry.path()).is_ok_and(|m| m.is_dir());
        if real && now.saturating_sub(at) >= 3600 {
            let bytes = crate::host::usage::dir_bytes(&entry.path());
            if std::fs::remove_dir_all(entry.path()).is_ok() {
                freed += bytes;
            }
        }
    }
    freed
}

/// Whether this process inherited the hold on `target` from a heavy run it runs under: `HELD_ENV` names the folder and
/// a descriptor that is open on that folder's lock file.
fn inherited(target: &Path) -> bool {
    std::env::var_os(HELD_ENV).is_some_and(|m| inherited_from(&m.to_string_lossy(), target))
}

/// Whether `marker` (`<fd> <folder>`) names a descriptor of this process that is open on `target`'s lock file and
/// holds the lock.
fn inherited_from(marker: &str, target: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // The folder in the marker is for people; the descriptor's file decides.
        let Some(fd) = marker.split(' ').next().and_then(|fd| fd.parse::<i32>().ok()) else { return false };
        let Ok(on_disk) = std::fs::metadata(target.join(TARGET_LOCK)) else { return false };
        let mut st = std::mem::MaybeUninit::<libc::stat>::uninit();
        // SAFETY: fstat writes a stat into the buffer and reads nothing else; a closed or foreign fd just fails.
        if unsafe { libc::fstat(fd, st.as_mut_ptr()) } != 0 {
            return false;
        }
        // SAFETY: fstat succeeded, so the buffer is initialised.
        let st = unsafe { st.assume_init() };
        if st.st_dev as u64 != on_disk.dev() || st.st_ino as u64 != on_disk.ino() {
            return false;
        }
        // The descriptor must hold the lock itself: a lock on one open file is taken again at once by its holder and
        // refused to any other open of the file.
        // SAFETY: flock on a descriptor this process has open; it changes no memory.
        unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) == 0 }
    }
    // Off Unix the command gets no descriptor: the marker naming this folder is the parent's word that it holds it.
    #[cfg(not(unix))]
    {
        marker.split_once(' ').is_some_and(|(_, folder)| Path::new(folder) == target)
    }
}

/// Whether the open `file` is the one at `path` now: a folder removed or replaced since the open has another.
fn same_file(file: &std::fs::File, path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        match (file.metadata(), std::fs::metadata(path)) {
            (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
            _ => false,
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (file, path);
        true
    }
}

/// One try at a folder's lock.
enum Try {
    Taken(std::fs::File),
    Busy(String),
    /// The lock file was replaced between its open and its lock: open it again.
    Moved,
    Cannot(std::io::Error),
}

/// Tries `target`'s lock once, under its gate. A short-lived gate keeps a probe (`target_in_use`) from ever making a
/// taker see the folder as busy.
fn try_hold(target: &Path) -> Try {
    let open = |name: &str| {
        std::fs::create_dir_all(target).and_then(|_| {
            std::fs::File::options().read(true).write(true).create(true).truncate(false).open(target.join(name))
        })
    };
    match (open(TARGET_GATE), open(TARGET_LOCK)) {
        (Ok(gate), Ok(file)) => lock_opened(target, gate, file),
        (Err(e), _) | (_, Err(e)) => Try::Cannot(e),
    }
}

/// Locks `file`, the folder's lock file as opened, under `gate`: taken only while it is still the file at the path.
/// A hold taken `COMMAND_CEILING` ago is over, as its lease is: its lock file is unlinked, so whatever still has it
/// open holds nothing, and the taker opens a new one.
fn lock_opened(target: &Path, gate: std::fs::File, file: std::fs::File) -> Try {
    if let Err(e) = gate.lock() {
        return Try::Cannot(e);
    }
    let out = match file.try_lock() {
        Ok(()) if same_file(&file, &target.join(TARGET_LOCK)) => Try::Taken(file),
        Ok(()) => {
            let _ = file.unlock();
            Try::Moved
        }
        Err(std::fs::TryLockError::WouldBlock) => {
            let who = target.join(TARGET_WHO);
            let ceiling = crate::domain::ops::lock::COMMAND_CEILING;
            let age = std::fs::metadata(&who).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
            if age.is_some_and(|a| a >= ceiling) && std::fs::remove_file(target.join(TARGET_LOCK)).is_ok() {
                let _ = std::fs::remove_file(&who);
                Try::Moved
            } else {
                Try::Busy(std::fs::read_to_string(&who).unwrap_or_default())
            }
        }
        Err(std::fs::TryLockError::Error(e)) => Try::Cannot(e),
    };
    let _ = gate.unlock();
    out
}

/// Takes `target`'s hold (`who` names it in the message another run gets), or None while something else holds it or
/// it can't be locked; for loom's own cleanup, which never runs inside a heavy run's command.
pub fn take_hold(target: &Path, who: &str) -> Option<TargetHold> {
    for _ in 0..3 {
        match try_hold(target) {
            Try::Taken(file) => {
                let used = super::clean::units::last_held(target);
                let _ = std::fs::write(target.join(TARGET_WHO), who);
                return Some(TargetHold { file: Some(file), folder: target.to_path_buf(), used });
            }
            Try::Moved => continue,
            Try::Busy(_) | Try::Cannot(_) => return None,
        }
    }
    None
}

/// Takes `target`'s hold for this run (`who` names it in the message another run gets), or says who holds it. A run
/// nested in the holder's command takes nothing and goes. A folder loom can't lock is no folder it can guard: a run
/// that `must` hold it (a shared folder) is refused, any other goes and its build says what fails.
pub fn hold_target(target: &Path, who: &str, must: bool) -> std::result::Result<Option<TargetHold>, NoHold> {
    // Made first, so the path is canonical whether or not the folder existed: a nested run names it the same way.
    let _ = std::fs::create_dir_all(target);
    let target = std::fs::canonicalize(target).unwrap_or_else(|_| target.to_path_buf());
    if inherited(&target) {
        return Ok(Some(TargetHold { file: None, folder: target, used: None }));
    }
    let mut why = "it was replaced while loom took it".to_string();
    for _ in 0..3 {
        match try_hold(&target) {
            Try::Taken(file) => {
                let _ = std::fs::write(target.join(TARGET_WHO), who);
                return Ok(Some(TargetHold { file: Some(file), folder: target, used: None }));
            }
            Try::Moved => continue,
            Try::Busy(holder) => return Err(NoHold::Busy(busy_message(&target, &holder))),
            Try::Cannot(e) => {
                why = e.to_string();
                break;
            }
        }
    }
    let why = format!("loom cannot lock {} for this run: {why}", target.display());
    if must {
        return Err(NoHold::Cannot(why));
    }
    crate::errln!("loom: {why}");
    Ok(None)
}

/// Says who holds `target`: a heavy run, or processes its command left running after its loom exited.
fn busy_message(target: &Path, holder: &str) -> String {
    let lsof = target.join(TARGET_LOCK);
    let pid = holder.rsplit_once("(pid ").and_then(|(_, p)| p.trim().trim_end_matches(')').parse::<u32>().ok());
    if pid.is_some_and(|p| !crate::sys::alive(p)) {
        return format!(
            "the Cargo target {} is still held by processes the heavy run of {holder} left running; they keep it until \
             they exit, at most {} hours after that run started (`lsof {}` shows them)",
            target.display(),
            crate::domain::ops::lock::COMMAND_CEILING.as_secs() / 3600,
            lsof.display()
        );
    }
    let holder = if holder.trim().is_empty() { "another heavy run" } else { holder };
    format!(
        "the Cargo target {} is in use by a heavy run of {holder}; runs in one target folder take turns, so one build \
         never replaces the binaries another run is testing (`lsof {}` shows what holds it)",
        target.display(),
        lsof.display()
    )
}

/// Whether a heavy run holds `target` now (its `.loom-heavy.lock`). Asked under the gate, as `hold_target` does, so
/// the probe never makes a run that is taking its share see the folder as another worktree's.
pub fn target_in_use(target: &Path) -> bool {
    let open = |name: &str| std::fs::File::options().read(true).write(true).open(target.join(name));
    let (Ok(gate), Ok(file)) = (open(TARGET_GATE), open(TARGET_LOCK)) else { return false };
    if gate.lock().is_err() {
        return true;
    }
    let held = match file.try_lock() {
        Ok(()) => {
            let _ = file.unlock();
            false
        }
        Err(_) => true,
    };
    let _ = gate.unlock();
    held
}

/// The volume admission measures: where the clones live.
pub fn disk(app: &App) -> PathBuf {
    crate::server::machine::work_dir(&app.cfg)
}

/// A verdict that holds a run because another worktree's run uses its target folder: shown and recorded like a wait
/// on the machine, but it holds back no builder.
pub fn target_busy(why: String) -> Verdict {
    let check =
        crate::domain::health::Check { name: "target".into(), value: None, limit: 0.0, ok: false, text: why.clone() };
    Verdict { ok: false, checks: vec![check], why }
}

/// Whether a run is alive: its command's process group once it started, else its loom. One on another host is taken as
/// alive, its lease decides.
fn alive(run: &heavy::RunningRun, here: &str) -> bool {
    run.host != here
        || if run.child_pid > 0 { super::lock::group_alive(run.child_pid) } else { super::lock::pid_alive(run.pid) }
}

/// The admitted runs on this host whose loom and command are both gone, read before any write
/// transaction (it runs `kill -0`): their reservations stop counting at once.
fn dead_runs(app: &mut App) -> Result<BTreeSet<(i64, String)>> {
    let here = super::lock::hostname();
    let records = app.read(|r, ctx| heavy::running(r, ctx.now, &here, &|_| true))?;
    Ok(records.into_iter().filter(|r| !alive(r, &here)).map(|r| (r.pid, r.host)).collect())
}

/// The heavy runs admitted and not ended, earliest first, each with its process tree's memory from `rss` (one `ps`).
fn running_of(records: Vec<heavy::RunningRun>, except_pid: Option<i64>, rss: &BTreeMap<u32, u64>) -> Vec<Running> {
    records
        .into_iter()
        .filter(|run| Some(run.pid) != except_pid)
        .map(|run| Running {
            memory_used: if run.child_pid > 0 { rss.get(&(run.child_pid as u32)).copied().unwrap_or(0) } else { 0 },
            cost: run.cost,
        })
        .collect()
}

pub fn running_now(app: &mut App, except_pid: Option<i64>) -> Result<Vec<Running>> {
    let dead = dead_runs(app)?;
    let here = super::lock::hostname();
    let records =
        app.read(|r, ctx| heavy::running(r, ctx.now, &here, &|run| !dead.contains(&(run.pid, run.host.clone()))))?;
    let rss = crate::host::usage::rss_by_group().unwrap_or_default();
    Ok(running_of(records, except_pid, &rss))
}

/// Measures the room for more builders and records it, for every session's next start. None until a build was measured.
pub fn measure_room(app: &mut App) -> Result<Option<heavy::Room>> {
    let facts = crate::host::facts(&disk(app));
    let running = running_now(app, None)?;
    let (waiters, per_builder, live) = app.read(|r, ctx| {
        Ok((
            heavy::waiting_on_room(r, ctx.now)?,
            heavy::per_builder(r, ctx.now)?,
            crate::domain::ops::capacity::all_live_builders(r)?,
        ))
    })?;
    let room = admission::builder_room(&facts, &app.cfg.guard, &running, waiters, &per_builder).map(|b| heavy::Room {
        at: app.clock.now(),
        live,
        extra: b.extra,
        why: b.why,
    });
    app.write(Source::Cli, |tx, _| heavy::set_room(tx, room.as_ref()))?;
    Ok(room)
}

/// What prices a heavy run: its repo and the warm shared folder it builds into. The cost is read again at each look
/// and inside the admission transaction, so a run that waited is priced by what finished meanwhile.
#[derive(Clone, Debug, Default)]
pub struct Price {
    pub repo: String,
    pub shared: Option<String>,
}

impl Price {
    pub fn cost(&self, r: &dyn crate::store::Reader, now: crate::clock::Ts) -> Result<BuildCost> {
        heavy::cost(r, &self.repo, self.shared.as_deref(), now)
    }
}

/// The verdict for a heavy run of `cost` now; a first look while it waits, the decision is `admit_and_reserve`'s.
pub fn verdict(app: &mut App, cost: &BuildCost, pid: i64) -> Result<(crate::domain::health::Facts, Verdict)> {
    let facts = crate::host::facts(&disk(app));
    let running = running_now(app, Some(pid))?;
    let v = admission::admit(&facts, &app.cfg.guard, &running, cost);
    Ok((facts, v))
}

/// What holds the disk, and what loom could free, for a run the disk holds back: the admitted runs' reservations, and
/// the last reclaim scan.
pub fn disk_context(app: &mut App, pid: i64) -> Result<String> {
    let running = running_now(app, Some(pid))?;
    let scan = app.read(|r, _| heavy::reclaim_scan(r))?;
    let gb = crate::domain::build_cost::gb;
    let mut parts = Vec::new();
    if !running.is_empty() {
        let kinds: Vec<String> =
            running.iter().map(|r| format!("{} ({} peak)", r.cost.repo, gb(r.cost.disk_peak))).collect();
        parts.push(format!("{} heavy run(s) reserve room: {}", running.len(), kinds.join(", ")));
    }
    match scan {
        Some(s) => {
            let free: u64 = s.reclaimable.values().sum();
            let mut by: Vec<(&String, &u64)> = s.reclaimable.iter().filter(|(_, b)| **b > 0).collect();
            by.sort_by_key(|(_, b)| std::cmp::Reverse(**b));
            let top: Vec<String> = by.iter().take(3).map(|(w, b)| format!("{w} {}", gb(**b))).collect();
            let which = if top.is_empty() { String::new() } else { format!(" ({})", top.join(", ")) };
            parts.push(format!("loom can free {} of build units{which}", gb(free)));
            if s.owner_unknown > 0 {
                parts.push(format!("{} of build units no ledger traces are kept", gb(s.owner_unknown)));
            }
            let folders: Vec<String> = s.folders.iter().take(3).map(|(f, b)| format!("{f} {}", gb(*b))).collect();
            if !folders.is_empty() {
                parts.push(format!("the largest build folders: {}", folders.join(", ")));
            }
        }
        None => parts.push("no reclaim scan yet".into()),
    }
    parts.push("`loom clean` lists the rest (merged worktrees' folders, caches)".into());
    Ok(parts.join("; "))
}

/// Decides a heavy run that holds a slot, and reserves its cost in the same transaction when it is admitted: the next
/// waiter's decision reads the reservation, so two runs can't both take the same room. Memory, swap, load and the dead
/// runs are read before the transaction (they run commands); free disk is read inside it.
pub fn admit_and_reserve(app: &mut App, price: &Price, pid: i64, host: &str) -> Result<Verdict> {
    let volume = disk(app);
    let facts = crate::host::facts(&volume);
    let rss = crate::host::usage::rss_by_group().unwrap_or_default();
    let dead = dead_runs(app)?;
    let guard = app.cfg.guard.clone();
    app.write(Source::Cli, |tx, ctx| {
        let mut facts = facts.clone();
        facts.disk_free_bytes = crate::host::usage::disk_free(&volume).or(facts.disk_free_bytes);
        let d = Decide { facts: &facts, guard: &guard, rss: &rss, dead: &dead, price, pid, host };
        decide_and_reserve(tx, ctx.now, &d)
    })
}

/// What one admission decides on.
struct Decide<'a> {
    facts: &'a crate::domain::health::Facts,
    guard: &'a crate::domain::health::GuardConfig,
    rss: &'a BTreeMap<u32, u64>,
    dead: &'a BTreeSet<(i64, String)>,
    price: &'a Price,
    pid: i64,
    host: &'a str,
}

fn decide_and_reserve(tx: &mut dyn crate::store::Tx, now: crate::clock::Ts, d: &Decide) -> Result<Verdict> {
    let alive = |run: &heavy::RunningRun| !d.dead.contains(&(run.pid, run.host.clone()));
    heavy::sweep(tx, now, d.host, &alive)?;
    let running = running_of(heavy::running(&*tx, now, d.host, &alive)?, Some(d.pid), d.rss);
    let cost = d.price.cost(&*tx, now)?;
    let v = admission::admit(d.facts, d.guard, &running, &cost);
    if v.ok {
        let run = heavy::RunningRun { pid: d.pid, host: d.host.to_string(), child_pid: 0, cost, since: Some(now) };
        heavy::start_running(tx, &run)?;
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GB: u64 = 1 << 30;

    fn argv(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    fn sh(script: &str) -> Vec<String> {
        vec!["sh".into(), "-c".into(), script.into()]
    }

    /// A command takes turns in its target folder unless every program it runs can't reach one.
    /// Cargo behind `env`, an assignment, `sh -c`, `timeout`, `nice`, `make` or as `cargo.exe` still takes turns; a
    /// miss is a test binary replaced under a running test, a false take only a wait. Only `go`, `gotestsum` and `tsc`
    /// can't reach a Cargo folder; a test runner runs its binaries, docker can mount it.
    #[test]
    fn a_command_takes_turns_unless_it_is_known_not_to_be_cargo() {
        let t = |a: Vec<String>| Build::new(a, PathBuf::from("/"), None, Some(PathBuf::from("/t")), None).takes_turns();
        for cargo in [
            argv("cargo test --lib"),
            argv("/Users/me/.rustup/toolchains/stable/bin/cargo check"),
            sh("cd loom && cargo test 2>&1 | tail"),
            argv("env RUST_LOG=1 cargo test"),
            argv("RUST_BACKTRACE=1 cargo test"),
            sh("RUST_BACKTRACE=1 cargo test"),
            argv("timeout 900 cargo test"),
            argv("nice -n 5 cargo test"),
            argv("make test"),
            argv("just test"),
            argv("cargo.exe test"),
            argv("./scripts/ci.sh"),
            sh("pnpm build && cargo test"),
        ] {
            assert!(t(cargo.clone()), "{cargo:?} takes turns");
        }
        for scripts in [
            argv("pnpm build"),
            argv("npm run tauri build"),
            argv("xcodebuild -scheme Loom"),
            argv("python -m maturin develop"),
        ] {
            assert!(t(scripts.clone()), "{scripts:?} runs project scripts, which may run Cargo");
        }
        for reaches in [
            argv("npx playwright test"),
            sh("cd web && npx vitest run | tail -5"),
            argv("env CI=1 npx jest"),
            argv("docker run -v x:/t img"),
        ] {
            assert!(t(reaches.clone()), "{reaches:?} runs or mounts the folder's files");
        }
        for not in
            [argv("go test ./..."), sh("cd svc && go test ./... | tail -5"), argv("gotestsum ./..."), argv("tsc -p .")]
        {
            assert!(!t(not.clone()), "{not:?} never touches a Cargo folder");
        }
        assert!(
            !Build::new(argv("cargo test"), PathBuf::from("/"), None, None, None).takes_turns(),
            "no folder, no turns"
        );
        let dir = std::env::temp_dir().join(format!("loom-heavy-nocargo-{}", std::process::id()));
        let go = Build::new(argv("go test ./..."), dir.clone(), Some("/w/a".into()), Some(dir.clone()), None);
        assert!(go.take_target().unwrap().is_none(), "nothing held for a non-Cargo command");
        assert!(!dir.join(".loom-heavy.lock").exists());
    }

    /// A run takes its turn in the folder its command writes, and is priced by its repo's warm shared folder only when
    /// it builds there: nothing in the command points Cargo elsewhere. Each row: the command, its turn folder, and
    /// whether the shared folder prices it; loom hands every one the shared folder `/t`.
    #[test]
    fn a_run_takes_turns_where_its_command_writes_and_is_priced_by_the_shared_folder_only_there() {
        let home = std::env::var("HOME").unwrap_or_default();
        let t = Some(PathBuf::from("/t"));
        let x = Some(PathBuf::from("/x"));
        let rows: Vec<(Vec<String>, Option<PathBuf>, bool)> = vec![
            (argv("cargo test --lib"), t.clone(), true),
            (sh("cd loom && cargo test 2>&1 | tail -5"), t.clone(), true),
            (argv("cargo nextest run"), t.clone(), true),
            (argv("cargo-nextest run"), t.clone(), true),
            (argv("env RUST_LOG=1 timeout 900 cargo test"), t.clone(), true),
            (argv("env CARGO_TARGET_DIR=/t cargo test"), t.clone(), true),
            (argv("env CARGO_TARGET_DIR=/x cargo test"), x.clone(), false),
            (sh("CARGO_TARGET_DIR=/x cargo test"), x.clone(), false),
            (sh("export CARGO_TARGET_DIR=/x; cargo test"), x.clone(), false),
            (argv("cargo test --target-dir /x"), x.clone(), false),
            (argv("cargo test --target-dir=/x"), x.clone(), false),
            (argv("env CARGO_TARGET_DIR=~/x cargo test"), Some(PathBuf::from(&home).join("x")), false),
            (argv("env CARGO_TARGET_DIR=$TARGET cargo test"), None, false),
            (argv("env -u CARGO_TARGET_DIR cargo test"), None, false),
            (argv("env -i PATH=/bin cargo test"), None, false),
            (argv("env CARGO_BUILD_TARGET_DIR=/x cargo test"), t.clone(), true),
            (argv("pnpm build"), t.clone(), false),
            (argv("bash scripts/cargo.sh test"), t.clone(), false),
            (argv("./scripts/cargo.sh test"), t.clone(), false),
            (sh("cargo build && ./target/debug/app"), t.clone(), false),
            (argv("npx playwright test"), t.clone(), false),
            (argv("go test ./..."), None, false),
        ];
        let folder = std::env::temp_dir().join(format!("loom-heavy-priced-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("debug/.fingerprint/loom-0123456789abcdef")).unwrap();
        super::super::clean::units::note_builds(&folder, &kinds(&argv("cargo test")).builds).unwrap();
        let canon = std::fs::canonicalize(&folder).unwrap();
        for (cmd, turn, priced) in rows {
            let mut b = Build::new(cmd.clone(), PathBuf::from("/"), None, t.clone(), None);
            assert_eq!(b.turn_folder(), turn, "{cmd:?}");
            b.target = Some(canon.clone());
            b.shared = true;
            assert_eq!(b.shared_key().is_some(), priced, "{cmd:?}");
        }
        let mut cold = Build::new(argv("cargo test"), PathBuf::from("/"), None, Some(folder.join("cold")), None);
        cold.shared = true;
        assert_eq!(cold.shared_key(), None, "a shared folder with no build yet prices nothing: a fresh build");
        let mut own = Build::new(argv("cargo test"), PathBuf::from("/"), None, Some(canon.clone()), None);
        assert_eq!(own.shared_key(), None, "a folder of its own");
        own.shared = true;
        assert_eq!(own.shared_key(), Some(canon.display().to_string()));
        let _ = std::fs::remove_dir_all(&folder);
        let unhanded = Build::new(argv("cargo test"), PathBuf::from("/"), None, None, None);
        assert_eq!((unhanded.turn_folder(), unhanded.shared_key()), (None, None), "no folder handed over");
        let note = Build::new(argv("env CARGO_TARGET_DIR=/x cargo test"), PathBuf::from("/"), None, t.clone(), None)
            .folder_note();
        assert!(
            note.is_some_and(|n| n.contains("CARGO_TARGET_DIR=<folder> loom lock run heavy")),
            "it says how to hand it over"
        );
        assert!(Build::new(argv("cargo test"), PathBuf::from("/"), None, t, None).folder_note().is_none());
    }

    /// A command's builds are told apart by profile, what they make (`check` metadata, a `test` build, a plain
    /// `build`), features, target platform and the compiler flags the environment gives, and its toolchain is read from
    /// `+X` and `RUSTUP_TOOLCHAIN`; a folder is warm only for the kinds a held run built there.
    #[test]
    fn a_folder_is_warm_only_for_the_kinds_built_there() {
        let k = |s: &str| kinds_in(&argv(s), &[]).builds;
        assert_eq!(k("cargo test"), ["dev test"]);
        assert_eq!(k("cargo test --release"), ["release test"]);
        assert_eq!(k("cargo build -r --features b,a"), ["release build features=a,b"]);
        assert_eq!(
            k("cargo test -F a --features=b --no-default-features"),
            ["dev test features=a,b no-default-features"]
        );
        assert_eq!(
            k("cargo test --profile ci --target x86_64-unknown-linux-gnu"),
            ["ci test target=x86_64-unknown-linux-gnu"]
        );
        assert_eq!(k("cargo test --features test-fault -- --features ignored"), ["dev test features=test-fault"]);
        assert_eq!(k("cargo bench"), ["bench test"]);
        assert_eq!(k("cargo nextest run"), k("cargo-nextest run"), "nextest builds tests either way");
        assert_ne!(k("cargo clippy"), k("cargo test"), "metadata is no test build");
        assert_eq!(k("cargo check"), k("cargo clippy"));
        assert_ne!(k("cargo build"), k("cargo test"), "a test build makes the dev-dependencies too");
        let flags = k("env RUSTFLAGS=-Cdebuginfo=0 cargo test");
        assert!(flags[0].starts_with("dev test env="), "{flags:?}");
        assert_ne!(flags, k("cargo test"), "other compiler flags are another build");
        assert_ne!(k("CARGO_PROFILE_DEV_DEBUG=0 cargo test"), k("cargo test"));
        assert_eq!(
            k("RUST_LOG=debug cargo test"),
            k("cargo test"),
            "a variable the compiler ignores is the same build"
        );
        let inherited = [("RUSTFLAGS".to_string(), "-Cdebuginfo=0".to_string())];
        assert_eq!(kinds_in(&argv("cargo test"), &inherited).builds, flags, "flags from loom's environment count too");
        assert_eq!(kinds_in(&argv("env -u RUSTFLAGS cargo test"), &inherited).builds, k("cargo test"));
        assert!(k("make e2e").is_empty());
        assert_eq!(kinds(&argv("cargo +nightly test")).plus.as_deref(), Some("nightly"));
        assert_eq!(kinds(&argv("env RUSTUP_TOOLCHAIN=1.97.1 cargo test")).rustup_toolchain.as_deref(), Some("1.97.1"));
        assert_eq!(profile_dirs("dev test"), ["debug"]);
        assert_eq!(profile_dirs("bench test"), ["release"]);
        assert_eq!(profile_dirs("ci test target=x86_64-unknown-linux-gnu"), ["ci", "x86_64-unknown-linux-gnu/ci"]);
        let folder = std::env::temp_dir().join(format!("loom-heavy-kinds-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let canon = std::fs::canonicalize(&folder).unwrap();
        let build = |cmd: &str| {
            let mut b = Build::new(argv(cmd), PathBuf::from("/"), None, Some(canon.clone()), None);
            b.shared = true;
            b
        };
        assert_eq!(build("cargo test").shared_key(), None, "nothing built yet");
        super::super::clean::units::note_builds(&folder, &kinds(&argv("cargo clippy")).builds).unwrap();
        assert_eq!(build("cargo test").shared_key(), None, "a folder that only checked is cold for tests");
        super::super::clean::units::note_builds(&folder, &kinds(&argv("cargo test")).builds).unwrap();
        assert!(build("cargo test").shared_key().is_some(), "the same kind is warm");
        assert_eq!(build("cargo test --release").shared_key(), None, "another profile is a fresh build");
        assert_eq!(build("cargo test --features x").shared_key(), None, "another feature set is a fresh build");
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// A Cargo call whose profile loom can't read from its words (an alias, `xtask`, a plugin, `--profile "$P"`)
    /// hands every profile over; Cargo's own subcommands hand over only theirs.
    #[test]
    fn an_alias_or_plugin_hands_over_every_profile() {
        let every = |s: &str| kinds(&argv(s)).every_profile;
        for unknown in
            ["cargo rt", "cargo xtask dist", "cargo llvm-cov", "cargo +nightly rt", "cargo test --profile $P"]
        {
            assert!(every(unknown), "{unknown}");
        }
        for known in [
            "cargo test",
            "cargo t --release",
            "cargo nextest run",
            "cargo-nextest run",
            "cargo fmt",
            "cargo --version",
        ] {
            assert!(!every(known), "{known}");
        }
        let build = |cmd: &str| {
            let mut b = Build::new(argv(cmd), PathBuf::from("/"), None, None, None);
            b.source = Some(PathBuf::from("/w/a"));
            b
        };
        assert_eq!(build("cargo test --release").profiles(), Some(vec!["release".to_string()]));
        assert_eq!(build("cargo rt").profiles(), None, "an alias for `test --release` may build any profile");
    }

    /// A command names every worktree its words point Cargo at, read loosely: two in one command can't share a
    /// folder's hand-over. One worktree, or none loom can name, is one.
    #[test]
    fn a_command_naming_two_worktrees_is_mixed() {
        let base = std::env::temp_dir().join(format!("loom-heavy-named-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        for w in ["a", "b"] {
            std::fs::create_dir_all(base.join(w).join("sub")).unwrap();
            let ok = std::process::Command::new("git").args(["init", "-q"]).current_dir(base.join(w)).status().unwrap();
            assert!(ok.success());
        }
        let main = base.join("a");
        let n = |s: &str| named_trees(&sh(s), &main).len();
        for two in [
            "cd ../b && cargo test; cd ../a && cargo test",
            "cargo test && cd ../b && cargo test",
            "(cd ../b && cargo test); cargo test",
            "pushd ../b; cargo test; popd; cargo test",
            "env -C ../b cargo test; cargo test",
            "cargo -C ../b test; cargo test",
            "cargo test --manifest-path ../b/Cargo.toml && cargo test",
            "cargo test --manifest-path=../b/Cargo.toml && cargo test",
            "sh -c 'cd ../b && cargo test' && cargo test",
            "cd ../b; git status; cd ../a; cargo test",
        ] {
            assert_eq!(n(two), 2, "{two}");
        }
        for one in
            ["cargo test", "cd sub && cargo test", "cd ../b && cargo test", "cd $X && cargo test", "./scripts/test.sh"]
        {
            assert!(n(one) <= 1, "{one}");
        }
        let mut build =
            Build::new(sh("cargo test; cd ../b && cargo test"), main.clone(), None, Some(base.join("t")), None);
        assert_eq!(build.mixed_sources(), None, "only a shared folder is handed over");
        build.shared = true;
        let why = build.mixed_sources().unwrap();
        assert!(why.contains("builds more than one worktree") && why.contains("run one worktree per command"), "{why}");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// The worktree a command builds follows plain `cd`s in the shell that runs Cargo; anything that could move a
    /// Cargo call where loom can't see makes its sources unknown.
    #[test]
    fn a_runs_sources_are_where_its_cargo_runs() {
        let base = std::env::temp_dir().join(format!("loom-heavy-source-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        for w in ["a", "b"] {
            std::fs::create_dir_all(base.join(w).join("sub")).unwrap();
            let ok = std::process::Command::new("git").args(["init", "-q"]).current_dir(base.join(w)).status().unwrap();
            assert!(ok.success());
        }
        let real = |w: &str| std::fs::canonicalize(base.join(w)).unwrap();
        let main = base.join("a");
        let tree = |s: &str| source_tree(&sh(s), &main, Some("/loom/wt"));
        assert_eq!(source_tree(&argv("cargo test"), &main, Some("/loom/wt")), Some(PathBuf::from("/loom/wt")));
        assert_eq!(tree(&format!("cd {} && cargo test", base.join("b/sub").display())), Some(real("b")));
        assert_eq!(tree("cd ../b && cargo test"), Some(real("b")));
        assert_eq!(tree("cd ../b; RUST_BACKTRACE=1 cargo test 2>&1 | tail -5"), Some(real("b")));
        assert_eq!(
            tree("sh -c 'cd ../b' && cargo test"),
            Some(PathBuf::from("/loom/wt")),
            "a cd in a child shell stays there"
        );
        for unknown in [
            "cd $W && cargo test",
            "cd ~/b && cargo test",
            "cd && cargo test",
            "cd -P ../b && cargo test",
            "cargo test --manifest-path ../b/Cargo.toml",
            "cargo -C ../b test",
            "cargo test && cd ../b && cargo test",
            "pushd ../b && cargo test",
            "pushd ../b; popd; cargo test",
            "(cd ../b) && cargo test",
            "cd $(echo ../b) && cargo test",
            "cd `echo ../b` && cargo test",
            "cd ../b | true; cargo test",
            "cd ../b & cargo test",
            "eval 'cd ../b' && cargo test",
            "echo ../b | xargs -I{} sh -c 'cd {} && cargo test'",
            "./scripts/test.sh",
            "bash scripts/test.sh",
            "make test",
            "cd ../nowhere && cargo test",
            "cargo test 2>&1 | sed -n 1p",
            "cargo test | awk '{ print }'",
        ] {
            assert_eq!(tree(unknown), None, "{unknown}");
        }
        for wrapped in
            [argv("env -C ../b cargo test"), argv("env --chdir=../b cargo test"), argv("env --chdir ../b cargo test")]
        {
            assert_eq!(source_tree(&wrapped, &main, Some("/loom/wt")), None, "{wrapped:?}");
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A lock file replaced between its open and its lock (its folder removed meanwhile) is no hold: the taker opens
    /// the new one.
    #[test]
    fn a_lock_file_replaced_before_it_was_locked_is_no_hold() {
        let target = std::env::temp_dir().join(format!("loom-heavy-moved-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&target);
        std::fs::create_dir_all(&target).unwrap();
        let open = |name: &str| {
            std::fs::File::options()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(target.join(name))
                .unwrap()
        };
        let (gate, file) = (open(TARGET_GATE), open(TARGET_LOCK));
        let moved = target.with_file_name(format!("loom-heavy-moved-old-{}", std::process::id()));
        std::fs::rename(&target, &moved).unwrap();
        std::fs::create_dir_all(&target).unwrap();
        assert!(matches!(lock_opened(&target, gate, file), Try::Moved), "the old file is no lock on the folder");
        let (gate, file) = (open(TARGET_GATE), open(TARGET_LOCK));
        assert!(matches!(lock_opened(&target, gate, file), Try::Taken(_)), "the folder's own file is");
        let _ = std::fs::remove_dir_all(&moved);
        let _ = std::fs::remove_dir_all(&target);
    }

    /// Cleanup takes a folder as a heavy run does: never while a run holds it, and a folder it removes is renamed away
    /// under its gate first, so the next run gets a new folder of its own.
    #[test]
    fn a_folder_is_removed_only_under_its_hold() {
        let target = std::env::temp_dir().join(format!("loom-heavy-remove-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&target);
        let run = hold_target(&target, "/w/a (pid 1)", true).unwrap().unwrap();
        let canon = run.folder().to_path_buf();
        assert!(take_hold(&canon, "cleanup").is_none(), "a run holds it");
        drop(run);
        let started = std::time::Instant::now();
        let cleanup = loop {
            match take_hold(&canon, "cleanup") {
                None if started.elapsed() < std::time::Duration::from_secs(5) => std::thread::yield_now(),
                taken => break taken.expect("free once the run ends"),
            }
        };
        let busy = hold_target(&canon, "/w/b (pid 2)", true).unwrap_err().why().to_string();
        assert!(busy.contains("in use by a heavy run of cleanup"), "{busy}");
        cleanup.remove().unwrap();
        assert!(!canon.exists(), "removed whole");
        let next = hold_target(&canon, "/w/b (pid 2)", true).unwrap();
        assert!(next.is_some(), "the next run gets a new folder");
        drop(next);
        let _ = std::fs::remove_dir_all(&canon);
    }

    /// One run at a time holds a target folder, whatever worktree either names; reclaim sees it held.
    #[test]
    fn a_target_is_held_by_one_run_at_a_time() {
        let target = std::env::temp_dir().join(format!("loom-heavy-in-use-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&target);
        assert!(!target_in_use(&target), "never held");
        let hold = hold_target(&target, "/w/a (pid 1)", true).unwrap();
        assert!(hold.is_some());
        assert!(target_in_use(&target), "held by a run");
        let second = hold_target(&target, "/w/a (pid 2)", true).unwrap_err().why().to_string();
        assert!(second.contains("in use by a heavy run of /w/a (pid 1)"), "the same worktree waits too: {second}");
        drop(hold);
        // A test elsewhere in this process may fork meanwhile: its child holds the lock until it execs.
        let started = std::time::Instant::now();
        let next = loop {
            match hold_target(&target, "/w/b (pid 3)", true) {
                Err(_) if started.elapsed() < std::time::Duration::from_secs(5) => std::thread::yield_now(),
                taken => break taken,
            }
        };
        assert!(next.unwrap().is_some(), "free once the first ends");
        let _ = std::fs::remove_dir_all(&target);
    }

    /// Letting go of a hold closes loom's descriptor and never unlocks: a descriptor the command inherited, still open
    /// in a process it left running, keeps the folder until it closes.
    #[test]
    fn a_dropped_hold_stays_with_a_descriptor_its_command_kept() {
        let target = std::env::temp_dir().join(format!("loom-heavy-left-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&target);
        let hold = hold_target(&target, "/w/a (pid 1)", true).unwrap().unwrap();
        let canon = hold.folder().to_path_buf();
        let kept = hold.file.as_ref().unwrap().try_clone().unwrap();
        drop(hold);
        assert!(target_in_use(&canon), "the process the command left still holds it");
        drop(kept);
        let started = std::time::Instant::now();
        while target_in_use(&canon) && started.elapsed() < std::time::Duration::from_secs(5) {
            std::thread::yield_now();
        }
        assert!(!target_in_use(&canon), "free once it closes");
        let _ = std::fs::remove_dir_all(&canon);
    }

    /// A holder whose loom is gone is named as what its command left running; a hold taken `COMMAND_CEILING` ago is
    /// over, as its lease is, and the next run takes the folder with a new lock file.
    #[test]
    fn a_hold_left_running_is_named_and_ends_at_the_ceiling() {
        let target = std::env::temp_dir().join(format!("loom-heavy-ceiling-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&target);
        let mut gone = std::process::Command::new("true").spawn().unwrap();
        let dead = gone.id();
        gone.wait().unwrap();
        let first = hold_target(&target, &format!("/w/a (pid {dead})"), true).unwrap().unwrap();
        let canon = first.folder().to_path_buf();
        let busy = hold_target(&canon, "/w/b (pid 2)", true).unwrap_err().why().to_string();
        assert!(busy.contains("left running") && busy.contains("at most 6 hours"), "{busy}");
        let who = std::fs::File::options().write(true).open(canon.join(TARGET_WHO)).unwrap();
        let past = crate::domain::ops::lock::COMMAND_CEILING + std::time::Duration::from_secs(60);
        who.set_modified(std::time::SystemTime::now() - past).unwrap();
        let next = hold_target(&canon, "/w/b (pid 2)", true).unwrap().unwrap();
        assert!(next.owned(), "past the ceiling the folder is taken over");
        assert_eq!(std::fs::read_to_string(canon.join(TARGET_WHO)).unwrap(), "/w/b (pid 2)");
        drop((first, next));
        let _ = std::fs::remove_dir_all(&canon);
    }

    /// A shared folder loom can't lock refuses the run; any other folder lets it go, and its build says what fails.
    #[test]
    fn a_shared_folder_loom_cannot_lock_refuses_the_run() {
        let file = std::env::temp_dir().join(format!("loom-heavy-not-a-folder-{}", std::process::id()));
        std::fs::write(&file, "").unwrap();
        assert!(matches!(hold_target(&file, "/w/a (pid 1)", true), Err(NoHold::Cannot(_))), "shared: refused");
        assert!(matches!(hold_target(&file, "/w/a (pid 1)", false), Ok(None)), "its own: it goes");
        let _ = std::fs::remove_file(&file);
    }

    /// A removal stopped halfway leaves its renamed folder; an hour later the next cleanup deletes it. A newer one,
    /// another hidden entry or a link stays.
    #[cfg(unix)]
    #[test]
    fn folders_an_interrupted_removal_left_are_collected_after_an_hour() {
        let root = std::env::temp_dir().join(format!("loom-heavy-tombs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let now = std::time::SystemTime::now();
        let secs = now.duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        let old = root.join(format!("{TOMB}acme-0a1b2c3d-rust-7-{}", secs - 3601));
        let new = root.join(format!("{TOMB}acme-1a1b2c3d-rust-8-{}", secs - 60));
        let other = root.join(".cache");
        for d in [&old, &new, &other] {
            std::fs::create_dir_all(d.join("debug")).unwrap();
            std::fs::write(d.join("debug/bin"), vec![0u8; 4096]).unwrap();
        }
        let link = root.join(format!("{TOMB}link-9-{}", secs - 7200));
        std::os::unix::fs::symlink(&other, &link).unwrap();
        assert!(collect_tombs(&root, now) >= 4096);
        assert!(!old.exists(), "over an hour old");
        assert!(new.exists() && other.exists() && other.join("debug/bin").exists(), "newer, or not a tomb");
        assert!(std::fs::symlink_metadata(&link).is_ok(), "a link is never followed");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A nested run goes only on the holder's own descriptor of the folder's lock: a marker naming another folder, a
    /// closed descriptor, or another open of the lock file is no hold.
    #[cfg(unix)]
    #[test]
    fn a_hold_is_inherited_only_through_the_holders_descriptor() {
        use std::os::fd::AsRawFd;
        let target = std::env::temp_dir().join(format!("loom-heavy-inherit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&target);
        let hold = hold_target(&target, "/w/a (pid 1)", true).unwrap().unwrap();
        let canon = std::fs::canonicalize(&target).unwrap();
        let (marker, _) = hold.inherit().unwrap();
        assert!(inherited_from(&marker, &canon), "the holder's descriptor: {marker}");
        assert!(!inherited_from(&marker, Path::new("/elsewhere")), "another folder");
        let other = std::fs::File::open(canon.join(TARGET_LOCK)).unwrap();
        assert!(
            !inherited_from(&format!("{} {}", other.as_raw_fd(), canon.display()), &canon),
            "another open of the file"
        );
        assert!(!inherited_from(&format!("987654 {}", canon.display()), &canon), "a closed descriptor");
        let elsewhere = target.with_file_name(format!("loom-heavy-inherit-other-{}", std::process::id()));
        let other_hold = hold_target(&elsewhere, "/w/b (pid 2)", true).unwrap().unwrap();
        let (other_marker, _) = other_hold.inherit().unwrap();
        assert!(!inherited_from(&other_marker, &canon), "a hold of another folder's lock");
        drop(other_hold);
        let _ = std::fs::remove_dir_all(&elsewhere);
        drop(hold);
        let _ = std::fs::remove_dir_all(&target);
    }

    /// Two waiters that both saw room can't both take it. The decision and the reservation of the
    /// admitted run's cost are one transaction, so the second decision counts the first run before its command starts.
    #[test]
    fn the_second_of_two_runs_admitted_together_sees_the_firsts_reservation() {
        use crate::domain::ops::lock;
        use crate::store::Store;
        let dir = std::env::temp_dir().join(format!("loom-heavy-reserve-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut db = crate::store::Db::open(&dir.join("loom.db")).unwrap();
        let mut cfg = crate::config::Config::parse(crate::config::BUILT_IN, "built-in").unwrap();
        cfg.domain.get_mut("heavy").unwrap().holders = 2;
        let now: crate::clock::Ts = "2026-12-19T09:00:00Z".parse().unwrap();
        let caller = crate::cli::app::Caller { check_ancestors: false, ..Default::default() };
        let facts = crate::domain::health::Facts {
            free_memory_pct: Some(60.0),
            swap_used_bytes: Some(0),
            disk_free_bytes: Some(12 * GB),
            load_1m: Some(1.0),
            cpus: Some(10),
            memory_total_bytes: Some(16 * GB),
            disk_path: None,
        };
        let guard = crate::domain::health::GuardConfig { min_disk_gb: 8.0, ..Default::default() };
        // One measured run of repo k: 3 GB of disk, 1 GB of memory.
        db.write(|tx| {
            let ctx = caller.resolve(&*tx, &cfg, now, Source::Cli)?;
            let claim = lock::Claim {
                domain: "heavy",
                ttl: std::time::Duration::from_secs(60),
                pid: 9,
                host: "h",
                command: "cargo test",
            };
            lock::acquire_in_turn(tx, &ctx, &claim, 0, &|_| true)?.expect("a slot");
            let usage = crate::domain::build_cost::Sample {
                repo: "k".into(),
                disk_peak: 3 * GB,
                memory_peak: GB,
                ..Default::default()
            };
            lock::release(tx, &ctx, "heavy", 9, "h", Some(0), Some(serde_json::to_value(usage).unwrap()))
        })
        .unwrap();
        let price = Price { repo: "k".into(), shared: None };
        let dead = BTreeSet::new();
        let decide = |db: &mut crate::store::Db, pid: i64, dead: &BTreeSet<(i64, String)>| {
            db.write(|tx| {
                let ctx = caller.resolve(&*tx, &cfg, now, Source::Cli)?;
                let claim = lock::Claim {
                    domain: "heavy",
                    ttl: std::time::Duration::from_secs(600),
                    pid,
                    host: "h",
                    command: "cargo test",
                };
                lock::acquire_in_turn(tx, &ctx, &claim, 0, &|_| true)?.expect("a slot");
                let rss = BTreeMap::new();
                let d = Decide { facts: &facts, guard: &guard, rss: &rss, dead, price: &price, pid, host: "h" };
                decide_and_reserve(tx, now, &d)
            })
            .unwrap()
        };
        let first = decide(&mut db, 1, &dead);
        assert!(first.ok, "12 GB less 3 leaves 9 over the floor: {first:?}");
        let second = decide(&mut db, 2, &dead);
        assert!(
            !second.ok,
            "12 GB less 3 and 3 leaves 6 under the floor; the first run's reservation counts: {second:?}"
        );
        assert!(second.why.contains("less 6 GB for builds leaves 6 GB"), "{}", second.why);
        let reserved = db.read(|r| heavy::running(r, now, "h", &|_| true)).unwrap();
        assert_eq!(
            reserved.iter().map(|r| (r.pid, r.child_pid)).collect::<Vec<_>>(),
            vec![(1, 0)],
            "reserved before it started"
        );
        // The refused run gives its slot back, as `hold` does.
        db.write(|tx| {
            let ctx = caller.resolve(&*tx, &cfg, now, Source::Cli)?;
            lock::release(tx, &ctx, "heavy", 2, "h", None, None)
        })
        .unwrap();
        // Once run 1's loom and command are gone, its reservation stops counting at once.
        let gone: BTreeSet<(i64, String)> = [(1, "h".to_string())].into();
        let third = decide(&mut db, 2, &gone);
        assert!(third.ok, "the dead run's 3 GB are free again: {third:?}");
        let left = db.read(|r| heavy::running(r, now, "h", &|_| true)).unwrap();
        assert_eq!(left.iter().map(|r| r.pid).collect::<Vec<_>>(), vec![2], "and its record is swept");
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The ledger is written for a repo whose Cargo workspace is not at the git root, as loom's own is
    /// (`loom/`). A real `git` repo with the crate in a subfolder, a real `cargo metadata`, and a target holding a unit
    /// the run built: the unit is the worktree's afterwards, and its next build is warm.
    #[test]
    fn a_nested_workspaces_units_go_into_the_ledger() {
        let root = std::env::temp_dir().join(format!("loom-heavy-nested-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (repo, target) = (root.join("repo"), root.join("target"));
        std::fs::create_dir_all(repo.join("sub/src")).unwrap();
        std::fs::write(
            repo.join("sub/Cargo.toml"),
            "[package]\nname = \"nested-crate\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        )
        .unwrap();
        std::fs::write(repo.join("sub/src/lib.rs"), "").unwrap();
        let git = |args: &[&str]| {
            let ok = std::process::Command::new("git").args(args).current_dir(&repo).output().unwrap().status.success();
            assert!(ok, "git {args:?}");
        };
        git(&["init", "-q"]);
        git(&["add", "."]);
        let unit = target.join("debug/.fingerprint/nested_crate-0123456789abcdef");
        std::fs::create_dir_all(&unit).unwrap();
        std::fs::write(unit.join("lib-nested_crate"), "fp").unwrap();
        std::fs::write(unit.join("invoked.timestamp"), "").unwrap();
        let worktree = repo.display().to_string();
        let build = Build::new(argv("cargo test"), repo.clone(), Some(worktree.clone()), Some(target.clone()), None);
        let noted = || super::super::clean::units::built_before(&std::fs::canonicalize(&target).unwrap(), &worktree);
        assert!(!noted());
        build.note_units(std::time::SystemTime::UNIX_EPOCH, None);
        assert!(!noted(), "a run that didn't hold the folder notes nothing");
        let held = build.turn_folder();
        build.note_units(std::time::SystemTime::UNIX_EPOCH, held.as_deref());
        let ledger = super::super::clean::units::ledger(&std::fs::canonicalize(&target).unwrap());
        assert_eq!(
            ledger.get(&("debug".to_string(), "nested_crate-0123456789abcdef".to_string())),
            Some(&BTreeSet::from([worktree.clone()])),
            "{ledger:?}"
        );
        assert!(noted(), "its next build is warm");
        let _ = std::fs::remove_dir_all(root);
    }
}
