use std::sync::OnceLock;

use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd, html};

/// Markdown agents and the owner write, as HTML that is safe to insert: one renderer for the whole board.
pub fn render(md: &str) -> String {
    // The CSP blocks remote images, so an image renders as a link to it. A task list item's box is a glyph, so no
    // form input ever reaches the page.
    let opts = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let parser = Parser::new_ext(md, opts).map(|e| match e {
        Event::TaskListMarker(done) => Event::Text(if done { "☑ " } else { "☐ " }.into()),
        Event::Start(Tag::Image { link_type, dest_url, title, id }) => {
            Event::Start(Tag::Link { link_type, dest_url, title, id })
        }
        Event::End(TagEnd::Image) => Event::End(TagEnd::Link),
        e => e,
    });
    let mut raw = String::with_capacity(md.len() * 3 / 2);
    html::push_html(&mut raw, parser);
    let clean = sanitizer().clean(&raw).to_string();
    clean.trim_end().to_string()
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
            .url_relative(ammonia::UrlRelative::Deny)
            .rm_tags(["img"])
            .link_rel(Some("noopener noreferrer nofollow"))
            .set_tag_attribute_value("a", "target", "_blank");
        b
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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
