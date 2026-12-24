//! The no-self-limits check replayed on real Claude Code transcripts, read-only: every stop and hand-back is judged
//! as the hook would judge it, with an empty proof ledger and no guard events (old sessions have none). Ignored;
//! run it by hand:
//!
//! `LOOM_REPLAY_DIRS=<projects dir>[:<projects dir>…] LOOM_REPLAY_OUT=<file> cargo test --test limit_replay --
//! --ignored --nocapture`
//!
//! Each `projects` dir holds one folder per project with `<session>.jsonl` and `<session>/subagents/agent-*.jsonl`.
//! Optional: `LOOM_REPLAY_CUTOFF` (an RFC 3339 time; lines after it are left out), `LOOM_REPLAY_MAINS` (how many
//! main transcripts, newest first, default 60), `LOOM_REPLAY_SKIP` and `LOOM_REPLAY_TAKE` (which subagent
//! transcripts, newest first, default all). The out file starts with the counts, then one line per challenge: kind,
//! file, line, claim and the message it came from.

use std::path::{Path, PathBuf};

use loom::cli::transcript::turn_of;
use loom::domain::ops::principles::claims::same_claim;
use loom::domain::ops::principles::{limit_claims, shown};
use serde_json::Value;

/// How far back the hook reads a turn.
const TAIL: usize = 2 * 1024 * 1024;

fn var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

/// The transcripts under `dirs`, newest first: main ones, or with `sub` the subagents'.
fn transcripts(dirs: &[PathBuf], sub: bool) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for project in dirs.iter().filter_map(|d| std::fs::read_dir(d).ok()).flatten().flatten() {
        let Ok(entries) = std::fs::read_dir(project.path()) else { continue };
        for e in entries.flatten().map(|e| e.path()) {
            if !sub && e.extension().is_some_and(|x| x == "jsonl") {
                out.push(e);
            } else if sub && e.is_dir() {
                let agents = std::fs::read_dir(e.join("subagents")).into_iter().flatten().flatten().map(|f| f.path());
                out.extend(agents.filter(|f| {
                    let n = f.file_name().unwrap_or_default().to_string_lossy();
                    n.starts_with("agent-") && n.ends_with(".jsonl")
                }));
            }
        }
    }
    let mut dated: Vec<_> =
        out.into_iter().filter_map(|f| std::fs::metadata(&f).and_then(|m| m.modified()).ok().map(|m| (m, f))).collect();
    dated.sort();
    dated.into_iter().rev().map(|(_, f)| f).collect()
}

/// The transcript's lines up to the cutoff.
fn lines_of(path: &Path, cutoff: Option<&str>) -> Vec<String> {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let mut out = Vec::new();
    for l in text.lines() {
        let ts = serde_json::from_str::<Value>(l).ok().and_then(|v| v["timestamp"].as_str().map(str::to_string));
        if let (Some(ts), Some(cut)) = (ts, cutoff)
            && ts.as_str() > cut
        {
            break;
        }
        out.push(l.to_string());
    }
    out
}

/// The lines before `end` that fit in the hook's tail read.
fn tail(lines: &[String], end: usize) -> &[String] {
    let mut size = 0;
    let mut start = end;
    while start > 0 && size + lines[start - 1].len() < TAIL {
        start -= 1;
        size += lines[start].len() + 1;
    }
    &lines[start..end]
}

/// A real prompt, as the turn reader counts one.
fn is_prompt(v: &Value) -> bool {
    if v["type"] != "user" || v["isMeta"] == true {
        return false;
    }
    let said = match v.pointer("/message/content") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(parts)) if !parts.iter().any(|p| p["type"] == "tool_result") => {
            parts.iter().filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join("\n")
        }
        _ => return false,
    };
    let said = said.trim_start();
    ![
        "Stop hook feedback",
        "SubagentStop hook feedback",
        "<task-notification>",
        "[SYSTEM NOTIFICATION",
        "<system-reminder>",
    ]
    .iter()
    .any(|m| said.starts_with(m))
}

/// An assistant line's text parts, and whether it made a call.
fn text_of(v: &Value) -> (Vec<String>, bool) {
    let mut text = Vec::new();
    let mut call = false;
    if v["type"] == "assistant"
        && let Some(Value::Array(parts)) = v.pointer("/message/content")
    {
        for p in parts {
            match p["type"].as_str() {
                Some("text") => text.extend(p["text"].as_str().map(str::to_string)),
                Some("tool_use") => call = true,
                _ => {}
            }
        }
    }
    (text, call)
}

/// What the hook would challenge in `message` at a stop after `lines`, a claim once per session.
fn judge(message: &str, lines: &[String], asked: &mut Vec<String>) -> Vec<String> {
    let claims = limit_claims(message);
    if claims.is_empty() {
        return Vec::new();
    }
    let t = turn_of(lines.iter().map(String::as_str));
    let mut open = Vec::new();
    for c in claims {
        if asked.iter().any(|q| same_claim(q, &c)) {
            continue;
        }
        if shown(&c, message, &t.attempts, &t.attempts, &t.prompts, &[]).is_none() {
            asked.push(c.clone());
            open.push(c);
        }
    }
    open
}

#[derive(Default)]
struct Tally {
    stops: usize,
    challenged: usize,
    claims: usize,
    lines: String,
}

impl Tally {
    fn add(&mut self, kind: &str, file: &Path, at: usize, message: &str, open: &[String]) {
        self.stops += 1;
        self.challenged += usize::from(!open.is_empty());
        self.claims += open.len();
        let flat: String = message.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(1200).collect();
        for c in open {
            self.lines.push_str(&format!("{kind}\t{}\t{at}\t{c}\t{flat}\n", file.display()));
        }
    }

    fn line(&self, name: &str) -> String {
        let pct = 100.0 * self.challenged as f64 / self.stops.max(1) as f64;
        format!("{name}: {} of {} stops challenged ({pct:.2}%), {} claims\n", self.challenged, self.stops, self.claims)
    }
}

#[test]
#[ignore]
fn replay() {
    let (Some(dirs), Some(out)) = (var("LOOM_REPLAY_DIRS"), var("LOOM_REPLAY_OUT")) else {
        panic!("set LOOM_REPLAY_DIRS and LOOM_REPLAY_OUT");
    };
    let dirs: Vec<PathBuf> = dirs.split(':').map(PathBuf::from).collect();
    let cutoff = var("LOOM_REPLAY_CUTOFF");
    let num = |name: &str, default: usize| var(name).and_then(|v| v.parse().ok()).unwrap_or(default);

    let mut mains = Tally::default();
    for f in transcripts(&dirs, false).into_iter().take(num("LOOM_REPLAY_MAINS", 60)) {
        let lines = lines_of(&f, cutoff.as_deref());
        let mut asked = Vec::new();
        let mut last: Vec<String> = Vec::new();
        let mut stop = |end: usize, last: &mut Vec<String>, t: &mut Tally| {
            if !last.is_empty() {
                let message = last.join("\n");
                let open = judge(&message, tail(&lines, end), &mut asked);
                t.add("MAIN", &f, end, &message, &open);
            }
            last.clear();
        };
        for (i, l) in lines.iter().enumerate() {
            let Ok(v) = serde_json::from_str::<Value>(l) else { continue };
            if is_prompt(&v) {
                stop(i, &mut last, &mut mains);
                continue;
            }
            let (text, call) = text_of(&v);
            if call {
                last.clear();
            }
            last.extend(text);
        }
        stop(lines.len(), &mut last, &mut mains);
    }

    let mut backs = Tally::default();
    let subs = transcripts(&dirs, true);
    for f in subs.into_iter().skip(num("LOOM_REPLAY_SKIP", 0)).take(num("LOOM_REPLAY_TAKE", usize::MAX)) {
        let lines = lines_of(&f, cutoff.as_deref());
        let mut back: Option<(usize, String)> = None;
        for (i, l) in lines.iter().enumerate() {
            let Ok(v) = serde_json::from_str::<Value>(l) else { continue };
            for p in v.pointer("/message/content").and_then(Value::as_array).into_iter().flatten() {
                if p["name"] == "SubagentHandback"
                    && let Some(m) = p.pointer("/input/message").and_then(Value::as_str)
                {
                    back = Some((i, m.to_string()));
                }
            }
        }
        if let Some((at, message)) = back {
            let open = judge(&message, tail(&lines, at), &mut Vec::new());
            backs.add("BACK", &f, at, &message, &open);
        }
    }

    let all = Tally {
        stops: mains.stops + backs.stops,
        challenged: mains.challenged + backs.challenged,
        claims: mains.claims + backs.claims,
        lines: String::new(),
    };
    let summary = format!("{}{}{}", backs.line("hand-backs"), mains.line("main stops"), all.line("combined"));
    std::fs::write(&out, format!("{summary}{}{}", backs.lines, mains.lines)).unwrap();
    println!("{summary}");
}
