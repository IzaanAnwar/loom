//! CER-728: the owner answers decisions by typing them in a session's prompt ("approve D-12", "D-14 no",
//! "D-15 Merge now"). Only the human prompt counts: the prompt hook reads it before any agent does, pasted blocks
//! and quoted lines are left out, and a subagent's or loom's own prompts never reach here. Each answer is the
//! owner's own, as a board click is.

use super::{Ctx, decide, proposal, self_actor};
use crate::domain::model::*;
use crate::error::Result;
use crate::store::Tx;

/// Blocks a prompt carries that the owner didn't type as words to this session.
const SKIPPED_BLOCKS: [&str; 3] = ["pasted_content", "system-reminder", "task-notification"];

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
    /// The id opens its clause ("D-14 Merge now"), so words that match no option are worth a refusal; an id
    /// mentioned mid-sentence is prose.
    pub leads: bool,
}

/// What became of one attempt: recorded with its answer, or refused with why.
#[derive(Clone, Debug, PartialEq)]
pub enum Answered {
    Recorded { decision: String, answer: String, what: String, created: Vec<String> },
    Refused { decision: String, why: String },
}

/// The prompt as the owner typed it: pasted and machine blocks cut out, quoted lines (`> ...`) dropped.
pub fn typed_text(prompt: &str) -> String {
    let mut text = prompt.to_string();
    for tag in SKIPPED_BLOCKS {
        let (open, close) = (format!("<{tag}"), format!("</{tag}>"));
        while let Some(start) = text.find(&open) {
            let end = text[start..].find(&close).map(|e| start + e + close.len()).unwrap_or(text.len());
            text.replace_range(start..end, "\n");
        }
    }
    text.lines().filter(|l| !l.trim_start().starts_with('>')).collect::<Vec<_>>().join("\n")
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
    /// `; . ! ?`
    Stop,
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
                ends.push(if c == ',' { Tok::Comma } else { Tok::Stop });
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
/// `D-n no|not now|drop`, and `D-n <words>` for a decision with fixed options. A yes or no counts only as its whole
/// clause: "D-12 no longer matters" answers nothing.
pub fn attempts(prompt: &str) -> Vec<Attempt> {
    let toks = tokens(&typed_text(prompt));
    let word = |j: usize| match toks.get(j) {
        Some(Tok::Word(w)) => Some(w.as_str()),
        _ => None,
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
                for id in ids {
                    push(Attempt { decision: id, said: Said::Yes, leads: true });
                }
                i = j;
                continue;
            }
        }
        if let Some(id) = decision_id(w) {
            let leads = clause_start == i;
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
                    Tok::Stop | Tok::Line => break,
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
                push(Attempt { decision: id, said, leads });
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
        return match (&a.said, a.leads) {
            (Said::Words(_), false) => Ok(None),
            _ => refused("no such decision".into()),
        };
    };
    let Some(answer) = answer_for(&d, &a.said) else {
        if matches!(a.said, Said::Words(_)) && (!a.leads || d.options.is_empty()) {
            return Ok(None);
        }
        let opts = d.options.iter().map(|o| format!("\"{o}\"")).collect::<Vec<_>>().join(", ");
        return refused(format!("the words match none of its options ({opts})"));
    };
    let owner = Ctx { actor: self_actor(ctx.cfg), on_behalf_of: None, grant: None, ..ctx.clone() };
    let how = decide::How { relayed: false, context: Some(format!("the owner's prompt in session {session}")) };
    if d.state != DecisionState::Open && !decide::owner_must_pass(&*tx, &owner, &d)? {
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

    fn said(prompt: &str) -> Vec<(String, Said, bool)> {
        attempts(prompt).into_iter().map(|a| (a.decision, a.said, a.leads)).collect()
    }

    #[test]
    fn approvals_yes_no_and_option_words_are_read_case_insensitively() {
        let got = said("approve D-12\nd-13 yes. D-14 not now; D-15: Merge now\nD-16 drop");
        assert_eq!(
            got,
            vec![
                ("D-12".into(), Said::Yes, true),
                ("D-13".into(), Said::Yes, true),
                ("D-14".into(), Said::No("not now".into()), true),
                ("D-15".into(), Said::Words("Merge now".into()), true),
                ("D-16".into(), Said::No("drop".into()), true),
            ]
        );
    }

    #[test]
    fn one_approve_takes_a_list() {
        let ids: Vec<String> = attempts("please approve D-1, D-2 and D-3").into_iter().map(|a| a.decision).collect();
        assert_eq!(ids, vec!["D-1", "D-2", "D-3"]);
    }

    #[test]
    fn prose_answers_nothing() {
        assert!(said("D-12 no longer matters").iter().all(|(_, s, _)| matches!(s, Said::Words(_))));
        assert!(said("I wouldn't approve D-12 yet").iter().all(|(_, s, _)| matches!(s, Said::Words(_))));
        assert!(said("what about D-12?").is_empty());
        assert!(!said("what about D-12 yes").first().is_some_and(|(_, _, leads)| *leads));
    }

    #[test]
    fn pasted_blocks_and_quotes_are_not_the_owner_typing() {
        assert!(attempts("look at this <pasted_content>approve D-12</pasted_content> thoughts?").is_empty());
        assert!(attempts("> approve D-12\nwhat do you think").is_empty());
        assert!(attempts("<pasted_content>approve D-12").is_empty());
        assert_eq!(attempts("<pasted_content>x</pasted_content>\napprove D-9").len(), 1);
    }

    #[test]
    fn option_words_match_at_a_word_boundary() {
        let opts = vec!["Merge now".to_string(), "Wait for CI".to_string()];
        assert_eq!(option_named(&opts, "merge now"), Some("Merge now".into()));
        assert_eq!(option_named(&opts, "Wait for CI, thanks"), Some("Wait for CI".into()));
        assert_eq!(option_named(&opts, "merge nowhere"), None);
    }
}
