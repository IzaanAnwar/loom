//! Markdown docs (briefs, reports, memory) as one doc per section. Their text is not stored: a chunk is a byte
//! range in the file, read again (and masked again) when a snippet or the preview shows it.

use std::path::Path;

use super::model::{Kind, NewChunk, NewDoc};
use super::sources::Ctx;
use super::text;
use crate::domain::mask::withhold_lines;

pub struct Section {
    pub anchor: String,
    pub heading: String,
    /// Byte range in the file.
    pub start: usize,
    pub end: usize,
}

/// GitHub-style anchors: lower case, letters, digits, `-` and `_`; repeats get `-1`, `-2`.
fn slug(heading: &str, seen: &mut Vec<String>) -> String {
    let base: String = heading
        .trim()
        .to_lowercase()
        .chars()
        .filter_map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' {
                Some(c)
            } else if c == ' ' {
                Some('-')
            } else {
                None
            }
        })
        .collect();
    let n = seen.iter().filter(|s| **s == base).count();
    seen.push(base.clone());
    if n == 0 { base } else { format!("{base}-{n}") }
}

/// Sections split on `#` headings outside code fences; text before the first heading is the `top` section.
pub fn sections(text: &str) -> Vec<Section> {
    let mut out: Vec<Section> = Vec::new();
    let mut seen = Vec::new();
    let mut fence = false;
    let mut off = 0;
    let mut cur = Section { anchor: "top".into(), heading: String::new(), start: 0, end: 0 };
    for line in text.split_inclusive('\n') {
        let t = line.trim_start();
        if t.starts_with("```") || t.starts_with("~~~") {
            fence = !fence;
        }
        let level = t.chars().take_while(|&c| c == '#').count();
        if !fence && (1..=6).contains(&level) && t[level..].starts_with(' ') {
            cur.end = off;
            if cur.end > cur.start || !cur.heading.is_empty() {
                out.push(cur);
            }
            let heading = t[level..].trim().to_string();
            cur = Section { anchor: slug(&heading, &mut seen), heading, start: off, end: 0 };
        }
        off += line.len();
    }
    cur.end = text.len();
    if cur.end > cur.start {
        out.push(cur);
    }
    out
}

/// The last two parts of a path: `reports/item-153-loom-storage.md`, `memory/landing-prod-hold.md`.
pub fn short_path(path: &str) -> String {
    let parts: Vec<&str> = path.rsplit('/').take(2).collect();
    parts.into_iter().rev().collect::<Vec<_>>().join("/")
}

pub fn key(path: &str, anchor: &str) -> String {
    format!("doc:{path}#{anchor}")
}

/// One doc per section of the file. A section that holds a credential-looking line keeps the line out of FTS.
pub fn docs(ctx: &Ctx, path: &Path, content: &str, mtime: &str) -> Vec<NewDoc> {
    let p = path.display().to_string();
    let short = short_path(&p);
    sections(content)
        .into_iter()
        .filter_map(|s| {
            let body = &content[s.start..s.end];
            let ranges = text::chunks(body);
            if ranges.is_empty() && s.heading.is_empty() {
                return None;
            }
            let chunks: Vec<NewChunk> = if ranges.is_empty() {
                vec![NewChunk {
                    body: String::new(),
                    keep: false,
                    src_line: Some(s.start as i64),
                    src_from: None,
                    src_len: None,
                }]
            } else {
                ranges
                    .into_iter()
                    .map(|(a, b)| NewChunk {
                        body: withhold_lines(&body[a..b]),
                        keep: false,
                        src_line: Some(s.start as i64),
                        src_from: Some((s.start + a) as i64),
                        src_len: Some((b - a) as i64),
                    })
                    .collect()
            };
            let title = if s.heading.is_empty() { short.clone() } else { format!("{short} › {}", s.heading) };
            let mut refs = ctx.refs(body);
            refs.sort();
            refs.dedup();
            Some(NewDoc {
                key: key(&p, &s.anchor),
                kind: Kind::Doc,
                target: format!("{p}#{}", s.anchor),
                title: withhold_lines(&title),
                work_id: None,
                session_id: None,
                repo: None,
                actor_id: None,
                at: mtime.to_string(),
                chunks,
                refs,
            })
        })
        .collect()
}

/// The masked text of a section, for the preview; None when it is gone.
pub fn section_text(path: &str, anchor: &str) -> Option<(String, String)> {
    let content = std::fs::read_to_string(path).ok()?;
    let s = sections(&content).into_iter().find(|s| s.anchor == anchor)?;
    Some((s.heading.clone(), withhold_lines(&content[s.start..s.end])))
}

/// A chunk's bytes from its file, masked; None when the file changed under it.
pub fn chunk_text(path: &str, from: i64, len: i64) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path).ok()?;
    f.seek(SeekFrom::Start(from as u64)).ok()?;
    let mut buf = vec![0; len as usize];
    f.read_exact(&mut buf).ok()?;
    String::from_utf8(buf).ok().map(|t| withhold_lines(&t))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sections_by_heading_skipping_fences() {
        let md = "intro\n# One\nbody\n```\n# not a heading\n```\n## Two\nmore\n## Two\nagain\n";
        let s = sections(md);
        let names: Vec<(&str, &str)> = s.iter().map(|s| (s.anchor.as_str(), s.heading.as_str())).collect();
        assert_eq!(names, [("top", ""), ("one", "One"), ("two", "Two"), ("two-1", "Two")]);
        assert_eq!(&md[s[1].start..s[1].end], "# One\nbody\n```\n# not a heading\n```\n");
        assert_eq!(short_path("/a/b/reports/item-153.md"), "reports/item-153.md");
    }
}
