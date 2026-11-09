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
        .map(|p| p.strip_prefix(root).unwrap().display().to_string())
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
