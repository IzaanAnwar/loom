//! Skills that compete for the same requests, and skills no request reaches. Both are read from the descriptions,
//! which are all a model sees when it picks a skill: two descriptions built from the same words trigger on the same
//! prompts; a description whose own words appear in none of the owner's prompts is never picked.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use super::asks::asks_in;
use super::installed::Skill;

/// Words too common in skill descriptions to say what one is for.
const STOP: &[&str] = &[
    "about", "after", "also", "always", "and", "any", "anything", "apply", "asked", "asks", "before", "being", "best",
    "build", "code", "does", "each", "every", "from", "have", "into", "just", "like", "load", "make", "more", "must",
    "need", "needs", "only", "other", "over", "should", "skill", "skills", "some", "such", "task", "tasks", "than",
    "that", "their", "them", "then", "there", "these", "they", "this", "those", "through", "trigger", "triggers",
    "used", "user", "users", "using", "wants", "what", "when", "whenever", "where", "which", "while", "with",
    "without", "work", "would", "your",
];
/// The fewest shared words, and the share of the smaller description they make, for two skills to overlap.
const MIN_SHARED: usize = 5;
const MIN_SHARE: f64 = 0.4;
/// A word in more descriptions than this says nothing about any one skill.
const DISTINCT_MAX: usize = 3;
/// Distinct description words a prompt must hold to be one the skill could be picked for.
const MIN_PROMPT_HITS: usize = 2;
const SHOWN_WORDS: usize = 10;

pub fn terms(text: &str) -> BTreeSet<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() >= 4 && !w.chars().all(|c| c.is_ascii_digit()) && !STOP.contains(w))
        .map(str::to_string)
        .collect()
}

#[derive(Clone, Debug, Serialize)]
pub struct Overlap {
    pub a: String,
    pub b: String,
    /// `same_name`: two skills invoked by one name; `same_text`: two copies of one file; `description`: shared words.
    pub why: &'static str,
    /// The shared share of the smaller description, 0 to 1.
    pub share: f64,
    pub shared: Vec<String>,
    /// Turns in which both came in.
    pub together: usize,
}

pub fn overlaps(skills: &[Skill], together: &BTreeMap<(usize, usize), usize>) -> Vec<Overlap> {
    let words: Vec<BTreeSet<String>> = skills.iter().map(|s| terms(&s.description)).collect();
    let mut out = Vec::new();
    for i in 0..skills.len() {
        for j in i + 1..skills.len() {
            let (a, b) = (&skills[i], &skills[j]);
            let shared: Vec<String> = words[i].intersection(&words[j]).cloned().collect();
            let smaller = words[i].len().min(words[j].len()).max(1);
            let share = shared.len() as f64 / smaller as f64;
            let why = if a.text == b.text {
                "same_text"
            } else if a.name == b.name {
                "same_name"
            } else if shared.len() >= MIN_SHARED && share >= MIN_SHARE {
                "description"
            } else {
                continue;
            };
            out.push(Overlap {
                a: a.id.clone(),
                b: b.id.clone(),
                why,
                share: (share * 100.0).round() / 100.0,
                shared: shared.into_iter().take(SHOWN_WORDS).collect(),
                together: together.get(&(i, j)).copied().unwrap_or(0),
            });
        }
    }
    out.sort_by(|x, y| y.share.total_cmp(&x.share).then(y.together.cmp(&x.together)));
    out
}

/// Per skill, how many of the owner's prompts it could be picked for: ones that ask for it by name, or that hold
/// at least `MIN_PROMPT_HITS` of the words only its description (and at most two others) uses.
pub fn reachable(skills: &[Skill], prompts: &[&str]) -> Vec<usize> {
    let words: Vec<BTreeSet<String>> = skills.iter().map(|s| terms(&s.description)).collect();
    let mut seen_in: BTreeMap<&str, usize> = BTreeMap::new();
    for w in &words {
        for t in w {
            *seen_in.entry(t.as_str()).or_default() += 1;
        }
    }
    let distinct: Vec<BTreeSet<&str>> =
        words.iter().map(|w| w.iter().map(String::as_str).filter(|t| seen_in[t] <= DISTINCT_MAX).collect()).collect();
    let prompt_terms: Vec<BTreeSet<String>> = prompts.iter().map(|p| terms(p)).collect();
    let names: BTreeSet<String> = skills.iter().map(|s| s.name.clone()).collect();
    let asked: Vec<BTreeSet<String>> =
        prompts.iter().map(|p| asks_in(p, &names).into_iter().map(|a| a.name).collect()).collect();
    skills
        .iter()
        .enumerate()
        .map(|(i, s)| {
            prompt_terms
                .iter()
                .zip(&asked)
                .filter(|(pt, named)| {
                    named.contains(&s.name)
                        || distinct[i].iter().filter(|t| pt.contains(**t)).count() >= MIN_PROMPT_HITS
                })
                .count()
        })
        .collect()
}
