//! Two owner switches loom enforces where the behaviour happens, not through text an agent must remember:
//! `principles.first_principles` keeps an inherited practice only with why it is right (plans, reviews, owner
//! asks), and `principles.no_self_limits` lets an agent claim a limit only after it tried: a failed tool call on
//! the same thing in its last few prompts, or a proof backed by one (its stop, owner asks).

pub mod claims;

use std::collections::BTreeMap;
use std::time::Duration;

use serde::Serialize;
use serde_json::{Value, json};

use claims::{about, covers, same_claim};
pub use claims::{content_words, limit_claims};

use super::{Ctx, emit, settings};
use crate::clock::Ts;
use crate::config::Config;
use crate::domain::event::ty;
use crate::error::{Error, Result};
use crate::store::{EventQuery, Reader, Tx};

pub const FIRST_PRINCIPLES: &str = "principles.first_principles";
pub const NO_SELF_LIMITS: &str = "principles.no_self_limits";
pub const SKIP_REPOS: &str = "principles.skip_repos";

/// The question every inherited practice answers.
pub const QUESTION: &str =
    "Is this how we do things because it's right, or because it's just how we've always done it?";

/// The fewest words an answer needs to count as one.
pub const MIN_WORDS: usize = 6;

/// The fewest subject words a proved claim names: "I can't do this for now" proves nothing.
pub const PROOF_WORDS: usize = 3;

/// How long a proof holds: a limit true today on this machine may not be tomorrow.
pub const PROOF_LIFE: Duration = Duration::from_secs(24 * 3600);

/// How a limit challenge starts, so a transcript tells its block from others.
pub const CHALLENGE_MARK: &str = "loom (no self-limits)";

/// How much of a tool call's input and result a proof keeps.
const KEPT: usize = 300;

/// Whether the switch `key` is on for `repo` (`None`: no repo known): on, and the repo not in `principles.skip_repos`.
pub fn on(r: &dyn Reader, cfg: &Config, key: &str, repo: Option<&str>) -> Result<bool> {
    if !settings::flag(r, cfg, key)? {
        return Ok(false);
    }
    let skipped = settings::get(r, cfg, SKIP_REPOS)?;
    Ok(!repo.is_some_and(|repo| settings::list::entries(&skipped).into_iter().any(|s| same_repo(cfg, s, repo))))
}

/// Whether two names are one repo: a `[gh.repos]` key, its name or short name, or `owner/name`.
pub fn same_repo(cfg: &Config, a: &str, b: &str) -> bool {
    let full = |x: &str| -> Option<String> {
        let known = cfg.gh.resolve_service(x).and_then(|(key, _)| cfg.gh.repo_full(&cfg.gh.repos[&key]).ok());
        known.or_else(|| x.contains('/').then(|| x.to_string())).map(|f| f.to_lowercase())
    };
    let name = |x: &str| x.rsplit('/').next().unwrap_or(x).to_lowercase();
    match (full(a), full(b)) {
        (Some(fa), Some(fb)) if fa.contains('/') && fb.contains('/') => fa == fb,
        (fa, fb) => {
            let (na, nb) = (name(&fa.unwrap_or_else(|| a.into())), name(&fb.unwrap_or_else(|| b.into())));
            na == nb || cfg.gh.short_name(&na) == cfg.gh.short_name(&nb)
        }
    }
}

/// Missing, or too thin to be an answer: under `min` words, or a placeholder.
pub fn is_token(answer: &str, min: usize) -> bool {
    let a = answer.trim().trim_end_matches('.').to_lowercase();
    const PLACEHOLDERS: &[&str] = &["none", "n/a", "na", "nothing", "-", "same", "tbd", "todo", "no", "nope"];
    PLACEHOLDERS.contains(&a.as_str()) || a.split_whitespace().count() < min
}

/// One tool call of a turn as the transcript holds it: what was called, the start of its result, whether it failed.
#[derive(Clone, Debug, Default)]
pub struct Attempt {
    pub what: String,
    pub result: String,
    pub failed: bool,
}

impl Attempt {
    fn text(&self) -> String {
        format!("{}\n{}", self.what, self.result)
    }
}

/// How many of the session's latest prompts a try is looked for in: a limit tried a turn ago and said again is tried.
pub const TRY_PROMPTS: usize = 3;

/// What a stop's transcript says of its turn: the tool calls since the `TRY_PROMPTS`th last prompt, those since the
/// last stop block (or a hand-back loom refused), and the last hand-back made since the last prompt (a subagent's
/// report).
#[derive(Clone, Debug, Default)]
pub struct Turn {
    pub attempts: Vec<Attempt>,
    pub since_block: Vec<Attempt>,
    pub handback: Option<String>,
    /// The last hand-back loom refused since the last prompt, while none was delivered after it.
    pub refused: Option<String>,
    /// Whether the turn's last block was a limit challenge; `None` when it had none.
    pub limit_block: Option<bool>,
}

/// A limit proved real, for one session and repo and `PROOF_LIFE`: by hand (`loom limit prove`) or by a failed
/// tool call on it in the turn that claimed it (`auto`).
#[derive(Clone, Debug, Serialize)]
pub struct Proved {
    pub claim: String,
    pub tried: String,
    pub evidence: String,
    pub by: String,
    pub at: Ts,
    pub session: Option<String>,
    pub repo: Option<String>,
    pub auto: bool,
}

/// Records that `claim` is a real limit in the caller's session and `repo`. `seen`: the evidence is text from a tool
/// result in that session's transcript; a proof without it, without a session, or with a claim that names too
/// little is refused.
pub fn prove(
    tx: &mut dyn Tx,
    ctx: &Ctx,
    repo: Option<&str>,
    claim: &str,
    tried: &str,
    evidence: &str,
    seen: bool,
) -> Result<Proved> {
    let Some(session) = ctx.session_id.clone() else {
        return Err(Error::usage(
            "a proof holds for the session that claims the limit: run `loom limit prove` from that session",
        ));
    };
    if content_words(claim).len() < PROOF_WORDS {
        return Err(Error::usage(format!(
            "the claim needs at least {PROOF_WORDS} words that name what is limited (the tool, test, file or service), \
             not filler like \"this\" or \"for now\""
        )));
    }
    let thin = [("--tried", tried, MIN_WORDS), ("--evidence", evidence, 3)];
    if let Some((name, _, min)) = thin.iter().find(|(_, v, min)| is_token(v, *min)) {
        return Err(Error::usage(format!(
            "{name} needs at least {min} words: say exactly what was tried and the error, doc or command that rules \
             the rest out"
        )));
    }
    if !seen {
        return Err(Error::usage(
            "--evidence must be text copied from a tool result in this session's transcript (the error or output \
             that rules the rest out): loom found none that holds it. Run the command that shows the limit, then \
             quote its output",
        ));
    }
    record(tx, ctx, &session, repo, claim, tried, evidence, false)
}

#[allow(clippy::too_many_arguments)]
fn record(
    tx: &mut dyn Tx,
    ctx: &Ctx,
    session: &str,
    repo: Option<&str>,
    claim: &str,
    tried: &str,
    evidence: &str,
    auto: bool,
) -> Result<Proved> {
    let (claim, tried, evidence) = (masked(claim, KEPT), masked_call(tried), masked(evidence, KEPT));
    let data = json!({"claim": claim, "tried": tried, "evidence": evidence, "repo": repo, "auto": auto});
    emit(tx, ctx, ctx.event(ty::LIMIT_PROVED).session(Some(session)).subject(&claim).data(data))?;
    Ok(Proved {
        claim,
        tried,
        evidence,
        by: ctx.actor.id.clone(),
        at: ctx.now,
        session: Some(session.into()),
        repo: repo.map(str::to_string),
        auto,
    })
}

/// `text` as loom stores what an agent said or saw: each line that carries a credential withheld, cut to `cap` bytes.
fn masked(text: &str, cap: usize) -> String {
    super::mistake::scrub(text.trim(), cap)
}

/// A call as loom stores it: masked as every command is, then as any text.
fn masked_call(call: &str) -> String {
    masked(&crate::domain::mask::mask_command(call.trim()), KEPT)
}

fn proof_of(e: crate::domain::model::Event) -> Proved {
    Proved {
        claim: text(&e.data, "claim"),
        tried: text(&e.data, "tried"),
        evidence: text(&e.data, "evidence"),
        by: e.actor_id,
        at: e.ts,
        session: e.session_id,
        repo: e.data["repo"].as_str().map(str::to_string),
        auto: e.data["auto"].as_bool().unwrap_or(false),
    }
}

/// Every proved limit, newest first.
pub fn proved(r: &dyn Reader) -> Result<Vec<Proved>> {
    let q = EventQuery { kinds: vec![ty::LIMIT_PROVED.into()], newest_first: true, ..Default::default() };
    Ok(r.events(&q)?.into_iter().map(proof_of).collect())
}

/// The proofs that hold for `session` in `repo` now: made in it, for the same repo, within `PROOF_LIFE`.
pub fn proofs(r: &dyn Reader, cfg: &Config, session: &str, repo: Option<&str>, now: Ts) -> Result<Vec<Proved>> {
    let q = EventQuery {
        kinds: vec![ty::LIMIT_PROVED.into()],
        session_id: Some(session.into()),
        since: Some(now.minus(PROOF_LIFE)),
        ..Default::default()
    };
    let same = |p: &Proved| match (p.repo.as_deref(), repo) {
        (Some(a), Some(b)) => same_repo(cfg, a, b),
        (a, b) => a.is_none() && b.is_none(),
    };
    Ok(r.events(&q)?.into_iter().map(proof_of).filter(same).collect())
}

fn text(v: &Value, key: &str) -> String {
    v[key].as_str().unwrap_or_default().to_string()
}

/// Who stops: the session's main agent, or one of its subagents.
fn agent_key(agent: Option<&str>) -> Value {
    agent.map_or(Value::Null, Value::from)
}

fn quotes(v: &Value, key: &str) -> Vec<String> {
    v[key].as_array().into_iter().flatten().filter_map(|q| q.as_str().map(str::to_string)).collect()
}

/// This member's challenges and their outcomes in the session, newest first.
fn history(r: &dyn Reader, session: &str, agent: Option<&str>) -> Result<Vec<crate::domain::model::Event>> {
    let q = EventQuery {
        kinds: vec![ty::LIMIT_CHALLENGED.into(), ty::LIMIT_SETTLED.into()],
        session_id: Some(session.into()),
        newest_first: true,
        ..Default::default()
    };
    Ok(r.events(&q)?.into_iter().filter(|e| e.data["agent"] == agent_key(agent)).collect())
}

/// The claims of this member's last challenge, while no settle followed it.
pub fn pending(r: &dyn Reader, session: &str, agent: Option<&str>) -> Result<Option<Vec<String>>> {
    let last = history(r, session, agent)?.into_iter().next();
    Ok(last.filter(|e| e.kind == ty::LIMIT_CHALLENGED).map(|e| quotes(&e.data, "quotes")))
}

/// The first failed tool call in `attempts` that is about `claim`.
fn failed_at<'a>(attempts: &'a [Attempt], claim: &str) -> Option<&'a Attempt> {
    attempts.iter().find(|a| a.failed && about(claim, &a.text()))
}

/// At a stop: the challenge that blocks it, when its final message claims a limit with no attempt behind it. A
/// claim passes when a proof covers it, when a tool call on the same thing failed in the turn's span (recorded as its
/// proof) or any call on it ran there, or when it was already challenged in this session. With no transcript
/// (`turn` is `None`) nothing is challenged and the claims are counted as unread.
pub fn stop_check(
    tx: &mut dyn Tx,
    ctx: &Ctx,
    session: &str,
    agent: Option<&str>,
    repo: Option<&str>,
    message: &str,
    turn: Option<&Turn>,
) -> Result<Option<String>> {
    let claims: Vec<String> = limit_claims(message).iter().map(|c| masked(c, usize::MAX)).collect();
    if claims.is_empty() {
        return Ok(None);
    }
    let known = proofs(&*tx, ctx.cfg, session, repo, ctx.now)?;
    let asked: Vec<String> = history(&*tx, session, agent)?
        .into_iter()
        .filter(|e| e.kind == ty::LIMIT_CHALLENGED)
        .flat_map(|e| quotes(&e.data, "quotes"))
        .collect();
    let fresh: Vec<String> = claims
        .into_iter()
        .filter(|c| !known.iter().any(|p| covers(&p.claim, c)) && !asked.iter().any(|q| same_claim(q, c)))
        .collect();
    // With no transcript loom can't see whether it was tried, so it doesn't guess: it counts the stop as unread.
    let Some(t) = turn else {
        if !fresh.is_empty() {
            let data = json!({"agent": agent_key(agent), "claims": fresh.len()});
            emit(tx, ctx, ctx.event(ty::LIMIT_UNREAD).session(Some(session)).data(data))?;
        }
        return Ok(None);
    };
    let mut open = Vec::new();
    for claim in fresh {
        // A failed call on it is its proof; any call on it is a try, which is all the owner asks.
        if let Some(a) = failed_at(&t.attempts, &claim) {
            record(tx, ctx, session, repo, &claim, &a.what, &a.result, true)?;
            continue;
        }
        if !t.attempts.iter().any(|a| about(&claim, &a.text())) {
            open.push(claim);
        }
    }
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
        "{CHALLENGE_MARK}: you said {}, and nothing in your last turns tried it. Try it, or show the call that \
         failed; a loom guard or owner rule is a valid reason (say which). A real limit you already hit: `loom limit \
         prove \"<the limit>\" --tried \"<what you ran>\" --evidence \"<its exact output, copied from the tool \
         result>\"`.",
        quoted.join(" and ")
    )
}

/// The outcome of a challenge, from the turn that answered the blocked stop.
#[derive(Debug, Default, PartialEq, Serialize)]
pub struct Settled {
    /// A proof covers it, a call on it failed after the block, or the reply named the guard or rule behind it.
    pub proved: Vec<String>,
    /// A call on it succeeded after the block: the agent did it.
    pub overturned: Vec<String>,
    /// Still claimed, with no call on it.
    pub stood: Vec<String>,
    /// No longer said, and no call on it either: reworded, not done.
    pub dropped: Vec<String>,
}

/// After a blocked stop: each challenged claim proved, overturned (a call on it succeeded), stood or dropped.
#[allow(clippy::too_many_arguments)]
pub fn after_block(
    tx: &mut dyn Tx,
    ctx: &Ctx,
    session: &str,
    agent: Option<&str>,
    repo: Option<&str>,
    message: &str,
    turn: Option<&Turn>,
) -> Result<Option<Settled>> {
    // A reply to another block (a "Needs you" one) is not this challenge's answer.
    if turn.and_then(|t| t.limit_block) == Some(false) {
        return Ok(None);
    }
    let Some(pending) = pending(&*tx, session, agent)? else { return Ok(None) };
    let known = proofs(&*tx, ctx.cfg, session, repo, ctx.now)?;
    let still: Vec<String> = limit_claims(message).iter().map(|c| masked(c, usize::MAX)).collect();
    let reply: &[Attempt] = turn.map_or(&[], |t| &t.since_block);
    let rules = claims::rule_reasons(message);
    let mut s = Settled::default();
    for q in pending {
        let ruled = rules.iter().any(|r| about(&q, r) || same_claim(&q, r));
        if known.iter().any(|p| covers(&p.claim, &q)) || ruled {
            s.proved.push(q);
        } else if reply.iter().any(|a| !a.failed && about(&q, &a.text())) {
            s.overturned.push(q);
        } else if let Some(a) = failed_at(reply, &q) {
            record(tx, ctx, session, repo, &q, &a.what, &a.result, true)?;
            s.proved.push(q);
        } else if still.iter().any(|c| same_claim(&q, c)) {
            s.stood.push(q);
        } else {
            s.dropped.push(q);
        }
    }
    let data = json!({
        "agent": agent_key(agent), "proved": s.proved, "overturned": s.overturned, "stood": s.stood,
        "dropped": s.dropped,
    });
    emit(tx, ctx, ctx.event(ty::LIMIT_SETTLED).session(Some(session)).data(data))?;
    Ok(Some(s))
}

/// Whether a review answers the first-principles question: a "First principles" heading or label whose section
/// says at least 12 words of its own.
pub fn review_answers(body: &str) -> bool {
    let lines: Vec<&str> = body.lines().collect();
    let Some((at, inline)) = lines.iter().enumerate().find_map(|(i, l)| section_label(l).map(|rest| (i, rest))) else {
        return false;
    };
    let below: Vec<&str> = lines[at + 1..].iter().take_while(|l| !ends_section(l)).copied().collect();
    !is_token(&format!("{inline} {}", below.join(" ")).replace(QUESTION, " "), 12)
}

/// The text after a "First principles" heading (`## First principles`) or label (`**First principles**`,
/// `First principles:` opening a line); `None` for any other line, a title that mentions it included.
fn section_label(line: &str) -> Option<&str> {
    const NAME: &str = "first principles";
    let line = line.trim();
    let heading = line.starts_with('#');
    let start = line.trim_start_matches(['#', '-', ' ']);
    let bold = start.starts_with("**") || start.starts_with("__");
    let start = start.trim_start_matches(['*', '_', ' ']);
    if !start.get(..NAME.len()).is_some_and(|p| p.eq_ignore_ascii_case(NAME)) {
        return None;
    }
    let rest = &start[NAME.len()..];
    let after = rest.trim_start_matches(['*', '_']).trim_start();
    let labelled = after.starts_with(':') || (bold && rest.starts_with(['*', '_']));
    (heading || labelled).then(|| after.trim_start_matches(':').trim_start_matches(['*', '_']).trim())
}

/// A line that ends a section: the next heading, or a report's closing label.
fn ends_section(line: &str) -> bool {
    let l = line.trim().trim_start_matches(['*', '_', '-', ' ']).to_lowercase();
    line.trim_start().starts_with('#')
        || ["review verdict:", "verdict:", "reviewed:", "owner needed:", "rules followed:"]
            .iter()
            .any(|p| l.starts_with(p))
}

/// What the checks caught over a span, per member, with recent examples.
#[derive(Debug, Default, Serialize)]
pub struct Report {
    pub since: Option<Ts>,
    #[serde(flatten)]
    pub total: Counts,
    pub by_member: BTreeMap<String, Counts>,
    pub examples: Vec<Example>,
}

#[derive(Debug, Default, Serialize)]
pub struct Counts {
    pub challenged: usize,
    /// Claims let through because no transcript showed whether they were tried.
    pub no_transcript: usize,
    pub proved: usize,
    pub overturned: usize,
    pub stood: usize,
    pub dropped: usize,
}

impl Counts {
    /// Each outcome's name and counter, in the order settled events hold them.
    fn outcomes(&mut self) -> [(&'static str, &mut usize); 4] {
        [
            ("proved", &mut self.proved),
            ("overturned", &mut self.overturned),
            ("stood", &mut self.stood),
            ("dropped", &mut self.dropped),
        ]
    }
}

#[derive(Debug, Serialize)]
pub struct Example {
    pub at: Ts,
    pub member: String,
    pub claim: String,
    pub outcome: String,
}

/// Limit claims caught, proved real, overturned (a call on it then succeeded), left standing and dropped over the
/// last `span`, per member by its room name.
pub fn report(r: &dyn Reader, now: Ts, span: Duration) -> Result<Report> {
    let since = now.minus(span);
    let q = EventQuery {
        kinds: vec![ty::LIMIT_CHALLENGED.into(), ty::LIMIT_SETTLED.into(), ty::LIMIT_UNREAD.into()],
        since: Some(since),
        ..Default::default()
    };
    let mut rep = Report { since: Some(since), ..Default::default() };
    let mut names: BTreeMap<(Option<String>, Option<String>), String> = BTreeMap::new();
    for e in r.events(&q)? {
        let agent = e.data["agent"].as_str().map(str::to_string);
        let key = (e.session_id.clone(), agent.clone());
        let member = match names.get(&key) {
            Some(name) => name.clone(),
            None => {
                let name = match e.session_id.clone() {
                    Some(session) => super::msg::handle(r, &super::msg::Member { session, agent })?,
                    None => "?".into(),
                };
                names.entry(key).or_insert(name).clone()
            }
        };
        let c = rep.by_member.entry(member.clone()).or_default();
        if e.kind == ty::LIMIT_UNREAD {
            let n = e.data["claims"].as_u64().unwrap_or(0) as usize;
            c.no_transcript += n;
            rep.total.no_transcript += n;
            continue;
        }
        if e.kind == ty::LIMIT_CHALLENGED {
            let n = quotes(&e.data, "quotes").len();
            c.challenged += n;
            rep.total.challenged += n;
            continue;
        }
        for ((outcome, mine), (_, all)) in c.outcomes().into_iter().zip(rep.total.outcomes()) {
            let claims = quotes(&e.data, outcome);
            *mine += claims.len();
            *all += claims.len();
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
        let w = report(r, now, Duration::from_secs(7 * 24 * 3600))?.total;
        lines.push(format!(
            "loom principle: try before you claim a limit; a stop that claims one with nothing tried is pushed back \
             (a real one: `loom limit prove`). This week: {} claims challenged, {} proved, {} overturned.",
            w.challenged, w.proved, w.overturned
        ));
    }
    Ok((!lines.is_empty()).then(|| lines.join("\n")))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Placeholders and one-word answers are tokens; a real sentence is not.
    #[test]
    fn token_answers_are_refused() {
        for t in ["", "n/a", "None.", "same as before", "tbd"] {
            assert!(is_token(t, MIN_WORDS), "{t}");
        }
        assert!(!is_token("Keep the queue: retries need ordering and Postgres already gives us that", MIN_WORDS));
    }

    /// A review answers only with a real "First principles" heading or label and a section of its own words.
    #[test]
    fn a_review_answers_with_a_real_section() {
        let good = "## Findings\nnone\n## First principles\nThe retry loop is habit: a queue with backoff is the \
                    right design here, and the change settled for polling where a webhook exists.\n## Verdict\npass";
        assert!(review_answers(good));
        let label = "Findings: none.\n**First principles:** the retry loop is habit, and a queue with backoff is the \
                     right design for these webhooks.\nReview verdict: PASS";
        assert!(review_answers(label));
        assert!(!review_answers("## Findings\nnone\n## First principles\nn/a\n## Verdict\npass"));
        assert!(!review_answers("## Findings\nall good\nReview verdict: pass"));
        let title = "# PR 35 review: first principles and no self-limits\nAll findings fixed and every test passes \
                     on the head; nothing else to add here at all.\nReview verdict: PASS";
        assert!(!review_answers(title), "a title that mentions it is no section");
        let mention = "- The first principles switch is read once per stop, which is cheap and keeps the hook fast \
                       enough for every session.\nReview verdict: PASS";
        assert!(!review_answers(mention), "a passing mention is no section");
        let question = format!("## First principles\n{QUESTION} Yes.\nReview verdict: PASS");
        assert!(!review_answers(&question), "the question copied is not an answer");
        let trailer = "## First principles\nIt is right.\nReview verdict: PASS\nReviewed: acme/app#1@abc by the \
                       reviewer on the head with every test\nOwner needed: no";
        assert!(!review_answers(trailer), "the report's closing lines are not the section's words");
    }
}
