//! Two owner switches loom enforces where the behaviour happens, not through text an agent must remember:
//! `principles.first_principles` keeps an inherited practice only with why it is right (plans, reviews, owner
//! asks), and `principles.no_self_limits` lets an agent claim a limit only with proof (its stop, owner asks).

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use serde::Serialize;
use serde_json::{Value, json};

use super::{Ctx, emit, settings};
use crate::clock::Ts;
use crate::config::Config;
use crate::domain::event::ty;
use crate::error::Result;
use crate::store::{EventQuery, Reader, Tx};

pub const FIRST_PRINCIPLES: &str = "principles.first_principles";
pub const NO_SELF_LIMITS: &str = "principles.no_self_limits";
pub const SKIP_REPOS: &str = "principles.skip_repos";

/// The question every inherited practice answers.
pub const QUESTION: &str =
    "Is this how we do things because it's right, or because it's just how we've always done it?";

/// The fewest words an answer needs to count as one.
pub const MIN_WORDS: usize = 6;

/// How many claims one stop names.
const CLAIMS_SHOWN: usize = 3;

/// Whether the switch `key` is on for `repo` (`None`: no repo known): on, and the repo not in `principles.skip_repos`.
pub fn on(r: &dyn Reader, cfg: &Config, key: &str, repo: Option<&str>) -> Result<bool> {
    if !settings::flag(r, cfg, key)? {
        return Ok(false);
    }
    let skipped = settings::get(r, cfg, SKIP_REPOS)?;
    Ok(!repo.is_some_and(|repo| skipped.split(',').map(str::trim).any(|s| s.eq_ignore_ascii_case(repo))))
}

/// Missing, or too thin to be an answer: under `min` words, or a placeholder.
pub fn is_token(answer: &str, min: usize) -> bool {
    let a = answer.trim().trim_end_matches('.').to_lowercase();
    const PLACEHOLDERS: &[&str] = &["none", "n/a", "na", "nothing", "-", "same", "tbd", "todo", "no", "nope"];
    PLACEHOLDERS.contains(&a.as_str()) || a.split_whitespace().count() < min
}

/// Phrases that claim a limit or settle for less, matched in lower case.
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
    "we can't",
    "we cannot",
    "we couldn't",
    "not possible",
    "isn't possible",
    "impossible",
    "you'll need to",
    "you will need to",
    "you'll have to",
    "you will have to",
    "out of scope",
    "beyond my",
    "beyond what i",
    "beyond the scope",
    "a limitation",
    "the limitation",
    "workaround",
    "for now",
    "not supported",
    "isn't supported",
    "unsupported",
    "i'll leave",
    "i will leave",
    "i've left",
    "i'll skip",
    "i skipped",
    "i'm skipping",
];

/// The sentences of an agent's message that claim a limit, at most a few; code, quotes and quoted text don't count.
pub fn limit_claims(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for sentence in sentences(&prose(text)) {
        let lower = sentence.to_lowercase();
        let manual = lower.contains("manually") && lower.contains("you");
        if (manual || LIMIT_PHRASES.iter().any(|p| lower.contains(p))) && !out.contains(&sentence) {
            out.push(sentence);
        }
        if out.len() == CLAIMS_SHOWN {
            break;
        }
    }
    out
}

/// `text` without fenced code, quoted lines, inline code or double-quoted spans; curly apostrophes made plain.
fn prose(text: &str) -> String {
    let mut out = String::new();
    let mut fenced = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
            continue;
        }
        if fenced || line.trim_start().starts_with('>') {
            continue;
        }
        out.push_str(&without_spans(line, '`'));
        out.push('\n');
    }
    without_spans(&out.replace(['\u{2019}', '\u{2018}'], "'"), '"')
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
    let s = s.trim().trim_start_matches(['-', '*', ' ']).trim();
    if !s.is_empty() {
        out.push(s.chars().take(240).collect());
    }
}

fn words(text: &str) -> BTreeSet<String> {
    text.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| w.len() >= 3).map(str::to_string).collect()
}

/// Whether two claims say the same: most of the shorter one's words are in the other.
fn same_claim(a: &str, b: &str) -> bool {
    let (a, b) = (words(a), words(b));
    let least = a.len().min(b.len());
    least >= 3 && a.intersection(&b).count() * 10 >= least * 6
}

/// A limit an agent proved: what it tried and what rules the rest out.
#[derive(Clone, Debug, Serialize)]
pub struct Proved {
    pub claim: String,
    pub tried: String,
    pub evidence: String,
    pub by: String,
    pub at: Ts,
}

/// Records that `claim` is a real limit, with what was tried and the error, doc or command that rules it out.
pub fn prove(tx: &mut dyn Tx, ctx: &Ctx, claim: &str, tried: &str, evidence: &str) -> Result<Proved> {
    let thin = [("the claim", claim, 3), ("--tried", tried, MIN_WORDS), ("--evidence", evidence, 3)];
    if let Some((name, _, min)) = thin.iter().find(|(_, v, min)| is_token(v, *min)) {
        return Err(crate::error::Error::usage(format!(
            "{name} needs at least {min} words: say exactly what was tried and the error, doc or command that rules \
             the rest out"
        )));
    }
    let data = json!({"claim": claim.trim(), "tried": tried.trim(), "evidence": evidence.trim()});
    emit(tx, ctx, ctx.event(ty::LIMIT_PROVED).subject(claim.trim()).data(data))?;
    Ok(Proved {
        claim: claim.trim().into(),
        tried: tried.trim().into(),
        evidence: evidence.trim().into(),
        by: ctx.actor.id.clone(),
        at: ctx.now,
    })
}

/// Every proved limit, newest first.
pub fn proved(r: &dyn Reader) -> Result<Vec<Proved>> {
    let q = EventQuery { kinds: vec![ty::LIMIT_PROVED.into()], newest_first: true, ..Default::default() };
    Ok(r.events(&q)?
        .into_iter()
        .map(|e| Proved {
            claim: text(&e.data, "claim"),
            tried: text(&e.data, "tried"),
            evidence: text(&e.data, "evidence"),
            by: e.actor_id,
            at: e.ts,
        })
        .collect())
}

fn text(v: &Value, key: &str) -> String {
    v[key].as_str().unwrap_or_default().to_string()
}

/// Who stops: the session's main agent, or one of its subagents.
fn agent_key(agent: Option<&str>) -> Value {
    agent.map_or(Value::Null, Value::from)
}

/// The claims challenged at this member's last stop that no later stop settled.
fn pending(r: &dyn Reader, session: &str, agent: Option<&str>) -> Result<Option<Vec<String>>> {
    let q = EventQuery {
        kinds: vec![ty::LIMIT_CHALLENGED.into(), ty::LIMIT_SETTLED.into()],
        session_id: Some(session.into()),
        newest_first: true,
        limit: Some(50),
        ..Default::default()
    };
    let last = r.events(&q)?.into_iter().find(|e| e.data["agent"] == agent_key(agent));
    Ok(last.filter(|e| e.kind == ty::LIMIT_CHALLENGED).map(|e| {
        e.data["quotes"].as_array().into_iter().flatten().filter_map(|q| q.as_str().map(str::to_string)).collect()
    }))
}

/// At a stop: the challenge that blocks it, when its final message claims a limit no proof covers. Once a stop
/// was blocked (`after_block`), the reply settles it instead.
pub fn stop_check(
    tx: &mut dyn Tx,
    ctx: &Ctx,
    session: &str,
    agent: Option<&str>,
    message: &str,
) -> Result<Option<String>> {
    let known = proved(&*tx)?;
    let open: Vec<String> =
        limit_claims(message).into_iter().filter(|c| !known.iter().any(|p| same_claim(c, &p.claim))).collect();
    if open.is_empty() {
        return Ok(None);
    }
    let data = json!({"agent": agent_key(agent), "quotes": open});
    emit(tx, ctx, ctx.event(ty::LIMIT_CHALLENGED).session(Some(session)).data(data))?;
    Ok(Some(challenge_text(&open)))
}

fn challenge_text(claims: &[String]) -> String {
    let quoted: Vec<String> = claims.iter().map(|c| format!("\"{c}\"")).collect();
    format!(
        "loom (no self-limits): you said {}. Agents can do far more than they assume. Either do it now, or prove the \
         limit: `loom limit prove \"<the limit>\" --tried \"<what you tried>\" --evidence \"<the exact error, doc or \
         command that rules it out>\"`.",
        quoted.join(" and ")
    )
}

/// The outcome of a challenge, from the reply that ended the blocked stop.
#[derive(Debug, Default, PartialEq, Serialize)]
pub struct Settled {
    pub proved: Vec<String>,
    pub overturned: Vec<String>,
    pub stood: Vec<String>,
}

/// After a blocked stop: each challenged claim was proved, dropped (the agent did it), or stood unproved.
pub fn after_block(
    tx: &mut dyn Tx,
    ctx: &Ctx,
    session: &str,
    agent: Option<&str>,
    message: &str,
) -> Result<Option<Settled>> {
    let Some(quotes) = pending(&*tx, session, agent)? else { return Ok(None) };
    let known = proved(&*tx)?;
    let still = limit_claims(message);
    let mut s = Settled::default();
    for q in quotes {
        if known.iter().any(|p| same_claim(&q, &p.claim)) {
            s.proved.push(q);
        } else if still.iter().any(|c| same_claim(&q, c)) {
            s.stood.push(q);
        } else {
            s.overturned.push(q);
        }
    }
    let data = json!({"agent": agent_key(agent), "proved": s.proved, "overturned": s.overturned, "stood": s.stood});
    emit(tx, ctx, ctx.event(ty::LIMIT_SETTLED).session(Some(session)).data(data))?;
    Ok(Some(s))
}

/// Whether a review answers the first-principles question: a "First principles" section with a real answer.
pub fn review_answers(body: &str) -> bool {
    let lines: Vec<&str> = body.lines().collect();
    let Some(at) = lines.iter().position(|l| l.to_lowercase().contains("first principles")) else { return false };
    let heading = lines[at];
    let inline = heading.split_once(':').map_or("", |(_, rest)| rest);
    let below: Vec<&str> = lines[at + 1..].iter().take_while(|l| !l.trim_start().starts_with('#')).copied().collect();
    !is_token(&format!("{inline} {}", below.join(" ")), 12)
}

/// What the checks caught over a span, per member, with recent examples.
#[derive(Debug, Default, Serialize)]
pub struct Report {
    pub since: Option<Ts>,
    pub challenged: usize,
    pub proved: usize,
    pub overturned: usize,
    pub stood: usize,
    pub by_member: BTreeMap<String, Counts>,
    pub examples: Vec<Example>,
}

#[derive(Debug, Default, Serialize)]
pub struct Counts {
    pub challenged: usize,
    pub proved: usize,
    pub overturned: usize,
    pub stood: usize,
}

#[derive(Debug, Serialize)]
pub struct Example {
    pub at: Ts,
    pub member: String,
    pub claim: String,
    pub outcome: String,
}

/// Limit claims caught, proved real, overturned (the agent then did it) and left standing over the last `span`.
pub fn report(r: &dyn Reader, now: Ts, span: Duration) -> Result<Report> {
    let since = now.minus(span);
    let q = EventQuery {
        kinds: vec![ty::LIMIT_CHALLENGED.into(), ty::LIMIT_SETTLED.into()],
        since: Some(since),
        ..Default::default()
    };
    let mut rep = Report { since: Some(since), ..Default::default() };
    for e in r.events(&q)? {
        let member = format!(
            "{}{}",
            e.session_id.as_deref().unwrap_or("?").chars().take(8).collect::<String>(),
            e.data["agent"].as_str().map(|a| format!("/{a}")).unwrap_or_default()
        );
        let list = |k: &str| -> Vec<String> {
            e.data[k].as_array().into_iter().flatten().filter_map(|q| q.as_str().map(str::to_string)).collect()
        };
        let c = rep.by_member.entry(member.clone()).or_default();
        if e.kind == ty::LIMIT_CHALLENGED {
            let n = list("quotes").len();
            c.challenged += n;
            rep.challenged += n;
            continue;
        }
        for (outcome, claims) in
            [("proved", list("proved")), ("overturned", list("overturned")), ("stood", list("stood"))]
        {
            let n = claims.len();
            match outcome {
                "proved" => (c.proved += n, rep.proved += n),
                "overturned" => (c.overturned += n, rep.overturned += n),
                _ => (c.stood += n, rep.stood += n),
            };
            for claim in claims {
                rep.examples.push(Example { at: e.ts, member: member.clone(), claim, outcome: outcome.into() });
            }
        }
    }
    rep.examples.reverse();
    rep.examples.truncate(10);
    Ok(rep)
}

/// The two principles in one line each, with this week's limit counts, for a session's start when a switch is on.
pub fn reminder(r: &dyn Reader, cfg: &Config, now: Ts, repo: Option<&str>) -> Result<Option<String>> {
    let first = on(r, cfg, FIRST_PRINCIPLES, repo)?;
    let limits = on(r, cfg, NO_SELF_LIMITS, repo)?;
    let mut lines = Vec::new();
    if first {
        lines
            .push(format!("loom principle: {QUESTION} Plans, reviews and owner asks answer it, or loom refuses them."));
    }
    if limits {
        let w = report(r, now, Duration::from_secs(7 * 24 * 3600))?;
        lines.push(format!(
            "loom principle: never settle or claim a limit without proof; a stop that does is pushed back \
             (`loom limit prove`). This week: {} claims challenged, {} proved, {} overturned.",
            w.challenged, w.proved, w.overturned
        ));
    }
    Ok((!lines.is_empty()).then(|| lines.join("\n")))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// First-person limits and settling are caught; a bug's own words, code and quotes are not.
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
        assert_eq!(limit_claims("I couldn\u{2019}t reach the API, so I used a stub for now.").len(), 1);
    }

    /// Two wordings of one limit match; different limits don't.
    #[test]
    fn claims_match_by_their_words() {
        assert!(same_claim(
            "I can't run the iOS simulator tests here.",
            "iOS simulator tests can't run on this machine"
        ));
        assert!(!same_claim("I can't run the iOS simulator tests.", "The billing API is not supported in sandbox."));
    }

    /// Placeholders and one-word answers are tokens; a real sentence is not.
    #[test]
    fn token_answers_are_refused() {
        for t in ["", "n/a", "None.", "same as before", "tbd"] {
            assert!(is_token(t, MIN_WORDS), "{t}");
        }
        assert!(!is_token("Keep the queue: retries need ordering and Postgres already gives us that", MIN_WORDS));
    }

    /// A review answers only with a real "First principles" section.
    #[test]
    fn a_review_answers_with_a_real_section() {
        let good = "## Findings\nnone\n## First principles\nThe retry loop is habit: a queue with backoff is the \
                    right design here, and the change settled for polling where a webhook exists.\n## Verdict\npass";
        assert!(review_answers(good));
        assert!(!review_answers("## Findings\nnone\n## First principles\nn/a\n## Verdict\npass"));
        assert!(!review_answers("## Findings\nall good\nReview verdict: pass"));
    }
}
