//! Review findings (CER-201): a blocker or should counts only with a repro (the exact command, what it printed, what
//! the intent requires); without one it is stored as a nit. A rerun on the reviewed head settles it: still failing,
//! it can be fixed, and a fixed one is also a `code_defect` caught before merge; passing, it is unproven. A
//! pre-existing finding (the PR didn't bring it in) never blocks; it links to an item or a mistake class.

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::mistake::{self, ClassChoice, Recorded};
use super::{Ctx, emit};
use crate::domain::event::ty;
use crate::domain::mask::credential_in;
use crate::domain::model::*;
use crate::error::{Error, Result};
use crate::store::Tx;

const TITLE_CAP: usize = 200;
/// Bug classes that name a repo rule the change broke (CER-314), each optionally narrowed by `:<section>`
/// (`agents_md:how-we-work`): once confirmed (resolved fixed or intentional) the finding becomes a `process_skip` in
/// the class of that rule in that repo, so a repeat opens the item that makes it impossible; a rejected one never
/// counts.
const RULE_CLASSES: [(&str, &str); 5] = [
    ("agents_md", "AGENTS.md"),
    ("claude_md", "CLAUDE.md"),
    ("design_md", "DESIGN.md"),
    ("review_md", "REVIEW.md"),
    ("skill", "a project skill's rule"),
];

/// Whether a bug class names a repo rule.
pub fn names_a_rule(bug_class: &str) -> bool {
    broken_rule(bug_class, "").is_some()
}

/// The rule a bug class names: its file and section, and the class's exact rule key in `repo`.
fn broken_rule(bug_class: &str, repo: &str) -> Option<(String, String)> {
    let lower = bug_class.trim().to_ascii_lowercase();
    let (name, section) = match lower.split_once(':') {
        Some((n, s)) => (n.to_string(), Some(s.trim().to_string()).filter(|s| !s.is_empty())),
        None => (lower.clone(), None),
    };
    let (_, label) = RULE_CLASSES.iter().find(|(k, _)| *k == name)?;
    let title = match &section {
        Some(s) => format!("{label} § {s} not followed"),
        None => format!("{label} rules not followed"),
    };
    Some((title, format!("rules:{repo}:{lower}")))
}

fn clip(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

#[derive(Clone, Debug, Default)]
pub struct NewFinding {
    pub pr: String,
    pub head: Option<String>,
    pub severity: Option<FindingSeverity>,
    pub title: String,
    pub repro: Option<String>,
    pub files: Vec<String>,
    pub reviewer: Option<String>,
    pub bug_class: Option<String>,
    pub link: Option<String>,
    pub tokens: Option<i64>,
}

pub fn add(tx: &mut dyn Tx, ctx: &Ctx, n: &NewFinding) -> Result<Finding> {
    let pr_url = super::proof::pr_url(ctx.cfg, &n.pr)
        .ok_or_else(|| Error::usage(format!("--pr must be a PR (repo#N or its URL): {:?}", n.pr)))?;
    let title = n.title.trim();
    if title.is_empty() || title.chars().count() > TITLE_CAP {
        return Err(Error::usage(format!("a finding's title is 1 to {TITLE_CAP} characters")));
    }
    let repro = n.repro.as_deref().map(str::trim).filter(|r| !r.is_empty());
    if let Some(what) = repro.and_then(credential_in).or_else(|| credential_in(title)) {
        return Err(Error::refused(format!("the finding looks like it carries {what}; not stored")));
    }
    let asked = n.severity.unwrap_or(FindingSeverity::Nit);
    let severity = if repro.is_none() && asked.blocks() { FindingSeverity::Nit } else { asked };
    let link = n.link.as_deref().map(str::trim).filter(|l| !l.is_empty());
    if let Some(l) = link {
        let found = if l.starts_with("MC-") { tx.mistake_class(l)?.is_some() } else { tx.work(l)?.is_some() };
        if !found {
            return Err(Error::not_found("item or mistake class", l));
        }
    }
    if severity == FindingSeverity::PreExisting && link.is_none() {
        return Err(Error::usage(
            "a pre-existing finding never blocks the PR: --link the item (CER-n) or mistake class (MC-n) it goes to",
        ));
    }
    let bug_class = n.bug_class.as_deref().map(str::trim).filter(|c| !c.is_empty()).map(|c| clip(c, 80));
    let pr = tx.pr(&pr_url)?;
    let run = ctx.run_id.as_deref().map(|id| tx.run(id)).transpose()?.flatten();
    let num = tx.max_finding_num()? + 1;
    let f = Finding {
        id: format!("F-{num}"),
        head: n.head.clone().or_else(|| pr.as_ref().and_then(|p| p.head_sha.clone())),
        pr_url,
        severity,
        asked,
        title: title.to_string(),
        bug_class,
        link: link.map(str::to_string),
        repro: repro.map(|r| mistake::scrub(r, mistake::TEXT_CAP)),
        files: n.files.iter().map(|f| mistake::file_ref(f)).collect::<Result<_>>()?,
        reviewer: run.as_ref().and_then(|r| r.model.clone()).or_else(|| n.reviewer.clone()),
        tokens: n.tokens.filter(|t| *t > 0),
        run_id: ctx.run_id.clone(),
        outcome: FindingOutcome::Open,
        rerun_ref: None,
        rerun_exit: None,
        mistake_id: None,
        created_by: ctx.actor.id.clone(),
        created_at: ctx.now,
        resolved_at: None,
    };
    let work = pr.and_then(|p| p.work_id);
    tx.put_finding(&f)?;
    let ev = ctx.event(ty::FINDING_ADDED).work(work.as_deref()).subject(f.id.clone()).data(json!({
        "pr": f.pr_url, "head": f.head, "severity": f.severity, "asked": f.asked, "reviewer": f.reviewer,
    }));
    emit(tx, ctx, ev)?;
    Ok(f)
}

/// The repo, class title and exact rule of a finding that names a broken repo rule.
fn rule_of(r: &dyn crate::store::Reader, f: &Finding) -> Result<Option<(String, String, String)>> {
    let Some(class) = f.bug_class.as_deref() else { return Ok(None) };
    let repo = match r.pr(&f.pr_url)? {
        Some(p) => p.repo,
        None => match crate::gh::parse_pr_url(&f.pr_url) {
            Ok((owner, name, _)) => format!("{owner}/{name}"),
            Err(_) => return Ok(None),
        },
    };
    let repo = repo.rsplit('/').next().unwrap_or(&repo).to_string();
    Ok(broken_rule(class, &repo).map(|(title, rule)| (repo, title, rule)))
}

/// A confirmed broken repo rule (its finding fixed or intentional), as a `process_skip` in that rule's class.
fn rule_mistake(
    tx: &mut dyn Tx,
    ctx: &Ctx,
    f: &Finding,
    repo: &str,
    title: &str,
    rule: &str,
) -> Result<(String, mistake::Joined)> {
    let mut m = mistake::draft(MistakeKind::ProcessSkip, mistake::writer(ctx), ctx.now);
    m.signal = Some("finding".into());
    m.detected_by = Some(DetectedBy::Reviewer);
    m.repo = Some(repo.to_string());
    m.work_id = tx.pr(&f.pr_url)?.and_then(|p| p.work_id);
    m.git_head = f.head.clone();
    m.impact_ref = Some(f.pr_url.clone());
    m.files = f.files.clone();
    m.error_text = Some(format!("{}: {}", f.id, f.title));
    let mut m = mistake::record(tx, ctx, m, Some(&format!("finding:{}", f.id)))?
        .ok_or_else(|| Error::internal("the finding's mistake was recorded already"))?;
    let class = mistake::class_for_rule(tx, ctx, rule, title, &m)?;
    let joined = mistake::join(tx, ctx, &mut m, &class)?;
    Ok((m.id, joined))
}

/// The rerun a blocker or should is settled by: the Bash call as the transcript holds it.
#[derive(Clone, Debug)]
pub struct Rerun {
    pub call: Mistake,
}

impl Rerun {
    fn failed(&self) -> bool {
        self.call.is_error == Some(true) || self.call.exit_code.is_some_and(|c| c != 0)
    }

    /// The command it ran, as the repro names it. The call is stored as the record keeps every command (CER-561
    /// review r2): every `NAME=value` masked, the JSON cut at the text cap, the hook's `export LOOM_SESSION=…;` in
    /// front; so the repro is masked the same way and spacing is ignored. Review r3: arguments match whole (a test
    /// named `review_f44_x` is not `review_f44`); the only additions allowed after the repro's command are output
    /// flags (`-q`, `--nocapture`, …), `2>&1`, and a pipe to `tail`, `head` or `grep`.
    fn matches(&self, repro: &str) -> bool {
        let Some(input) = self.call.tool_input.as_deref() else { return false };
        let cmd = command_of(input);
        let first = cmd.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
        let first = match first.strip_prefix("export LOOM_SESSION=").and_then(|r| r.split_once("; ")) {
            Some((_, rest)) => rest,
            None => first,
        };
        let call = bare(first.split_whitespace().collect());
        let Some(head) = call.first().copied() else { return false };
        let masked = crate::domain::mask::mask_command(repro);
        [repro, masked.as_str()].iter().any(|r| {
            r.lines().any(|l| {
                let words: Vec<&str> = l.split_whitespace().collect();
                words.iter().position(|w| *w == head).is_some_and(|at| bare(words[at..].to_vec()) == call)
            })
        })
    }
}

/// Output-only additions a rerun may make to the repro's command.
/// Review r4: `--exact` changes which tests run, so it is an argument, never one of these.
const OUTPUT_FLAGS: [&str; 8] =
    ["--", "-q", "--quiet", "--nocapture", "--show-output", "--no-fail-fast", "2>&1", "--color=never"];

/// A command's words without what only shapes its output: a pipe to `tail`, `head` or `grep` (and all after it, which
/// a clipped record may cut anywhere) and trailing output flags.
fn bare(mut words: Vec<&str>) -> Vec<&str> {
    if let Some(at) = words.windows(2).position(|w| w[0] == "|" && matches!(w[1], "tail" | "head" | "grep")) {
        words.truncate(at);
    }
    while words.last().is_some_and(|w| OUTPUT_FLAGS.contains(w) || w.starts_with("--test-threads=")) {
        words.pop();
    }
    words
}

/// A stored tool input's `command`, also from JSON the record cut short.
fn command_of(input: &str) -> String {
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(input) {
        return v.get("command").and_then(|c| c.as_str()).unwrap_or_default().to_string();
    }
    let Some(at) = input.find("\"command\":\"") else { return String::new() };
    let mut out = String::new();
    let mut chars = input[at + "\"command\":\"".len()..].chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => break,
            '\\' => match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('u') => {
                    let hex: String = chars.by_ref().take(4).collect();
                    out.extend(u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32));
                }
                Some(other) => out.push(other),
                None => break,
            },
            c => out.push(c),
        }
    }
    out
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Resolved {
    pub finding: Finding,
    /// The code defect a fixed blocker or should became.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mistake: Option<Recorded>,
}

/// Settles `F-n`. A blocker or should is fixed only with a rerun of its repro that still failed, and unproven only
/// with one that passed; declined and dup need none. A nit is fixed or declined in one line.
pub fn resolve(
    tx: &mut dyn Tx,
    ctx: &Ctx,
    id: &str,
    outcome: FindingOutcome,
    rerun: Option<Rerun>,
    class: &ClassChoice,
) -> Result<Resolved> {
    let mut f = tx.finding(id)?.ok_or_else(|| Error::not_found("finding", id))?;
    if f.outcome != FindingOutcome::Open {
        return Err(Error::usage(format!("{} is {} already", f.id, f.outcome)));
    }
    if outcome == FindingOutcome::Open {
        return Err(Error::usage("--outcome is fixed, declined, unproven, dup, intentional or didnt_matter"));
    }
    let proven = f.severity.blocks();
    if proven && matches!(outcome, FindingOutcome::Fixed | FindingOutcome::Unproven) {
        let Some(r) = &rerun else {
            return Err(Error::usage(format!(
                "a {} is {outcome} only on a rerun of its repro on the reviewed head: run it, then pass --tool-use",
                f.severity
            )));
        };
        if !r.matches(f.repro.as_deref().unwrap_or("")) {
            return Err(Error::usage("that tool call didn't run the repro's command"));
        }
        if outcome == FindingOutcome::Fixed && !r.failed() {
            return Err(Error::refused(format!(
                "the rerun passed: {} doesn't reproduce on that head; it is unproven. loom reads the call's exit \
                 status, and a piped rerun (`| tail`, `| grep`) reports the last command's: rerun it unpiped, or with \
                 `set -o pipefail`",
                f.id
            )));
        }
        if outcome == FindingOutcome::Unproven && r.failed() {
            return Err(Error::refused(format!("the rerun failed: {} reproduces; fix it", f.id)));
        }
    }
    f.outcome = outcome;
    f.resolved_at = Some(ctx.now);
    if let Some(r) = &rerun {
        f.rerun_ref = r.call.transcript_ref.clone();
        f.rerun_exit = Some(r.call.exit_code.unwrap_or(if r.failed() { 1 } else { 0 }));
    }
    let mut recorded = None;
    let confirmed = matches!(outcome, FindingOutcome::Fixed | FindingOutcome::Intentional);
    if confirmed && let Some((repo, title, rule)) = rule_of(&*tx, &f)? {
        let (m, joined) = rule_mistake(tx, ctx, &f, &repo, &title, &rule)?;
        f.mistake_id = Some(m.clone());
        recorded = Some(Recorded { mistake: mistake::show(&*tx, ctx.cfg, &m)?, joined: Some(joined), suggested: None });
    } else if proven
        && outcome == FindingOutcome::Fixed
        && let Some(r) = rerun
    {
        let pr = tx.pr(&f.pr_url)?;
        let mut m = r.call;
        m.kind = MistakeKind::CodeDefect;
        m.signal = Some("finding".into());
        m.detected_by = Some(DetectedBy::Reviewer);
        m.impact_ref = Some(f.pr_url.clone());
        m.files = f.files.clone();
        m.repo = pr.as_ref().map(|p| p.repo.rsplit('/').next().unwrap_or(&p.repo).to_string()).or(m.repo);
        m.work_id = pr.as_ref().and_then(|p| p.work_id.clone()).or(m.work_id);
        m.git_head = f.head.clone().or(m.git_head);
        let mut m = mistake::record(tx, ctx, m, Some(&format!("finding:{}", f.id)))?
            .ok_or_else(|| Error::internal("finding's defect not recorded"))?;
        let joined = mistake::choose(tx, ctx, &mut m, class)?;
        f.mistake_id = Some(m.id.clone());
        recorded = Some(Recorded { mistake: mistake::show(&*tx, ctx.cfg, &m.id)?, joined, suggested: None });
    }
    tx.put_finding(&f)?;
    let ev = ctx.event(ty::FINDING_RESOLVED).subject(f.id.clone()).data(json!({
        "outcome": f.outcome, "rerun": f.rerun_ref, "exit": f.rerun_exit, "mistake": f.mistake_id,
    }));
    emit(tx, ctx, ev)?;
    Ok(Resolved { finding: f, mistake: recorded })
}

#[cfg(test)]
mod rerun_tests {
    use super::*;

    /// The rerun as `loom finding resolve --tool-use` loads it: the call's input scrubbed and clipped for the record.
    fn rerun(cmd: &str) -> Rerun {
        let at = "2026-11-26T10:00:00Z".parse().unwrap();
        let mut m = mistake::draft(MistakeKind::CodeDefect, Provenance::Observed, at);
        m.tool_input = Some(mistake::scrub_input(&json!({"command": cmd, "description": "rerun the repro"})));
        Rerun { call: m }
    }

    #[test]
    fn review_r2_a_rerun_of_the_repro_matches_as_loom_loads_it() {
        let first = "export PATH=/opt/homebrew/opt/rustup/bin:$PATH CARGO_INCREMENTAL=0 && loom lock run heavy -- \
                     cargo test --locked --manifest-path loom/Cargo.toml --test team review_f44";
        let repro = format!("Repro (on the reviewed head):\n    {first}\nExpect: the test fails.");
        assert!(rerun(first).matches(&repro), "the same command");
        let long = format!("{first} 2>&1 | grep -E '{}panicked'", "test result|".repeat(400));
        assert!(rerun(&long).matches(&repro), "a long call the record clipped still names its command");
        assert!(rerun(&format!("export LOOM_SESSION=2c09b646; {first}")).matches(&repro), "the hook's prefix aside");
        assert!(rerun(&format!("  {}", first.replace(" && ", "  &&  "))).matches(&repro), "spacing aside");
        assert!(!rerun("cargo test --test room").matches(&repro), "another command never matches");
    }

    #[test]
    fn review_r3_a_rerun_matches_whole_arguments_only() {
        let repro = "Repro:\n    cargo test --locked --test team review_f44\nExpect: it fails.";
        assert!(!rerun("cargo test --locked --test team review_f44_unrelated").matches(repro), "another test");
        assert!(!rerun("cargo test --locked --test team review_f44 && rm -rf x").matches(repro), "more commands");
        assert!(!rerun("cargo test --locked --test team").matches(repro), "fewer arguments");
        assert!(rerun("cargo test --locked --test team review_f44 -- --nocapture").matches(repro));
        assert!(rerun("cargo test --locked --test team review_f44 -q --nocapture 2>&1 | tail -20").matches(repro));
        // Review r4: `--exact` changes which tests run, so it is an argument, never an output flag.
        assert!(!rerun("cargo test --locked --test team review_f44 -- --exact").matches(repro));
        assert!(rerun("cargo test --locked --test team review_f44 | grep -E 'FAILED|test result'").matches(repro));
    }
}
