//! Skills worth shipping in the loom plugin for every loom user: used often, rarely corrected after, and not loom's
//! own already. For each: who wrote it and its licence, what in it is this machine's or this owner's (paths, names,
//! accounts, item ids) and must become a setting, and the programs it needs.

use std::collections::BTreeSet;

use serde::Serialize;

use super::installed::Skill;

/// Sessions a skill must have come into, and invocations in all, to be worth offering to others.
const MIN_SESSIONS: usize = 3;
const MIN_USES: usize = 5;
/// The loom plugin's own name: its skills ship already.
pub const LOOM_PLUGIN: &str = "loom";
/// Programs a skill may tell an agent to run; naming one makes it a requirement.
const PROGRAMS: &[&str] = &[
    "codex",
    "gh",
    "git",
    "docker",
    "kubectl",
    "az",
    "aws",
    "gcloud",
    "terraform",
    "npx",
    "npm",
    "pnpm",
    "bun",
    "node",
    "python3",
    "python",
    "uv",
    "cargo",
    "go",
    "jq",
    "curl",
    "playwright",
    "psql",
    "sqlite3",
    "make",
];
const SHOWN_MARKS: usize = 8;

#[derive(Clone, Debug, Serialize)]
pub struct Candidate {
    pub skill: String,
    pub uses: usize,
    pub sessions: usize,
    pub corrected_rate: f64,
    pub author: String,
    pub license: String,
    /// Its licence lets loom ship it (credited in THIRD_PARTY_NOTICES.md). False also when no licence was found:
    /// then the owner confirms who wrote it first.
    pub licence_allows: bool,
    /// What must become a setting first.
    pub private: Vec<String>,
    pub needs: Vec<String>,
}

pub struct Usage {
    pub uses: usize,
    pub sessions: usize,
    pub corrected_rate: f64,
    pub harmful: bool,
}

/// `shipped`: the short names of the loom plugin's skills; a skill by one of those names ships already.
pub fn candidate(
    skill: &Skill,
    u: &Usage,
    baseline_rate: f64,
    private_words: &[String],
    shipped: &BTreeSet<String>,
) -> Option<Candidate> {
    let busy = u.sessions >= MIN_SESSIONS && u.uses >= MIN_USES;
    let helps = !u.harmful && u.corrected_rate <= baseline_rate.max(0.0) * 1.5 + f64::EPSILON;
    if !busy || !helps || skill.plugin.as_deref() == Some(LOOM_PLUGIN) || shipped.contains(&skill.name) {
        return None;
    }
    let license = skill.license.clone().unwrap_or_else(|| "none found".into());
    Some(Candidate {
        skill: skill.id.clone(),
        uses: u.uses,
        sessions: u.sessions,
        corrected_rate: u.corrected_rate,
        licence_allows: permissive(&license),
        author: skill.author.clone().unwrap_or_else(|| "unknown (no author in its frontmatter)".into()),
        license,
        private: private_marks(&skill.text, private_words),
        needs: programs(&skill_texts(skill)),
    })
}

/// The skill's text and its shell scripts': what an agent following it runs.
fn skill_texts(skill: &Skill) -> String {
    let mut all = skill.text.clone();
    let scripts = std::fs::read_dir(skill.dir()).into_iter().flatten().flatten().map(|e| e.path());
    for path in scripts.filter(|p| p.extension().is_some_and(|x| x == "sh")) {
        if let Ok(body) = std::fs::read_to_string(&path) {
            all.push_str("\n```sh\n");
            all.push_str(&body.replace(['|', ';', '&', '(', '`'], "\n"));
            all.push_str("\n```\n");
        }
    }
    all
}

/// Licences that let loom ship a skill with its notice, as an SPDX id or a licence file's first line, compared whole
/// (case and a trailing full stop aside). Anything else, a compound (`MIT OR …`) or custom terms included, is for a
/// person to read.
const PERMISSIVE: &[&str] = &[
    "mit",
    "mit license",
    "the mit license",
    "the mit license (mit)",
    "apache-2.0",
    "apache license",
    "apache license 2.0",
    "apache license, version 2.0",
    "bsd-2-clause",
    "bsd-3-clause",
    "bsd 2-clause license",
    "bsd 3-clause license",
    "0bsd",
    "isc",
    "isc license",
    "mpl-2.0",
    "mozilla public license version 2.0",
    "mozilla public license, version 2.0",
    "unlicense",
    "the unlicense",
    "cc0-1.0",
    "cc-by-4.0",
    "zlib",
];

fn permissive(license: &str) -> bool {
    let l = license.trim().trim_end_matches('.').to_ascii_lowercase();
    PERMISSIVE.contains(&l.as_str())
}

/// Each kind of private value in `text`, once, with where it first shows. A config word written with a capital
/// (a person's name) matches only so, so "Said" is not the word "said"; the others match in any case. Both match
/// whole words only.
pub fn private_marks(text: &str, private_words: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let lower = text.to_ascii_lowercase();
    for (needle, what) in [("/users/", "a home path"), ("/home/", "a home path"), ("~/", "a path in a home folder")] {
        if let Some(at) = lower.find(needle) {
            out.push(format!("{what}: {}", word_at(text, at)));
        }
    }
    if let Some(email) = text.split_whitespace().find(|w| looks_like_email(w)) {
        out.push(format!("an email address: {email}"));
    }
    for w in private_words.iter().filter(|w| w.len() >= 3) {
        let named = w.starts_with(|c: char| c.is_uppercase());
        let (hay, needle) = if named { (text.to_string(), w.clone()) } else { (lower.clone(), w.to_ascii_lowercase()) };
        if let Some(at) = whole_word(&hay, &needle) {
            out.push(format!("a name from the config: {}", word_at(text, at)));
        }
    }
    out.dedup();
    out.truncate(SHOWN_MARKS);
    out
}

fn whole_word(hay: &str, needle: &str) -> Option<usize> {
    hay.match_indices(needle).map(|(at, _)| at).find(|&at| {
        let before = hay[..at].chars().next_back();
        let after = hay[at + needle.len()..].chars().next();
        before.is_none_or(|c| !c.is_alphanumeric()) && after.is_none_or(|c| !c.is_alphanumeric())
    })
}

fn word_at(text: &str, at: usize) -> String {
    let start = text[..at].rfind(char::is_whitespace).map_or(0, |i| i + 1);
    let end = text[at..].find(char::is_whitespace).map_or(text.len(), |i| at + i);
    text[start..end].trim_matches(|c: char| "`'\"(),".contains(c)).chars().take(80).collect()
}

/// An address, not a placeholder at a reserved domain (`name@example.com`).
fn looks_like_email(w: &str) -> bool {
    let w = w.trim_matches(|c: char| !c.is_alphanumeric());
    let placeholder = ["example.com", "example.org", "example.net"].iter().any(|d| w.ends_with(d));
    w.split_once('@').is_some_and(|(user, host)| !user.is_empty() && host.contains('.') && !host.starts_with('.'))
        && !w.contains('/')
        && !placeholder
}

/// Programs the skill names at the start of a command: in a code block's line or an inline code span.
pub fn programs(text: &str) -> Vec<String> {
    let mut found = std::collections::BTreeSet::new();
    let mut in_block = false;
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with("```") {
            in_block = !in_block;
            continue;
        }
        let mut heads: Vec<&str> = text_spans(t);
        if in_block {
            heads.push(t.trim_start_matches("$ "));
        }
        for h in heads {
            let first = h.split_whitespace().next().unwrap_or("");
            if PROGRAMS.contains(&first) {
                found.insert(first.to_string());
            }
        }
    }
    found.into_iter().collect()
}

fn text_spans(line: &str) -> Vec<&str> {
    line.split('`').skip(1).step_by(2).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_known_licences_allow_shipping() {
        for ok in ["MIT", "MIT License", "Apache-2.0", "Apache License", "BSD-3-Clause", "ISC."] {
            assert!(super::permissive(ok), "{ok}");
        }
        for no in ["Redistribution is not permitted", "MIT OR GPL-3.0", "Proprietary", "present", "submit a PR"] {
            assert!(!super::permissive(no), "{no}");
        }
    }

    use super::{private_marks, programs};

    #[test]
    fn finds_private_values_and_programs() {
        let text = "Run `codex exec` then:\n```bash\ngh pr view 1\n```\nNotes in /Users/ada/notes.md, ask ada@acme.test about acme-app, as Ada said.";
        let marks = private_marks(text, &["acme-app".into()]);
        assert!(marks.iter().any(|m| m.contains("/Users/ada/notes.md")), "{marks:?}");
        assert!(marks.iter().any(|m| m.contains("ada@acme.test")), "{marks:?}");
        assert!(marks.iter().any(|m| m.contains("acme-app")), "{marks:?}");
        assert!(private_marks("as I said", &["Said".into()]).is_empty(), "a name matches as written");
        assert!(private_marks("ask name@example.com", &[]).is_empty(), "a placeholder address");
        assert_eq!(programs(text), ["codex", "gh"]);
    }
}
