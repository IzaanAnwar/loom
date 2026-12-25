use std::time::{Duration, Instant};

use clap::Subcommand;

use super::text;
use crate::cli::app::{App, Out};
use crate::clock::parse_duration;
use crate::domain::input::DecisionAsk;
use crate::domain::model::*;
use crate::domain::ops::{artefact, cockpit, decide, merge, needs_you, proven, question};
use crate::error::{Error, ErrorCode, Result};
use crate::store::DecisionQuery;

const POLL: Duration = Duration::from_millis(250);

/// What a decision or task shows the owner beyond its words.
#[derive(Debug, clap::Args)]
pub struct ShownArgs {
    /// A task's value the owner copies, `NAME=VALUE`, once per field in order (a DNS record's name, type and
    /// value): each gets its own Copy on the board.
    #[arg(long = "field", value_name = "NAME=VALUE")]
    pub fields: Vec<String>,
    /// How you check the task once the owner says Done (`dig +short TXT _acme.example.com`); then record the
    /// result with `loom decide check`.
    #[arg(long)]
    pub verify: Option<String>,
    /// The text before the change an approval is about (a file), shown beside --after-file.
    #[arg(long)]
    pub before_file: Option<std::path::PathBuf>,
    /// The text after the change (a file), shown beside --before-file.
    #[arg(long)]
    pub after_file: Option<std::path::PathBuf>,
}

/// What Needs you shows of an ask beyond its words: how long it takes, what waiting costs, until when it matters.
#[derive(Debug, clap::Args)]
pub struct NeedsArgs {
    /// About how many minutes the owner needs for it.
    #[arg(long)]
    pub minutes: Option<u32>,
    /// What happens while it waits, in plain words ("the prod fix slips a day").
    #[arg(long = "if-waits")]
    pub if_waits: Option<String>,
    /// When it stops mattering: a time (2026-12-24T18:00:00Z) or a span from now (2h). Past it, Needs you closes it.
    #[arg(long)]
    pub until: Option<String>,
    /// The PR it asks to merge or look at (URL, owner/name#N or key#N): Needs you folds it into that PR's Merge row
    /// and closes it once the PR merges or closes.
    #[arg(long)]
    pub pr: Option<String>,
    /// A script the owner runs with one button, under his Touch ID (`--run <path>`): instead of asking him to paste it.
    #[arg(long)]
    pub run: Option<String>,
    /// A loom setting the owner applies with one button (`--apply <key>=<value>`): instead of asking him to edit config.
    #[arg(long)]
    pub apply: Option<String>,
}

/// `--until`: a timestamp, or a span from `now`.
fn until_of(raw: Option<&str>, now: crate::clock::Ts) -> Result<Option<crate::clock::Ts>> {
    let Some(raw) = raw.map(str::trim).filter(|r| !r.is_empty()) else { return Ok(None) };
    if let Ok(at) = raw.parse() {
        return Ok(Some(at));
    }
    Ok(Some(now.plus(parse_duration(raw)?)))
}

#[derive(Debug, Subcommand)]
pub enum DecideCmd {
    /// Ask the owner; the answer reaches this session as a message. An agent's question carries four parts or is
    /// refused (exit 2): <WHAT> it is and where it comes from (its item, PR or "from <session>", or --work),
    /// --situation now, why it matters (<UNBLOCKS> or --why), and what each option does (one --does after each
    /// --option). With `--body-file`, a decision's parts can come as labelled sections instead: `What:`,
    /// `Situation:`, `Why it matters:`, `Question:` and `Options:` with `- <label>: <what it does>` lines. A question
    /// matching an open or recently answered decision is not asked again (exit 3 names it; `--distinct-from D-n`
    /// says it is another question). A task (`--kind task`) is text the owner sends or reads: its body shows in full
    /// on the board with a Copy button, and it is answered Sent, Done or Not now. A file without sections (and a
    /// task's) is the ask: with <WHAT> <UNBLOCKS> it is the ask, with <WHAT> <ASK> <UNBLOCKS> it follows the ask.
    #[command(after_help = "Examples:
  loom decide ask \"Retry limit for card payments (ITEM-12)\" \"How many retries before a card payment fails?\" \\
    \"ITEM-12 ships the retry loop\" --situation \"Payments fail on the first network error today\" \\
    --option \"3 retries\" --does \"fails after about 10 s\" --option \"5 retries\" --does \"fails after about 30 s\" \\
    --work ITEM-12
  loom decide ask \"Merge app#41 (ITEM-12)\" \"Approve the screenshots?\" \"the merge\" --kind approval --gate merge \\
    --situation \"PR open, CI green\" --work ITEM-12
  loom decide ask \"Set the DNS record (ITEM-9)\" --kind task --body-file dns.md --field \"name=_acme\" --work ITEM-9")]
    Ask {
        /// What it is and where it comes from: its item, PR or \"from <session>\" (or --work).
        what: Option<String>,
        /// The question itself, or the command or link for a command item.
        ask: Option<String>,
        /// What the answer unblocks (the same as --why).
        unblocks: Option<String>,
        /// An answer the owner can pick (repeat; each followed by its --does).
        #[arg(long = "option")]
        options: Vec<String>,
        /// What the --option before it does in practice, once per option, in the same order.
        #[arg(long = "does")]
        does: Vec<String>,
        /// The situation now, in plain words.
        #[arg(long)]
        situation: Option<String>,
        /// Why it matters: what breaks or waits (the same as <UNBLOCKS>).
        #[arg(long)]
        why: Option<String>,
        /// This is another question than D-n, though it looks alike (recorded).
        #[arg(long = "distinct-from", value_delimiter = ',')]
        distinct_from: Vec<String>,
        /// The earlier decision this one follows, such as a clarification after its answer (D-n; recorded and shown).
        #[arg(long, value_delimiter = ',')]
        follows: Vec<String>,
        /// The transition it gates: `loom gate check` refuses it while the decision is open.
        #[arg(long)]
        gate: Option<GateFor>,
        /// What the owner is asked for.
        #[arg(long, default_value = "decision")]
        kind: DecisionKind,
        /// The work item it belongs to (ITEM-n).
        #[arg(long)]
        work: Option<String>,
        /// A task's body (Markdown), or a decision's labelled sections, read from this file.
        #[arg(long)]
        body_file: Option<std::path::PathBuf>,
        /// A file shown inside the task on the board (Markdown rendered, images inline); kept as an artefact.
        #[arg(long = "attach")]
        attach: Vec<std::path::PathBuf>,
        /// Why this is critical: it waits for the owner. An agent's decision or approval says --critical or
        /// --routine.
        #[arg(long, conflicts_with = "routine")]
        critical: Option<String>,
        /// A code-only kind (naming, structure, style, tests, refactor, perf, docs, design or order): loom answers it
        /// with its first (recommended) option and lists it by kind in `loom decide digest`, unless its words name
        /// prod, money, secrets, deletes, access or anything that leaves loom. Any other ask is --critical.
        #[arg(long, value_name = "KIND")]
        routine: Option<String>,
        /// What else you weighed, and why not (required of agents while `principles.first_principles` is on).
        #[arg(long)]
        alternatives: Option<String>,
        /// What stops an agent doing it (required of an agent's task, or an ask that claims a limit, while
        /// `principles.no_self_limits` is on).
        #[arg(long)]
        why_not_agent: Option<String>,
        #[command(flatten)]
        shown: Box<ShownArgs>,
        #[command(flatten)]
        needs: Box<NeedsArgs>,
    },
    /// What the owner can act on now, as Needs you shows it: one row each, most blocking first, with what each
    /// unblocks and what waiting costs. Rows whose PR merged or closed, or whose time passed, are closed first.
    NeedsYou,
    /// Put a decision on hold with why: Needs you shows "on hold: <why>" and no button until `--off`.
    Hold {
        id: String,
        /// Why it must wait.
        #[arg(long, required_unless_present = "off")]
        reason: Option<String>,
        /// Take the hold off.
        #[arg(long, conflicts_with = "reason")]
        off: bool,
    },
    /// Say your ask is still needed when loom asks ("Still needed?"): it stays on Needs you instead of moving to the
    /// owner's Stale fold.
    Still {
        id: String,
    },
    /// What loom decided for the owner: agents' non-critical asks answered with their recommended option.
    Digest {
        /// How far back: a duration (24h, 7d).
        #[arg(long, default_value = "24h")]
        since: String,
    },
    /// Record your check of a task the owner marked done: `--pass` closes it, `--fail` tells the owner on their
    /// desk what you saw, and the task stays answered. Only the asking session checks.
    Check {
        id: String,
        #[arg(long, conflicts_with = "fail")]
        pass: bool,
        #[arg(long)]
        fail: bool,
        /// What the check saw ("dig returns the new TXT value").
        note: String,
    },
    /// Show another session's open question to the owner in this session instead of asking a copy: you
    /// join it, and the owner's answer here (AskUserQuestion with its words and options, printed here) answers it.
    Present {
        id: String,
    },
    /// Improve an open question in place instead of asking a copy: its what, its question, the situation, why it
    /// matters, or what each option does (one --does per option, in order). The options and any answer stay; the
    /// old text stays in its history (`decide show`). Any session may.
    Reword {
        id: String,
        #[arg(long)]
        what: Option<String>,
        #[arg(long)]
        ask: Option<String>,
        #[arg(long)]
        situation: Option<String>,
        #[arg(long)]
        why: Option<String>,
        #[arg(long = "does")]
        does: Vec<String>,
    },
    /// Block until the decision is answered, done or dropped (exit 3 on timeout).
    Wait {
        id: String,
        #[arg(long, default_value = "30m")]
        timeout: String,
    },
    /// Answer it. From an agent, `--relayed` says the owner gave this answer in the session, `--context` where
    /// (an `M-n`, a URL). An answer that disagrees with a standing one is recorded as a conflict and refused.
    /// With `--from D-m`, the owner answered the same question as D-m: D-n takes that answer, marked as copied.
    /// Another session's question takes only the owner's words, relayed with --relayed --context.
    Answer {
        id: String,
        answer: Option<String>,
        #[arg(long)]
        relayed: bool,
        /// Where the owner said it: an id (M-n), a link or a short note.
        #[arg(long)]
        context: Option<String>,
        #[arg(long = "from")]
        twin: Option<String>,
    },
    /// Who may act on an answer, and what it lets them do (the owner's). A relay citing it is checked
    /// against this scope by `decide answer --relayed`; `decide scope D-n` alone shows it.
    Scope {
        id: String,
        /// A session name or id (repeatable); `*` is anyone.
        #[arg(long)]
        who: Vec<String>,
        /// The action, in the owner's words.
        #[arg(long)]
        may: Option<String>,
        /// Allow reviews and new comments on owner/repo or owner/repo#123 for the named session(s).
        /// Name the target in `gh` by GitHub PR URL, or by number with `-R github.com/owner/repo`. The grant
        /// covers the named session's subagents too: they run under its session id.
        #[arg(long, conflicts_with = "may")]
        pr_review: Option<String>,
    },
    /// Kinds of approval the owner gave every time, at least --min times: candidates for a standing rule.
    Suggest {
        #[arg(long, default_value_t = 5)]
        min: usize,
    },
    /// Replace the standing answer (answered by mistake, or the owner changed their mind); the old one stays in the log.
    Supersede {
        id: String,
        #[arg(long)]
        answer: String,
        #[arg(long)]
        reason: String,
        #[arg(long)]
        relayed: bool,
        #[arg(long)]
        context: Option<String>,
    },
    /// Answers that disagree: a later answer refused against the standing one, or one question answered two ways.
    Conflicts,
    Done {
        id: String,
    },
    Drop {
        id: String,
        #[arg(long)]
        reason: Option<String>,
        /// Another session's question: the owner said to drop it (with --context, where they said it).
        #[arg(long)]
        relayed: bool,
        #[arg(long)]
        context: Option<String>,
    },
    List {
        /// Include answered, done and dropped.
        #[arg(long)]
        all: bool,
        #[arg(long)]
        work: Option<String>,
    },
    Show {
        id: String,
    },
}

/// The owner's own terminal answer to a gate asks their proof with loom's words for that gate, so
/// a command another program typed into a terminal shows what it would pass.
/// Approving a release or prod gate, or dropping one (a drop lets it through), is critical; turning a gate down or
/// answering it in other words, and any act on a merge or done gate, is ordinary (`owner::Act`).
fn owner_gate_words(app: &mut App, id: &str, verb: &str, answer: Option<&str>) -> Result<()> {
    let words = app.read(|r, ctx| {
        let d = crate::domain::ops::need_decision(r, id)?;
        let lets_through = answer.is_none_or(|a| decide::gate_approves(d.kind, &d.options, a));
        let act = if lets_through { crate::owner::Act::of_gate(d.gate_for) } else { crate::owner::Act::Ordinary };
        match ctx.is_human() && d.gate_for.is_some() {
            true => proven::gate_words(r, &d, verb).map(|w| Some((act, w))),
            false => Ok(None),
        }
    })?;
    match words {
        Some((act, w)) => crate::owner::prove_act(act, &w),
        None => Ok(()),
    }
}

fn one(d: Decision) -> Result<Out> {
    let line = text::decision_line(&d);
    Out::new(&d, line)
}

/// A `--body-file`'s text into the parts. A decision's file may carry labelled sections (`question::parse_sections`);
/// a file without them, and a task's file, is the ask, with the same arity as without it: with
/// <WHAT> <UNBLOCKS> the file is the ask, with <WHAT> <ASK> <UNBLOCKS> it follows the ask.
fn body_into(parts: &mut question::Parts, body: &str, kind: DecisionKind) {
    if kind != DecisionKind::Task {
        let before =
            (parts.what.clone(), parts.ask.clone(), parts.why.clone(), parts.situation.clone(), parts.options.len());
        question::parse_sections(body, parts);
        let after =
            (parts.what.clone(), parts.ask.clone(), parts.why.clone(), parts.situation.clone(), parts.options.len());
        if before != after {
            return;
        }
    }
    let body = body.trim_end();
    if parts.why.trim().is_empty() {
        parts.why = std::mem::take(&mut parts.ask);
        parts.ask = body.to_string();
    } else {
        parts.ask = format!("{}\n\n{body}", parts.ask.trim_end());
    }
}

pub fn run(app: &mut App, cmd: DecideCmd) -> Result<Out> {
    match cmd {
        DecideCmd::Ask {
            what,
            ask,
            unblocks,
            options,
            does,
            situation,
            why,
            distinct_from,
            follows,
            gate,
            kind,
            work,
            body_file,
            attach,
            critical,
            routine,
            alternatives,
            why_not_agent,
            shown,
            needs,
        } => {
            let ShownArgs { fields, verify, before_file, after_file } = *shown;
            let until = until_of(needs.until.as_deref(), app.clock.now())?;
            if kind != DecisionKind::Task && !attach.is_empty() {
                return Err(Error::usage(
                    "--attach is for a task (add --kind task); a decision carries a file's text with --body-file",
                ));
            }
            let read = |path: &std::path::Path| {
                std::fs::read_to_string(path).map_err(|e| Error::usage(format!("cannot read {}: {e}", path.display())))
            };
            let mut parts = question::Parts {
                what: what.unwrap_or_default(),
                ask: ask.unwrap_or_default(),
                why: why.or(unblocks).unwrap_or_default(),
                situation,
                options,
                does,
                work: work.clone(),
            };
            let body = body_file.map(|path| read(&path)).transpose()?;
            if let Some(text) = &body {
                body_into(&mut parts, text, kind);
            }
            let incomplete = parts.what.trim().is_empty() || parts.ask.trim().is_empty() || parts.why.trim().is_empty();
            // An agent's missing parts are named one by one (`decide::ask_owner`); anyone else gets the usage.
            if incomplete
                && (kind == DecisionKind::Task || app.read(|_, ctx| Ok(ctx.actor.kind != ActorKind::Agent))?)
            {
                return Err(Error::usage("a decision needs <WHAT> <ASK> <UNBLOCKS>"));
            }
            let files = attach
                .iter()
                .map(|p| {
                    let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("file").to_string();
                    Ok((name, super::room::store_file(app, p)?))
                })
                .collect::<Result<Vec<_>>>()?;
            let input = DecisionAsk {
                kind,
                what: parts.what.clone(),
                ask: parts.ask.clone(),
                unblocks: parts.why.clone(),
                options: parts.options.clone(),
                gate_for: gate,
                work_id: work,
            };
            let diff = match (before_file, after_file) {
                (Some(b), Some(a)) => Some(question::Diff { before: read(&b)?, after: read(&a)? }),
                (None, None) => None,
                _ => return Err(Error::usage("a before/after diff takes both --before-file and --after-file")),
            };
            let extra = decide::AskContext {
                situation: parts.situation.clone(),
                does: parts.does.clone(),
                distinct_from: distinct_from.iter().map(|d| d.trim().to_uppercase()).collect(),
                follows,
                fields: decide::parse_fields(&fields)?,
                verify,
                diff,
                critical,
                routine,
                body,
                minutes: needs.minutes,
                if_waits: needs.if_waits.clone(),
                until,
                pr: needs.pr.clone(),
                run: needs.run.clone(),
                apply: needs.apply.clone(),
                run_cwd: std::env::current_dir().ok().map(|d| d.display().to_string()),
                alternatives,
                why_not_agent,
            };
            let asked = app.write(Source::Cli, |tx, ctx| {
                let asked = decide::ask_owner(tx, ctx, &input, &extra)?;
                if let decide::Asked::New(d) = &asked {
                    for (name, stored) in &files {
                        let on =
                            artefact::On { work: d.work_id.as_deref(), msg: None, decision: Some(&d.id), desk: None };
                        artefact::record(tx, ctx, name, stored, &on, None)?;
                    }
                }
                Ok(asked)
            })?;
            match asked {
                decide::Asked::New(d) => {
                    let text = format!("{} {}", d.what, d.ask);
                    let bare = app.read(|r, _| question::bare_ids(r, &text))?;
                    if bare.is_empty() {
                        return one(d);
                    }
                    let named: Vec<String> = bare.iter().map(|(id, what)| format!("{id} ({what})")).collect();
                    let hint = format!(
                        "{}\nThe owner reads ids with what they are: name {} that way (`loom decide reword {}`).",
                        text::decision_line(&d),
                        named.join(", "),
                        d.id
                    );
                    Out::new(&d, hint)
                }
                decide::Asked::Refused(_, why) => Err(Error::refused(why)),
                decide::Asked::Decided(d, line) => Out::new(&d, format!("{}\n{line}", text::decision_line(&d))),
                decide::Asked::Existing(d, line) => {
                    let text = format!("{}\nNot asked again: {line}.", text::decision_line(&d));
                    Out::new(&d, text)
                }
            }
        }
        DecideCmd::Present { id } => {
            let d = app.write(Source::Cli, |tx, ctx| cockpit::present(tx, ctx, &id))?;
            let mut text = format!(
                "{}\nYou present {} now: put it to the owner with AskUserQuestion in these words, and their answer \
                 there answers it.\nQuestion: {}",
                text::decision_line(&d),
                d.id,
                d.ask
            );
            for o in &d.options {
                text.push_str(&format!("\nOption: {o}"));
            }
            Out::new(&d, text)
        }
        DecideCmd::Reword { id, what, ask, situation, why, does } => {
            let w = question::Reword { what, ask, why, situation, does };
            one(app.write(Source::Cli, |tx, ctx| question::reword(tx, ctx, &id, &w))?)
        }
        DecideCmd::Wait { id, timeout } => one(wait(app, &id, parse_duration(&timeout)?)?),
        DecideCmd::Answer { id, answer, relayed, context, twin } => match (answer, twin) {
            (None, Some(twin)) => {
                let how = decide::How { relayed, context, head: None };
                owner_gate_words(app, &id, "answer", None)?;
                one(app.write(Source::Cli, |tx, ctx| decide::answer_from_twin(tx, ctx, &id, &twin, &how))?)
            }
            (Some(answer), None) => {
                // An agent's yes to the owner's look takes his proof, showing loom's words for the PR; a relayed one
                // is refused before any dialog.
                let look = app.read(|r, ctx| {
                    let d = crate::domain::ops::need_decision(r, &id)?;
                    match merge::look_needs_proof(r, ctx, &d, &answer, relayed)? {
                        true => merge::look_confirmation(r, &d).map(Some),
                        false => merge::guard_look(r, ctx, &d).map(|_| None),
                    }
                })?;
                if let Some(c) = look {
                    let ordinary = |w: &str| crate::owner::prove_fresh(crate::owner::Act::Ordinary, w);
                    let p = proven::Proven::by(c.words.clone(), None, &ordinary)?;
                    return one(app.write(Source::Cli, |tx, ctx| merge::answer_look(tx, ctx, &id, &answer, &c, &p))??);
                }
                let how = decide::How { relayed, context, head: None };
                // An agent's yes to a gate asks the owner's proof, showing loom's own words for the act.
                let ask = app.read(|r, ctx| {
                    let d = crate::domain::ops::need_decision(r, &id)?;
                    match proven::needed(ctx, &d, &answer, &how) {
                        true => proven::gate_prompt(r, &d).map(|p| Some((crate::owner::Act::of_gate(d.gate_for), p))),
                        false => Ok(None),
                    }
                })?;
                if let Some((act, (prompt, head))) = ask {
                    let p = proven::Proven::by(prompt, head, &|w| crate::owner::prove_fresh(act, w))?;
                    return one(app.write(Source::Cli, |tx, ctx| proven::answer(tx, ctx, &id, &answer, &p))??);
                }
                owner_gate_words(app, &id, "answer", Some(&answer))?;
                one(app.write(Source::Cli, |tx, ctx| decide::answer_with(tx, ctx, &id, &answer, &how))??)
            }
            _ => Err(Error::usage("give the answer, or --from D-m to copy the owner's answer to the same question")),
        },
        DecideCmd::Scope { id, who, may, pr_review } => {
            use crate::domain::ops::grant_scope;
            let scope = match (may, pr_review) {
                (Some(may), _) => Some(app.write(Source::Cli, |tx, ctx| grant_scope::set(tx, ctx, &id, &who, &may))?),
                (_, Some(target)) => {
                    Some(app.write(Source::Cli, |tx, ctx| grant_scope::set_pr_review(tx, ctx, &id, &who, &target))?)
                }
                (None, None) => app.read(|r, _| grant_scope::of(r, &id))?,
            };
            let text = match &scope {
                Some(s) => format!("{}: {} may {}", s.decision, s.who.join(", "), s.may),
                None => format!("{id} has no scope: a relay citing it is trusted as before"),
            };
            Out::new(&scope, text)
        }
        DecideCmd::Suggest { min } => {
            let found = app.read(|r, _| crate::domain::ops::grant_scope::proposals(r, min))?;
            let lines: Vec<String> = found
                .iter()
                .map(|p| {
                    format!(
                        "\"{}\": approved {} of {} times ({}); a standing rule: `loom rule add \"...\" --source \"...\" --when \"{}\" --answer Approve`",
                        p.pattern,
                        p.times,
                        p.times,
                        p.decisions.join(", "),
                        p.pattern
                    )
                })
                .collect();
            let text = if lines.is_empty() { format!("No approval given {min} times without a refusal.") } else { lines.join("\n") };
            Out::new(&found, text)
        }
        DecideCmd::Supersede { id, answer, reason, relayed, context } => {
            let how = decide::How { relayed, context, head: None };
            owner_gate_words(app, &id, "answer", Some(&answer))?;
            one(app.write(Source::Cli, |tx, ctx| decide::supersede(tx, ctx, &id, &answer, &reason, &how))?)
        }
        DecideCmd::Conflicts => {
            let cs = app.read(|r, ctx| decide::conflicts(r, ctx.now))?;
            let lines: Vec<String> = cs
                .iter()
                .map(|c| {
                    let other = c.other.as_deref().map(|o| format!(" and {o}")).unwrap_or_default();
                    let from = |f: &Option<AnswerFrom>| f.as_ref().map(decide::describe).unwrap_or_default();
                    format!(
                        "{}{other}: \"{}\" ({}) vs \"{}\" ({}) · {}",
                        c.decision,
                        c.standing,
                        from(&c.standing_from),
                        c.other_answer,
                        from(&c.other_from),
                        c.what
                    )
                })
                .collect();
            Out::new(&cs, if lines.is_empty() { "No conflicting answers.".to_string() } else { lines.join("\n") })
        }
        DecideCmd::Done { id } => one(app.write(Source::Cli, |tx, ctx| decide::done(tx, ctx, &id))?),
        DecideCmd::Check { id, pass, fail, note } => {
            if pass == fail {
                return Err(Error::usage("say what the check found: --pass or --fail"));
            }
            one(app.write(Source::Cli, |tx, ctx| decide::check(tx, ctx, &id, pass, &note))?)
        }
        DecideCmd::NeedsYou => {
            let list = app.write(Source::Cli, |tx, ctx| {
                needs_you::sweep(tx, ctx)?;
                needs_you::list(&*tx, ctx.cfg, ctx.now)
            })?;
            let text = match needs_you::block(&list, usize::MAX) {
                t if t.is_empty() => "Nothing needs the owner.".to_string(),
                t => t.split_once('\n').map(|(_, rows)| rows.to_string()).unwrap_or(t),
            };
            Out::new(&list, text)
        }
        DecideCmd::Hold { id, reason, off } => {
            let id = id.trim().to_uppercase();
            app.write(Source::Cli, |tx, ctx| {
                let d = crate::domain::ops::need_decision(&*tx, &id)?;
                if d.state != DecisionState::Open {
                    return Err(Error::refused(format!("{id} is {}: only an open ask is put on hold", d.state)));
                }
                needs_you::set_hold(tx, ctx, &id, !off, reason.as_deref())
            })?;
            let text = match off {
                true => format!("{id} is off hold"),
                false => format!("{id} is on hold: {}", reason.unwrap_or_default()),
            };
            Out::new(&serde_json::json!({"id": id, "on_hold": !off}), text)
        }
        DecideCmd::Still { id } => {
            let id = id.trim().to_uppercase();
            app.write(Source::Cli, |tx, ctx| needs_you::still(tx, ctx, &id))?;
            Out::new(&serde_json::json!({"id": id, "still_needed": true}), format!("{id} stays on Needs you"))
        }
        DecideCmd::Drop { id, reason, relayed, context } => {
            let how = decide::How { relayed, context, head: None };
            // A drop lets a gate through: the owner's check names the gate it drops.
            owner_gate_words(app, &id, "drop", None)?;
            one(app.write(Source::Cli, |tx, ctx| decide::drop_with(tx, ctx, &id, reason.as_deref(), &how))?)
        }
        DecideCmd::List { all, work } => {
            let states = if all { vec![] } else { vec![DecisionState::Open] };
            let q = DecisionQuery { states, work_id: work, ..Default::default() };
            let (ds, count) = app.read(|r, ctx| Ok((decide::list(r, &q)?, needs_you::count(r, ctx.cfg, ctx.now)?)))?;
            let lines = text::lines(&ds, text::decision_line, "No open decisions.");
            Out::new(&ds, format!("{lines}\n{count} on Needs you (`loom decide needs-you`)"))
        }
        DecideCmd::Digest { since } => {
            let since = app.clock.now().minus(parse_duration(&since)?);
            let all = app.read(|r, _| decide::digest(r, since))?;
            let (mut lines, mut kind) = (Vec::new(), None);
            for a in &all {
                if kind != Some(a.kind.as_str()) {
                    lines.push(format!("{}:", a.kind));
                    kind = Some(a.kind.as_str());
                }
                lines.push(format!("  {} {} · \"{}\" (asked by {}, {})", a.id, a.what, a.option, a.asked_by, a.at));
                if let Some(alt) = &a.alternatives {
                    lines.push(format!("    weighed: {alt}"));
                }
            }
            let text = match lines.is_empty() {
                true => "loom decided nothing for you in that time.".to_string(),
                false => format!("Decided for you (routine, their recommended option), by kind:\n{}", lines.join("\n")),
            };
            Out::new(&all, text)
        }
        DecideCmd::Show { id } => {
            let (d, steps, files, brief) = app.read(|r, _| {
                Ok((
                    decide::get(r, &id)?,
                    decide::history(r, &id)?,
                    artefact::of_decision(r, &id)?,
                    question::brief(r, &id)?,
                ))
            })?;
            let mut t = vec![text::decision_line(&d)];
            if d.kind == DecisionKind::Task {
                t.push(d.ask.clone());
            } else {
                if let Some(s) = &brief.situation {
                    t.push(format!("  situation: {s}"));
                }
                t.push(format!("  why it matters: {}", d.unblocks));
                t.push(format!("  ask: {}", d.ask));
                for (i, o) in d.options.iter().enumerate() {
                    match brief.descriptions.get(i).filter(|x| !x.is_empty()) {
                        Some(does) => t.push(format!("  option {o}: {does}")),
                        None => t.push(format!("  option {o}")),
                    }
                }
            }
            t.extend(brief.fields.iter().map(|f| format!("  field {}: {}", f.name, f.value)));
            if let Some(v) = &brief.verify {
                t.push(format!(
                    "  check once done: {v} (then `loom decide check {} --pass|--fail \"what it saw\"`)",
                    d.id
                ));
            }
            if brief.diff.is_some() {
                t.push("  carries a before/after text (`--json` has both)".to_string());
            }
            if let Some(c) = &brief.check {
                let verdict = if c.passed { "passed" } else { "failed" };
                t.push(format!("  checked by {} at {}: {verdict}: {}", c.by, c.at, c.note));
            }
            if !brief.follows.is_empty() {
                t.push(format!("  follows {}", brief.follows.join(", ")));
            }
            if !brief.links.is_empty() {
                t.push(format!("  linked to {} (named or alike when asked)", brief.links.join(", ")));
            }
            for w in &brief.rewordings {
                let was = w.before.get("ask").and_then(|v| v.as_str()).unwrap_or_default();
                t.push(format!("  {} reworded by {}; it asked: {was}", w.at, w.by));
            }
            if d.kind == DecisionKind::Task {
                t.extend(
                    files.iter().map(|a| format!("  attached {} {} (`loom room artefact {}`)", a.id, a.name, a.id)),
                );
            }
            for s in steps.iter().filter(|s| s.kind != "answered" || steps.len() > 1) {
                t.push(format!("  {} {} \"{}\" by {}", s.at, s.kind, s.answer, decide::describe(&s.from)));
            }
            Out::new(&d, t.join("\n"))
        }
    }
}

/// Polls until the decision leaves `open`; the caller's run keeps its heartbeat meanwhile.
fn wait(app: &mut App, id: &str, timeout: Duration) -> Result<Decision> {
    let started = Instant::now();
    let mut heartbeat = super::run::Heartbeat::start(app.clock.now());
    loop {
        let d = app.read(|r, _| decide::get(r, id))?;
        if d.state != DecisionState::Open {
            return Ok(d);
        }
        if started.elapsed() >= timeout {
            return Err(Error::new(ErrorCode::Timeout, format!("{id} is still open after {}s", timeout.as_secs())));
        }
        heartbeat.beat(app)?;
        std::thread::sleep(POLL);
    }
}
