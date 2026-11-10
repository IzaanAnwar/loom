//! CER-314: a repo's rules stay in force for the whole session, cheaply. What the hooks put back in an agent's
//! context (after a compaction, on its first edit in a repo, every `rules.reinject_every` tool calls) and the advice
//! before an edit or a commit: only the lines that apply, never whole files, cut to `rules.reinject_chars`.
//!
//! A repo's rules are its `AGENTS.md` "how we work" section (the lead of each rule), the review profile's lines for
//! the paths being changed (`REVIEW.md` lines and the `AGENTS.md`/`CLAUDE.md` sections that name them, as
//! `loom review brief` cuts them), its project skills (`.agents/skills`, `.claude/skills`) and `DESIGN.md`'s sections.

use std::path::{Path, PathBuf};

use super::review::{self, Layer, RepoTree};

pub const AGENTS: &str = "AGENTS.md";
pub const DESIGN: &str = "DESIGN.md";
const REVIEW: &str = "REVIEW.md";
const CLAUDE: &str = "CLAUDE.md";
const SKILL_DIRS: [&str; 2] = [".agents/skills", ".claude/skills"];
const HOW_WE_WORK: [&str; 3] = ["how we work", "working rules", "how to work"];
const COMMIT_WORDS: [&str; 3] = ["commit", "pull request", "branch"];
const LEAD_CHARS: usize = 120;
const DESIGN_SECTIONS: usize = 8;
const TYPE_SKILLS: usize = 10;
const UI_TYPES: [&str; 9] = ["tsx", "jsx", "css", "scss", "html", "vue", "svelte", "astro", "mdx"];

/// The rules one repo has.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RepoRules {
    pub name: String,
    /// The rules files it has, of AGENTS.md, CLAUDE.md, REVIEW.md and DESIGN.md.
    pub files: Vec<&'static str>,
    /// AGENTS.md's "how we work" section: its heading and the lead of each rule.
    pub how: Option<(String, Vec<String>)>,
    pub skills: Vec<String>,
    pub skill_dirs: Vec<&'static str>,
    /// DESIGN.md's `##` sections.
    pub design: Vec<String>,
    /// AGENTS.md's sections about commits, branches and pull requests, as pointers.
    pub commit_sections: Vec<String>,
}

impl RepoRules {
    pub fn is_empty(&self) -> bool {
        self.files.is_empty() && self.skills.is_empty()
    }
}

/// The repo a file or directory is in: the nearest one at or above it with a `.git` (a clone, or a worktree's
/// `.git` file).
pub fn repo_root(path: &Path) -> Option<PathBuf> {
    path.ancestors().find(|d| d.join(".git").exists()).map(Path::to_path_buf)
}

/// `file` relative to `root`, as the review profile names paths.
pub fn relative(root: &Path, file: &Path) -> Option<String> {
    file.strip_prefix(root).ok().map(|p| p.to_string_lossy().into_owned()).filter(|p| !p.is_empty())
}

pub fn load(tree: &RepoTree, name: &str) -> RepoRules {
    let mut r = RepoRules { name: name.to_string(), ..Default::default() };
    for f in [AGENTS, CLAUDE, REVIEW, DESIGN] {
        if tree.read(f).is_some() {
            r.files.push(f);
        }
    }
    if let Some(text) = tree.read(AGENTS) {
        r.how = how_we_work(&text);
        r.commit_sections = sections_about(AGENTS, &text, &COMMIT_WORDS);
    }
    if let Some(text) = tree.read(DESIGN) {
        r.design = text
            .lines()
            .filter_map(|l| l.strip_prefix("## "))
            .map(|h| h.split(" (").next().unwrap_or(h).trim().to_string())
            .take(DESIGN_SECTIONS)
            .collect();
    }
    for dir in SKILL_DIRS {
        let names = tree.list(dir);
        if names.is_empty() {
            continue;
        }
        r.skill_dirs.push(dir);
        r.skills.extend(names);
    }
    r.skills.sort();
    r.skills.dedup();
    r
}

/// The review profile's lines for `files`: `REVIEW.md` lines whose paths match one of them, and the `AGENTS.md` and
/// `CLAUDE.md` sections that name one.
pub fn path_lines(tree: &RepoTree, files: &[String]) -> Vec<String> {
    if files.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    if let Some(text) = tree.read(REVIEW) {
        for s in review::parse(&text, Layer::Repo, REVIEW) {
            for l in s.lines {
                if l.paths.iter().any(|p| files.iter().any(|f| review::path_matches(p, f))) {
                    out.push(format!("{REVIEW}: {}", flat(&l.text)));
                }
            }
        }
    }
    for f in [AGENTS, CLAUDE] {
        if let Some(text) = tree.read(f) {
            out.extend(review::named_sections(f, &text, files).into_iter().map(|l| l.text));
        }
    }
    out
}

/// The rules files a packet or advice names, for the report check.
pub fn named_files(text: &str) -> Vec<&'static str> {
    [AGENTS, CLAUDE, REVIEW, DESIGN].into_iter().filter(|f| text.contains(f)).collect()
}

/// What goes back into the context for a repo: its "how we work", the lines for the paths being changed, the
/// design notes and the skills, in that order, cut to `cap` characters (the skills go first).
pub fn packet(r: &RepoRules, lines: &[String], cap: usize) -> String {
    if r.is_empty() && lines.is_empty() {
        return String::new();
    }
    let mut out = vec![format!(
        "loom: {}'s rules are still in force (a reminder; the files bind, read them when unsure):",
        r.name
    )];
    match &r.how {
        Some((heading, leads)) => out.push(format!("- {AGENTS} § {heading}: {}", leads.join(" | "))),
        None if r.files.contains(&AGENTS) => out.push(format!("- Read {AGENTS} before you change code.")),
        None if r.files.contains(&CLAUDE) => out.push(format!("- Read {CLAUDE} before you change code.")),
        None => {}
    }
    out.extend(lines.iter().map(|l| format!("- {l}")));
    if r.files.contains(&DESIGN) {
        let sections = if r.design.is_empty() { String::new() } else { format!(" (§ {})", r.design.join(", § ")) };
        out.push(format!("- {DESIGN} governs UI work{sections}."));
    }
    if !r.skills.is_empty() {
        out.push(format!(
            "- Project skills ({}): {}. Use the ones that fit the change.",
            r.skill_dirs.join(", "),
            r.skills.join(", ")
        ));
    }
    clip(&out.join("\n"), cap)
}

/// The advice before an edit of `file`: the lines for its path, the skills for its type, DESIGN.md for a UI file.
/// None when nothing in the repo is about this file in particular.
pub fn advice(r: &RepoRules, file: &str, lines: &[String], cap: usize) -> Option<String> {
    let mut parts: Vec<String> = lines.to_vec();
    let ext = file.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    let skills = skills_for(&r.skills, &ext);
    if !skills.is_empty() {
        parts.push(format!("skills for .{ext} files: {}", skills.join(", ")));
    }
    if is_ui(file) && r.files.contains(&DESIGN) {
        parts.push(format!("{DESIGN} for UI"));
    }
    if parts.is_empty() {
        return None;
    }
    Some(clip(&format!("loom: {}'s rules for {file}: {}.", r.name, parts.join("; ")), cap))
}

/// The advice before a commit: the lines for the staged files and AGENTS.md's sections about commits.
pub fn commit_advice(r: &RepoRules, lines: &[String], cap: usize) -> Option<String> {
    let parts: Vec<&String> = lines.iter().chain(&r.commit_sections).collect();
    if parts.is_empty() {
        return None;
    }
    let parts: Vec<&str> = parts.iter().map(|s| s.as_str()).collect();
    Some(clip(&format!("loom: before this commit in {}, its rules: {}.", r.name, parts.join("; ")), cap))
}

/// Whether `file` is a UI file, which DESIGN.md governs.
pub fn is_ui(file: &str) -> bool {
    file.rsplit_once('.').is_some_and(|(_, e)| UI_TYPES.contains(&e.to_ascii_lowercase().as_str()))
}

/// The project skills about a file type, by the words in their names.
fn skills_for(skills: &[String], ext: &str) -> Vec<String> {
    let words: &[&str] = match ext {
        "go" => &["golang", "go-"],
        "rs" => &["rust"],
        "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" => &["typescript", "javascript", "react", "frontend", "next"],
        "java" | "kt" => &["java", "spring", "kotlin"],
        "py" => &["python", "django", "fastapi"],
        "sql" => &["database", "sql", "postgres", "migration"],
        "tf" => &["terraform"],
        "css" | "scss" | "html" | "vue" | "svelte" | "astro" => &["frontend", "css", "design"],
        _ => &[],
    };
    let mut out: Vec<String> =
        skills.iter().filter(|s| words.iter().any(|w| s.to_ascii_lowercase().contains(w))).cloned().collect();
    if out.len() > TYPE_SKILLS {
        let more = out.len() - TYPE_SKILLS;
        out.truncate(TYPE_SKILLS);
        out.push(format!("+{more} more"));
    }
    out
}

/// AGENTS.md's "how we work" section: its heading and the lead of each rule in it, its `###` parts included.
fn how_we_work(text: &str) -> Option<(String, Vec<String>)> {
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.iter().position(|l| {
        l.strip_prefix("## ").is_some_and(|h| HOW_WE_WORK.iter().any(|w| h.to_ascii_lowercase().contains(w)))
    })?;
    let heading = lines[start].trim_start_matches('#').trim().to_string();
    let end = lines[start + 1..].iter().position(|l| l.starts_with("## ")).map_or(lines.len(), |i| start + 1 + i);
    let mut leads = Vec::new();
    for s in review::parse(&lines[start + 1..end].join("\n"), Layer::Pointer, AGENTS) {
        for (i, l) in s.lines.iter().enumerate() {
            let lead = lead_of(&l.text);
            if lead.is_empty() {
                continue;
            }
            leads.push(if i == 0 && !s.heading.is_empty() { format!("{}: {lead}", s.heading) } else { lead });
        }
    }
    (!leads.is_empty()).then_some((heading, leads))
}

/// The `##` sections of `file` whose heading has one of `words`, as pointers with their lines.
fn sections_about(file: &str, text: &str, words: &[&str]) -> Vec<String> {
    let lines: Vec<&str> = text.lines().collect();
    let starts: Vec<usize> = (0..lines.len()).filter(|&i| lines[i].starts_with("## ")).collect();
    starts
        .iter()
        .enumerate()
        .filter_map(|(n, &i)| {
            let heading = lines[i][3..].trim();
            let lower = heading.to_ascii_lowercase();
            words.iter().any(|w| lower.contains(w)).then(|| {
                let to = starts.get(n + 1).copied().unwrap_or(lines.len());
                format!("`{file}` § {heading} (lines {}-{to})", i + 1)
            })
        })
        .collect()
}

/// The lead of a rule: its bold opening, else its first sentence, with its number kept.
fn lead_of(unit: &str) -> String {
    let flat = flat(unit);
    if flat.starts_with("```") || flat.starts_with('|') || flat.starts_with('>') {
        return String::new();
    }
    let body = flat.strip_prefix("- ").or_else(|| flat.strip_prefix("* ")).unwrap_or(&flat);
    let (num, body) = match body.split_once(". ") {
        Some((n, rest)) if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) => (format!("{n}. "), rest),
        _ => (String::new(), body),
    };
    let lead = match body.strip_prefix("**").and_then(|b| b.split_once("**")) {
        Some((bold, _)) => bold.to_string(),
        None => match body.find(". ") {
            Some(at) => body[..=at].to_string(),
            None => body.to_string(),
        },
    };
    format!("{num}{}", clip(lead.trim(), LEAD_CHARS))
}

fn flat(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// At most `cap` characters, ending in "…" when cut.
fn clip(s: &str, cap: usize) -> String {
    if s.chars().count() <= cap {
        return s.to_string();
    }
    let mut out: String = s.chars().take(cap.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// The "Rules followed" section of a report, from its heading to the next heading; None without one.
pub fn rules_followed(report: &str) -> Option<String> {
    let lines: Vec<&str> = report.lines().collect();
    let start = lines.iter().position(|l| {
        l.trim().trim_start_matches(['#', '*', '-', ' ']).to_ascii_lowercase().starts_with("rules followed")
    })?;
    let end = lines[start + 1..]
        .iter()
        .position(|l| l.trim_start().starts_with('#') || is_bold_heading(l))
        .map_or(lines.len(), |i| start + 1 + i);
    Some(lines[start..end].join("\n"))
}

/// `**Owner needed:**` alone on its line: the next section of a report written without `#` headings.
fn is_bold_heading(line: &str) -> bool {
    let t = line.trim();
    t.starts_with("**") && (t.ends_with("**") || t.ends_with(":**") || t.ends_with("**:")) && t.len() < 60
}

#[cfg(test)]
mod tests {
    use super::*;

    const AGENTS_MD: &str = "# acme-api\n\nIntro.\n\n## How we work\n\nEvery change goes through these steps. Bugs \
        ship through the step skipped.\n\n1. **Write down the goal.** One paragraph at the start.\n2. **Tests \
        first.** Before the code.\n- **Reviews.** Every PR.\n\n### Branches\n\nPull requests go into `release`. Never into main.\n\n## \
        Security\n\nNo secrets in logs; see `internal/auth/`.\n\n## Pull requests and commits\n\nOne commit per \
        item.\n";

    #[test]
    fn how_we_work_keeps_the_lead_of_each_rule() {
        let (heading, leads) = how_we_work(AGENTS_MD).unwrap();
        assert_eq!(heading, "How we work");
        assert_eq!(
            leads,
            vec![
                "Every change goes through these steps.",
                "1. Write down the goal.",
                "2. Tests first.",
                "Reviews.",
                "Branches: Pull requests go into `release`.",
            ]
        );
        assert_eq!(
            sections_about(AGENTS, AGENTS_MD, &COMMIT_WORDS),
            vec!["`AGENTS.md` § Pull requests and commits (lines 21-23)"]
        );
    }

    #[test]
    fn a_packet_is_cut_to_its_cap_and_skills_go_first() {
        let r = RepoRules {
            name: "acme-api".into(),
            files: vec![AGENTS],
            how: how_we_work(AGENTS_MD),
            skills: (0..40).map(|i| format!("skill-{i:02}")).collect(),
            skill_dirs: vec![".agents/skills"],
            ..Default::default()
        };
        let full = packet(&r, &[], 10_000);
        assert!(full.contains("1. Write down the goal.") && full.contains("skill-39"), "{full}");
        let cut = packet(&r, &[], 300);
        assert_eq!(cut.chars().count(), 300);
        assert!(cut.contains("2. Tests first.") && cut.ends_with('…') && !cut.contains("skill-39"), "{cut}");
    }

    #[test]
    fn advice_names_the_skills_for_a_file_type_and_design_for_ui() {
        let r = RepoRules {
            name: "acme-web".into(),
            files: vec![DESIGN],
            skills: vec!["golang-testing".into(), "react-hooks".into(), "secure-code".into()],
            ..Default::default()
        };
        let a = advice(&r, "src/App.tsx", &[], 1500).unwrap();
        assert!(a.contains("react-hooks") && a.contains("DESIGN.md for UI") && !a.contains("golang"), "{a}");
        assert_eq!(advice(&r, "README.txt", &[], 1500), None, "nothing about this file: quiet");
    }

    #[test]
    fn the_rules_followed_section_ends_at_the_next_heading() {
        let report = "Done.\n\n## Rules followed\n- AGENTS.md § How we work\n\n## Owner needed\nNone";
        assert_eq!(rules_followed(report).unwrap(), "## Rules followed\n- AGENTS.md § How we work\n");
        let bold = "**Rules followed:** AGENTS.md, DESIGN.md\n**Owner needed:**\nNone";
        assert_eq!(rules_followed(bold).unwrap(), "**Rules followed:** AGENTS.md, DESIGN.md");
        assert_eq!(rules_followed("Done. Owner needed: None"), None);
    }
}
