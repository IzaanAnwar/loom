//! Skills that compete for the same requests: two skills invoked by one name, or two descriptions (all a model sees
//! when it picks a skill) built from the same distinctive words, with the words they share shown. Copies of one text
//! under several ids are not a pair here: they are one group (`Report::same_text`).

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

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
    /// `same_name`: two skills invoked by one name; `description`: shared words.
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
                // Reported once as a group (`Report::same_text`).
                continue;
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
