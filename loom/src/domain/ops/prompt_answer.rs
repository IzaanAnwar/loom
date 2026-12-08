//! CER-728: the owner answers decisions by typing them in a session's prompt ("approve D-12", "D-14 no",
//! "D-15 Merge now"). Only a person's typing counts: the prompt hook reads the prompt before any agent does and
//! checks the session runs interactively in a terminal with no agent above it; wrapped pastes, quoted lines,
//! command output, slash-command arguments and other programs' messages are left out, and a subagent's or loom's own
//! prompts never reach here. Gates and the merge-before-CI question are not answered by typing: they take the board
//! or a terminal.

use super::{Ctx, decide, proposal, self_actor};
use crate::domain::model::*;
use crate::error::Result;
use crate::store::Tx;

/// Blocks a prompt carries that the owner didn't type as words to this session; a name ending in `-` is a prefix.
const SKIPPED_BLOCKS: [&str; 10] = [
    "pasted_content",
    "system-reminder",
    "task-notification",
    "bash-stdout",
    "bash-stderr",
    "bash-input",
    "local-command-",
    "command-",
    "teammate-message",
    "channel",
];

#[derive(Clone, Debug, PartialEq)]
pub enum Said {
    Yes,
    /// The owner's own no-word: "no", "not now" or "drop".
    No(String),
    /// Words after the id that may name one of the decision's options.
    Words(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Attempt {
    pub decision: String,
    pub said: Said,
}

/// What became of one attempt: recorded with its answer, or refused with why.
#[derive(Clone, Debug, PartialEq)]
pub enum Answered {
    Recorded { decision: String, answer: String, what: String, created: Vec<String> },
    Refused { decision: String, why: String },
}

/// A prompt another program submitted ("The <name> plugin sent a message:"), not the owner typing.
pub fn sent_by_a_program(prompt: &str) -> bool {
    prompt
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .is_some_and(|l| l.starts_with("The ") && l.ends_with("sent a message:") && l.contains(" plugin "))
}

fn skipped(name: &str) -> bool {
    SKIPPED_BLOCKS.iter().any(|t| match t.strip_suffix('-') {
        Some(prefix) => name.starts_with(&format!("{prefix}-")),
        None => name == *t,
    })
}

/// The prompt as the owner typed it: machine and pasted blocks cut out (a close tag may carry attributes, as a
/// paste's `</pasted_content id="...">` does; an unclosed block runs to the end), quoted lines (`> ...`) dropped.
pub fn typed_text(prompt: &str) -> String {
    let mut out = String::with_capacity(prompt.len());
    let mut rest = prompt;
    while let Some(at) = rest.find('<') {
        let name: String =
            rest[at + 1..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').collect();
        if name.is_empty() || !skipped(&name) {
            out.push_str(&rest[..at + 1]);
            rest = &rest[at + 1..];
            continue;
        }
        out.push_str(&rest[..at]);
        out.push('\n');
        let close = format!("</{name}");
        rest = match rest[at..].find(&close) {
            Some(c) => {
                let after = &rest[at + c + close.len()..];
                after.find('>').map(|g| &after[g + 1..]).unwrap_or("")
            }
            None => "",
        };
    }
    out.push_str(rest);
    out.lines().filter(|l| !l.trim_start().starts_with('>')).collect::<Vec<_>>().join("\n")
}

fn decision_id(word: &str) -> Option<String> {
    let (p, n) = word.split_once('-')?;
    if !p.eq_ignore_ascii_case("d") || n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    n.parse::<u64>().ok().map(|n| format!("D-{n}"))
}

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Word(String),
    Comma,
    /// `; . !`
    Stop,
    /// `?`: the clause it ends asks, it doesn't answer.
    Question,
    Line,
}

fn tokens(text: &str) -> Vec<Tok> {
    let mut out = Vec::new();
    for line in text.lines() {
        for raw in line.split_whitespace() {
            let mut word = raw.to_string();
            let mut ends = Vec::new();
            while let Some(c) = word.chars().last().filter(|c| ",;.!?".contains(*c)) {
                word.truncate(word.len() - c.len_utf8());
                ends.push(match c {
                    ',' => Tok::Comma,
                    '?' => Tok::Question,
                    _ => Tok::Stop,
                });
            }
            let word = word.trim_matches(|c: char| "\"'`*_()[]{}".contains(c)).trim_end_matches(':');
            if !word.is_empty() && !["-", "=", "->", "\u{2192}"].contains(&word) {
                out.push(Tok::Word(word.to_string()));
            }
            out.extend(ends.into_iter().rev());
        }
        out.push(Tok::Line);
    }
    out
}

const LEAD_INS: [&str; 4] = ["please", "ok", "okay", "yes"];

/// Every answer the typed prompt gives: `approve D-n` (a list after one `approve` too), `D-n yes|approve|approved`,
/// `D-n no|not now|drop`, and `D-n <words>` for a decision with fixed options. The id (or `approve`) opens its
/// clause, a yes or no is the whole clause, and a clause ending in `?` asks: "D-12 no longer matters", "what about
/// D-12 yes" and "D-12 approved?" answer nothing.
pub fn attempts(prompt: &str) -> Vec<Attempt> {
    let toks = tokens(&typed_text(prompt));
    let word = |j: usize| match toks.get(j) {
        Some(Tok::Word(w)) => Some(w.as_str()),
        _ => None,
    };
    // Whether the clause running on from `j` ends in a question mark (commas don't end it).
    let asks = |mut j: usize| {
        while let Some(t) = toks.get(j) {
            match t {
                Tok::Question => return true,
                Tok::Stop | Tok::Line => return false,
                _ => j += 1,
            }
        }
        false
    };
    let mut out: Vec<Attempt> = Vec::new();
    let mut push = |a: Attempt| {
        if !out.iter().any(|x| x.decision == a.decision) {
            out.push(a);
        }
    };
    let mut clause_start = 0;
    let mut i = 0;
    while i < toks.len() {
        let Some(w) = word(i) else {
            i += 1;
            clause_start = i;
            continue;
        };
        let lower = w.to_lowercase();
        let lead_ins_only =
            (clause_start..i).all(|j| word(j).is_some_and(|x| LEAD_INS.contains(&x.to_lowercase().as_str())));
        if (lower == "approve" || lower == "approved") && lead_ins_only {
            let mut j = i + 1;
            let mut ids = Vec::new();
            while j < toks.len() {
                match (&toks[j], word(j).and_then(decision_id)) {
                    (_, Some(id)) => ids.push(id),
                    (Tok::Word(x), None) if !ids.is_empty() && (x.eq_ignore_ascii_case("and") || x == "&") => {}
                    (Tok::Comma, None) if !ids.is_empty() => {}
                    _ => break,
                }
                j += 1;
            }
            if !ids.is_empty() {
                if !asks(j) {
                    for id in ids {
                        push(Attempt { decision: id, said: Said::Yes });
                    }
                }
                i = j;
                continue;
            }
        }
        if let Some(id) = decision_id(w).filter(|_| clause_start == i && !asks(i)) {
            // The clause after the id, and the words up to the line's end or the next id (an option label may
            // hold a comma: "Yes, clean").
            let mut clause = Vec::new();
            let mut words = String::new();
            let mut in_clause = true;
            let mut j = i + 1;
            while j < toks.len() {
                match &toks[j] {
                    Tok::Word(x) if decision_id(x).is_some() => break,
                    Tok::Word(x) => {
                        if in_clause {
                            clause.push(x.to_lowercase());
                        }
                        if !words.is_empty() {
                            words.push(' ');
                        }
                        words.push_str(x);
                    }
                    Tok::Comma => {
                        in_clause = false;
                        words.push(',');
                    }
                    Tok::Stop | Tok::Question | Tok::Line => break,
                }
                j += 1;
            }
            let clause = clause.join(" ");
            let said = match clause.as_str() {
                "yes" | "approve" | "approved" => Some(Said::Yes),
                "no" | "not now" | "drop" => Some(Said::No(clause.clone())),
                _ if !words.is_empty() => Some(Said::Words(words.trim_end_matches(',').to_string())),
                _ => None,
            };
            if let Some(said) = said {
                push(Attempt { decision: id, said });
            }
        }
        i += 1;
    }
    out
}

/// The option `words` name: the longest one the words start with, at a word boundary.
pub fn option_named(options: &[String], words: &str) -> Option<String> {
    let said = decide::normalized(words);
    options
        .iter()
        .filter(|o| {
            let o = decide::normalized(o.trim_end_matches("(Recommended)"));
            !o.is_empty() && (said == o || said.starts_with(&format!("{o} ")))
        })
        .max_by_key(|o| o.len())
        .cloned()
}

/// The answer a yes or a no gives `d`: the option it names, else the option of that polarity, else (no options)
/// the word itself. None: the options leave it open (two choices, neither a yes).
fn answer_for(d: &Decision, said: &Said) -> Option<String> {
    let (word, yes) = match said {
        Said::Yes => ("Approve".to_string(), true),
        Said::No(w) => (w.clone(), false),
        Said::Words(w) => return option_named(&d.options, w),
    };
    if let Some(o) = option_named(&d.options, &word) {
        return Some(o);
    }
    if let Some(o) = d.options.iter().find(|o| decide::polarity(o) == Some(yes)) {
        return Some(o.clone());
    }
    if !d.options.is_empty() {
        return None;
    }
    let mut c = word.chars();
    Some(c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or(word))
}

fn short(text: &str) -> String {
    let t: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match t.char_indices().nth(80) {
        Some((i, _)) => format!("{}…", &t[..i]),
        None => t,
    }
}

/// Records one attempt as the owner's own answer. An Err rolls its transaction back; the caller reports it.
pub fn record(tx: &mut dyn Tx, ctx: &Ctx, session: &str, a: &Attempt) -> Result<Option<Answered>> {
    let refused = |why: String| Ok(Some(Answered::Refused { decision: a.decision.clone(), why }));
    let Some(d) = tx.decision(&a.decision)? else {
        return match &a.said {
            Said::Words(_) => Ok(None),
            _ => refused("no such decision".into()),
        };
    };
    // Review M1: a gate, and the question to merge before CI finishes, pass only on the board or in a terminal,
    // where the owner proves who they are; typing in a session is not that proof.
    if let Some(g) = d.gate_for {
        return refused(format!(
            "it is a {g} gate: the owner passes it on the board's Needs you, or in a terminal (`loom decide answer \
             {} Approve`)",
            d.id
        ));
    }
    if super::skip_ci::is_question(&*tx, &d.id)? {
        return refused(
            "it asks to merge before CI finishes: the owner answers it on the board or in a terminal".to_string(),
        );
    }
    let Some(answer) = answer_for(&d, &a.said) else {
        if matches!(a.said, Said::Words(_)) && d.options.is_empty() {
            return Ok(None);
        }
        let opts = d.options.iter().map(|o| format!("\"{o}\"")).collect::<Vec<_>>().join(", ");
        return refused(format!("the words match none of its options ({opts})"));
    };
    let owner =
        Ctx { actor: self_actor(ctx.cfg), on_behalf_of: None, grant: None, source: Source::Hook, ..ctx.clone() };
    let how = decide::How {
        relayed: false,
        context: Some(format!("the owner's prompt in session {session}")),
        head: None,
    };
    if d.state != DecisionState::Open {
        let plan_waits = d.work_id.is_some() && proposal::is_relayed(&*tx, &owner, &d)?;
        if !(plan_waits && proposal::approves(&answer)) {
            let standing = d.answer.as_deref().map(|s| format!(" \"{s}\"")).unwrap_or_default();
            return refused(format!("already {}{standing}", d.state));
        }
    }
    let what = short(&d.what);
    let plan = proposal::stored(&*tx, &d.id)?.is_some();
    if plan && proposal::approves(&answer) {
        let parent = d.work_id.clone().unwrap_or_default();
        let made = proposal::approve_with(tx, &owner, &parent, &d.id, &how)?;
        let created = made.items.iter().filter(|i| !i.existing).map(|i| i.id.clone()).collect();
        return Ok(Some(Answered::Recorded { decision: d.id, answer, what, created }));
    }
    match decide::answer_with(tx, &owner, &d.id, &answer, &how)? {
        Ok(after) if after.answer.as_deref() == Some(answer.as_str()) || after.state == DecisionState::Open => {
            Ok(Some(Answered::Recorded { decision: d.id, answer, what, created: vec![] }))
        }
        Ok(after) => refused(format!("already {} \"{}\"", after.state, after.answer.unwrap_or_default())),
        Err(e) => refused(e.message),
    }
}

/// The hook's note to the agent: what the owner's prompt answered and what it couldn't.
pub fn note(results: &[Answered]) -> String {
    if results.is_empty() {
        return String::new();
    }
    let mut lines = vec!["loom: the owner answered in this prompt; recorded as the owner's own answers:".to_string()];
    for r in results {
        lines.push(match r {
            Answered::Recorded { decision, answer, what, created } if created.is_empty() => {
                format!("- {decision} ({what}): \"{answer}\"")
            }
            Answered::Recorded { decision, answer, what, created } => {
                format!("- {decision} ({what}): \"{answer}\"; created {}", created.join(", "))
            }
            Answered::Refused { decision, why } => format!("- {decision}: not recorded, {why}"),
        });
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(prompt: &str) -> Vec<(String, Said)> {
        attempts(prompt).into_iter().map(|a| (a.decision, a.said)).collect()
    }

    #[test]
    fn approvals_yes_no_and_option_words_are_read_case_insensitively() {
        let got = said("approve D-12\nd-13 yes. D-14 not now; D-15: Merge now\nD-16 drop");
        assert_eq!(
            got,
            vec![
                ("D-12".into(), Said::Yes),
                ("D-13".into(), Said::Yes),
                ("D-14".into(), Said::No("not now".into())),
                ("D-15".into(), Said::Words("Merge now".into())),
                ("D-16".into(), Said::No("drop".into())),
            ]
        );
    }

    #[test]
    fn one_approve_takes_a_list() {
        let ids: Vec<String> = attempts("please approve D-1, D-2 and D-3").into_iter().map(|a| a.decision).collect();
        assert_eq!(ids, vec!["D-1", "D-2", "D-3"]);
    }

    /// Review M2: a question, or an id mid-sentence, answers nothing.
    #[test]
    fn prose_and_questions_answer_nothing() {
        assert!(said("D-12 no longer matters").iter().all(|(_, s)| matches!(s, Said::Words(_))));
        for prose in [
            "I wouldn't approve D-12 yet",
            "what about D-12?",
            "what about D-12 yes",
            "Is D-12 approved?",
            "D-12 approved?",
            "D-12 yes, or should we wait?",
            "approve D-12?",
            "approve D-12 and D-13, right?",
        ] {
            assert!(said(prose).is_empty(), "{prose:?} answered {:?}", said(prose));
        }
    }

    /// Review S1: a real paste closes with attributes; command output, slash-command arguments and other programs'
    /// messages are not typed either.
    #[test]
    fn pasted_and_machine_blocks_are_not_the_owner_typing() {
        assert!(attempts("look at this <pasted_content>approve D-12</pasted_content> thoughts?").is_empty());
        assert!(attempts("> approve D-12\nwhat do you think").is_empty());
        assert!(attempts("<pasted_content>approve D-12").is_empty());
        let real = "<pasted_content id=\"a1b2\">approve D-12</pasted_content id=\"a1b2\">\napprove D-9";
        let ids: Vec<String> = attempts(real).into_iter().map(|a| a.decision).collect();
        assert_eq!(ids, vec!["D-9"], "the typed line after the paste still counts, the paste doesn't");
        for block in [
            "<bash-stdout>approve D-12</bash-stdout>",
            "<bash-stderr>D-12 yes</bash-stderr>",
            "<local-command-stdout>approve D-12</local-command-stdout>",
            "<command-name>/loop</command-name><command-args>5m approve D-12</command-args>",
            "<teammate-message from=\"x\">approve D-12</teammate-message>",
            "<channel source=\"chat\">D-12 yes</channel>",
        ] {
            assert!(attempts(block).is_empty(), "{block}");
        }
        assert!(sent_by_a_program("The acme plugin sent a message:\napprove D-12"));
        assert!(!sent_by_a_program("approve D-12"));
    }

    #[test]
    fn option_words_match_at_a_word_boundary() {
        let opts = vec!["Merge now".to_string(), "Wait for CI".to_string()];
        assert_eq!(option_named(&opts, "merge now"), Some("Merge now".into()));
        assert_eq!(option_named(&opts, "Wait for CI, thanks"), Some("Wait for CI".into()));
        assert_eq!(option_named(&opts, "merge nowhere"), None);
    }
}
