//! A subagent's last tool call as its transcript records it: when it was made, and whether it was the hand-back
//! that ends the run. Read only from a regular file under an agent's own transcript folders, at most `TAIL` bytes,
//! and never inside a write transaction.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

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

/// The folders agents keep their transcripts in: each `~/.claude*/projects` and `~/.codex*/sessions`, and those of
/// `CLAUDE_CONFIG_DIR` and `CODEX_HOME` when set.
pub fn roots() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from)
        && let Ok(entries) = std::fs::read_dir(&home)
    {
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with(".claude") {
                out.push(e.path().join("projects"));
            } else if name.starts_with(".codex") {
                out.push(e.path().join("sessions"));
            }
        }
    }
    for (var, sub) in [("CLAUDE_CONFIG_DIR", "projects"), ("CODEX_HOME", "sessions")] {
        if let Some(dir) = std::env::var_os(var).filter(|d| !d.is_empty()) {
            out.push(PathBuf::from(dir).join(sub));
        }
    }
    out
}

/// The newest tool call in the transcript at `path`, or `None` when it is outside `roots`, not a regular file,
/// unreadable, or holds no call in its tail.
pub fn last_call(path: &Path, roots: &[PathBuf]) -> Option<LastCall> {
    if !under(path, roots) {
        return None;
    }
    let tail = read_tail(path)?;
    String::from_utf8_lossy(&tail).lines().rev().filter(|l| l.contains("\"tool_use\"")).find_map(call_in)
}

fn under(path: &Path, roots: &[PathBuf]) -> bool {
    let Ok(real) = path.canonicalize() else { return false };
    roots.iter().filter_map(|r| r.canonicalize().ok()).any(|root| real.starts_with(root))
}

/// The last `TAIL` bytes of a regular file. The open never blocks (a FIFO), and the file is checked once open, so a
/// path swapped for something else is refused too.
fn read_tail(path: &Path) -> Option<Vec<u8>> {
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut opts, libc::O_NONBLOCK);
    let mut f = opts.open(path).ok()?;
    let meta = f.metadata().ok()?;
    if !meta.is_file() {
        return None;
    }
    tail(&mut f, meta.len())
}

/// At most `TAIL` bytes from `TAIL` before the end, even when the file grew after its length was taken.
fn tail(f: &mut (impl Read + Seek), len: u64) -> Option<Vec<u8>> {
    f.seek(SeekFrom::Start(len.saturating_sub(TAIL))).ok()?;
    let mut buf = Vec::new();
    f.take(TAIL).read_to_end(&mut buf).ok()?;
    Some(buf)
}

fn call_in(line: &str) -> Option<LastCall> {
    let v: Value = serde_json::from_str(line).ok()?;
    let content = v.pointer("/message/content")?.as_array()?;
    let call = content.iter().rev().find(|c| c.get("type").and_then(Value::as_str) == Some("tool_use"))?;
    let name = call.get("name")?.as_str()?;
    let at = v.get("timestamp")?.as_str()?.parse().ok()?;
    Some(LastCall { at, handback: name == HANDBACK })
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

    fn dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("loom-transcript-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The newest tool call wins, a later tool result is not one, and only the hand-back tool itself hands back.
    #[test]
    fn the_newest_call_and_whether_it_hands_back() {
        let dir = dir("tail");
        let roots = [dir.clone()];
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
        let last = last_call(&path, &roots).unwrap();
        assert_eq!(last, LastCall { at: "2026-12-24T01:10:00Z".parse().unwrap(), handback: true });
        std::fs::write(&path, [text.clone(), line("Read", "2026-12-24T01:20:00Z")].join("\n")).unwrap();
        assert!(!last_call(&path, &roots).unwrap().handback, "a call after the hand-back means it was resumed");
        std::fs::write(&path, [text, line("mcp__x__SubagentHandback", "2026-12-24T01:20:00Z")].join("\n")).unwrap();
        assert!(!last_call(&path, &roots).unwrap().handback, "a tool that only ends with the name");
        assert_eq!(last_call(&dir.join("none.jsonl"), &roots), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A transcript outside the agents' folders is never read, however it is reached.
    #[test]
    fn only_a_transcript_under_the_agents_folders_is_read() {
        let (inside, outside) = (dir("inside"), dir("outside"));
        let path = outside.join("agent.jsonl");
        std::fs::write(&path, line("Bash", "2026-12-24T01:00:00Z")).unwrap();
        assert_eq!(last_call(&path, std::slice::from_ref(&inside)), None);
        assert!(last_call(&path, std::slice::from_ref(&outside)).is_some());
        let dotted = inside.join("..").join(outside.file_name().unwrap()).join("agent.jsonl");
        assert_eq!(last_call(&dotted, std::slice::from_ref(&inside)), None, "`..` leaves the folder");
        #[cfg(unix)]
        {
            let link = inside.join("link.jsonl");
            std::os::unix::fs::symlink(&path, &link).unwrap();
            assert_eq!(last_call(&link, std::slice::from_ref(&inside)), None, "a link out of the folder");
        }
        let _ = std::fs::remove_dir_all(&inside);
        let _ = std::fs::remove_dir_all(&outside);
    }

    /// A FIFO or a device never blocks the read or fills memory: neither is a regular file.
    #[cfg(unix)]
    #[test]
    fn a_fifo_or_a_device_is_not_read() {
        let dir = dir("special");
        let fifo = dir.join("agent.jsonl");
        assert!(std::process::Command::new("mkfifo").arg(&fifo).status().unwrap().success());
        let roots = vec![dir.clone(), PathBuf::from("/dev")];
        let (done, finished) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let zero = Path::new("/dev/zero");
            let raw = (read_tail(&fifo), read_tail(zero));
            let _ = done.send((raw.0, raw.1, last_call(&fifo, &roots), last_call(zero, &roots)));
        });
        let read = finished.recv_timeout(std::time::Duration::from_secs(5)).expect("the read returned in time");
        assert_eq!(read, (None, None, None, None));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A file that grew after its length was taken still gives at most `TAIL` bytes.
    #[test]
    fn a_growing_file_gives_at_most_the_tail() {
        let mut grown = std::io::Cursor::new(vec![b'x'; 3 * TAIL as usize]);
        assert_eq!(tail(&mut grown, TAIL).unwrap().len(), TAIL as usize);
    }
}
