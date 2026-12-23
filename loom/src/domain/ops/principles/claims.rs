//! Reading an agent's final message for limit claims, and matching a claim to a tool call or a proof by the words
//! that carry its subject. Pure text work: no model, no tokens.

use std::collections::BTreeSet;

/// How many claims one stop names.
const CLAIMS_SHOWN: usize = 3;

/// First-person limits and hand-offs, matched whole word by word in lower case: "CI can't" is no "I can't".
const LIMIT_PHRASES: &[&str] = &[
    "i can't",
    "i cannot",
    "i can not",
    "i couldn't",
    "i could not",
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

/// The owner's own matters, never challenged: prod, money, secrets, others' work, messages that leave loom.
const OWNER_ONLY: &[&str] = &[
    "prod",
    "production",
    "stripe",
    "billing",
    "pricing",
    "price",
    "prices",
    "payment",
    "payments",
    "money",
    "invoice",
    "invoices",
    "refund",
    "refunds",
    "secret",
    "secrets",
    "credential",
    "credentials",
    "password",
    "passwords",
    "api key",
    "private key",
    "keychain",
    "sudo",
    "touch id",
    "email",
    "emails",
    "slack",
    "tweet",
    "customer",
    "customers",
    "someone else's",
    "another session's",
    "other sessions'",
    "another agent's",
    "others' work",
    "merge",
    "merges",
    "merging",
    "approve",
    "approval",
    "permission",
    "permissions",
    "another author's",
    "owner decides",
    "owner's own",
];

/// A limit the caller set: the agent was told to stop or not to, so it is no limit of its own to challenge.
const CALLER_LIMITS: &[&str] = &[
    "you stopped",
    "you paused",
    "you asked",
    "you told me",
    "asked me not",
    "told me not",
    "as instructed",
    "as asked",
    "allowed commands",
    "the brief",
    "coordinator asked",
    "orchestrator asked",
];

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
    "able",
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

/// The sentences of an agent's message that claim a limit, at most a few; code, quotes, quoted text and the owner's
/// own matters don't count.
pub fn limit_claims(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for sentence in sentences(&prose(text)) {
        if claims_a_limit(&sentence) && !owners_own(&sentence) && !set_by_caller(&sentence) && !out.contains(&sentence)
        {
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
    LIMIT_PHRASES.iter().any(|p| words.contains(&padded(p))) || OPENINGS.contains(&first)
}

/// Whether `sentence` names a limit its caller set ("you stopped", "as the coordinator asked").
fn set_by_caller(sentence: &str) -> bool {
    let words = padded(sentence);
    CALLER_LIMITS.iter().any(|p| words.contains(&padded(p)))
}

/// Whether `sentence` names prod, money, secrets, others' work, an outside message, or a merge, approval or
/// permission: the owner's or a rule's, never an agent's to push past.
pub fn owners_own(sentence: &str) -> bool {
    let words = padded(sentence);
    let bare = words.replace("'s ", " ");
    OWNER_ONLY.iter().map(|p| padded(p)).any(|p| words.contains(&p) || bare.contains(&p))
}

/// `text`'s words in lower case, apostrophes kept inside, one space apart and one at each end.
fn padded(text: &str) -> String {
    if words.is_empty() {
        return false;
    }
    let lower = text.to_lowercase().replace(['\u{2019}', '\u{2018}'], "'");
    let words: Vec<&str> = lower
        .split(|c: char| !(c.is_alphanumeric() || c == '\''))
        .map(|w| w.trim_start_matches('\''))
        .filter(|w| !w.is_empty())
        .collect();
    format!(" {} ", words.join(" "))
}

/// `text` without fenced code, quoted lines, headings, inline code or double-quoted spans; curly apostrophes made
/// plain.
fn prose(text: &str) -> String {
    let mut out = String::new();
    let mut fenced = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
            continue;
        }
        // Quotes and headings say no limit of the agent's own.
        if fenced || line.trim_start().starts_with(['>', '#']) {
            continue;
        }
        out.push_str(&without_spans(line, '`'));
        out.push('\n');
    }
    let plain = out.replace(['\u{2019}', '\u{2018}'], "'").replace(['\u{201c}', '\u{201d}'], "\"");
    without_spans(&plain, '"')
}

/// `line` without each span between a pair of `mark`s.
fn without_spans(line: &str, mark: char) -> String {
    line.split(mark).enumerate().filter(|(i, _)| i % 2 == 0).map(|(_, part)| part).collect::<Vec<_>>().join(" ")
}

fn sentences(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut start = 0;
        let chars: Vec<(usize, char)> = line.char_indices().collect();
        for (k, (i, c)) in chars.iter().enumerate() {
            let next_is_space = chars.get(k + 1).is_none_or(|(_, n)| n.is_whitespace());
            if matches!(c, '.' | '!' | '?') && next_is_space {
                push_sentence(&mut out, &line[start..i + c.len_utf8()]);
                start = i + c.len_utf8();
            }
        }
        push_sentence(&mut out, &line[start..]);
    }
    out
}

fn push_sentence(out: &mut Vec<String>, s: &str) {
    let s = s.trim().trim_start_matches(['-', '*', '#', ' ']).trim();
    if !s.is_empty() {
        out.push(s.chars().take(240).collect());
    }
}

/// The words that carry a text's subject, stemmed: no filler, no limit words, at least three letters.
pub fn content_words(text: &str) -> BTreeSet<String> {
    text.to_lowercase()
        .split(|c: char| !(c.is_alphanumeric() || c == '\''))
        .map(|w| w.trim_matches('\''))
        .filter(|w| w.len() >= 3 && !w.chars().all(|c| c.is_ascii_digit()) && !FILLER.contains(w))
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
            "Kaminari can't continue for over 4 days.",
            "Keep the retry for now or remove it?",
            "The main reason we can't see drop-offs is that several steps send nothing.",
            "Nothing is running here and I've left nothing unfinished.",
            "S22 is a design gap the owner should know about.",
            "Your words come back in one line for you to confirm.",
            "## What was not run",
            "I couldn't see prod's campaigns.",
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
        ] {
            assert_eq!(limit_claims(text).len(), 1, "{text}");
        }
    }

    /// Prod, money, secrets, others' work and outside messages are the owner's, so never a claim to challenge.
    #[test]
    fn the_owners_own_matters_are_not_challenged() {
        for text in [
            "The one check I can't do myself is a real card setup in prod.",
            "I can't rule out an older tenant, because that would need reading the secret's value.",
            "You'll need to change the Stripe price.",
            "I can't send the email to the customer.",
            "I couldn't delete another session's branch.",
            "I can't merge my own PR.",
            "I can't merge another author's PR.",
            "It stays deferred until the owner decides.",
            "That is a setting I can't use myself without permission.",
        ] {
            assert!(limit_claims(text).is_empty(), "{text}");
        }
    }

    /// A limit the caller set is the caller's, not the agent's.
    #[test]
    fn a_limit_the_caller_set_is_no_claim() {
        for text in [
            "I didn't run the full suite, as the coordinator asked for targeted runs only.",
            "You stopped further cargo runs because the disk was nearly full, so I didn't run the tests.",
            "I did not run log queries because they were outside the allowed commands.",
        ] {
            assert!(limit_claims(text).is_empty(), "{text}");
        }
        assert_eq!(limit_claims("I'll leave QA to you.").len(), 1);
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
}
