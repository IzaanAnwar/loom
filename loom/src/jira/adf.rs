//! The loom-owned block inside an issue's description (Atlassian Document Format): plain paragraphs between two
//! marker paragraphs. Everything outside the markers is the issue's own and is kept as it is.

use serde_json::{Value, json};

const START: &str = "— loom: ";
const START_TAIL: &str = " (written by loom; edits here are replaced) —";
pub const END: &str = "— end of loom block —";

fn paragraph(text: &str) -> Value {
    if text.is_empty() {
        return json!({"type": "paragraph", "content": []});
    }
    json!({"type": "paragraph", "content": [{"type": "text", "text": text}]})
}

/// The text of a node and everything under it; a mention reads as its `@name`.
pub fn text_of(node: &Value) -> String {
    let mut out = String::new();
    walk(node, &mut out);
    out
}

fn walk(node: &Value, out: &mut String) {
    match node.get("type").and_then(Value::as_str) {
        Some("text") => out.push_str(node.get("text").and_then(Value::as_str).unwrap_or_default()),
        Some("mention") => out.push_str(node.pointer("/attrs/text").and_then(Value::as_str).unwrap_or_default()),
        Some("inlineCard") => out.push_str(node.pointer("/attrs/url").and_then(Value::as_str).unwrap_or_default()),
        Some("hardBreak") => out.push('\n'),
        _ => {}
    }
    if let Some(kids) = node.get("content").and_then(Value::as_array) {
        let blocks = matches!(node.get("type").and_then(Value::as_str), Some("doc" | "bulletList" | "orderedList"));
        for (i, k) in kids.iter().enumerate() {
            if blocks && i > 0 {
                out.push('\n');
            }
            walk(k, out);
        }
    }
}

/// The text of an ADF value, or of a plain string (older issues and comments).
pub fn plain(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        v => text_of(v),
    }
}

fn top(desc: Option<&Value>) -> Vec<Value> {
    match desc {
        Some(Value::Object(_)) => {
            desc.and_then(|d| d.get("content")).and_then(Value::as_array).cloned().unwrap_or_default()
        }
        Some(Value::String(s)) if !s.is_empty() => s.split('\n').map(paragraph).collect(),
        _ => Vec::new(),
    }
}

fn is_start(node: &Value) -> bool {
    node.get("type").and_then(Value::as_str) == Some("paragraph") && text_of(node).starts_with(START)
}

fn is_end(node: &Value) -> bool {
    node.get("type").and_then(Value::as_str) == Some("paragraph") && text_of(node) == END
}

/// Where the block sits among the description's top-level nodes: start and end, inclusive.
fn span(nodes: &[Value]) -> Option<(usize, usize)> {
    let s = nodes.iter().position(is_start)?;
    let e = nodes[s..].iter().position(is_end)? + s;
    Some((s, e))
}

/// The block's lines as they stand in Jira, the markers included; None when it has none.
pub fn block_lines(desc: Option<&Value>) -> Option<Vec<String>> {
    let nodes = top(desc);
    let (s, e) = span(&nodes)?;
    Some(nodes[s..=e].iter().map(text_of).collect())
}

/// The block for `work_id` with `lines`, markers included, as its text lines.
pub fn lines_with_markers(work_id: &str, lines: &[String]) -> Vec<String> {
    let mut out = vec![format!("{START}{work_id}{START_TAIL}")];
    out.extend(lines.iter().cloned());
    out.push(END.to_string());
    out
}

/// The human section's lines (`jira::about`) as ADF nodes: `## ` a heading, consecutive `- ` lines a bullet list.
fn about_nodes(lines: &[String]) -> Vec<Value> {
    let mut nodes: Vec<Value> = Vec::new();
    for l in lines {
        if let Some(h) = l.strip_prefix("## ") {
            nodes.push(json!({"type": "heading", "attrs": {"level": 3}, "content": [{"type": "text", "text": h}]}));
        } else if let Some(item) = l.strip_prefix("- ") {
            let li = json!({"type": "listItem", "content": [paragraph(item)]});
            match nodes.last_mut().filter(|n| n["type"] == "bulletList") {
                Some(list) => list["content"].as_array_mut().expect("a list's items").push(li),
                None => nodes.push(json!({"type": "bulletList", "content": [li]})),
            }
        } else {
            nodes.push(paragraph(l));
        }
    }
    nodes
}

/// A paragraph with nothing in it but blank text.
fn is_empty_paragraph(node: &Value) -> bool {
    node["type"] == "paragraph"
        && node.get("content").and_then(Value::as_array).is_none_or(|kids| {
            kids.iter().all(|k| k["type"] == "text" && k["text"].as_str().is_none_or(|t| t.trim().is_empty()))
        })
}

/// Each node's kind and text: what a reader sees, whatever attributes Jira adds when it stores a description.
fn shape(nodes: &[Value]) -> Vec<(String, String)> {
    nodes.iter().map(|n| (n["type"].as_str().unwrap_or_default().to_string(), text_of(n))).collect()
}

/// The description with `about` above its loom block, when it has nothing of its own (only the block, rules and
/// empty paragraphs), or once when all it has is exactly `replaces` (the section an earlier loom wrote, which `about`
/// now says more fully); None when it has anything else (text, a picture, a date, an emoji), which stays the card's.
pub fn with_about(desc: Option<&Value>, about: &[String], replaces: &[String]) -> Option<Value> {
    let nodes = top(desc);
    let span = span(&nodes);
    let own: Vec<Value> = nodes
        .iter()
        .enumerate()
        .filter(|(i, n)| {
            !span.is_some_and(|(s, e)| (s..=e).contains(i)) && n["type"] != "rule" && !is_empty_paragraph(n)
        })
        .map(|(_, n)| n.clone())
        .collect();
    let earlier = !replaces.is_empty() && replaces != about && shape(&own) == shape(&about_nodes(replaces));
    if (!own.is_empty() && !earlier) || about.is_empty() {
        return None;
    }
    let block: Vec<Value> = span.map(|(s, e)| nodes[s..=e].to_vec()).unwrap_or_default();
    let mut content = about_nodes(about);
    if !block.is_empty() {
        content.push(json!({"type": "rule"}));
        content.extend(block);
    }
    Some(json!({"type": "doc", "version": 1, "content": content}))
}

/// The description with its block replaced by `lines` (markers included), or the block appended after a rule.
pub fn splice(desc: Option<&Value>, lines: &[String]) -> Value {
    let mut nodes = top(desc);
    let block: Vec<Value> = lines.iter().map(|l| paragraph(l)).collect();
    match span(&nodes) {
        Some((s, e)) => {
            nodes.splice(s..=e, block);
        }
        None => {
            if !nodes.is_empty() {
                nodes.push(json!({"type": "rule"}));
            }
            nodes.extend(block);
        }
    }
    json!({"type": "doc", "version": 1, "content": nodes})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_block_is_replaced_and_the_rest_kept() {
        let own = json!({"type": "doc", "version": 1, "content": [
            {"type": "heading", "attrs": {"level": 2}, "content": [{"type": "text", "text": "Goal"}]},
            {"type": "paragraph", "content": [{"type": "text", "text": "Their words"}]}
        ]});
        let first = splice(Some(&own), &lines_with_markers("ENG-1", &["stage: building".into()]));
        assert_eq!(block_lines(Some(&first)).unwrap()[1], "stage: building");
        assert_eq!(text_of(&first.pointer("/content/1").unwrap().clone()), "Their words");
        let second = splice(Some(&first), &lines_with_markers("ENG-1", &["stage: on qa".into()]));
        let content = second["content"].as_array().unwrap();
        assert_eq!(content.len(), first["content"].as_array().unwrap().len(), "replaced in place, not appended");
        assert_eq!(block_lines(Some(&second)).unwrap()[1], "stage: on qa");
        assert_eq!(block_lines(Some(&own)), None);
        assert_eq!(block_lines(Some(&json!("plain text"))), None);
    }

    /// CER-511 F: a description with only the loom block gets the human section above it once; one with any text of
    /// its own is never touched.
    #[test]
    fn the_human_section_goes_only_where_there_is_no_text_of_their_own() {
        let about: Vec<String> =
            ["## Outcome", "Reminders arrive", "## Done when", "- one", "- two"].map(String::from).into();
        let block = lines_with_markers("ENG-1", &["Being built".into()]);
        let bare = splice(None, &block);
        let added = with_about(Some(&bare), &about, &[]).expect("a block-only card gets one");
        assert_eq!(added["content"][0]["type"], "heading");
        assert_eq!(added["content"][3]["content"].as_array().unwrap().len(), 2, "one list of two items");
        assert_eq!(block_lines(Some(&added)).unwrap(), block, "the block is kept as it was");
        assert_eq!(with_about(Some(&added), &about, &[]), None, "once");
        let theirs = json!({"type": "doc", "version": 1, "content": [
            {"type": "paragraph", "content": [{"type": "text", "text": "Their words"}]}]});
        assert_eq!(with_about(Some(&splice(Some(&theirs), &block)), &about, &[]), None, "their text stays theirs");
        let picture = json!({"type": "doc", "version": 1, "content": [
            {"type": "mediaSingle", "content": [{"type": "media", "attrs": {"id": "abc", "type": "file"}}]},
            {"type": "paragraph", "content": [{"type": "emoji", "attrs": {"shortName": ":tada:"}}]}]});
        assert_eq!(
            with_about(Some(&splice(Some(&picture), &block)), &about, &[]),
            None,
            "a pasted picture stays theirs"
        );
        let blank = json!({"type": "doc", "version": 1, "content": [{"type": "paragraph", "content": []},
            {"type": "paragraph", "content": [{"type": "text", "text": "  "}]}]});
        assert!(with_about(Some(&splice(Some(&blank), &block)), &about, &[]).is_some(), "blank lines are nothing");
        assert!(with_about(None, &about, &[]).is_some(), "a new card");
    }

    /// CER-511 H: a card holding exactly the bare section an earlier loom wrote gets the fuller one once; a section a
    /// person edited stays theirs.
    #[test]
    fn an_earlier_bare_section_is_replaced_once_and_an_edited_one_never() {
        let bare: Vec<String> = ["## Outcome", "Reminders arrive"].map(String::from).into();
        let full: Vec<String> =
            ["## Outcome", "Reminders arrive", "## Why", "Customers missed renewals."].map(String::from).into();
        let block = lines_with_markers("ENG-1", &["Being built".into()]);
        let written = splice(with_about(None, &bare, &[]).as_ref(), &block);
        let upgraded = with_about(Some(&written), &full, &bare).expect("replaced once");
        assert_eq!(text_of(&upgraded["content"][3]), "Customers missed renewals.");
        assert_eq!(block_lines(Some(&upgraded)).unwrap(), block);
        assert_eq!(with_about(Some(&upgraded), &full, &bare), None, "once");
        assert_eq!(with_about(Some(&written), &bare, &bare), None, "nothing fuller to say");
        let mut edited = written.clone();
        edited["content"][1]["content"][0]["text"] = "Reminders arrive, even offline".into();
        assert_eq!(with_about(Some(&edited), &full, &bare), None, "a person's edit stays");
        let mut added = written.clone();
        added["content"]
            .as_array_mut()
            .unwrap()
            .push(json!({"type": "paragraph", "content": [{"type": "text", "text": "Note"}]}));
        assert_eq!(with_about(Some(&added), &full, &bare), None, "a person's addition stays");
    }

    #[test]
    fn mentions_read_as_their_name() {
        let c = json!({"type": "doc", "content": [{"type": "paragraph", "content": [
            {"type": "mention", "attrs": {"text": "@Ana"}}, {"type": "text", "text": " and @Kaze, look"}]}]});
        assert_eq!(plain(&c), "@Ana and @Kaze, look");
    }
}
