//! Codex's patch tool (`apply_patch`): its `*** Begin Patch` text read into one operation per file, and each applied
//! to the file's text the way the tool applies it (codex-rs `apply-patch`: a chunk's `@@ context` line found first,
//! its old lines then sought from there exactly, then ignoring trailing spaces, then surrounding spaces, then with
//! unicode punctuation folded; replacements placed in the original's lines and applied last to first), so a Codex
//! edit is judged on the file it would leave, like an edit tool's. A patch this can't read or apply is one the tool
//! would refuse too.

use serde_json::Value;

/// One file's part of a patch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    Add { path: String, text: String },
    Delete { path: String },
    Update { path: String, to: Option<String>, chunks: Vec<Chunk> },
}

/// One `@@` chunk: the line it is anchored after, the old run (context and removed lines) and the new one (context
/// and added lines), and whether it must end at the file's end.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Chunk {
    context: Option<String>,
    old: Vec<String>,
    new: Vec<String>,
    at_end: bool,
}

impl Op {
    pub fn path(&self) -> &str {
        match self {
            Op::Add { path, .. } | Op::Delete { path } | Op::Update { path, .. } => path,
        }
    }

    pub fn moved_to(&self) -> Option<&str> {
        match self {
            Op::Update { to, .. } => to.as_deref(),
            _ => None,
        }
    }

    /// The file's text after this op, from its text before (`None`: missing, `Some(None)`: not text); the outer
    /// `None` when the tool would refuse it, the inner `None` when the file is gone after it.
    pub fn apply(&self, before: Option<Option<&str>>) -> Option<Option<String>> {
        match (self, before) {
            (Op::Add { text, .. }, None) => Some(Some(text.clone())),
            (Op::Add { .. }, Some(_)) => None,
            (Op::Delete { .. }, Some(_)) => Some(None),
            (Op::Delete { .. }, None) => None,
            (Op::Update { chunks, .. }, Some(Some(text))) => apply_chunks(text, chunks).map(Some),
            (Op::Update { .. }, _) => None,
        }
    }
}

/// The patch text in a hook's tool input: the field holding `*** Begin Patch`, whichever the runtime names it.
pub fn text_of(input: &Value) -> Option<&str> {
    begins(input).or_else(|| input.as_object()?.values().find_map(begins))
}

fn begins(v: &Value) -> Option<&str> {
    v.as_str().filter(|s| s.trim_start().starts_with("*** Begin Patch"))
}

/// The operations of a patch; `None` when it isn't one the tool reads.
pub fn parse(patch: &str) -> Option<Vec<Op>> {
    let mut lines = patch.lines().map(|l| l.strip_suffix('\r').unwrap_or(l)).peekable();
    if lines.next()?.trim() != "*** Begin Patch" {
        return None;
    }
    let mut ops = Vec::new();
    while let Some(line) = lines.next() {
        if line.trim() == "*** End Patch" {
            return Some(ops);
        }
        if let Some(path) = line.strip_prefix("*** Add File: ") {
            let mut text = String::new();
            while let Some(l) = lines.peek().and_then(|l| l.strip_prefix('+')) {
                text.push_str(l);
                text.push('\n');
                lines.next();
            }
            ops.push(Op::Add { path: path.trim().into(), text });
        } else if let Some(path) = line.strip_prefix("*** Delete File: ") {
            ops.push(Op::Delete { path: path.trim().into() });
        } else if let Some(path) = line.strip_prefix("*** Update File: ") {
            let to =
                lines.next_if(|l| l.starts_with("*** Move to: ")).map(|l| l["*** Move to: ".len()..].trim().into());
            let mut chunks: Vec<Chunk> = Vec::new();
            while let Some(&l) = lines.peek() {
                if l.starts_with("*** ") && l != "*** End of File" {
                    break;
                }
                lines.next();
                if let Some(anchor) = l.strip_prefix("@@") {
                    let anchor = anchor.strip_prefix(' ').unwrap_or(anchor);
                    chunks.push(Chunk { context: (!anchor.is_empty()).then(|| anchor.into()), ..Chunk::default() });
                    continue;
                }
                if chunks.is_empty() {
                    chunks.push(Chunk::default());
                }
                let c = chunks.last_mut()?;
                if l == "*** End of File" {
                    c.at_end = true;
                } else if let Some(t) = l.strip_prefix('+') {
                    c.new.push(t.into());
                } else if let Some(t) = l.strip_prefix('-') {
                    c.old.push(t.into());
                } else if l.is_empty() || l.starts_with(' ') {
                    let t = l.strip_prefix(' ').unwrap_or(l);
                    c.old.push(t.into());
                    c.new.push(t.into());
                } else {
                    return None;
                }
            }
            ops.push(Op::Update { path: path.trim().into(), to, chunks });
        } else if !line.trim().is_empty() {
            return None;
        }
    }
    None
}

/// The text with each chunk's old run replaced by its new one, as the tool does it.
fn apply_chunks(text: &str, chunks: &[Chunk]) -> Option<String> {
    let mut lines: Vec<String> = text.split('\n').map(str::to_string).collect();
    if lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    let mut replacements: Vec<(usize, usize, Vec<String>)> = Vec::new();
    let mut at = 0;
    for c in chunks {
        if let Some(anchor) = &c.context {
            at = seek(&lines, std::slice::from_ref(anchor), at, false)? + 1;
        }
        if c.old.is_empty() {
            let end = if lines.last().is_some_and(String::is_empty) { lines.len() - 1 } else { lines.len() };
            replacements.push((end, 0, c.new.clone()));
            continue;
        }
        let (mut old, mut new) = (&c.old[..], &c.new[..]);
        let mut found = seek(&lines, old, at, c.at_end);
        if found.is_none() && old.last().is_some_and(String::is_empty) {
            old = &old[..old.len() - 1];
            if new.last().is_some_and(String::is_empty) {
                new = &new[..new.len() - 1];
            }
            found = seek(&lines, old, at, c.at_end);
        }
        let start = found?;
        replacements.push((start, old.len(), new.to_vec()));
        at = start + old.len();
    }
    replacements.sort_by_key(|(start, _, _)| *start);
    for (start, len, new) in replacements.into_iter().rev() {
        lines.splice(start..start + len, new);
    }
    if !lines.last().is_some_and(String::is_empty) {
        lines.push(String::new());
    }
    Some(lines.join("\n"))
}

/// Where `want` first appears in `lines` from `from` (from the last place it fits, at the file's end), trying each
/// match the tool tries, strictest first.
fn seek(lines: &[String], want: &[String], from: usize, at_end: bool) -> Option<usize> {
    if want.is_empty() {
        return Some(from);
    }
    if want.len() > lines.len() {
        return None;
    }
    let start = if at_end { lines.len() - want.len() } else { from };
    let tries: [fn(&str) -> String; 4] =
        [|s| s.to_string(), |s| s.trim_end().to_string(), |s| s.trim().to_string(), |s| fold(s.trim())];
    tries.iter().find_map(|norm| {
        (start..=lines.len() - want.len())
            .find(|&i| lines[i..i + want.len()].iter().zip(want).all(|(a, b)| norm(a) == norm(b)))
    })
}

/// Unicode dashes, quotes and spaces as their ASCII forms.
fn fold(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '\u{2010}'..='\u{2015}' | '\u{2212}' => '-',
            '\u{2018}'..='\u{201B}' => '\'',
            '\u{201C}'..='\u{201F}' => '"',
            '\u{00A0}' | '\u{2002}'..='\u{200A}' | '\u{202F}' | '\u{205F}' | '\u{3000}' => ' ',
            other => other,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_patch_reads_into_one_op_per_file_and_applies_as_the_tool_does() {
        let patch = concat!(
            "*** Begin Patch\n*** Add File: new.txt\n+one\n+two\n",
            "*** Update File: a.txt\n*** Move to: b.txt\n@@\n ctx\n-old\n+new\n",
            "*** Delete File: gone.txt\n*** End Patch\n"
        );
        let ops = parse(patch).unwrap();
        assert_eq!(ops.len(), 3);
        assert_eq!(ops[0].apply(None).unwrap().unwrap(), "one\ntwo\n");
        assert_eq!(ops[1].moved_to(), Some("b.txt"));
        assert_eq!(ops[1].apply(Some(Some("a\nctx\nold\nz\n"))).unwrap().unwrap(), "a\nctx\nnew\nz\n");
        assert_eq!(ops[1].apply(Some(Some("nothing here\n"))), None, "the tool refuses a hunk it can't place");
        assert_eq!(ops[2].apply(Some(Some("x\n"))), Some(None));
        assert_eq!(parse("not a patch"), None);
        let anchored =
            parse("*** Begin Patch\n*** Update File: a\n@@ fn second\n-    same\n+    mine\n*** End Patch").unwrap();
        let text = "fn first\n    same\nfn second\n    same\n";
        assert_eq!(anchored[0].apply(Some(Some(text))).unwrap().unwrap(), "fn first\n    same\nfn second\n    mine\n");
        let folded = parse("*** Begin Patch\n*** Update File: a\n@@\n-a - b\n+c\n*** End Patch").unwrap();
        assert_eq!(folded[0].apply(Some(Some("a \u{2014} b\n"))).unwrap().unwrap(), "c\n", "unicode dashes fold");
        let at_end = parse("*** Begin Patch\n*** Update File: a\n@@\n-x\n+y\n*** End of File\n*** End Patch").unwrap();
        assert_eq!(at_end[0].apply(Some(Some("x\nz\nx\n"))).unwrap().unwrap(), "x\nz\ny\n", "the last x");
        let added = parse("*** Begin Patch\n*** Update File: a\n@@\n+tail\n*** End Patch").unwrap();
        assert_eq!(added[0].apply(Some(Some("a\nb"))).unwrap().unwrap(), "a\nb\ntail\n");
        assert_eq!(text_of(&serde_json::json!({"command": patch})), Some(patch));
        assert_eq!(text_of(&serde_json::json!(patch)), Some(patch));
    }
}
