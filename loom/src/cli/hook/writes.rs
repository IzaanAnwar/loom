//! Which files a shell command writes, as far as its words say: redirections, the tools that change files, git
//! commands that change the working tree, and scripts that write. It decides when a repo's rules go in (`rules`), so a
//! miss costs only that; it guards nothing.

use std::path::{Path, PathBuf};

use super::{coord, shell};

/// Tools whose every path is written.
const ALL_PATHS: &[&str] = &["tee", "touch", "rm", "rmdir", "mkdir", "mv", "truncate", "patch", "unlink"];
/// Tools that write their last path.
const LAST_PATH: &[&str] = &["cp", "ln", "install", "rsync"];
/// `git` commands that change the working tree; a commit has advice of its own.
const GIT: &[&str] = &["apply", "am", "mv", "rm", "restore", "revert", "cherry-pick", "merge", "rebase"];
const INTERPRETERS: &[&str] = &["python", "python3", "node", "ruby", "perl", "deno", "bun"];
/// What a script that writes a file says.
const SCRIPT_WRITES: &[&str] = &[
    ".write(",
    "write_text",
    "write_bytes",
    "writelines",
    "writeFile",
    "appendFile",
    "\"w\"",
    "'w'",
    "\"a\"",
    "'a'",
    "shutil.",
    "os.rename",
    "os.replace",
    "File.write",
];
/// Commands of other tools that rewrite the project's files.
const TOOLS: &[(&str, &[&str])] = &[
    ("cargo", &["fmt", "add", "remove", "fix"]),
    ("go", &["mod", "get", "generate", "fmt"]),
    ("npm", &["install", "add", "remove", "uninstall"]),
    ("pnpm", &["install", "add", "remove"]),
    ("yarn", &["install", "add", "remove"]),
];

/// The paths `command`, run in `cwd`, writes; the folder it runs in when it doesn't say which file.
pub fn written(command: &str, cwd: &str) -> Vec<PathBuf> {
    let simples = shell::expand(command);
    let mut out: Vec<PathBuf> = Vec::new();
    for (s, dir) in coord::walk(&simples, cwd) {
        let at = |p: &str| Path::new(&dir).join(p);
        out.extend(redirected(&s.words).iter().map(|p| at(p)));
        if let Some((sub, _)) = shell::git_sub(&s.words) {
            if GIT.contains(&sub) {
                out.push(PathBuf::from(coord::git_dir(&s.words, Some(&dir)).unwrap_or(dir)));
            }
            continue;
        }
        let Some((program, args)) = shell::split_program(&s.words) else { continue };
        let paths: Vec<&str> = args.iter().map(String::as_str).filter(|a| !a.starts_with(['-', '>', '<'])).collect();
        let has = |f: &str| args.iter().any(|a| a == f);
        if ALL_PATHS.contains(&program) {
            out.extend(paths.iter().map(|p| at(p)));
        } else if LAST_PATH.contains(&program) || (edits_in_place(program, args)) {
            out.extend(paths.last().map(|p| at(p)));
        } else if (INTERPRETERS.contains(&program) && SCRIPT_WRITES.iter().any(|w| command.contains(w)))
            || TOOLS.iter().any(|(t, subs)| *t == program && paths.first().is_some_and(|p| subs.contains(p)))
            || has("--write")
            || has("--fix")
        {
            out.push(PathBuf::from(&dir));
        }
    }
    out.retain(|p| !p.starts_with("/dev"));
    out
}

/// `sed -i`, `perl -pi`, `gofmt -w`.
fn edits_in_place(program: &str, args: &[String]) -> bool {
    let short = |c: char| args.iter().any(|a| a.starts_with('-') && !a.starts_with("--") && a.contains(c));
    match program {
        "sed" | "gsed" => short('i') || args.iter().any(|a| a.starts_with("--in-place")),
        "perl" | "ruby" => args.iter().any(|a| a.starts_with("-i") || a.starts_with("-pi") || a.starts_with("-ni")),
        "gofmt" | "goimports" => short('w'),
        _ => false,
    }
}

/// The targets of `>`, `>>`, `2>` and `&>`, never another descriptor.
fn redirected(words: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut words = words.iter();
    while let Some(w) = words.next() {
        let Some(rest) = w.trim_start_matches(|c: char| c.is_ascii_digit() || c == '&').strip_prefix('>') else {
            continue;
        };
        let target = rest.trim_start_matches(['>', '|']);
        let target = if target.is_empty() { words.next().cloned().unwrap_or_default() } else { target.to_string() };
        if !target.is_empty() && !target.starts_with('&') {
            out.push(target);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_names_the_files_it_writes() {
        let w = |c: &str| -> Vec<String> { written(c, "/r").iter().map(|p| p.display().to_string()).collect() };
        for (command, paths) in [
            ("cat > src/a.rs <<'EOF'\nx > y\nEOF", vec!["/r/src/a.rs"]),
            ("cd web && echo hi >>notes.md", vec!["/r/web/notes.md"]),
            ("sed -i '' 's/a/b/' src/a.rs", vec!["/r/src/a.rs"]),
            ("cp /tmp/x src/x && mv a b", vec!["/r/src/x", "/r/a", "/r/b"]),
            ("python3 - <<'EOF'\nopen('a','w').write('x')\nEOF", vec!["/r"]),
            ("git apply fix.patch", vec!["/r"]),
            ("cargo fmt", vec!["/r"]),
        ] {
            assert_eq!(w(command), paths, "{command}");
        }
        for reads in [
            "cargo test 2>&1 | tail -5",
            "rg -n foo src > /dev/null",
            "sed -n 1,5p a.rs",
            "python3 -c 'print(1)'",
            "git log --oneline",
            "echo \"a -> b\"",
        ] {
            assert_eq!(w(reads), Vec::<String>::new(), "{reads}");
        }
    }
}
