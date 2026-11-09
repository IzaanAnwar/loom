//! What an Agent prompt says about its run (CER-200): the item on its `Work:` line, its headline (the first line that
//! says what to do), and its kind. Only builders count against the builder limit, so the kind has to come from the
//! brief, not from the subagent type alone: a general-purpose agent reviews as often as it builds.

use super::model::RunKind;

const WORDS: &[(RunKind, &[&str])] = &[
    (RunKind::Reviewer, &["review", "re-review", "rereview"]),
    (RunKind::Qa, &["qa", "smoke", "e2e"]),
    (RunKind::Research, &["research", "investigate", "survey", "explore", "audit", "find", "compare", "look"]),
    (RunKind::Builder, &["build", "implement", "fix", "add", "write", "refactor", "migrate", "ship", "create"]),
];

/// A `Kind:` line counts among a brief's first lines only; one further down is part of the task text.
const KIND_LINES: usize = 5;

/// Subagent types that never build.
const RESEARCH_TYPES: &[&str] = &["explore", "plan", "claude-code-guide", "statusline-setup"];

/// The item a `Work: CER-n` line names (any line, leading spaces allowed).
pub fn work_ref(prompt: &str, prefix: &str) -> Option<String> {
    prompt.lines().find_map(|l| {
        let rest = l.trim_start().strip_prefix("Work:")?.trim_start();
        let num: String =
            rest.strip_prefix(prefix)?.strip_prefix('-')?.chars().take_while(char::is_ascii_digit).collect();
        (!num.is_empty()).then(|| format!("{prefix}-{num}"))
    })
}

fn bare(line: &str) -> String {
    line.trim().trim_start_matches(['#', '*', '-', '>', ' ']).replace("**", "").trim().to_string()
}

/// The first line that isn't the `Work:` line or a `Kind:` line, without Markdown marks, at most 160 characters.
pub fn headline(prompt: &str) -> Option<String> {
    prompt
        .lines()
        .map(bare)
        .find(|l| {
            !l.is_empty() && !l.starts_with("Work:") && !l.get(..5).is_some_and(|k| k.eq_ignore_ascii_case("kind:"))
        })
        .map(|l| l.chars().take(160).collect())
}

fn stem_matches(word: &str, stem: &str) -> bool {
    word == stem
        || (word.starts_with(stem)
            && matches!(&word[stem.len()..], "s" | "ed" | "er" | "ers" | "es" | "ing" | "ion" | "ions" | "d"))
        || (stem.ends_with('e')
            && word.starts_with(&stem[..stem.len() - 1])
            && word[stem.len() - 1..].starts_with("ing"))
}

/// The kind a brief's own words give: the category of its headline's earliest kind word.
fn from_words(line: &str) -> Option<RunKind> {
    let lower = line.to_lowercase();
    let words: Vec<&str> =
        lower.split(|c: char| !(c.is_alphanumeric() || c == '-')).filter(|w| !w.is_empty()).collect();
    words.iter().find_map(|w| WORDS.iter().find(|(_, stems)| stems.iter().any(|s| stem_matches(w, s))).map(|(k, _)| *k))
}

/// The kind the first lines of a brief state: a `Kind:` line, or "review only" (CER-308: a review brief that says
/// so is not a builder's).
fn stated(text: &str) -> Option<RunKind> {
    let first: Vec<String> = text.lines().map(bare).filter(|l| !l.is_empty()).take(KIND_LINES).collect();
    let explicit = first.iter().find_map(|l| {
        let (key, value) = l.split_once(':')?;
        let word = value.trim().split(|c: char| !c.is_ascii_alphanumeric()).next()?.to_ascii_lowercase();
        let k = key.trim().eq_ignore_ascii_case("kind").then(|| word.parse::<RunKind>().ok()).flatten();
        k.filter(|k| !matches!(k, RunKind::Session | RunKind::Other))
    });
    let review_only = || {
        first.iter().any(|l| {
            let l = l.to_lowercase().replace(['-', '_'], " ");
            l.contains("review only") || l.contains("read only review")
        })
    };
    explicit.or_else(|| review_only().then_some(RunKind::Reviewer))
}

/// The Markdown files a brief's first lines point at (`Your brief is /path/brief.md`): absolute paths only.
pub fn brief_paths(prompt: &str) -> Vec<String> {
    prompt
        .lines()
        .map(bare)
        .filter(|l| !l.is_empty())
        .take(KIND_LINES)
        .flat_map(|l| {
            l.split(|c: char| c.is_whitespace() || c == '`' || c == '(' || c == ')')
                .map(|w| w.trim_end_matches(['.', ',', ':', ';']).to_string())
                .filter(|w| w.starts_with('/') && w.ends_with(".md"))
                .collect::<Vec<_>>()
        })
        .collect()
}

/// As `classify`, and a brief whose first lines name a brief file is classified by that file's stated kind too
/// (`read` returns the start of a file).
pub fn classify_with(
    prompt: &str,
    subagent_type: Option<&str>,
    prefix: &str,
    read: &dyn Fn(&str) -> Option<String>,
) -> RunKind {
    if let Some(k) = stated(prompt) {
        return k;
    }
    if let Some(k) = brief_paths(prompt).iter().find_map(|p| read(p).as_deref().and_then(stated)) {
        return k;
    }
    classify(prompt, subagent_type, prefix)
}

/// A `Kind: builder|reviewer|research|qa` line, the subagent type, then the headline's words; a brief with a `Work:`
/// line and nothing else to go on is a builder's (what binding always meant), else `other`.
pub fn classify(prompt: &str, subagent_type: Option<&str>, prefix: &str) -> RunKind {
    if let Some(k) = stated(prompt) {
        return k;
    }
    let ty = subagent_type.unwrap_or_default().to_lowercase();
    if ty.contains("review") {
        return RunKind::Reviewer;
    }
    if RESEARCH_TYPES.iter().any(|t| ty == *t) {
        return RunKind::Research;
    }
    if let Some(k) = headline(prompt).as_deref().and_then(from_words) {
        return k;
    }
    if work_ref(prompt, prefix).is_some() { RunKind::Builder } else { RunKind::Other }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_work_line_and_the_headline() {
        let p = "Work: CER-200\n\n**You are building L5 of loom v2:** sessions don't collide.\n";
        assert_eq!(work_ref(p, "CER").as_deref(), Some("CER-200"));
        assert_eq!(headline(p).as_deref(), Some("You are building L5 of loom v2: sessions don't collide."));
        assert_eq!(work_ref("  Work: CER-12, CER-13", "CER").as_deref(), Some("CER-12"));
        assert_eq!(work_ref("see Work: CER-1", "CER"), None, "only at the start of a line");
        assert_eq!(work_ref("Work: CER-x", "CER"), None);
    }

    #[test]
    fn kinds_from_the_brief() {
        let k = |p: &str, t: Option<&str>| classify(p, t, "CER");
        assert_eq!(k("Work: CER-200\nYou are building L5", Some("general-purpose")), RunKind::Builder);
        assert_eq!(k("Work: CER-12\nReview PR #59 at its head", Some("general-purpose")), RunKind::Reviewer);
        assert_eq!(k("Work: CER-12\nYou are reviewing the fix", None), RunKind::Reviewer);
        assert_eq!(k("Work: CER-12\nFix the review findings on #59", None), RunKind::Builder, "the earliest word");
        assert_eq!(k("Work: CER-88\nAudit email security in prod data", None), RunKind::Research);
        assert_eq!(k("Work: CER-171\nQA the domains release on QA", None), RunKind::Qa);
        assert_eq!(k("Work: CER-171\nRun the smoke tests", None), RunKind::Qa);
        assert_eq!(k("Find where the gate opens", Some("Explore")), RunKind::Research);
        assert_eq!(k("Build it", Some("Plan")), RunKind::Research, "a planner never builds");
        assert_eq!(k("Work: CER-9\nThe thing", Some("general-purpose")), RunKind::Builder);
        assert_eq!(k("The thing", None), RunKind::Other);
        assert_eq!(k("Work: CER-9\nKind: qa\nBuild the QA proof", None), RunKind::Qa, "an explicit Kind line wins");
        assert_eq!(k("Work: CER-9\nKind: session\nBuild", None), RunKind::Builder, "only a subagent kind");
        assert_eq!(k("x", Some("code-reviewer")), RunKind::Reviewer);
        assert_eq!(k("Work: CER-9\nAddress the findings", None), RunKind::Builder, "findings is not find");
        let qa = "Work: CER-186\n**Kind:** QA (evidence only)\n\nFix nothing; gather the proof";
        assert_eq!(k(qa, Some("general-purpose")), RunKind::Qa, "a marked-up, upper-case Kind line with words after");
        assert_eq!(k("Work: CER-186\n\nkind: qa\nBuild the proof", None), RunKind::Qa, "lower case, after a blank");
        assert_eq!(headline(qa).as_deref(), Some("Fix nothing; gather the proof"));
        let deep = "Work: CER-9\nBuild it\na\nb\nc\nd\nKind: reviewer";
        assert_eq!(k(deep, None), RunKind::Builder, "a Kind line past the first lines is task text");
    }

    /// CER-308 (Yoru 6): a review brief that says review-only, or whose brief file says `Kind: reviewer`, is no
    /// builder.
    #[test]
    fn a_review_only_brief_or_brief_file_is_a_reviewer() {
        let none = |_: &str| None;
        let k = |p: &str, read: &dyn Fn(&str) -> Option<String>| classify_with(p, Some("general-purpose"), "CER", read);
        assert_eq!(k("Work: CER-290\nReview-only: the infra PR at its head", &none), RunKind::Reviewer);
        assert_eq!(k("Work: CER-290\nThis is a read-only review of #200", &none), RunKind::Reviewer);
        let brief = "Work: CER-290\n\nYour brief is /tmp/briefs/cer-290-brief.md. Read it first.";
        assert_eq!(k(brief, &none), RunKind::Builder, "no file to read: the Work line");
        let file =
            |p: &str| (p == "/tmp/briefs/cer-290-brief.md").then(|| "Work: CER-290\nKind: reviewer\n".to_string());
        assert_eq!(k(brief, &file), RunKind::Reviewer);
        assert_eq!(brief_paths(brief), vec!["/tmp/briefs/cer-290-brief.md"]);
    }
}
