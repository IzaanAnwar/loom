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

/// CER-492 (the owner's rule): skills and hook texts use placeholder ids and generic examples, never a real item
/// or case; real cases live only in eval sets (fixtures). Placeholders: CER-12, CER-13, CER-14, CER-100, CER-120,
/// CER-123.
#[test]
fn skills_use_placeholder_ids_only() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let allowed = ["CER-12", "CER-13", "CER-14", "CER-100", "CER-120", "CER-123"];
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
            for (at, _) in text.match_indices("CER-") {
                let id: String = text[at..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
                if id.len() > 4 && id[4..].chars().all(|c| c.is_ascii_digit()) && !allowed.contains(&id.as_str()) {
                    bad.push(format!("{}: {id}", f.display()));
                }
            }
        }
    }
    assert!(bad.is_empty(), "real item ids in skill or hook text: {bad:?}");
}

/// Fixtures hold no real company data: no file names the company or its products, and the Room and replay fixtures
/// (made up for CER-901) hold no session or run id and no real item id. The older fixtures use the test config's
/// `CER` prefix and made-up UUIDs on purpose, so those two checks cover the new fixtures only.
#[test]
fn fixtures_hold_no_real_company_data() {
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
    let is_item =
        |w: &str| w.strip_prefix("CER-").is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures");
    let mut all = Vec::new();
    files(&root, &mut all);
    let mut bad = Vec::new();
    for f in &all {
        let Ok(text) = std::fs::read_to_string(f) else { continue };
        let lower = text.to_lowercase();
        if ["certping", "seaionl"].iter().any(|w| lower.contains(w)) {
            bad.push(format!("{}: names the company", f.display()));
        }
        let new = ["replay", "contract/room"].iter().any(|d| f.starts_with(root.join(d)));
        let words = text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'));
        if new && let Some(w) = words.into_iter().find(|w| is_uuid(w) || is_ulid(w) || is_item(w)) {
            bad.push(format!("{}: {w}", f.display()));
        }
    }
    assert!(bad.is_empty(), "real data in fixtures: {bad:?}");
}
