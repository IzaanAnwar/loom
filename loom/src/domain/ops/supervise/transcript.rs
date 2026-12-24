//! A subagent's last tool call as its transcript records it: when it was made, and whether it was the hand-back
//! that ends the run.

use std::io::{Read, Seek, SeekFrom};

use serde_json::Value;

use crate::clock::Ts;

/// How much of a transcript's end is read: enough for its last calls, small enough to read on every sweep.
const TAIL: u64 = 256 * 1024;
const HANDBACK: &str = "SubagentHandback";

#[derive(Clone, Debug, PartialEq)]
pub struct LastCall {
    pub at: Ts,
    pub handback: bool,
}

/// The newest tool call in the transcript at `path`, or `None` when it can't be read or holds none in its tail.
pub fn last_call(path: &str) -> Option<LastCall> {
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    f.seek(SeekFrom::Start(len.saturating_sub(TAIL))).ok()?;
    let mut buf = Vec::new();
    f.read_to_end(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf);
    text.lines().rev().filter(|l| l.contains("\"tool_use\"")).find_map(call_in)
}

fn call_in(line: &str) -> Option<LastCall> {
    let v: Value = serde_json::from_str(line).ok()?;
    let content = v.pointer("/message/content")?.as_array()?;
    let call = content.iter().rev().find(|c| c.get("type").and_then(Value::as_str) == Some("tool_use"))?;
    let name = call.get("name")?.as_str()?;
    let at = v.get("timestamp")?.as_str()?.parse().ok()?;
    Some(LastCall { at, handback: name.ends_with(HANDBACK) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(name: &str, at: &str) -> String {
        serde_json::json!({
            "type": "assistant",
            "timestamp": at,
            "message": {"content": [{"type": "text", "text": "ok"}, {"type": "tool_use", "name": name, "input": {}}]},
        })
        .to_string()
    }

    /// The newest tool call wins, a later tool result is not one, and a hand-back is told apart.
    #[test]
    fn the_newest_call_and_whether_it_hands_back() {
        let dir = std::env::temp_dir().join(format!("loom-transcript-tail-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("agent.jsonl");
        let result = r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"x"}]}}"#;
        let text = [
            "partial line".to_string(),
            line("Bash", "2026-12-24T01:00:00Z"),
            line("SubagentHandback", "2026-12-24T01:10:00Z"),
            result.to_string(),
        ]
        .join("\n");
        std::fs::write(&path, &text).unwrap();
        let last = last_call(path.to_str().unwrap()).unwrap();
        assert_eq!(last, LastCall { at: "2026-12-24T01:10:00Z".parse().unwrap(), handback: true });
        std::fs::write(&path, [text, line("Read", "2026-12-24T01:20:00Z")].join("\n")).unwrap();
        let resumed = last_call(path.to_str().unwrap()).unwrap();
        assert!(!resumed.handback, "a call after the hand-back means it was resumed");
        assert_eq!(last_call(dir.join("none.jsonl").to_str().unwrap()), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
