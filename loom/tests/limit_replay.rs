//! The no-self-limits check replayed on real Claude Code transcripts, read-only: each subagent's last hand-back is
//! judged as the hook would judge it, with an empty proof ledger and no guard events (old sessions have none). Main
//! stops are not checked, so they are not replayed. Owner asks come from `LOOM_REPLAY_ASKS`, the JSON of a read-only
//! `loom db query --json` with columns `session`, `at`, `closed` (when it stopped being open: answered, else
//! closed) and `text`; an ask counts for its session while it was open at the hand-back, as the hook counts only open
//! asks. Ignored; run it by hand:
//!
//! `LOOM_REPLAY_DIRS=<projects dir>[:<projects dir>…] LOOM_REPLAY_OUT=<file> cargo test --test limit_replay --
//! --ignored --nocapture`
//!
//! Each `projects` dir holds one folder per project with `<session>/subagents/agent-*.jsonl`. Optional:
//! `LOOM_REPLAY_CUTOFF` (an RFC 3339 time; lines after it are left out), `LOOM_REPLAY_SKIP` and `LOOM_REPLAY_TAKE`
//! (which subagent transcripts, newest first, default all). The out file starts with the counts, then one line per
//! challenge: file, line, claim and the hand-back it came from. `<out>.passed` lists the claims a quoted error
//! (`quoted`), an instruction (`told`) or an owner ask (`ask`) let through, with what let each through.

use std::path::{Path, PathBuf};

use loom::cli::transcript::turn_of;
use loom::domain::ops::principles::claims::same_claim;
use loom::domain::ops::principles::{Shown, limit_claims, shown};
use serde_json::Value;

/// How far back the hook reads a turn.
const TAIL: usize = 2 * 1024 * 1024;

fn var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

/// The subagent transcripts under `dirs`, newest first.
fn transcripts(dirs: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for project in dirs.iter().filter_map(|d| std::fs::read_dir(d).ok()).flatten().flatten() {
        let Ok(entries) = std::fs::read_dir(project.path()) else { continue };
        for e in entries.flatten().map(|e| e.path()).filter(|e| e.is_dir()) {
            let agents = std::fs::read_dir(e.join("subagents")).into_iter().flatten().flatten().map(|f| f.path());
            out.extend(agents.filter(|f| {
                let n = f.file_name().unwrap_or_default().to_string_lossy();
                n.starts_with("agent-") && n.ends_with(".jsonl")
            }));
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

/// An owner ask from the asks file.
struct Ask {
    session: String,
    at: String,
    closed: String,
    text: String,
}

fn asks() -> Vec<Ask> {
    let Some(path) = var("LOOM_REPLAY_ASKS") else { return Vec::new() };
    let v: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let s = |r: &Value, k: &str| r[k].as_str().unwrap_or_default().to_string();
    let rows = v["rows"].as_array().into_iter().flatten();
    rows.map(|r| Ask { session: s(r, "session"), at: s(r, "at"), closed: s(r, "closed"), text: s(r, "text") }).collect()
}

/// The asks of `session` open at the time of the last line before `end` that has one.
fn open_asks(all: &[Ask], session: &str, lines: &[String], end: usize) -> Vec<String> {
    let time = lines[..end]
        .iter()
        .rev()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .find_map(|v| v["timestamp"].as_str().map(str::to_string))
        .unwrap_or_default();
    let open = |a: &Ask| a.session == session && a.at <= time && (a.closed.is_empty() || a.closed > time);
    all.iter().filter(|a| open(a)).map(|a| a.text.clone()).collect()
}

/// What the hook would challenge in a hand-back `message` after `lines`, and the claims a quoted error, an
/// instruction or an owner ask let through, each as `quoted|told|ask <tab> claim <tab> what let it through`.
fn judge(message: &str, lines: &[String], owned: &[String]) -> (Vec<String>, Vec<String>) {
    let t = turn_of(lines.iter().map(String::as_str));
    let (mut open, mut passed): (Vec<String>, Vec<String>) = (Vec::new(), Vec::new());
    for c in limit_claims(message) {
        if open.iter().any(|q| same_claim(q, &c)) {
            continue;
        }
        match shown(&c, message, &t.attempts, &t.attempts, &t.prompts, &[], owned) {
            None => open.push(c),
            Some(Shown::Quoted(q)) => passed.push(format!("quoted\t{c}\t{q}")),
            Some(Shown::Told(s)) => {
                passed.push(format!("told\t{c}\t{}", s.split_whitespace().collect::<Vec<_>>().join(" ")))
            }
            Some(Shown::Recorded(s)) => passed.push(format!("ask\t{c}\t{s}")),
            Some(_) => {}
        }
    }
    (open, passed)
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
    let owned = asks();

    let (mut backs, mut challenged, mut claims, mut lines_out, mut passed_out) =
        (0, 0, 0, String::new(), String::new());
    let subs = transcripts(&dirs);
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
        let Some((end, message)) = back else { continue };
        // A subagent's transcript sits in `<session>/subagents/`: its asks are its session's.
        let parent = f.parent().and_then(Path::parent).and_then(Path::file_name).unwrap_or_default();
        let (open, passed) =
            judge(&message, tail(&lines, end), &open_asks(&owned, &parent.to_string_lossy(), &lines, end));
        for p in passed {
            passed_out.push_str(&format!("{}\t{end}\t{p}\n", f.display()));
        }
        backs += 1;
        challenged += usize::from(!open.is_empty());
        claims += open.len();
        let flat: String = message.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(1200).collect();
        for c in open {
            lines_out.push_str(&format!("{}\t{end}\t{c}\t{flat}\n", f.display()));
        }
    }
    let pct = 100.0 * challenged as f64 / backs.max(1) as f64;
    let summary = format!("hand-backs: {challenged} of {backs} challenged ({pct:.2}%), {claims} claims\n");
    std::fs::write(&out, format!("{summary}{lines_out}")).unwrap();
    std::fs::write(format!("{out}.passed"), passed_out).unwrap();
    println!("{summary}");
}
