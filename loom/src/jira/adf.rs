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

    #[test]
    fn mentions_read_as_their_name() {
        let c = json!({"type": "doc", "content": [{"type": "paragraph", "content": [
            {"type": "mention", "attrs": {"text": "@Ana"}}, {"type": "text", "text": " and @Kaze, look"}]}]});
        assert_eq!(plain(&c), "@Ana and @Kaze, look");
    }
}
