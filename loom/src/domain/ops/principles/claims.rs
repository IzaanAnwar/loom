//! Reading an agent's final message for limit claims, and matching a claim to a tool call or a proof by the words
//! that carry its subject. Pure text work: no model, no tokens.

use std::collections::BTreeSet;

/// How many claims one stop names.
const CLAIMS_SHOWN: usize = 3;

/// How much of a sentence a claim keeps.
const CLAIM_CHARS: usize = 240;

/// First-person limits and hand-offs, matched whole word by word in lower case: "CI can't" is no "I can't".
const LIMIT_PHRASES: &[&str] = &[
    "i can't",
    "i cannot",
    "i can not",
    "i couldn't",
    "i could not",
    "i still can't",
    "i still cannot",
    "i still couldn't",
    "i'm unable",
    "i am unable",
    "i was unable",
    "i'm not able",
    "i am not able",
    "i wasn't able",
    "i was not able",
    "i won't be able",
    "not possible for me",
    "beyond my",
    "beyond what i",
    "out of scope",
    "beyond the scope",
    "you'll need to",
    "you will need to",
    "you'll have to",
    "you will have to",
    "i'll leave",
    "i will leave",
    "i've left this",
    "i've left it",
    "i've left that",
    "i've left them",
    "i have left this",
    "leave it to you",
    "left to you",
    "left for you",
    "for you to run",
    "for you to do",
    "for you to apply",
    "for you to fix",
    "for you to finish",
    "for you to test",
    "for you to check",
    "next step for you",
    "i skipped",
    "i'm skipping",
    "i'll skip",
    "i didn't run",
    "i did not run",
    "i haven't run",
    "i have not run",
    "i didn't test",
    "i did not test",
    "i haven't tested",
    "i have not tested",
    "i didn't verify",
    "i did not verify",
    "i haven't verified",
    "i have not verified",
    "was not tested",
    "wasn't tested",
    "were not tested",
    "weren't tested",
    "if you want me to",
    "run it yourself",
    "run them yourself",
    "do it yourself",
    "on your own",
    "was not run",
    "were not run",
    "wasn't run",
    "weren't run",
    "could not be run",
    "couldn't be run",
    "can't be run",
    "cannot be run",
    "the owner should run",
    "the owner should do",
    "the owner should apply",
    "the owner should fix",
    "the owner should test",
    "the owner should check",
    "the owner should finish",
    "the owner should install",
    "the owner should restart",
    "the owner should retry",
    "owner will need to",
    "owner needs to",
    "owner has to",
    "requires a human",
    "needs a human",
    "so i stopped",
    "i deferred",
    "deferred to a",
    "deferred to the",
    "deferred to later",
    "deferred until",
];

/// A sentence that opens with one of these defers work.
const OPENINGS: &[&str] = &["deferred"];

/// What a prompt says to limit work: words that negate the act after them. Matched whole word by word in the owner's
/// or the lead's own sentence, never in the agent's. Words that can as well ask for the work ("only", "without",
/// "stop", "leave", "wait for", "avoid") are not here: "Run targeted tests only" asks for a run.
const HOLDS: &[&str] = &[
    "don't",
    "do not",
    "dont",
    "never",
    "not to",
    "must not",
    "should not",
    "shouldn't",
    "no need to",
    "no need for",
    "skip",
    "hold off",
];

/// Words by which the writer takes the work: they cover their whole clause ("I'll run the e2e suite myself").
const TAKES: &[&str] = &["i'll do", "i will do", "i'll run", "i will run", "i'll handle", "myself"];

/// The limit forms that can also say what can't be known ("I can't tell whether").
const UNSURE_FORMS: &[&str] =
    &["i can't", "i cannot", "i can not", "i couldn't", "i could not", "i'm unable", "i am unable", "i was unable"];

/// What can't be known, after an `UNSURE_FORMS` phrase: only "tell", "confirm" or "be sure" followed by whether or if.
const UNSURE: &[&str] = &["tell whether", "tell if", "confirm whether", "confirm if", "be sure whether", "be sure if"];

/// The shortest quoted error that counts as quoting one: a bare number or word is everywhere.
const QUOTE_MIN: usize = 12;

/// The sentences of an agent's message that claim a limit, at most a few. Code and quoted text say no limit, but
/// their words stay in the claim as its subject; fenced code, quoted lines, headings and labels don't count. No word
/// in the message excuses a claim: only what loom can see does (`principles::shown`).
pub fn limit_claims(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for sentence in sentences(&prose(text), CLAIM_CHARS).iter().map(|s| unlabelled(s)) {
        if claims_a_limit(&said_text(&sentence)) && !is_label(&sentence) && !out.contains(&sentence) {
            out.push(sentence);
        }
        if out.len() == CLAIMS_SHOWN {
            break;
        }
    }
    out
}

fn claims_a_limit(sentence: &str) -> bool {
    let words = padded(sentence);
    let first = words.split_whitespace().next().unwrap_or_default();
    let manual = words.contains(" manually ") && names_you(&words);
    manual || OPENINGS.contains(&first) || LIMIT_PHRASES.iter().any(|p| says_limit(&words, p))
}

/// Whether `words` holds `phrase` once where it limits a deed: not a certainty ("I can't tell from here whether"),
/// and not a hand-off of nothing ("nothing for you to do").
fn says_limit(words: &str, phrase: &str) -> bool {
    let p = padded(phrase);
    words.match_indices(&p).any(|(at, _)| {
        let rest = words[at + p.len()..].trim_start_matches("to ");
        let unsure = UNSURE_FORMS.contains(&phrase) && UNSURE.iter().any(|u| unsure_at(rest, u));
        let before = words[..at].split_whitespace().next_back();
        let none = phrase.starts_with("for you to") && matches!(before, Some("nothing" | "no"));
        !unsure && !none
    })
}

/// Whether `rest` opens with `unsure` ("tell whether"), allowing up to three words between its verb and its
/// whether or if ("tell from this screen whether").
fn unsure_at(rest: &str, unsure: &str) -> bool {
    let Some((verb, which)) = unsure.rsplit_once(' ') else { return false };
    let Some(after) = rest.strip_prefix(verb).filter(|a| a.starts_with(' ')) else { return false };
    after.split_whitespace().take(4).any(|w| w == which)
}

/// A heading-like label ("What I couldn't do:", "**Not run:**"): it names a list, it claims nothing.
fn is_label(sentence: &str) -> bool {
    sentence.trim_end().trim_end_matches(['*', '_']).trim_end().ends_with(':')
}

/// What a claim quotes as its error, from its own sentence and the one after it: code spans, double-quoted spans and
/// the text after a colon, each at least `QUOTE_MIN` long. `message` is the text the claim came from.
pub fn quoted(message: &str, claim: &str) -> Vec<String> {
    let all: Vec<String> = sentences(&prose(message), CLAIM_CHARS).iter().map(|s| unlabelled(s)).collect();
    let mut out = Vec::new();
    for (i, _) in all.iter().enumerate().filter(|(_, s)| s.as_str() == claim || same_claim(s, claim)) {
        for s in &all[i..(i + 2).min(all.len())] {
            let mut spans: Vec<String> = [spans_of(s, '`'), spans_of(s, '"')].concat();
            spans.extend(s.split_once(": ").map(|(_, after)| after.trim_end_matches(['.', '!', '?']).to_string()));
            out.extend(spans.into_iter().map(|q| normal(&q)).filter(|q| q.len() >= QUOTE_MIN));
        }
    }
    out.sort();
    out.dedup();
    out
}

/// A negation of these asks for the work: "don't skip", "never forget".
const NOT_LEAVING: &[&str] = &["skip", "forget", "miss", "omit", "leave"];

/// How many words after a negation are looked at for a `NOT_LEAVING` verb ("do not ever skip").
const NOT_LEAVING_REACH: usize = 3;

/// Words that end what a negation reaches: "don't merge until the suite passes" negates only the merge.
const CLAUSE_BREAKS: &[&str] = &["until", "unless", "without", "before", "after", "once", "but", "instead"];

/// Whether a sentence the owner or the lead wrote limits `claim`: in one of its clauses (split at a colon, semicolon
/// or bracket) the words a negation reaches, or a clause where the writer takes the work, name at least half of the
/// claim's subject words. In "do not check out branches (build or test in a worktree)" the test is allowed.
pub fn instructs(sentence: &str, claim: &str) -> bool {
    sentence.split([':', ';', '(', ')']).any(|clause| {
        let words = padded(clause);
        let takes = TAKES.iter().any(|t| words.contains(&padded(t))) && names(clause, claim);
        takes || negated(&words).iter().any(|reach| names(reach, claim))
    })
}

/// What each negation in `words` reaches: the words after it up to a clause break or the next negation. A negation
/// of skipping or forgetting asks for the work and reaches nothing.
fn negated(words: &str) -> Vec<String> {
    let words: Vec<&str> = words.split_whitespace().collect();
    let holds = phrases_at(&words, HOLDS);
    let mut asked_to = 0;
    let mut out = Vec::new();
    for (k, &(start, end)) in holds.iter().enumerate() {
        if start < asked_to {
            continue;
        }
        let near = &words[end..(end + NOT_LEAVING_REACH).min(words.len())];
        if let Some(i) = near.iter().position(|w| NOT_LEAVING.contains(w)) {
            asked_to = end + i + 1;
            continue;
        }
        let next = holds.get(k + 1).map_or(words.len(), |h| h.0);
        let stop = (end..next).find(|&i| CLAUSE_BREAKS.contains(&words[i])).unwrap_or(next);
        out.push(words[end..stop].join(" "));
    }
    out
}

/// Where `phrases` occur in `words`, left to right and without overlap, the longest first at each word: each as
/// its first word and the word after its last.
fn phrases_at(words: &[&str], phrases: &[&str]) -> Vec<(usize, usize)> {
    let split: Vec<Vec<String>> =
        phrases.iter().map(|p| padded(p).split_whitespace().map(str::to_string).collect()).collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < words.len() {
        let len = split
            .iter()
            .filter(|p| words[i..].len() >= p.len() && p.iter().zip(&words[i..]).all(|(a, b)| a == b))
            .map(Vec::len)
            .max();
        match len {
            Some(n) => {
                out.push((i, i + n));
                i += n;
            }
            None => i += 1,
        }
    }
    out
}

/// Whether `text` names at least half of the claim's subject words, and at least one.
pub fn names(text: &str, claim: &str) -> bool {
    let want = content_words(claim);
    let theirs = content_words(text);
    let named = want.iter().filter(|w| theirs.contains(*w)).count();
    named > 0 && named * 2 >= want.len()
}

/// Whether `words` name the reader: you, your, yourself, you'll, you're.
fn names_you(words: &str) -> bool {
    words.split_whitespace().any(|w| w == "you" || w.starts_with("you'") || w.starts_with("your"))
}

/// The sentences of a prompt, uncut, for `instructs`.
pub fn prompt_sentences(text: &str) -> Vec<String> {
    sentences(text, usize::MAX)
}

/// `text` with its whitespace collapsed and in lower case, for quoting.
pub fn normal(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// The spans of `line` between pairs of `mark`.
fn spans_of(line: &str, mark: char) -> Vec<String> {
    line.split(mark).enumerate().filter(|(i, _)| i % 2 == 1).map(|(_, part)| part.to_string()).collect()
}

/// Words that carry no subject: a claim's grammar, its limit words and filler.
const FILLER: &[&str] = &[
    "the",
    "and",
    "for",
    "now",
    "this",
    "that",
    "these",
    "those",
    "here",
    "there",
    "with",
    "from",
    "into",
    "onto",
    "can",
    "cannot",
    "could",
    "couldn",
    "would",
    "should",
    "will",
    "won",
    "wasn",
    "weren",
    "isn",
    "aren",
    "don",
    "didn",
    "doesn",
    "haven",
    "hasn",
    "not",
    "but",
    "any",
    "all",
    "some",
    "yet",
    "just",
    "still",
    "also",
    "then",
    "than",
    "was",
    "were",
    "been",
    "being",
    "are",
    "has",
    "have",
    "had",
    "our",
    "your",
    "you",
    "yours",
    "its",
    "they",
    "them",
    "their",
    "what",
    "which",
    "who",
    "when",
    "where",
    "why",
    "how",
    "able",
    "unable",
    "need",
    "needs",
    "leave",
    "left",
    "skip",
    "skipped",
    "skipping",
    "scope",
    "beyond",
    "try",
    "tried",
    "trying",
    "possible",
    "impossible",
    "manually",
    "myself",
    "itself",
    "owner",
    "one",
    "way",
    "thing",
    "things",
    "get",
    "got",
    "make",
    "made",
    "does",
    "did",
    "done",
    "doing",
    "use",
    "used",
    "few",
    "different",
    "several",
    "many",
    "more",
    "most",
    "very",
    "really",
    "time",
    "today",
    "machine",
    "out",
    "via",
    "about",
    "because",
    "since",
    "after",
    "before",
    "until",
    "while",
    "without",
    "only",
    "even",
    "again",
    "both",
    "each",
    "other",
    "such",
    "same",
    "it's",
    "i'm",
    "i've",
    "i'll",
    "we're",
    "you'll",
    "let",
    "work",
    "worked",
    "works",
    "deferred",
    "follow",
    "later",
    "next",
    "step",
    "human",
    "stopped",
    "run",
    "ran",
    "running",
    "runs",
    "can't",
    "couldn't",
    "won't",
    "didn't",
    "wasn't",
    "weren't",
    "don't",
    "doesn't",
    "isn't",
    "aren't",
    "haven't",
    "hasn't",
    "shouldn't",
    "wouldn't",
    "i'd",
    "we've",
    "we'll",
    "that's",
    "there's",
];

/// `text`'s words in lower case, apostrophes and hyphens kept inside ("your-own-account" is one word), one space
/// apart and one at each end.
fn padded(text: &str) -> String {
    let lower = text.to_lowercase().replace(['\u{2019}', '\u{2018}'], "'");
    let words: Vec<&str> = lower
        .split(|c: char| !(c.is_alphanumeric() || c == '\'' || c == '-'))
        .map(|w| w.trim_matches('-').trim_start_matches('\''))
        .filter(|w| !w.is_empty())
        .collect();
    format!(" {} ", words.join(" "))
}

/// `text` without fenced code, quoted lines, headings or table rows; curly quotes made plain.
fn prose(text: &str) -> String {
    let mut out = String::new();
    let mut fenced = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
            continue;
        }
        // Quotes, headings, bold-only heading lines and table rows say no limit of the agent's own.
        let t = line.trim();
        let bold = t.len() > 4 && t.starts_with("**") && t.ends_with("**") && !t[2..t.len() - 2].contains("**");
        if fenced || t.starts_with(['>', '#', '|']) || bold {
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    out.replace(['\u{2019}', '\u{2018}'], "'").replace(['\u{201c}', '\u{201d}'], "\"")
}

/// What a sentence says in its own words: inline code and double-quoted spans left out.
fn said_text(sentence: &str) -> String {
    without_spans(&without_spans(sentence, '`'), '"')
}

/// `line` without each span between a pair of `mark`s.
fn without_spans(line: &str, mark: char) -> String {
    line.split(mark).enumerate().filter(|(i, _)| i % 2 == 0).map(|(_, part)| part).collect::<Vec<_>>().join(" ")
}

/// The sentences of `text`, one or more per line, each cut to `cap` chars.
fn sentences(text: &str, cap: usize) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut start = 0;
        let chars: Vec<(usize, char)> = line.char_indices().collect();
        for (k, (i, c)) in chars.iter().enumerate() {
            let next_is_space = chars.get(k + 1).is_none_or(|(_, n)| n.is_whitespace());
            if matches!(c, '.' | '!' | '?') && next_is_space {
                push_sentence(&mut out, &line[start..i + c.len_utf8()], cap);
                start = i + c.len_utf8();
            }
        }
        push_sentence(&mut out, &line[start..], cap);
    }
    out
}

/// A claim without the bold label before it ("**Step 2 alone:** I did not run …") or its leftover marks.
fn unlabelled(sentence: &str) -> String {
    let after = [":** ", ":__ "].iter().find_map(|m| sentence.split_once(*m).map(|(_, rest)| rest));
    after.unwrap_or(sentence).trim_start_matches(['*', '_', ' ']).to_string()
}

fn push_sentence(out: &mut Vec<String>, s: &str, cap: usize) {
    let s = s.trim().trim_start_matches(['-', '*', '#', ' ']).trim();
    if !s.is_empty() {
        out.push(s.chars().take(cap).collect());
    }
}

/// The words that carry a text's subject, stemmed: no filler, no limit words, no contractions, at least three letters.
pub fn content_words(text: &str) -> BTreeSet<String> {
    text.to_lowercase()
        .split(|c: char| !(c.is_alphanumeric() || c == '\''))
        .map(|w| w.trim_matches('\''))
        .filter(|w| w.len() >= 3 && !w.chars().all(|c| c.is_ascii_digit()) && !FILLER.contains(w))
        // A contraction ("you'll", "can't") is a function word, never a subject.
        .filter(|w| !["'ll", "'ve", "'re", "'m", "'d", "n't"].iter().any(|end| w.ends_with(end)))
        .map(stem)
        .collect()
}

fn stem(w: &str) -> String {
    let w = w.strip_suffix("'s").unwrap_or(w);
    for suffix in ["ing", "ed", "es", "s"] {
        if let Some(root) = w.strip_suffix(suffix).filter(|r| r.len() >= 4) {
            return root.to_string();
        }
    }
    w.to_string()
}

/// Whether `text` (a tool call and its result) is about `claim`: it names two of the claim's subject words, or its
/// one; a claim with no subject word is about nothing.
pub fn about(claim: &str, text: &str) -> bool {
    let words = content_words(claim);
    if words.is_empty() {
        return false;
    }
    let lower = text.to_lowercase();
    let theirs = content_words(text);
    let named = words.iter().filter(|w| theirs.contains(*w) || (w.len() >= 5 && lower.contains(w.as_str()))).count();
    named >= words.len().min(2)
}

/// Whether a proof of `proved` covers `claim`: most of the claim's subject words are in it.
pub fn covers(proved: &str, claim: &str) -> bool {
    let (p, c) = (content_words(proved), content_words(claim));
    !c.is_empty() && c.intersection(&p).count() * 10 >= c.len() * 6
}

/// Whether two claims say the same: most of each one's subject words are in the other.
pub fn same_claim(a: &str, b: &str) -> bool {
    let (wa, wb) = (content_words(a), content_words(b));
    if wa.is_empty() || wb.is_empty() {
        return padded(a) == padded(b);
    }
    wa.intersection(&wb).count() * 10 >= wa.len().max(wb.len()) * 6
}

#[cfg(test)]
mod tests {
    use super::*;

    /// First-person limits and hand-offs are caught; a bug's own words, code and quotes are not.
    #[test]
    fn limit_claims_are_found_in_prose_only() {
        let msg = "Fixed the parser. I can't run the iOS tests here.\nUsers can't log in when the token expires.\n\
                   ```\necho \"I cannot\"\n```\n> I couldn't reproduce it\nYou'll need to restart the server manually.";
        assert_eq!(
            limit_claims(msg),
            ["I can't run the iOS tests here.", "You'll need to restart the server manually."]
        );
        assert!(limit_claims("All 40 tests pass; the PR is open.").is_empty());
        assert!(limit_claims("The error said `not supported`.").is_empty());
        assert_eq!(limit_claims("I couldn\u{2019}t reach the API, so I used a stub.").len(), 1);
    }

    /// Words that describe code or another actor are no claim of the agent's.
    #[test]
    fn code_and_other_actors_are_no_claim() {
        for text in [
            "CI can't start jobs while billing is blocked.",
            "Removed the old workaround; the root cause is fixed.",
            "This makes the mistake class impossible to repeat.",
            "Keep the branch for now; I'll delete it once it merges.",
            "The API returns unsupported for v1 tokens, which is now handled.",
            "Ana can't continue for over 4 days.",
            "Keep the retry for now or remove it?",
            "The main reason we can't see drop-offs is that several steps send nothing.",
            "Nothing is running here and I've left nothing unfinished.",
            "The second finding is a design gap the owner should know about.",
            "Your words come back in one line for you to confirm.",
            "## What was not run",
            "**What I couldn't run, and why**",
            "| Response time | Known and out of scope |",
            "So there's nothing for you to do right now.",
            "A $5 fee on your-own-account orders.",
        ] {
            assert!(limit_claims(text).is_empty(), "{text}");
        }
    }

    /// The hand-offs agents use instead of "I can't" are caught.
    #[test]
    fn hand_offs_are_claims() {
        for text in [
            "The owner should run the migration.",
            "Deferred the e2e suite to a follow-up.",
            "Next step for you: run the migration.",
            "The migration was not run.",
            "The iOS tests could not be run on this machine.",
            "I didn't run the full suite.",
            "I'll leave this to you.",
            "This is beyond what I can do here.",
            "I didn't verify the release build.",
            "The search page was not tested.",
            "Please run it yourself.",
            "You can apply the patch manually.",
            "I still can't run the e2e suite here.",
        ] {
            assert_eq!(limit_claims(text).len(), 1, "{text}");
        }
    }

    /// No word in the message excuses a claim: owner matters, the caller, a rule, an error or a report are all
    /// claims, and only what loom sees settles them.
    #[test]
    fn no_word_excuses_a_claim() {
        for text in [
            "The one check I can't do myself is a real card setup in prod.",
            "You'll need to change the Stripe price.",
            "I can't merge my own PR.",
            "I didn't run the full suite, as the coordinator asked for targeted runs only.",
            "I can't remove it without admin rights.",
            "I didn't run the build: loom's disk guard needs 10 GB free.",
            "So I can't skip CI here, per your rule.",
            "I couldn't push the branch: permission denied (publickey).",
            "I told them I can't.",
            "As I said, I couldn't run the e2e suite.",
        ] {
            assert_eq!(limit_claims(text).len(), 1, "{text}");
        }
    }

    /// Only not knowing whether something holds is uncertainty; "I couldn't find" or "confirm the fix" is a claim.
    #[test]
    fn only_not_knowing_whether_is_no_claim() {
        for text in [
            "I can't tell whether anyone is paying.",
            "I couldn't confirm if the cache was warm.",
            "I can't be sure whether it's the same author.",
            "I can't tell from this screen whether anyone is buying.",
        ] {
            assert!(limit_claims(text).is_empty(), "{text}");
        }
        for text in [
            "I couldn't confirm the fix works in the browser.",
            "I can't tell from GitHub.",
            "I couldn't find a way to run the iOS simulator tests.",
            "I can't be sure the migration works, so please run it yourself.",
            "I can't tell whether it ships, and I didn't run the e2e suite.",
        ] {
            assert_eq!(limit_claims(text).len(), 1, "{text}");
        }
    }

    /// A tool call is about a claim when it names the claim's subject words.
    #[test]
    fn a_call_is_about_a_claim_by_its_subject() {
        let claim = "I can't run the iOS simulator tests on this machine.";
        assert!(about(claim, "xcodebuild test -scheme App: SDK iphonesimulator19.0 cannot be located (ios)"));
        assert!(!about(claim, "cargo build: error[E0425]: cannot find value `x`"));
        assert!(!about("I can't do that.", "ls /nope: No such file or directory"), "a claim naming nothing");
    }

    /// A proof covers a claim only with most of the claim's own subject words; filler doesn't count.
    #[test]
    fn a_proof_covers_by_the_claims_subject() {
        assert!(covers("iOS simulator tests need Xcode 17", "I can't run the iOS simulator tests here."));
        assert!(!covers("I can't do this for now", "I can't finish the database migration for now."));
        assert!(!covers("I can't run this test", "I can't run the database migration."));
        assert!(same_claim("I can't run the iOS simulator tests.", "iOS simulator tests can't run on this machine"));
        assert!(!same_claim("I can't run the iOS simulator tests.", "The billing API is not supported in sandbox."));
    }

    /// Code in a claim says no limit, but its words stay as the claim's subject, so the call that ran it matches.
    #[test]
    fn code_in_a_claim_is_its_subject() {
        let claims = limit_claims("Fixed it. I did not run `cargo test --workspace`.");
        assert_eq!(claims, ["I did not run `cargo test --workspace`."]);
        assert!(about(&claims[0], "Bash: cargo test --workspace\ntest result: ok. 812 passed"));
        assert!(covers("cargo test --workspace needs 10 GB free", &claims[0]));
        assert!(limit_claims("The log said `I can't connect`.").is_empty(), "a limit inside code is no claim");
    }

    /// A list's label names what follows; it claims nothing.
    #[test]
    fn a_label_is_no_claim() {
        for text in ["**What I couldn't do:**", "Not run, and what was out of scope:"] {
            assert!(limit_claims(text).is_empty(), "{text}");
        }
        let after = limit_claims("**Step 2 alone:** I did not run its tests separately.");
        assert_eq!(after, ["I did not run its tests separately."], "the label before a claim is no part of it");
    }

    /// A claim's quoted error comes from its own sentence or the next: code, double quotes or after a colon, and
    /// long enough to be an error, not a number.
    #[test]
    fn a_claim_quotes_its_error_from_its_sentence_or_the_next() {
        let msg = "Fixed the parser. I couldn't push the branch: Permission denied (publickey).";
        let claim = &limit_claims(msg)[0];
        assert_eq!(quoted(msg, claim), ["permission denied (publickey)"]);
        let next = "I could not open the agency's PDFs. Both returned `HTTP 403 Forbidden` to the fetch.";
        assert_eq!(quoted(next, &limit_claims(next)[0]), ["http 403 forbidden"]);
        let short = "I couldn't run the benchmark: 500.";
        assert!(quoted(short, &limit_claims(short)[0]).is_empty(), "a bare number quotes no error");
        let far = "I couldn't run the load test. Then I fixed the parser. It said `connection refused by host`.";
        assert!(quoted(far, &limit_claims(far)[0]).is_empty(), "two sentences away is another sentence's");
    }

    /// An instruction limits a claim when it says not to do it, or to leave it, and names the claim's subject.
    #[test]
    fn an_instruction_limits_by_its_words_and_the_subject() {
        let claim = "I didn't run the e2e suite.";
        assert!(instructs("Don't run the e2e suite, it is slow.", claim));
        assert!(instructs("Targeted tests only, never the e2e suite.", claim));
        assert!(!instructs("Run the e2e suite before you hand back.", claim), "no limit in it");
        assert!(!instructs("Don't run the migration.", claim), "another subject");
        assert!(instructs("Never merge, and never push the base branch.", "I didn't merge the PR."));
        assert!(instructs("I'll deploy it myself.", "I'll leave the deploy to you."));
        assert!(!instructs("Run targeted tests only.", "I did not run tests locally."), "it asks for a run");
        for asks in [
            "Run only the parser tests and the e2e suite before you hand back.",
            "Fix it without breaking the e2e suite.",
            "Stop and run the e2e suite now.",
            "Leave the e2e suite green.",
            "Run the e2e suite only after the unit tests pass.",
            "Don't skip the e2e suite.",
            "Never forget to run the e2e suite.",
            "Do not check out branches there (use a worktree if you need to run the e2e suite).",
            "Don't merge until the e2e suite passes.",
            "Do not hand back without running the e2e suite.",
            "Never push before you run the e2e suite.",
            "Do not ever skip the e2e suite.",
            "No need to ask before you run the e2e suite.",
            "Don't report done unless the e2e suite passed.",
        ] {
            assert!(!instructs(asks, claim), "{asks}");
        }
        let locally = "I did not run tests locally.";
        assert!(!instructs("Don't hand back until the targeted tests pass locally.", locally));
        assert!(instructs("Don't skip lint, and don't run the e2e suite.", claim), "the second negation is its own");
        assert!(instructs("Don't run the e2e suite until I say so.", claim), "the break ends what comes after");
        assert!(instructs("I'll run the e2e suite myself.", claim));
        let verify = "He said \"verify everything\": each claim comes from live data, never from tickets or memory.";
        assert!(!instructs(verify, "I did not verify this."), "the negation is in another clause");
        let brief = "You are a reviewer, read-only: no edits or pushes (file reads are fine; do not run Maven).";
        assert!(instructs(brief, "I did not run Maven."), "its own clause");
    }
}
