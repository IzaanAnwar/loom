//! The owner answers decisions by typing them in a session's prompt, each answer a line of its own ("approve D-12",
//! "D-14 no", "D-15 Merge now"). Only a person's typing counts: the prompt hook reads the prompt before any agent does
//! and checks the session runs interactively in a terminal with no agent above it. A prompt that holds a block loom
//! doesn't know, or opens with another program's "... sent a message:" line, answers nothing; pastes, quoted lines,
//! command output and slash-command arguments are cut out, and a subagent's or loom's own prompts never reach here.
//! Gates and the merge-before-CI question are not answered by typing: they take the board or a terminal.

use super::{Ctx, decide, proposal, self_actor};
use crate::domain::model::*;
use crate::error::Result;
use crate::store::Tx;

/// Blocks known to sit inside a prompt the owner typed; their contents are cut. A name ending in `-` is a prefix.
const CUT_BLOCKS: [&str; 7] =
    ["pasted_content", "system-reminder", "bash-stdout", "bash-stderr", "bash-input", "local-command-", "command-"];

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

/// A first line saying another program or session sent the prompt ("The <name> plugin sent a message:",
/// "Another Claude session sent a message:").
fn sent_by_a_program(text: &str) -> bool {
    text.lines().map(str::trim).find(|l| !l.is_empty()).is_some_and(|l| {
        let l = l.to_lowercase();
        l.contains(" sent ") && l.ends_with("message:")
    })
}

fn cut(name: &str) -> bool {
    CUT_BLOCKS.iter().any(|t| match t.strip_suffix('-') {
        Some(prefix) => name.starts_with(&format!("{prefix}-")),
        None => name == *t,
    })
}

/// The tag name a `<` opens, when it looks like one.
fn tag_name(after: &str) -> Option<&str> {
    let end = after.find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_')).unwrap_or(after.len());
    let name = &after[..end];
    name.starts_with(|c: char| c.is_ascii_alphabetic()).then_some(name)
}

/// Whether `<name` at the start of `rest` opens a block that closes later (`</name>` or `</name attr...>`).
fn closed_block(rest: &str, name: &str) -> bool {
    let bounded = |s: &str| s.starts_with(|c: char| c == '>' || c.is_whitespace());
    let close = format!("</{name}");
    bounded(&rest[1 + name.len()..]) && rest.match_indices(&close).any(|(at, _)| bounded(&rest[at + close.len()..]))
}

/// The prompt as the owner typed it, or None when it isn't the owner's typing: it holds a block not in
/// `CUT_BLOCKS`, or opens with another program's message line. Known blocks are cut (a close tag may carry
/// attributes, as a paste's `</pasted_content id="...">` does; an unclosed one runs to the end), quoted lines
/// (`> ...`) dropped.
pub fn typed_text(prompt: &str) -> Option<String> {
    let mut out = String::with_capacity(prompt.len());
    let mut rest = prompt;
    while let Some(at) = rest.find('<') {
        let Some(name) = tag_name(&rest[at + 1..]) else {
            out.push_str(&rest[..at + 1]);
            rest = &rest[at + 1..];
            continue;
        };
        if !cut(name) {
            if closed_block(&rest[at..], name) {
                return None;
            }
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
    let typed = out.lines().filter(|l| !l.trim_start().starts_with('>')).collect::<Vec<_>>().join("\n");
    (!sent_by_a_program(&typed)).then_some(typed)
}

fn decision_id(word: &str) -> Option<String> {
    let (p, n) = word.split_once('-')?;
    if !p.eq_ignore_ascii_case("d") || n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    n.parse::<u64>().ok().map(|n| format!("D-{n}"))
}

/// A word without the marks around it: quotes, emphasis, brackets, a trailing `:` or `,`.
fn bare(word: &str) -> &str {
    word.trim_matches(|c: char| "\"'`*_()[]{}".contains(c)).trim_end_matches([':', ','])
}

/// Every answer the typed prompt gives, each on a line of its own (see `answer_line`); the first answer to a
/// decision wins.
pub fn attempts(prompt: &str) -> Vec<Attempt> {
    let Some(text) = typed_text(prompt) else {
        return Vec::new();
    };
    let mut out: Vec<Attempt> = Vec::new();
    for a in text.lines().flat_map(answer_line) {
        if !out.iter().any(|x| x.decision == a.decision) {
            out.push(a);
        }
    }
    out
}

/// The answers a line gives when the whole line is an answer: `approve D-n` (or a list, `approve D-1, D-2 and D-3`),
/// `D-n yes|approve|approved`, `D-n no|not now|drop`, or `D-n <option words>`. A line that opens with anything else
/// or holds a `?` answers nothing: "Next: D-12, the certificate", "D-12 approved?".
fn answer_line(line: &str) -> Vec<Attempt> {
    let line = line.trim().trim_end_matches(['.', '!']).trim_end();
    if line.contains('?') {
        return Vec::new();
    }
    let (head, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
    let head = bare(head);
    if head.eq_ignore_ascii_case("approve") || head.eq_ignore_ascii_case("approved") {
        return approved_list(rest).into_iter().map(|decision| Attempt { decision, said: Said::Yes }).collect();
    }
    let Some(decision) = decision_id(head) else {
        return Vec::new();
    };
    let words = rest.trim().trim_start_matches([':', '-', '=']).trim();
    let said = match decide::normalized(words).as_str() {
        "" => return Vec::new(),
        "yes" | "approve" | "approved" => Said::Yes,
        no @ ("no" | "not now" | "drop") => Said::No(no.to_string()),
        _ => Said::Words(words.to_string()),
    };
    vec![Attempt { decision, said }]
}

/// The ids after `approve` when they are all that follows: `D-1, D-2 and D-3`.
fn approved_list(rest: &str) -> Vec<String> {
    let mut ids = Vec::new();
    for word in rest.split_whitespace() {
        let word = bare(word);
        match decision_id(word) {
            Some(id) => ids.push(id),
            None if !ids.is_empty() && (word.is_empty() || word.eq_ignore_ascii_case("and") || word == "&") => {}
            None => return Vec::new(),
        }
    }
    ids
}

/// The option `words` name: the one they are, ignoring case, punctuation and a "(Recommended)" mark.
pub fn option_named(options: &[String], words: &str) -> Option<String> {
    let said = decide::normalized(words);
    options
        .iter()
        .find(|o| {
            let o = decide::normalized(o.trim_end_matches("(Recommended)"));
            !o.is_empty() && said == o
        })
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
    // A gate, and the question to merge before CI finishes, pass only on the board or in a terminal,
    // where the owner proves who they are; typing in a session is not that proof.
    if let Some(g) = d.gate_for {
        return refused(format!(
            "it is a {g} gate: the owner passes it on the board's Needs you, or in a terminal (`loom decide answer \
             {} Approve`)",
            d.id
        ));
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
        let got = said("approve D-12\nd-13 yes.\nD-14 not now\nD-15: Merge now\nD-16 drop\nD-17 approved!");
        assert_eq!(
            got,
            vec![
                ("D-12".into(), Said::Yes),
                ("D-13".into(), Said::Yes),
                ("D-14".into(), Said::No("not now".into())),
                ("D-15".into(), Said::Words("Merge now".into())),
                ("D-16".into(), Said::No("drop".into())),
                ("D-17".into(), Said::Yes),
            ]
        );
    }

    #[test]
    fn one_approve_takes_a_list() {
        let ids: Vec<String> = attempts("approve D-1, D-2 and D-3").into_iter().map(|a| a.decision).collect();
        assert_eq!(ids, vec!["D-1", "D-2", "D-3"]);
        assert!(attempts("approve D-1, D-2 and the rest").is_empty());
    }

    /// Only a line that is all answer counts: an id in a sentence, prose around it, or a question answers nothing.
    #[test]
    fn prose_and_questions_answer_nothing() {
        assert!(said("D-12 no longer matters").iter().all(|(_, s)| matches!(s, Said::Words(_))));
        for prose in [
            "Next: both pages with the new times, D-2243, certificate and heartbeat.",
            "Owner needed: D-2258 Approve",
            "I wouldn't approve D-12 yet",
            "ok approve D-12, then carry on",
            "please approve D-12",
            "what about D-12?",
            "what about D-12 yes",
            "Is D-12 approved?",
            "D-12 approved?",
            "D-12 yes, or should we wait?",
            "approve D-12?",
            "approve D-12 and D-13, right?",
            "approve D-12 when CI is green",
        ] {
            assert!(said(prose).is_empty(), "{prose:?} answered {:?}", said(prose));
        }
    }

    /// A real paste closes with attributes; command output and slash-command arguments are not typed either.
    #[test]
    fn pasted_and_command_blocks_are_cut() {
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
        ] {
            assert!(attempts(block).is_empty(), "{block}");
        }
        let generics = "Vec<String> is fine\napprove D-12";
        assert_eq!(said(generics), vec![("D-12".into(), Said::Yes)], "an unclosed `<` is plain text");
    }

    /// Any block loom doesn't know makes the whole prompt another program's: none of its lines count.
    #[test]
    fn a_prompt_with_an_unknown_block_answers_nothing() {
        for prompt in [
            "<foo>notes</foo>\napprove D-12",
            "approve D-12\n<foo bar=\"1\">x</foo bar=\"1\">",
            "<task-notification>done</task-notification>\nD-12 yes",
            "<teammate-message from=\"x\">approve D-12</teammate-message>",
            "<channel source=\"chat\">D-12 yes</channel>",
        ] {
            assert!(said(prompt).is_empty(), "{prompt:?} answered {:?}", said(prompt));
        }
    }

    /// A subagent's hand-back as it reaches the lead session.
    #[test]
    fn a_hand_back_answers_nothing() {
        let hand_back = "Another Claude session sent a message:\n<agent-message from=\"lead/builder-7\">\nDone: PR \
                         open.\nD-2258 Approve\nOwner needed: D-2258 Approve\n</agent-message>";
        assert!(said(hand_back).is_empty(), "{:?}", said(hand_back));
        assert!(said("Another Claude session sent a message:\napprove D-12").is_empty(), "the preamble alone");
        assert!(said("The acme plugin sent a message:\napprove D-12").is_empty());
        assert!(said("<system-reminder>x</system-reminder>\nThe acme plugin sent a message:\nD-12 yes").is_empty());
        assert_eq!(said("approve D-12\nthe builder sent a message:"), vec![("D-12".into(), Said::Yes)]);
    }

    #[test]
    fn option_words_match_a_whole_option() {
        let opts = vec!["Merge now".to_string(), "Wait for CI (Recommended)".to_string()];
        assert_eq!(option_named(&opts, "merge now"), Some("Merge now".into()));
        assert_eq!(option_named(&opts, "wait for CI"), Some("Wait for CI (Recommended)".into()));
        assert_eq!(option_named(&opts, "Wait for CI, thanks"), None);
        assert_eq!(option_named(&opts, "merge nowhere"), None);
    }
}
