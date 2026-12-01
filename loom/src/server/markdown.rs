use std::borrow::Cow;
use std::collections::HashMap;
use std::path::Path;
use std::sync::OnceLock;

use pulldown_cmark::{CowStr, Event, MetadataBlockKind, Options, Parser, Tag, TagEnd, html};
use serde::Serialize;

use crate::doc::{self, Kind};

/// Markdown agents and the owner write, as HTML that is safe to insert: one renderer for the whole board.
pub fn render(md: &str) -> String {
    // CER-645: a local image an ask names shows inline. The sanitiser removes every image an author wrote; loom's own
    // (a raw-file image of a path, built here) go in after it, at markers no author text can carry.
    let md = md.replace([SHOT_OPEN, SHOT_CLOSE], "");
    let md = md.as_str();
    // Review S9: each render's markers carry a fresh nonce, so an entity (`&#xE000;0&#xE001;`) the sanitiser decodes
    // into the private-use characters, in text or an attribute, never matches one; any left over are removed.
    let shots = std::cell::RefCell::new(Shots { nonce: ulid::Ulid::generate().to_string(), html: Vec::new() });
    // The CSP blocks remote images, so an image renders as a link to it. A task list item's box is a glyph, so no
    // form input ever reaches the page.
    let opts = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    // Text inside a link or a code block stays as written; elsewhere a bare local path becomes a link (CER-645).
    let mut in_link = 0usize;
    let mut in_code = false;
    let parser = Parser::new_ext(md, opts).map(|e| match e {
        Event::Start(Tag::CodeBlock(k)) => {
            in_code = true;
            Event::Start(Tag::CodeBlock(k))
        }
        Event::End(TagEnd::CodeBlock) => {
            in_code = false;
            Event::End(TagEnd::CodeBlock)
        }
        Event::Text(t) if in_link == 0 && !in_code && (t.contains("/Users/") || t.contains("~/") || t.contains(" /")) => {
            match linked_paths(&t, &shots) {
                Some(html) => Event::InlineHtml(html.into()),
                None => Event::Text(t),
            }
        }
        Event::TaskListMarker(done) => Event::Text(if done { "☑ " } else { "☐ " }.into()),
        // Agents write line by line (a forecast, then each phase): a single line break is kept, as on GitHub.
        Event::SoftBreak => Event::HardBreak,
        Event::Start(Tag::Image { link_type, dest_url, title, id }) => {
            in_link += 1;
            let dest_url = reader_path(&dest_url).map(Into::into).unwrap_or(dest_url);
            Event::Start(Tag::Link { link_type, dest_url, title, id })
        }
        Event::End(TagEnd::Image) => {
            in_link = in_link.saturating_sub(1);
            Event::End(TagEnd::Link)
        }
        Event::Start(Tag::Link { link_type, dest_url, title, id }) => {
            in_link += 1;
            let dest_url = reader_path(&dest_url).map(Into::into).unwrap_or(dest_url);
            Event::Start(Tag::Link { link_type, dest_url, title, id })
        }
        Event::End(TagEnd::Link) => {
            in_link = in_link.saturating_sub(1);
            Event::End(TagEnd::Link)
        }
        Event::Code(code) => match (image_html(&code, &shots), reader_path(&code)) {
            (Some(img), _) => Event::InlineHtml(img.into()),
            (None, Some(href)) => {
                Event::InlineHtml(format!("<a href=\"{}\"><code>{}</code></a>", escape(&href), escape(&code)).into())
            }
            (None, None) => Event::Code(code),
        },
        e => e,
    });
    let mut raw = String::with_capacity(md.len() * 3 / 2);
    html::push_html(&mut raw, parser);
    let mut clean = sanitizer().clean(&raw).to_string();
    let shots = shots.into_inner();
    for (i, html) in shots.html.iter().enumerate() {
        clean = clean.replace(&shots.marker(i), html);
    }
    let clean = clean.replace([SHOT_OPEN, SHOT_CLOSE], "");
    // A table scrolls sideways in its own box on a narrow screen. Sanitised HTML holds `<table>` only as a real
    // table (text is escaped), so the wrapper can't be smuggled in or around.
    clean.trim_end().replace("<table>", r#"<div class="md-table"><table>"#).replace("</table>", "</table></div>")
}

/// The start of `md` that fits in `budget` bytes, cut only where Markdown allows: after a whole block, or, when the
/// first block alone is too long, after a table row or a list item of it (at least one). None when all of it fits.
pub fn cut(md: &str, budget: usize) -> Option<&str> {
    let md = md.trim_end();
    if md.len() <= budget {
        return None;
    }
    let opts = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut depth = 0usize;
    let mut end = 0usize;
    let mut first: Option<(Tag, std::ops::Range<usize>)> = None;
    let mut parts: Vec<usize> = Vec::new();
    for (e, range) in Parser::new_ext(md, opts).into_offset_iter() {
        match e {
            Event::Start(tag) => {
                if depth == 0 && first.is_none() {
                    first = Some((tag, range.clone()));
                } else if depth == 1 && end == 0 {
                    parts.push(range.end);
                }
                depth += 1;
            }
            Event::End(_) => {
                depth -= 1;
                if depth == 0 {
                    if range.end > budget {
                        break;
                    }
                    end = range.end;
                }
            }
            Event::Rule if depth == 0 => {
                if range.end > budget {
                    break;
                }
                end = range.end;
            }
            _ => {}
        }
    }
    if end > 0 {
        return Some(md[..end].trim_end());
    }
    let (tag, range) = first?;
    let split = matches!(tag, Tag::Table(_) | Tag::List(_));
    let keep = match tag {
        Tag::Table(_) => 2,
        _ => 1,
    };
    let fits = parts.iter().take_while(|&&p| p <= budget).count().max(keep);
    let at = match parts.get(fits - 1) {
        Some(&p) if split && fits < parts.len() => p,
        _ => return (range.end < md.len()).then(|| md[..range.end].trim_end()),
    };
    Some(md[..at].trim_end())
}

/// Markdown as the plain text it reads as, for pasting into a form or an email: the author's line breaks, list
/// numbers and bullets, code as it is, a link's address after its words; no emphasis or heading marks.
pub fn plain(md: &str) -> String {
    let opts = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut out = String::with_capacity(md.len());
    let mut lists: Vec<Option<u64>> = Vec::new();
    let mut links: Vec<(String, usize)> = Vec::new();
    let end_block = |out: &mut String| {
        let kept = out.trim_end_matches([' ', '\n']).len();
        out.truncate(kept);
        if !out.is_empty() {
            out.push_str("\n\n");
        }
    };
    for e in Parser::new_ext(md, opts) {
        match e {
            Event::Text(t) | Event::Code(t) | Event::Html(t) | Event::InlineHtml(t) => out.push_str(&t),
            Event::SoftBreak | Event::HardBreak => out.push('\n'),
            Event::Rule => {
                end_block(&mut out);
                out.push_str("---\n\n");
            }
            Event::TaskListMarker(done) => out.push_str(if done { "[x] " } else { "[ ] " }),
            Event::Start(Tag::List(first)) => {
                if lists.is_empty() {
                    end_block(&mut out);
                } else if !out.ends_with('\n') {
                    out.push('\n');
                }
                lists.push(first);
            }
            Event::End(TagEnd::List(_)) => {
                lists.pop();
                if lists.is_empty() {
                    end_block(&mut out);
                }
            }
            Event::Start(Tag::Item) => {
                if !out.is_empty() && !out.ends_with('\n') {
                    out.push('\n');
                }
                out.push_str(&"   ".repeat(lists.len().saturating_sub(1)));
                match lists.last_mut() {
                    Some(Some(n)) => {
                        out.push_str(&format!("{n}. "));
                        *n += 1;
                    }
                    _ => out.push_str("- "),
                }
            }
            Event::End(TagEnd::Item) => {
                let kept = out.trim_end_matches([' ', '\n']).len();
                out.truncate(kept);
                out.push('\n');
            }
            Event::Start(Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. }) => {
                links.push((dest_url.to_string(), out.len()));
            }
            Event::End(TagEnd::Link | TagEnd::Image) => {
                if let Some((url, at)) = links.pop()
                    && out[at..].trim() != url
                    && !url.is_empty()
                {
                    out.push_str(&format!(" ({url})"));
                }
            }
            Event::End(TagEnd::TableCell) => out.push_str(" | "),
            Event::End(TagEnd::TableHead | TagEnd::TableRow) => {
                let kept = out.trim_end_matches([' ', '|']).len();
                out.truncate(kept);
                out.push('\n');
            }
            Event::End(TagEnd::Paragraph | TagEnd::Heading(_) | TagEnd::CodeBlock | TagEnd::BlockQuote(_))
            | Event::End(TagEnd::Table) => {
                if lists.is_empty() {
                    end_block(&mut out);
                } else if !out.ends_with('\n') {
                    out.push('\n');
                }
            }
            _ => {}
        }
    }
    out.trim_end().to_string()
}

fn sanitizer() -> &'static ammonia::Builder<'static> {
    static CLEAN: OnceLock<ammonia::Builder<'static>> = OnceLock::new();
    CLEAN.get_or_init(|| {
        let mut b = ammonia::Builder::default();
        b.url_schemes(["http", "https", "mailto"].into())
            .url_relative(ammonia::UrlRelative::Custom(Box::new(board_relative)))
            .rm_tags(["img"])
            .link_rel(Some("noopener noreferrer nofollow"))
            .set_tag_attribute_value("a", "target", "_blank");
        b
    })
}

/// The board's reader page; a rendered link to a local document points here.
pub const READER: &str = "/docs?path=";
/// A document's raw bytes, by its absolute path (`/api/docs/file/Users/...`), so an HTML file's relative images
/// resolve next to it.
pub const RAW: &str = "/api/docs/file";
/// Every id in a rendered document carries this, so nothing in it can shadow a name on the page.
const ID_PREFIX: &str = "doc-";

/// A path as a URL: every byte but unreserved characters and `/` percent-encoded.
pub fn encode_path(p: &str) -> String {
    let mut out = String::with_capacity(p.len());
    for b in p.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn decode_path(p: &str) -> String {
    let b = p.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        match (b[i], b.get(i + 1).copied().and_then(hex), b.get(i + 2).copied().and_then(hex)) {
            (b'%', Some(h), Some(l)) => {
                out.push((h * 16 + l) as u8);
                i += 3;
            }
            (c, _, _) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

/// An absolute (or `~/`) path to a file the reader shows, as its reader link: how an item body or a decision that
/// names a doc links to it.
fn reader_path(s: &str) -> Option<String> {
    let s = s.trim();
    let shaped =
        (s.starts_with('/') || s.starts_with("~/")) && !s.starts_with("//") && !s.contains(char::is_whitespace);
    if !shaped {
        return None;
    }
    let abs = doc::join(Path::new("/"), s);
    Kind::of(&abs)?;
    Some(format!("{READER}{}", encode_path(&abs.to_string_lossy())))
}

/// A local image path (a screenshot an agent names) as the image itself, linked to the reader: the owner sees it
/// where the ask names it (CER-645). Only files the reader serves load; the rest show a broken-image outline.
const SHOT_OPEN: char = '\u{E000}';
const SHOT_CLOSE: char = '\u{E001}';

/// loom's own images of one render, put in after the sanitiser at markers only this render knows.
struct Shots {
    nonce: String,
    html: Vec<String>,
}

impl Shots {
    fn marker(&self, i: usize) -> String {
        format!("{SHOT_OPEN}{}-{i}{SHOT_CLOSE}", self.nonce)
    }
}

fn image_html(s: &str, shots: &std::cell::RefCell<Shots>) -> Option<String> {
    let href = reader_path(s)?;
    let abs = doc::join(Path::new("/"), s.trim());
    if Kind::of(&abs)? != Kind::Image {
        return None;
    }
    let src = format!("{RAW}{}", encode_path(&abs.to_string_lossy()));
    let name = abs.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let html = format!(
        "<a class=\"shot\" href=\"{}\"><img src=\"{}\" alt=\"{}\" loading=\"lazy\"></a>",
        escape(&href),
        escape(&src),
        escape(&name)
    );
    let mut all = shots.borrow_mut();
    all.html.push(html);
    Some(all.marker(all.html.len() - 1))
}

/// A text with bare local paths (`/Users/me/report.md`, `~/shots/a.png`) as reader links or images; None when it
/// names none the reader shows.
fn linked_paths(text: &str, shots: &std::cell::RefCell<Shots>) -> Option<String> {
    let mut out = String::with_capacity(text.len() + 64);
    let mut any = false;
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut String, any: &mut bool| {
        if word.is_empty() {
            return;
        }
        let trail = word.len() - word.trim_end_matches(['.', ',', ';', ':', ')', '?', '!']).len();
        let (core, tail) = word.split_at(word.len() - trail);
        let lead = core.len() - core.trim_start_matches('(').len();
        let (open, path) = core.split_at(lead);
        let html = image_html(path, shots).or_else(|| {
            reader_path(path).map(|href| format!("<a href=\"{}\">{}</a>", escape(&href), escape(path)))
        });
        match html {
            Some(h) => {
                *any = true;
                out.push_str(&escape(open));
                out.push_str(&h);
                out.push_str(&escape(tail));
            }
            None => out.push_str(&escape(word)),
        }
        word.clear();
    };
    for c in text.chars() {
        if c.is_whitespace() {
            flush(&mut word, &mut out, &mut any);
            out.push(c);
        } else {
            word.push(c);
        }
    }
    flush(&mut word, &mut out, &mut any);
    any.then_some(out)
}

/// A rendered document: sanitised HTML, its headings for a table of contents, and its front matter.
#[derive(Debug, Default, Serialize, PartialEq)]
pub struct Rendered {
    pub html: String,
    pub toc: Vec<Heading>,
    pub front_matter: Vec<(String, String)>,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct Heading {
    pub level: u8,
    pub id: String,
    pub text: String,
}

/// A whole document for the reader (`dir` is its folder): GitHub-flavoured markdown with footnotes, alerts and front
/// matter; headings get ids, relative links open in the reader and relative images load from the raw file.
pub fn render_doc(md: &str, dir: &Path) -> Rendered {
    let opts = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_GFM
        | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS
        | Options::ENABLE_PLUSES_DELIMITED_METADATA_BLOCKS;
    let mut events: Vec<Event> = Parser::new_ext(md, opts).collect();
    let mut out = Rendered::default();
    let mut slugs: HashMap<String, usize> = HashMap::new();
    let mut meta: Option<(MetadataBlockKind, String)> = None;
    let mut i = 0;
    while i < events.len() {
        match &events[i] {
            Event::Start(Tag::MetadataBlock(kind)) => meta = Some((*kind, String::new())),
            Event::Text(t) if meta.is_some() => {
                meta.as_mut().unwrap().1.push_str(t);
                events[i] = Event::Text("".into());
            }
            Event::End(TagEnd::MetadataBlock(_)) => {
                if let Some((kind, text)) = meta.take() {
                    out.front_matter = front_matter(&text, kind);
                }
            }
            Event::Start(Tag::Heading { level, .. }) => {
                let level = *level as u8;
                let text: String = events[i + 1..]
                    .iter()
                    .take_while(|e| !matches!(e, Event::End(TagEnd::Heading(_))))
                    .filter_map(|e| match e {
                        Event::Text(t) | Event::Code(t) => Some(t.as_ref()),
                        _ => None,
                    })
                    .collect();
                let base = slug(&text);
                let n = slugs.entry(base.clone()).or_insert(0);
                let id = if *n == 0 { base } else { format!("{base}-{n}") };
                *n += 1;
                if let Event::Start(Tag::Heading { id: slot, .. }) = &mut events[i] {
                    *slot = Some(CowStr::from(id.clone()));
                }
                if level <= 4 {
                    out.toc.push(Heading { level, id: format!("{ID_PREFIX}{id}"), text });
                }
            }
            Event::Start(Tag::Link { dest_url, .. }) => {
                let to = link(dir, dest_url);
                if let Event::Start(Tag::Link { dest_url, .. }) = &mut events[i] {
                    *dest_url = to.into();
                }
            }
            Event::Start(Tag::Image { dest_url, .. }) if !is_remote(dest_url) => {
                let to = format!("{RAW}{}", encode_path(&doc::join(dir, &decode_path(dest_url)).to_string_lossy()));
                if let Event::Start(Tag::Image { dest_url, .. }) = &mut events[i] {
                    *dest_url = to.into();
                }
            }
            Event::Start(Tag::Image { link_type, dest_url, title, id }) => {
                let e = Tag::Link {
                    link_type: *link_type,
                    dest_url: dest_url.clone(),
                    title: title.clone(),
                    id: id.clone(),
                };
                events[i] = Event::Start(e);
                if let Some(end) = events[i..].iter().position(|e| matches!(e, Event::End(TagEnd::Image))) {
                    events[i + end] = Event::End(TagEnd::Link);
                }
            }
            Event::TaskListMarker(done) => events[i] = Event::Text(if *done { "☑ " } else { "☐ " }.into()),
            _ => {}
        }
        i += 1;
    }
    let events = events
        .into_iter()
        .filter(|e| !matches!(e, Event::Start(Tag::MetadataBlock(_)) | Event::End(TagEnd::MetadataBlock(_))));
    let mut raw = String::with_capacity(md.len() * 3 / 2);
    html::push_html(&mut raw, events);
    out.html = doc_sanitizer().clean(&raw).to_string().trim_end().to_string();
    out
}

/// Not a path on this machine: a URL with a scheme (the sanitiser keeps only http, https and mailto) or `//host`.
fn is_remote(url: &str) -> bool {
    url.starts_with("//") || url.split_once(':').is_some_and(|(s, _)| !s.is_empty() && !s.contains('/'))
}

/// A link in a document: a fragment stays (the sanitiser prefixes it), a URL with a scheme stays (the sanitiser
/// keeps http, https and mailto), and a path to another file opens in the reader, or raw when the reader can't show
/// its type.
fn link(dir: &Path, url: &str) -> String {
    if url.is_empty() || url.starts_with('#') || is_remote(url) {
        return url.to_string();
    }
    let (rest, frag) = match url.split_once('#') {
        Some((p, f)) => (p, Some(f)),
        None => (url, None),
    };
    let path = rest.split_once('?').map_or(rest, |(p, _)| p);
    let abs = doc::join(dir, &decode_path(path));
    let shown = encode_path(&abs.to_string_lossy());
    match Kind::of(&abs) {
        Some(_) => {
            let frag = frag.map(|f| format!("#{ID_PREFIX}{f}")).unwrap_or_default();
            format!("{READER}{shown}{frag}")
        }
        None => format!("{RAW}{shown}"),
    }
}

/// GitHub's heading anchors: lower case, letters, digits, `-` and `_` kept, spaces as `-`.
fn slug(text: &str) -> String {
    let s: String = text
        .trim()
        .to_lowercase()
        .chars()
        .filter_map(|c| match c {
            ' ' => Some('-'),
            c if c.is_alphanumeric() || c == '-' || c == '_' => Some(c),
            _ => None,
        })
        .collect();
    if s.is_empty() { "section".into() } else { s }
}

/// `key: value` (YAML) or `key = value` (TOML) lines; an indented or list line continues the value before it.
fn front_matter(text: &str, kind: MetadataBlockKind) -> Vec<(String, String)> {
    let sep = if kind == MetadataBlockKind::YamlStyle { ':' } else { '=' };
    let mut out: Vec<(String, String)> = Vec::new();
    for line in text.lines().filter(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#')) {
        let top = !line.starts_with([' ', '\t', '-']);
        match line.split_once(sep) {
            Some((k, v)) if top && !k.trim().is_empty() && !k.contains(' ') => {
                let v = v.trim().trim_matches('"').trim_matches('\'');
                out.push((k.trim().to_string(), v.to_string()));
            }
            _ => match out.last_mut() {
                Some((_, v)) => {
                    let item = line.trim().trim_start_matches("- ").trim();
                    if !v.is_empty() {
                        v.push_str(", ");
                    }
                    v.push_str(item);
                }
                None => out.push((String::new(), line.trim().to_string())),
            },
        }
    }
    out
}

/// The only relative links the board keeps: to the reader.
fn board_relative(u: &str) -> Option<Cow<'_, str>> {
    u.starts_with(READER).then_some(Cow::Borrowed(u))
}

/// A document keeps its own anchors, reader links and raw-file links.
fn doc_relative(u: &str) -> Option<Cow<'_, str>> {
    let ok = u.starts_with('#') || u.starts_with(READER) || u.starts_with(&format!("{RAW}/"));
    ok.then_some(Cow::Borrowed(u))
}

fn doc_sanitizer() -> &'static ammonia::Builder<'static> {
    static CLEAN: OnceLock<ammonia::Builder<'static>> = OnceLock::new();
    CLEAN.get_or_init(|| {
        let mut b = ammonia::Builder::default();
        b.url_schemes(["http", "https", "mailto"].into())
            .url_relative(ammonia::UrlRelative::Custom(Box::new(doc_relative)))
            .add_generic_attributes(["id"])
            .id_prefix(Some(ID_PREFIX))
            .add_tag_attributes("code", ["class"])
            .add_tag_attributes("div", ["class"])
            .add_tag_attributes("sup", ["class"])
            .add_tag_attributes("blockquote", ["class"])
            .add_tag_attributes("img", ["width", "height"])
            .attribute_filter(|_el, attr, value| match attr {
                "href" if value.starts_with('#') && !value.starts_with(&format!("#{ID_PREFIX}")) => {
                    Some(format!("#{ID_PREFIX}{}", &value[1..]).into())
                }
                "class" => {
                    let kept: Vec<&str> = value
                        .split_whitespace()
                        .filter(|c| ["language-", "footnote-", "markdown-alert"].iter().any(|p| c.starts_with(p)))
                        .collect();
                    (!kept.is_empty()).then(|| kept.join(" ").into())
                }
                _ => Some(value.into()),
            })
            .link_rel(Some("noopener noreferrer"));
        b
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOC: &str = "---\ntitle: Expiry alerts\ntags:\n  - email\n  - jobs\n---\n\n# Plan\n\n## Plan\n\n\
        | a | b |\n|---|---|\n| 1 | 2 |\n\n- [x] done\n- [ ] next\n\nSee[^n] and [the design](../design.md#flow), \
        [top](#plan), [site](https://example.com), [raw](data.bin).\n\n![chart](img/chart.png)\n\n\
        ![remote](https://example.com/x.png)\n\n```mermaid\ngraph TD; A-->B\n```\n\n```rust\nfn main() {}\n```\n\n\
        <script>alert(1)</script><img src=x onerror=alert(1)><div id=api class=\"toast\">x</div>\n\n\
        > [!NOTE]\n> careful\n\n[^n]: the note.\n";

    #[test]
    fn a_document_renders_gfm_with_anchors_a_toc_and_its_front_matter() {
        let r = render_doc(DOC, Path::new("/w/repo/docs"));
        let h = &r.html;
        assert!(h.contains("<table>") && h.contains("<td>1</td>"), "{h}");
        assert!(h.contains("☑ done") && h.contains("☐ next"), "{h}");
        assert!(h.contains(r#"<h1 id="doc-plan">"#) && h.contains(r#"<h2 id="doc-plan-1">"#), "{h}");
        let ids: Vec<&str> = r.toc.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["doc-plan", "doc-plan-1"]);
        assert_eq!(
            r.front_matter,
            vec![("title".into(), "Expiry alerts".into()), ("tags".into(), "email, jobs".into())]
        );
        assert!(!h.contains("Expiry alerts"), "front matter stays out of the body: {h}");
        assert!(h.contains(r#"class="language-mermaid""#) && h.contains(r#"class="language-rust""#), "{h}");
        assert!(h.contains(r#"class="footnote-reference""#) && h.contains(r##"href="#doc-n""##), "{h}");
        assert!(h.contains(r#"id="doc-n""#), "{h}");
        assert!(h.contains(r#"class="markdown-alert-note""#), "{h}");
    }

    #[cfg(unix)] // Unix absolute paths as doc links
    #[test]
    fn a_documents_links_open_in_the_reader_and_its_images_load_raw() {
        let h = render_doc(DOC, Path::new("/w/repo/docs")).html;
        assert!(h.contains(r##"href="/docs?path=/w/repo/design.md#doc-flow""##), "{h}");
        assert!(h.contains(r##"href="#doc-plan""##) && h.contains(r#"href="https://example.com""#), "{h}");
        assert!(h.contains(r#"href="/api/docs/file/w/repo/docs/data.bin""#), "{h}");
        assert!(h.contains(r#"<img src="/api/docs/file/w/repo/docs/img/chart.png" alt="chart""#), "{h}");
        assert!(h.contains(r#"href="https://example.com/x.png""#) && !h.contains(r#"src="https://"#), "{h}");
    }

    #[test]
    fn a_document_is_sanitised() {
        let r = render_doc(include_str!("testdata/xss.md"), Path::new("/w"));
        let lower = r.html.to_ascii_lowercase();
        for bad in ["<script", "<iframe", "<object", "<embed", "<style", "<form", "<input", "<svg", "<meta", "<base"] {
            assert!(!lower.contains(bad), "{bad} survived:\n{}", r.html);
        }
        for bad in [" on", "srcdoc", "style="] {
            assert!(!lower.contains(bad), "{bad} survived:\n{}", r.html);
        }
        let safe = ["https://", "http://", "#doc-", READER, "/api/docs/file/"];
        for attr in [" href=\"", " src=\""] {
            for (i, _) in lower.match_indices(attr) {
                let url = &r.html[i + attr.len()..];
                assert!(safe.iter().any(|p| url.starts_with(p)), "unsafe url {attr}{url:.40}");
            }
        }
        let h = render_doc(DOC, Path::new("/w")).html;
        assert!(h.contains(r#"<div id="doc-api">x</div>"#), "ids are prefixed and unknown classes dropped: {h}");
    }

    #[cfg(unix)] // Unix absolute paths as doc links
    #[test]
    fn a_doc_path_in_a_body_links_to_the_reader() {
        let html = render("Read `/w/briefs/plan.md` and [this](/w/x.md) or `not/abs.md` or `/w/tool.exe`.");
        assert!(html.contains(r#"<a href="/docs?path=/w/briefs/plan.md" target="_blank" rel="noopener noreferrer nofollow"><code>/w/briefs/plan.md</code></a>"#), "{html}");
        assert!(html.contains("<code>not/abs.md</code>") && html.contains("<code>/w/tool.exe</code>"), "{html}");
        assert!(html.contains(r#"href="/docs?path=/w/x.md""#) && !html.contains("href=\"/w/"), "{html}");
    }

    const PLAN: &str = "| Key | Title |\n|---|---|\n| scope | The scope and coverage map |\n\
        | pilot | One flow proves the boundary |\n| access | Access controls have evidence |\n\n\
        Forecast: likely 10 working days.\n";

    #[test]
    fn a_plan_table_renders_as_a_table_in_its_own_scroll_box() {
        let h = render(PLAN);
        assert!(h.contains(r#"<div class="md-table"><table>"#) && h.contains("</table></div>"), "{h}");
        assert!(h.contains("<th>Key</th>") && h.contains("<td>pilot</td>"), "{h}");
        assert!(!h.contains("|---|"), "{h}");
        let text = render("a `<table>` and <div class=\"md-table\">x</div>");
        assert!(!text.contains(r#"<div class="md-table">"#) && text.contains("&lt;table&gt;"), "{text}");
    }

    #[test]
    fn a_single_line_break_is_kept() {
        let h = render("Forecast: likely 6 days\n  phase p1: likely 3\nwarn overload");
        assert_eq!(h.matches("<br").count(), 2, "{h}");
    }

    #[test]
    fn a_preview_ends_at_a_block_or_a_table_row_never_inside_one() {
        assert_eq!(cut(PLAN, 1000), None);
        assert_eq!(cut("one\n\ntwo\n\nthree", 12), Some("one\n\ntwo"));
        let rows = cut(PLAN, 70).unwrap();
        assert_eq!(rows, "| Key | Title |\n|---|---|\n| scope | The scope and coverage map |");
        let h = render(rows);
        assert!(h.contains("<td>scope</td>") && h.ends_with("</table></div>"), "{h}");
        assert_eq!(cut(PLAN, 5).unwrap().lines().count(), 3, "the head and one row at least");
        assert_eq!(cut(PLAN, 150).unwrap(), PLAN.split("\n\n").next().unwrap(), "the whole table, not the forecast");
        assert_eq!(cut("- a\n- b\n- c\n", 4), Some("- a"));
        let long = "word ".repeat(50);
        assert_eq!(cut(&format!("{long}\n\nnext"), 20), Some(long.trim_end()), "a long first paragraph stays whole");
    }

    #[test]
    fn preview_fixture() {
        let req: crate::domain::input::PreviewRequest =
            serde_json::from_str(include_str!("../../fixtures/api/preview-request.json")).unwrap();
        let want: crate::domain::input::Preview =
            serde_json::from_str(include_str!("../../fixtures/api/preview.json")).unwrap();
        assert_eq!(render(&req.body_md), want.html);
    }

    #[test]
    fn xss_fixture_is_sanitised() {
        let html = render(include_str!("testdata/xss.md"));
        let lower = html.to_ascii_lowercase();
        let tags = ["<script", "<iframe", "<object", "<embed", "<style", "<form", "<input", "<svg", "<meta", "<base"];
        let attrs = [" on", "srcdoc", "style="];
        for bad in tags.iter().chain(&attrs) {
            assert!(!lower.contains(bad), "{bad} survived:\n{html}");
        }
        for attr in [" href=\"", " src=\""] {
            for (i, _) in lower.match_indices(attr) {
                let url = &lower[i + attr.len()..];
                assert!(url.starts_with("https://") || url.starts_with("http://"), "unsafe url {attr}{url:.40}");
            }
        }
        assert!(html.contains("<strong>still rendered</strong>"), "{html}");
        let ok = html.lines().find(|l| l.contains("https://example.com/ok")).unwrap();
        assert!(ok.contains(r#"target="_blank""#) && ok.contains(r#"rel="noopener noreferrer nofollow""#), "{ok}");
    }

    #[test]
    fn plain_text_keeps_the_line_breaks_and_drops_the_marks() {
        let md = "Hello,\n\nWe have **a few** questions.\nSee [the KB](https://kb.example/x).\n\n\
                  1. **Which `idn_script`?** For Hindi.\n2. Is KYC needed?\n   - for .in\n   - for .bharat\n\n\
                  ## Steps\n\n```\nloom health\nloom ui\n```\n\n- [x] done\n\nThank you.";
        assert_eq!(
            plain(md),
            "Hello,\n\nWe have a few questions.\nSee the KB (https://kb.example/x).\n\n\
             1. Which idn_script? For Hindi.\n2. Is KYC needed?\n   - for .in\n   - for .bharat\n\n\
             Steps\n\nloom health\nloom ui\n\n- [x] done\n\nThank you."
        );
        assert_eq!(plain("<https://a.example>"), "https://a.example");
        assert_eq!(plain("3. three\n4. four"), "3. three\n4. four");
        assert_eq!(plain("a\n\n\n\nb"), "a\n\nb");
    }

    #[test]
    fn task_lists_render_their_boxes_as_glyphs() {
        let html = render("- [x] window\n- [ ] copy");
        assert!(html.contains("<li>☑ window</li>") && html.contains("<li>☐ copy</li>"), "{html}");
        assert!(!html.contains("<input"), "{html}");
    }

    #[cfg(unix)] // Unix absolute paths as doc links
    #[test]
    fn a_local_screenshot_shows_inline_and_a_bare_report_path_opens_in_the_reader() {
        let html = render("See `/Users/me/shots/now.png` and the report /Users/me/reports/audit.md.");
        assert!(html.contains(r#"<img src="/api/docs/file/Users/me/shots/now.png" alt="now.png""#), "{html}");
        assert!(html.contains(r#"<a href="/docs?path=/Users/me/reports/audit.md""#), "{html}");
        assert!(html.contains(">/Users/me/reports/audit.md</a>."), "{html}");
        // An author's own image never renders, nor can text forge loom's marker.
        let forged = render("\u{E000}0\u{E001} <img src=\"/api/docs/file/x.png\">");
        assert!(!forged.contains("<img"), "{forged}");
        // Review S9: nor can an entity the sanitiser decodes, in text or inside an attribute, next to a real image.
        let shot = "`/Users/me/shots/now.png`";
        for md in [
            format!("{shot} <a title=\"&#xE000;0&#xE001;\" href=\"https://x.io\">t</a>"),
            format!("{shot} [t](https://x.io \"&#xE000;0&#xE001;\") &#xE000;0&#xE001;"),
        ] {
            let html = render(&md);
            assert_eq!(html.matches("<img").count(), 1, "{html}");
            assert!(!html.contains(['\u{E000}', '\u{E001}']), "{html}");
            assert!(!html.contains("title=\"<"), "{html}");
        }
        assert!(render("a [link /Users/me/a.md](https://x.io) stays").contains("link /Users/me/a.md</a>"));
    }

    #[test]
    fn images_become_links_that_open_in_a_new_tab() {
        let html =
            render("![the screenshot](https://example.com/shot.png)\n\n<img src=\"https://example.com/raw.png\">");
        assert!(!html.contains("<img"), "{html}");
        assert!(
            html.contains(r#"href="https://example.com/shot.png""#) && html.contains(">the screenshot</a>"),
            "{html}"
        );
        assert!(html.contains(r#"target="_blank""#) && html.contains("noopener"), "{html}");
    }
}
