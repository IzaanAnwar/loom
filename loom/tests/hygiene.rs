//! Source rules: SQL stays in `src/store/`, the wall clock stays in `src/clock.rs`.

use std::path::{Path, PathBuf};

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

fn files_containing(needles: &[&str]) -> Vec<String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    rust_files(&root.join("src"), &mut files);
    rust_files(&root.join("tests"), &mut files);
    files
        .into_iter()
        .filter(|p| p.file_name().is_some_and(|n| n != "hygiene.rs"))
        .filter(|p| {
            let text = std::fs::read_to_string(p).unwrap();
            needles.iter().any(|n| text.contains(n))
        })
        .map(|p| p.strip_prefix(root).unwrap().display().to_string().replace('\\', "/"))
        .collect()
}

#[test]
fn rusqlite_only_in_store() {
    let offenders: Vec<_> =
        files_containing(&["rusqlite"]).into_iter().filter(|f| !f.starts_with("src/store/")).collect();
    assert!(offenders.is_empty(), "rusqlite outside src/store/: {offenders:?}");
}

#[test]
fn wall_clock_only_in_clock_rs() {
    let offenders: Vec<_> = files_containing(&["now_utc", "SystemTime::now", "Utc::now", "Local::now"])
        .into_iter()
        .filter(|f| f != "src/clock.rs")
        .collect();
    assert!(offenders.is_empty(), "wall clock read outside src/clock.rs: {offenders:?}");
}

/// LOOM-492 (the owner's rule): skills and hook texts use placeholder ids and generic examples, never a real item
/// or case; real cases live only in eval sets (fixtures). Placeholders: ITEM-12, ITEM-13, ITEM-14, ITEM-100, ITEM-120,
/// ITEM-123.
#[test]
fn skills_use_placeholder_ids_only() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let allowed = ["ITEM-12", "ITEM-13", "ITEM-14", "ITEM-100", "ITEM-120", "ITEM-123"];
    let mut bad = Vec::new();
    for dir in ["skills", "hooks"] {
        let Ok(entries) = std::fs::read_dir(root.join(dir)) else { continue };
        let mut files: Vec<PathBuf> = Vec::new();
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                files.extend(std::fs::read_dir(&p).into_iter().flatten().flatten().map(|f| f.path()));
            } else {
                files.push(p);
            }
        }
        for f in files.into_iter().filter(|f| f.extension().is_some_and(|x| x == "md")) {
            let text = std::fs::read_to_string(&f).unwrap_or_default();
            for key in ["ITEM-", "LOOM-", "VCS-", "CDB-"] {
                for (at, _) in text.match_indices(key) {
                    let id: String =
                        text[at..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
                    let n = &id[key.len()..];
                    if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) && !allowed.contains(&id.as_str()) {
                        bad.push(format!("{}: {id}", f.display()));
                    }
                }
            }
        }
    }
    assert!(bad.is_empty(), "real item ids in skill or hook text: {bad:?}");
}

/// Fixtures hold no real data: the Room and replay fixtures (made up for LOOM-901) hold no session or run id and no
/// id of loom's own board (its keys are LOOM, VCS and CDB). The older fixtures use the test config's `ITEM` key and
/// made-up UUIDs on purpose, so these checks cover the new fixtures only. Company names are `repo_names_no_company`'s.
#[test]
fn fixtures_hold_no_real_data() {
    fn files(dir: &Path, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() { files(&p, out) } else { out.push(p) }
        }
    }
    let is_uuid = |w: &str| {
        let parts: Vec<&str> = w.split('-').collect();
        parts.iter().map(|p| p.len()).eq([8, 4, 4, 4, 12])
            && parts.iter().all(|p| p.chars().all(|c| c.is_ascii_hexdigit()))
    };
    let is_ulid = |w: &str| {
        w.len() == 26 && w.starts_with("01") && w.chars().all(|c| c.is_ascii_digit() || c.is_ascii_uppercase())
    };
    let is_item = |w: &str| {
        ["LOOM-", "VCS-", "CDB-"]
            .iter()
            .any(|k| w.strip_prefix(k).is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit())))
    };
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures");
    let mut all = Vec::new();
    files(&root, &mut all);
    let mut bad = Vec::new();
    for f in &all {
        let Ok(text) = std::fs::read_to_string(f) else { continue };
        let new = ["replay", "contract/room"].iter().any(|d| f.starts_with(root.join(d)));
        let words = text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'));
        if new && let Some(w) = words.into_iter().find(|w| is_uuid(w) || is_ulid(w) || is_item(w)) {
            bad.push(format!("{}: {w}", f.display()));
        }
    }
    assert!(bad.is_empty(), "real data in fixtures: {bad:?}");
}

/// The names of `names` that `text` holds, any case; a `word` name only where no letter joins it. A letter right
/// after a backslash is an escape (`\n`, `\t`), not part of the word: `"\nNAME-1"` in a source string names NAME.
fn names_in<'a>(text: &str, names: &'a [(String, bool)]) -> Vec<&'a str> {
    let lower = text.to_lowercase();
    let b = lower.as_bytes();
    let joins_before =
        |at: usize| at.checked_sub(1).is_some_and(|i| b[i].is_ascii_alphabetic() && !(i > 0 && b[i - 1] == b'\\'));
    let joins_after = |end: usize| b.get(end).is_some_and(u8::is_ascii_alphabetic);
    names
        .iter()
        .filter(|(name, word)| {
            lower
                .match_indices(name.as_str())
                .any(|(at, _)| !word || !(joins_before(at) || joins_after(at + name.len())))
        })
        .map(|(name, _)| name.as_str())
        .collect()
}

/// S12: a name right after an escape in a source string is caught; one inside a longer word is not.
#[test]
fn a_name_after_an_escape_is_caught() {
    let names = vec![("zq".to_string(), true), ("plain".to_string(), false)];
    let cases: &[(&str, &[&str])] = &[
        ("Work: zq-42", &["zq"]),
        (r#""\nZQ-42""#, &["zq"]),
        (r#""\tzq-42 \\nzq""#, &["zq"]),
        ("xzq-42 zqx", &[]),
        ("an unplainly word", &["plain"]),
    ];
    for (text, want) in cases {
        assert_eq!(names_in(text, &names), *want, "{text}");
    }
}

/// No tracked or new file in the repo names one company: its org, product, owner, people or item key. The names are
/// in scripts/neutral-names.txt (the file scripts/check-neutral.sh reads too), never in this file; `word:` matches a
/// name only as a whole word. A name in code, a test, a fixture or a doc fails here, not only in the script.
#[test]
fn repo_names_no_company() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let list = std::fs::read_to_string(repo.join("scripts/neutral-names.txt")).unwrap();
    let names: Vec<(String, bool)> = list
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| match l.strip_prefix("word:") {
            Some(w) => (w.to_lowercase(), true),
            None => (l.to_lowercase(), false),
        })
        .collect();
    assert!(!names.is_empty(), "scripts/neutral-names.txt names nothing");
    let out = std::process::Command::new("git")
        .args(["ls-files", "-z", "--cached", "--others", "--exclude-standard"])
        .current_dir(&repo)
        .output()
        .expect("git runs");
    assert!(out.status.success(), "git ls-files: {}", String::from_utf8_lossy(&out.stderr));
    let mut bad = Vec::new();
    for f in String::from_utf8(out.stdout).unwrap().split('\0').filter(|f| !f.is_empty()) {
        if f == "scripts/neutral-names.txt" {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(repo.join(f)) else { continue };
        bad.extend(names_in(&text, &names).into_iter().map(|name| format!("{f}: {name}")));
    }
    assert!(bad.is_empty(), "a company's name is back (put the value in config instead): {bad:?}");
}

/// Every test function that starts a program by path (the loom binary, under any name) or hands the loom binary to
/// a shell puts it on the test stand-in, so no loom a test starts can clean the real machine.
#[test]
fn tests_start_loom_only_on_the_stand_in() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let mut files = Vec::new();
    rust_files(&root, &mut files);
    let mut bad = Vec::new();
    for f in files {
        let rel = f.strip_prefix(&root).unwrap().display().to_string().replace('\\', "/");
        if rel == "hygiene.rs" || rel == "common/stand_in.rs" {
            continue;
        }
        let text = std::fs::read_to_string(&f).unwrap();
        bad.extend(off_stand_in(&text).into_iter().map(|name| format!("{rel}: fn {name}")));
    }
    assert!(bad.is_empty(), "starts loom off the stand-in (use common::stand_in): {bad:?}");
}

/// The stand-in check flags a function that starts loom bare and passes one on the stand-in or running a named tool.
#[test]
fn the_stand_in_check_catches_a_bare_start() {
    let source = "fn bare() {\n    Command::new(env!(\"CARGO_BIN_EXE_loom\")).output();\n}\n\n\
                  fn via_shell() {\n    let s = format!(\"{}\", env!(\"CARGO_BIN_EXE_loom\"));\n    \
                  Command::new(\"sh\").arg(s);\n}\n\n\
                  fn on_it() {\n    let mut c = Command::new(BIN);\n    stand_in::apply(&mut c, &dir);\n}\n\n\
                  fn tool() {\n    Command::new(\"git\").output();\n}\n";
    assert_eq!(off_stand_in(source), ["bare", "via_shell"]);
}

/// The functions in `source` that start a program by path, or hand the loom binary to a shell, and never name the
/// stand-in. A function's body runs to the first `}` at its own indent (rustfmt's layout).
fn off_stand_in(source: &str) -> Vec<String> {
    let lines: Vec<&str> = source.lines().collect();
    let mut bad = Vec::new();
    for (at, line) in lines.iter().enumerate() {
        let Some(name) = fn_name(line) else { continue };
        let indent = line.len() - line.trim_start().len();
        let end = if line.trim_end().ends_with('}') {
            at
        } else {
            (at + 1..lines.len())
                .find(|&i| {
                    let l = lines[i];
                    l.len() - l.trim_start().len() == indent && l.trim_start().starts_with('}')
                })
                .unwrap_or(lines.len() - 1)
        };
        let body = lines[at..=end].join("\n");
        let by_path = body.match_indices("Command::new(").any(|(i, m)| {
            let arg = &body[i + m.len()..];
            !arg.starts_with('"') && !arg.starts_with("std::env::current_exe")
        });
        let via_shell = body.contains("CARGO_BIN_EXE_loom")
            && (body.contains("Command::new(\"sh\")") || body.contains("Command::new(\"bash\")"));
        if (by_path || via_shell) && !body.contains("stand_in") {
            bad.push(name);
        }
    }
    bad
}

/// The name a line declares as a function (`fn x(`, `pub(super) fn x(`), if it declares one with a body.
fn fn_name(line: &str) -> Option<String> {
    let t = line.trim();
    let (before, after) = t.split_once("fn ")?;
    let before = before.trim();
    let keywords = before.is_empty() || before.starts_with("pub") || ["async", "unsafe", "const"].contains(&before);
    if !keywords || before.contains(['=', '/', '"']) || t.ends_with(';') {
        return None;
    }
    let name: String = after.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
    (!name.is_empty()).then_some(name)
}
