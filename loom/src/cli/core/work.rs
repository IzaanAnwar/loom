use std::path::PathBuf;

use clap::{Args, Subcommand};

use super::text;
use crate::cli::app::{App, Out, read_text};
use crate::domain::input::{PlanFile, WorkCreate, WorkEdit};
use crate::domain::model::*;
use crate::domain::ops::work;
use crate::error::{Error, Result};
use crate::store::WorkQuery;

#[derive(Debug, Subcommand)]
pub enum WorkCmd {
    /// Create a work item (warns on near-duplicate titles). `work create` is the same.
    #[command(
        visible_alias = "create",
        after_help = "Examples:
  loom work new \"The board shows each item's PR checks\" --repo app --type feature --area web
  loom work new \"Flaky login test passes reliably\" --repo app --type bug --priority high --parent ITEM-40
  loom work new \"Release notes for 1.4\" --repo app --type chore --unassigned --body-file notes.md"
    )]
    New(NewArgs),
    /// Full-text search over titles and bodies.
    #[command(alias = "search")]
    Find {
        query: String,
        #[arg(long, default_value_t = 10)]
        limit: usize,
    },
    /// The facts behind an item's stage: the event that set it, its PRs, evidence and release, and which of
    /// them are not its own (another item's PR, a deploy of none of its commits).
    Why {
        id: String,
    },
    Show {
        id: String,
        /// One compact context packet for an agent (`ops::brief`).
        #[arg(long, conflicts_with = "thread")]
        brief: bool,
        /// The whole thread as JSON Lines, oldest first.
        #[arg(long)]
        thread: bool,
        /// Everything the item's page shows: also its commits across repos and who made them, files and
        /// areas, overlaps, mistakes, room thread, Jira card and freshness (`{detail, facts}` with --json).
        #[arg(long, conflicts_with_all = ["brief", "thread"])]
        full: bool,
    },
    List(ListArgs),
    Edit(EditArgs),
    /// Hide an item from Today until the given date.
    Snooze {
        id: String,
        #[arg(long)]
        until: String,
    },
    /// Link a local agent item to the shared item it carries out.
    LinkShared {
        id: String,
        shared: crate::contract::SharedId,
    },
    Block {
        id: String,
        #[arg(long)]
        reason: String,
    },
    Unblock {
        id: String,
        #[arg(long)]
        reason: Option<String>,
    },
    /// Hold an item until another merges ("LOOM-223 after LOOM-201"): `loom work order ITEM-a --after ITEM-b`; it
    /// clears at the merge, not at ship. Each `--after` adds a hold; `--clear` removes them all.
    Order {
        id: String,
        #[arg(long, required_unless_present = "clear")]
        after: Option<String>,
        #[arg(long, conflicts_with = "after")]
        clear: bool,
    },
    /// Cancel an item: `loom work cancel ITEM-n --reason "why"` (the reason is required).
    Cancel {
        id: String,
        /// Why it is cancelled (required).
        #[arg(long, value_name = "WHY")]
        reason: String,
    },
    /// Set the state by hand. An owner's move wins until a later fact moves the item; agents may not set derived
    /// states. Done needs evidence unless the owner accepts it (`--accept`).
    Move {
        id: String,
        to: WorkState,
        /// Why: recorded with the move and shown with the stage it sets.
        #[arg(long)]
        reason: Option<String>,
        /// Done without evidence: the owner accepts it as done.
        #[arg(long)]
        accept: bool,
    },
    /// Link a synced PR to the item too (a PR can deliver several items); its merge and deploys count for it.
    Link {
        id: String,
        /// The PR: its URL, owner/name#N, or a [gh.repos] key or repo name with #N (app#522).
        pr: String,
        /// Why the PR delivers the item (recorded with who linked it).
        #[arg(long)]
        reason: Option<String>,
    },
    /// Remove a wrong PR link (`--reason` required): the PR's facts leave the item's stage, and sync never links the
    /// pair again (only a later `work link` does).
    Unlink {
        id: String,
        /// The PR, as `work link` takes it.
        pr: String,
        /// Why the PR doesn't deliver the item (required, recorded with who unlinked it).
        #[arg(long)]
        reason: String,
    },
    /// Link a GitHub issue (owner/name#N or its URL); loom comments when the work is done and closes it when
    /// released. The owner's command: agents are refused.
    LinkIssue {
        id: String,
        issue: String,
    },
    UnlinkIssue {
        id: String,
        issue: String,
    },
    /// Move items to another key: by id, or every item of a project (`--project loom`). Each keeps its number while
    /// the key has it free, else takes the key's next one; its old id stays an alias, so branches, PR bodies,
    /// messages and links that name it still reach it. It changes the id in every record: the owner runs it.
    #[command(after_help = "Examples:
  loom work rekey --project app --to APP --dry-run
  loom work rekey --project app --to APP
  loom work rekey ITEM-12 ITEM-14 --to OPS")]
    Rekey {
        #[arg(required_unless_present = "project", conflicts_with = "project")]
        ids: Vec<String>,
        /// Every item of this `[work.projects]` project not yet under the key.
        #[arg(long)]
        project: Option<String>,
        /// The key they move to: a project's key or `[work] prefix`.
        #[arg(long, value_name = "KEY")]
        to: String,
        /// List the moves without making them.
        #[arg(long)]
        dry_run: bool,
    },
    /// Set the horizon: now (the board and `loom next`), next or later (the Planned page). Putting an item on
    /// now is the owner's; agents plan next and later.
    Plan {
        id: String,
        /// now, next or later (required): `loom work plan ITEM-n --horizon next`.
        #[arg(long)]
        horizon: Horizon,
        /// The place within the horizon (lower first).
        #[arg(long)]
        rank: Option<f64>,
    },
    /// What goes to Jira. Items with children go on their own; `mark` sends a single item, `link` makes
    /// an item an issue someone already made (owner only).
    Jira {
        #[command(subcommand)]
        cmd: JiraCmd,
    },
    /// This item waits on a teammate's item (a team outcome TEAM-n, or person:ID for a teammate's item
    /// under one); the session holding it is told when that merges (or, --until shipped, reaches prod). Lists the
    /// item's waits without --on.
    After {
        id: String,
        #[arg(long)]
        on: Option<String>,
        /// merged (default) or shipped.
        #[arg(long, default_value = "merged")]
        until: String,
        /// Stop waiting.
        #[arg(long, requires = "on")]
        remove: bool,
    },
    /// The item's handoff note: where it stands, the next step, gotchas, branch and worktree, how to resume.
    /// Prints it without --set or --append.
    #[command(after_help = "Examples:
  loom work handoff ITEM-12 -m \"Branch item-12-fix at 3f2a1c9: parser done, tests red on Windows; next: fix path.rs\"
  loom work handoff ITEM-12 --append notes.md
  loom work handoff ITEM-12 --history")]
    Handoff {
        /// The work item (ITEM-n).
        id: String,
        /// Replace the note with this file ("-" reads stdin).
        #[arg(long, conflicts_with_all = ["append", "message"])]
        set: Option<PathBuf>,
        /// Add this file ("-" reads stdin) as a new paragraph.
        #[arg(long, conflicts_with = "message")]
        append: Option<PathBuf>,
        /// Replace the note with this text.
        #[arg(short = 'm', long)]
        message: Option<String>,
        /// Every version, oldest first.
        #[arg(long, conflicts_with_all = ["set", "append", "message"])]
        history: bool,
    },
    /// Split a work item into children from a plan file: a dry run, a proposal for the owner (--propose), or
    /// the approved plan created (--apply --approved-by D-n).
    Decompose {
        id: String,
        /// The plan; optional with --apply when the approval is a proposal, which carries its plan.
        #[arg(long, required_unless_present_any = ["apply", "suggest"])]
        plan: Option<PathBuf>,
        /// Propose parallel lanes from the files each part touches (git history of the item's repo), and flag lanes
        /// that would touch the same files; with --plan, judge that plan's items. Read-only: prints a plan.toml.
        #[arg(long, conflicts_with_all = ["propose", "apply"])]
        suggest: bool,
        /// Ask the owner to approve this plan (an approval decision on the item, replacing an earlier proposal).
        /// Refused while the plan has blocking findings (`--check`).
        #[arg(long, conflicts_with = "apply")]
        propose: bool,
        /// The plan's report without proposing it: owners proposed for unassigned items, the P50/P85
        /// forecast and critical path, and the findings (BLOCK ones keep --propose from the owner).
        #[arg(long, conflicts_with_all = ["propose", "apply", "suggest"])]
        check: bool,
        #[arg(long, requires = "approved_by")]
        apply: bool,
        /// The answered decision that approved the plan (D-n).
        #[arg(long)]
        approved_by: Option<String>,
    },
}

#[derive(Debug, Args)]
pub struct NewArgs {
    /// What will be true when it is done, in plain words.
    pub title: String,
    /// The repo it changes: a `[gh.repos]` key or repo name.
    #[arg(long)]
    pub repo: String,
    /// What kind of work it is.
    #[arg(long = "type")]
    pub kind: WorkType,
    /// An area it touches, from the documented set in the `loom-work` skill (repeat for each).
    #[arg(long = "area")]
    pub areas: Vec<String>,
    /// How soon it matters (default none).
    #[arg(long)]
    pub priority: Option<Priority>,
    /// How much could break (default medium).
    #[arg(long)]
    pub risk: Option<Risk>,
    /// The epic or parent item it belongs to (ITEM-n).
    #[arg(long)]
    pub parent: Option<String>,
    /// The person accountable for it (a `[team]` member or `[self]` id).
    #[arg(long)]
    pub accountable: Option<String>,
    /// No accountable person: the item stays unassigned (D-724), never the owner by default.
    #[arg(long, conflicts_with = "accountable")]
    pub unassigned: bool,
    /// An item it waits on (ITEM-n; repeat for each).
    #[arg(long = "blocked-by")]
    pub blocked_by: Vec<String>,
    /// A gated domain it touches (`[domain.X]` in loom.toml; repeat for each).
    #[arg(long = "domain")]
    pub domains: Vec<String>,
    /// A proof it needs before it is done, in plain words (repeat for each; `evidence add --proof N` covers one).
    #[arg(long = "proof")]
    pub proofs: Vec<String>,
    /// Its body (Markdown): the outcome, scope and acceptance, read from this file.
    #[arg(long)]
    pub body_file: Option<PathBuf>,
    /// backlog or todo.
    #[arg(long, default_value = "todo")]
    pub state: WorkState,
    /// now, next (the default) or later.
    #[arg(long)]
    pub horizon: Option<Horizon>,
    /// Also give it a Jira card in one step: `work jira mark` then `sync jira` (the card is written by the owner's
    /// sync or `loom serve`'s next one). Not for a bug.
    #[arg(long)]
    pub jira: bool,
    /// With --jira: the Jira epic it goes under (its key, ENG-12).
    #[arg(long, requires = "jira", value_name = "EPIC-KEY")]
    pub jira_parent: Option<String>,
}

#[derive(Debug, Args)]
pub struct ListArgs {
    #[arg(long = "state")]
    pub states: Vec<WorkState>,
    #[arg(long = "horizon")]
    pub horizons: Vec<Horizon>,
    #[arg(long)]
    pub repo: Option<String>,
    #[arg(long)]
    pub area: Option<String>,
    /// Only items assigned to this accountable person.
    #[arg(long)]
    pub accountable: Option<String>,
    #[arg(long)]
    pub parent: Option<String>,
    /// Include done and cancelled items.
    #[arg(long)]
    pub all: bool,
    #[arg(long)]
    pub limit: Option<usize>,
    /// Only items whose title or body has these words (as `work find`), with the other filters applied.
    #[arg(long)]
    pub search: Option<String>,
}

/// Lists given on the command line replace the stored list; `--repo ""`, `--parent ""` and
/// `--accountable ""` clear (an item without an accountable person is unassigned, D-724).
#[derive(Debug, Args)]
pub struct EditArgs {
    pub id: String,
    #[arg(long)]
    pub title: Option<String>,
    #[arg(long)]
    pub body_file: Option<PathBuf>,
    #[arg(long = "type")]
    pub kind: Option<WorkType>,
    #[arg(long)]
    pub repo: Option<String>,
    #[arg(long = "area")]
    pub areas: Vec<String>,
    #[arg(long)]
    pub priority: Option<Priority>,
    #[arg(long)]
    pub risk: Option<Risk>,
    #[arg(long)]
    pub parent: Option<String>,
    #[arg(long)]
    pub accountable: Option<String>,
    #[arg(long = "blocked-by")]
    pub blocked_by: Vec<String>,
    #[arg(long = "domain")]
    pub domains: Vec<String>,
    #[arg(long = "add-proof")]
    pub add_proofs: Vec<String>,
}

/// `loom comment <id> -m TEXT`, or `loom comment edit|delete <comment-id>`.
#[derive(Debug, Args)]
#[command(args_conflicts_with_subcommands = true, subcommand_negates_reqs = true)]
pub struct CommentCmd {
    #[command(subcommand)]
    pub action: Option<CommentAction>,
    #[command(flatten)]
    pub add: CommentArgs,
}

#[derive(Debug, Subcommand)]
pub enum CommentAction {
    /// Change a comment's text in loom (a copy on GitHub keeps its first text). Agents edit only their own.
    Edit(CommentEditArgs),
    /// Delete a comment in loom. Agents delete only their own.
    Delete { comment_id: String },
}

#[derive(Debug, Args)]
#[command(group(clap::ArgGroup::new("body").required(true).args(["file", "message"])))]
pub struct CommentArgs {
    #[arg(required = true)]
    pub id: Option<String>,
    /// Markdown file ("-" reads stdin).
    #[arg(short = 'f', long, visible_alias = "body-file")]
    pub file: Option<PathBuf>,
    /// `--body` too, as `gh` spells it.
    #[arg(short = 'm', long, visible_alias = "body")]
    pub message: Option<String>,
    /// Also post it to the item's linked issue or PR; `loom serve` does that in the background.
    #[arg(long)]
    pub github: bool,
}

#[derive(Debug, Args)]
#[command(group(clap::ArgGroup::new("body").required(true).args(["file", "message"])))]
pub struct CommentEditArgs {
    pub comment_id: String,
    #[arg(short = 'f', long, visible_alias = "body-file")]
    pub file: Option<PathBuf>,
    #[arg(short = 'm', long, visible_alias = "body")]
    pub message: Option<String>,
}

#[derive(Debug, Subcommand)]
pub enum JiraCmd {
    /// Send this item to Jira although it has no children (never a bug), under an epic with --parent.
    Mark {
        id: String,
        #[arg(long)]
        parent: Option<String>,
    },
    /// No card for this item, a parent included; a card already made keeps its link.
    Unmark { id: String },
    /// This item is the existing issue KEY: loom writes its status, labels and loom block, not its summary or
    /// assignee. Owner only.
    Link { id: String, key: String },
    /// loom stops writing to the item's issue; the issue stays in Jira. Owner only.
    Unlink { id: String },
    /// Settle a field loom and the item's Jira card disagree on: keep what was set in Jira (--jira), or have the next
    /// sync put loom's value back (--loom).
    Keep {
        id: String,
        #[arg(long, conflicts_with = "loom", required_unless_present = "loom")]
        jira: bool,
        #[arg(long)]
        loom: bool,
    },
}

fn jira(app: &mut App, cmd: JiraCmd) -> Result<Out> {
    use crate::jira::map;
    match cmd {
        JiraCmd::Mark { id, parent } => {
            app.write(Source::Cli, |tx, ctx| map::mark(tx, ctx, &id, parent.as_deref()))?;
            Out::new(&serde_json::json!({"work_id": id, "marked": true}), format!("{id} goes to Jira on the next sync"))
        }
        JiraCmd::Unmark { id } => {
            app.write(Source::Cli, |tx, ctx| map::unmark(tx, ctx, &id))?;
            Out::new(&serde_json::json!({"work_id": id, "marked": false}), format!("{id} gets no new Jira card"))
        }
        JiraCmd::Link { id, key } => {
            let l = app.write(Source::Cli, |tx, ctx| map::link(tx, ctx, &id, &key))?;
            Out::new(&l, format!("{id} is {} in Jira; the next sync writes its status and loom block", l.key))
        }
        JiraCmd::Unlink { id } => {
            let key = app.write(Source::Cli, |tx, ctx| map::unlink(tx, ctx, &id))?;
            let text = match &key {
                Some(k) => format!("{id} no longer writes to {k}"),
                None => format!("{id} had no Jira issue"),
            };
            Out::new(&serde_json::json!({"work_id": id, "key": key}), text)
        }
        JiraCmd::Keep { id, jira, .. } => {
            use crate::jira::respect::{self, Keep};
            let side = if jira { Keep::Jira } else { Keep::Loom };
            let lines = app.write(Source::Cli, |tx, ctx| respect::keep(tx, ctx, &id, side))?;
            Out::new(&serde_json::json!({"work_id": id, "kept": lines}), lines.join("\n"))
        }
    }
}

pub fn run(app: &mut App, cmd: WorkCmd) -> Result<Out> {
    match cmd {
        WorkCmd::Snooze { id, until } => {
            let date =
                app.write(Source::Cli, |tx, ctx| crate::domain::ops::today_board::snooze(tx, ctx, &id, &until))?;
            Out::new(&serde_json::json!({"id": id, "until": date.to_string()}), format!("{id} snoozed until {date}"))
        }
        WorkCmd::Rekey { ids, project, to, dry_run } => {
            use crate::domain::ops::rekey::{Rekey, rekey};
            let what = match project.as_deref() {
                Some(p) => Rekey::Project(p),
                None => Rekey::Items(&ids),
            };
            let report = app.write(Source::Cli, |tx, ctx| rekey(tx, ctx, what, &to, dry_run))?;
            Ok(Out::new(&report, text::rekey(&report))?.as_written())
        }
        WorkCmd::LinkShared { id, shared } => {
            app.write(Source::Cli, |tx, ctx| crate::domain::ops::today_board::link(tx, ctx, &id, shared))?;
            Out::new(&serde_json::json!({"id": id, "shared": shared}), format!("{id} linked to {shared}"))
        }
        WorkCmd::New(a) => {
            if a.jira && !app.cfg.jira.enabled() {
                return Err(crate::error::Error::usage(crate::jira::NOT_SET_UP));
            }
            if a.jira && a.kind == WorkType::Bug {
                return Err(crate::error::Error::usage(
                    "--jira is not for a bug: Jira carries the team's high-level work",
                ));
            }
            let (jira, jira_parent) = (a.jira, a.jira_parent.clone());
            let input = WorkCreate {
                title: a.title,
                body_md: a.body_file.as_deref().map(read_text).transpose()?.unwrap_or_default(),
                kind: Some(a.kind),
                repo: Some(a.repo),
                areas: a.areas,
                priority: a.priority,
                risk: a.risk,
                parent_id: a.parent,
                accountable_id: a.accountable,
                unassigned: a.unassigned,
                state: Some(a.state),
                horizon: a.horizon,
                blocked_by: a.blocked_by,
                domains: a.domains,
                proofs: a.proofs,
                ..Default::default()
            };
            // Made and marked in one transaction: a mark refused (a bad `--jira-parent`) leaves nothing to retry around.
            let created = app.write(Source::Cli, |tx, ctx| {
                let created = work::create(tx, ctx, &input)?;
                if jira {
                    crate::jira::map::mark(tx, ctx, &created.work.id, jira_parent.as_deref())?;
                }
                Ok(created)
            })?;
            let dups = possible_duplicates(app, &created.work).filter(|d| !d.is_empty());
            match &dups {
                Some(found) => {
                    let repo = crate::search::sources::Repos::new(&app.cfg);
                    let mine = created.work.repo.as_deref().and_then(|r| repo.name(r));
                    for d in found {
                        let same = if d.repo.is_some() && d.repo == mine { ", same repo" } else { "" };
                        let state = d.state.as_deref().unwrap_or("?").replace('_', " ");
                        crate::errln!("loom: warning: possible duplicate: {} ({state}{same}): {}", d.id, d.title);
                    }
                }
                None => {
                    for s in &created.similar {
                        crate::errln!("loom: warning: similar to {} ({}): {}", s.id, s.state, s.title);
                    }
                }
            }
            let mut text = format!("{} created ({}, {})", created.work.id, created.work.state, created.work.horizon);
            if jira {
                let sync = crate::cli::sync::SyncCmd::Jira {
                    dry_run: false,
                    project: None,
                    issue_type: None,
                    link: Vec::new(),
                    skip_repo: Vec::new(),
                };
                match crate::cli::sync::run(app, sync) {
                    Ok(out) => text.push_str(&format!("; marked for Jira; {}", out.text.lines().next().unwrap_or(""))),
                    Err(e) => {
                        text.push_str("; marked for Jira");
                        crate::errln!("loom: the Jira sync failed ({}); `loom sync jira` tries again", e.message);
                    }
                }
            }
            let mut json = serde_json::to_value(&created)?;
            if let (Some(found), Some(o)) = (dups, json.as_object_mut()) {
                o.insert("duplicates".into(), serde_json::to_value(found)?);
            }
            Out::new(&json, text)
        }
        WorkCmd::Find { query, limit } => {
            let hits = app.read(|r, _| work::find(r, &query, limit))?;
            let text =
                hits.iter().map(|h| format!("{:<8} {:<12} {}", h.id, h.state.as_str(), h.title)).collect::<Vec<_>>();
            Out::new(&hits, if text.is_empty() { "No matches.".to_string() } else { text.join("\n") })
        }
        WorkCmd::Why { id } => {
            let w = app.read(|r, ctx| crate::domain::ops::why::why(r, ctx, &id))?;
            Out::new(&w, why_text(&w))
        }
        WorkCmd::Show { id, brief: true, .. } => {
            let b = app.read(|r, ctx| crate::domain::ops::brief::packet(r, ctx.cfg, &id, ctx.now))?;
            Out::new(&b, brief_text(&b))
        }
        WorkCmd::Show { id, thread: true, .. } => {
            let entries = app.read(|r, _| crate::domain::ops::thread::for_work(r, &id))?;
            let mut lines = Vec::with_capacity(entries.len());
            for e in &entries {
                lines.push(serde_json::to_string(e)?);
            }
            Ok(Out::raw(lines.join("\n")))
        }
        WorkCmd::Show { id, full, .. } => {
            let (d, facts) = app.read(|r, ctx| {
                let mut d = work::show(r, &id)?;
                crate::domain::ops::proof::fill(r, ctx.cfg, ctx.now, &mut d)?;
                let facts = if full { Some(crate::domain::ops::item_facts::for_work(r, ctx, &id)?) } else { None };
                Ok((d, facts))
            })?;
            match facts {
                Some(f) => {
                    let text = format!("{}\n{}", show_text(&d, true), facts_text(&f));
                    Out::new(&serde_json::json!({"detail": d, "facts": f}), text)
                }
                None => Out::new(&d, show_text(&d, false)),
            }
        }
        WorkCmd::List(a) => {
            let states = if !a.states.is_empty() {
                a.states
            } else if a.all {
                vec![]
            } else {
                vec![WorkState::Backlog, WorkState::Todo, WorkState::InProgress, WorkState::InReview]
            };
            let mut q = WorkQuery {
                states,
                horizons: a.horizons,
                repo: a.repo,
                area: a.area,
                accountable_id: a.accountable,
                parent_id: a.parent,
                limit: a.limit,
                ..Default::default()
            };
            let cards = app.read(|r, _| {
                if let Some(text) = a.search.as_deref() {
                    q.ids = work::find(r, text, usize::MAX)?.into_iter().map(|h| h.id).collect();
                    if q.ids.is_empty() {
                        return Ok(vec![]);
                    }
                }
                work::list(r, &q)
            })?;
            Out::new(&cards, text::lines(&cards, text::card_line, "No work items."))
        }
        WorkCmd::Edit(a) => {
            let input = WorkEdit {
                title: a.title,
                body_md: a.body_file.as_deref().map(read_text).transpose()?,
                kind: a.kind,
                repo: a.repo.map(Some),
                areas: some_if_given(a.areas),
                priority: a.priority,
                risk: a.risk,
                parent_id: a.parent.map(Some),
                accountable_id: a.accountable.map(Some),
                blocked_by: some_if_given(a.blocked_by),
                domains: some_if_given(a.domains),
                add_proofs: a.add_proofs,
            };
            let w = app.write(Source::Cli, |tx, ctx| work::edit(tx, ctx, &a.id, &input))?;
            Out::new(&w, text::work_line(&w))
        }
        WorkCmd::Block { id, reason } => one(app, |tx, ctx| work::block(tx, ctx, &id, &reason)),
        WorkCmd::Unblock { id, reason } => one(app, |tx, ctx| work::unblock(tx, ctx, &id, reason.as_deref())),
        WorkCmd::Order { id, after, clear: _ } => {
            let w = app.write(Source::Cli, |tx, ctx| work::order(tx, ctx, &id, after.as_deref()))?;
            let held = app.read(|r, _| work::ordered_after(r, &w.id))?;
            let holds = match held.as_slice() {
                [] => format!("{} waits on no other merge", w.id),
                all => format!("{} waits until {} merge", w.id, all.join(", ")),
            };
            Out::new(&w, format!("{}\n{holds}", text::work_line(&w)))
        }
        WorkCmd::Cancel { id, reason } => one(app, |tx, ctx| work::cancel(tx, ctx, &id, &reason)),
        WorkCmd::Move { id, to, reason, accept } => {
            let req = crate::domain::input::MoveRequest { to, reason, accept };
            one(app, |tx, ctx| work::move_with(tx, ctx, &id, &req))
        }
        WorkCmd::Plan { id, horizon, rank } => {
            one(app, |tx, ctx| crate::domain::ops::plan::plan(tx, ctx, &id, horizon, rank))
        }
        WorkCmd::Jira { cmd } => jira(app, cmd),
        WorkCmd::After { id, on, until, remove } => {
            use crate::domain::ops::team_deps;
            let Some(on) = on else {
                let deps = app.read(|r, _| {
                    let id = crate::domain::ops::need_work(r, &id)?.id;
                    team_deps::of(r, &id)
                })?;
                let text = if deps.is_empty() {
                    format!("{id} waits on no teammate's item.")
                } else {
                    deps.iter()
                        .map(|d| match d.met_at {
                            Some(t) => format!("{} on {}: met at {t}", d.work, d.on.label()),
                            None => format!("{} on {}: waiting until it is {}", d.work, d.on.label(), d.until.as_str()),
                        })
                        .collect::<Vec<_>>()
                        .join("\n")
                };
                return Out::new(&deps, text);
            };
            if remove {
                let d = app.write(Source::Cli, |tx, ctx| team_deps::remove(tx, ctx, &id, &on))?;
                return Out::new(&d, format!("{} no longer waits on {}", d.work, d.on.label()));
            }
            let until = team_deps::Until::parse(&until)?;
            let d = app.write(Source::Cli, |tx, ctx| team_deps::add(tx, ctx, &id, &on, until))?;
            Out::new(
                &d,
                format!(
                    "{} waits on {}; the session holding {} is told when it is {} (checked on each link pass)",
                    d.work,
                    d.on.label(),
                    d.work,
                    until.as_str()
                ),
            )
        }
        WorkCmd::Handoff { id, set, append, message, history } => handoff(app, &id, set, append, message, history),
        WorkCmd::Link { id, pr, reason } => {
            let pr = app.cfg.gh.pr_url(&pr)?;
            if app.read(|r, _| r.pr(&pr))?.is_none() {
                crate::cli::sync::sync_pr(app, &pr)?;
            }
            let p =
                app.write(Source::Cli, |tx, ctx| crate::gh::sync::link_pr_why(tx, ctx, &id, &pr, reason.as_deref()))?;
            Out::new(&p, format!("{} linked to {id} (stage follows its facts now)", p.url))
        }
        WorkCmd::Unlink { id, pr, reason } => {
            let pr = app.cfg.gh.pr_url(&pr)?;
            let p = app.write(Source::Cli, |tx, ctx| crate::gh::sync::unlink_pr(tx, ctx, &id, &pr, &reason))?;
            let stage = app.read(|r, _| crate::domain::ops::need_work(r, &id))?.stage;
            Out::new(&p, format!("{} unlinked from {id}; its stage is {stage} now", p.url))
        }
        WorkCmd::LinkIssue { id, issue } => {
            let l = app.write(Source::Cli, |tx, ctx| crate::domain::ops::issue::link(tx, ctx, &id, &issue))?;
            Out::new(&l, format!("{} linked to {}", l.reference, l.work_id))
        }
        WorkCmd::UnlinkIssue { id, issue } => {
            let gone = app.write(Source::Cli, |tx, ctx| crate::domain::ops::issue::unlink(tx, ctx, &id, &issue))?;
            Out::new(&serde_json::json!({ "unlinked": gone }), if gone { "unlinked" } else { "not linked" })
        }
        WorkCmd::Decompose { id, plan, propose, apply, approved_by, suggest, check } => {
            let plan: Option<PlanFile> = plan
                .map(|p| {
                    toml::from_str(&read_text(&p)?).map_err(|e| Error::usage(format!("bad plan {}: {e}", p.display())))
                })
                .transpose()?;
            if suggest {
                return super::lanes::suggest(app, &id, plan.as_ref());
            }
            if check {
                let plan = plan.ok_or_else(|| Error::usage("--check needs --plan plan.toml"))?;
                let (_, report) = app.read(|r, ctx| crate::domain::ops::proposal::planned(r, ctx, &id, &plan))?;
                let text = crate::domain::ops::proposal::report_text(&report);
                let mut out = Out::new(&report, text)?;
                out.exit = if report.blocking > 0 { 3 } else { 0 };
                return Ok(out);
            }
            if propose {
                let plan = plan.ok_or_else(|| Error::usage("--propose needs --plan plan.toml"))?;
                let d = app.write(Source::Cli, |tx, ctx| crate::domain::ops::proposal::propose(tx, ctx, &id, &plan))?;
                let text = format!("{}: asked the owner to approve the plan for {id}\n{}", d.id, d.ask);
                return Out::new(&d, text);
            }
            let approval = if apply { approved_by } else { None };
            let d =
                app.write(Source::Cli, |tx, ctx| work::decompose(tx, ctx, &id, plan.as_ref(), approval.as_deref()))?;
            Out::new(&d, decomposition_text(&d))
        }
    }
}

#[derive(Debug, Args)]
pub struct RoadmapArgs {
    /// Only this epic.
    #[arg(long)]
    pub epic: Option<String>,
    #[arg(long = "horizon")]
    pub horizons: Vec<Horizon>,
}

pub fn roadmap(app: &mut App, a: RoadmapArgs) -> Result<Out> {
    use crate::domain::ops::roadmap;
    let q = roadmap::RoadmapQuery { epic: a.epic, horizons: a.horizons, done_since: None };
    let map = app.read(|r, ctx| roadmap::roadmap(r, ctx, &q))?;
    Out::new(&map, roadmap_text(&map))
}

fn roadmap_text(map: &crate::domain::ops::roadmap::Roadmap) -> String {
    let mut t = Vec::new();
    for e in &map.epics {
        let p = &e.progress;
        let mut facts = vec![p.parts.words(), format!("proofs {}/{}", p.proofs_met, p.proofs_total)];
        if p.stuck > 0 {
            facts.push(format!("{} stuck", p.stuck));
        }
        if p.proposed > 0 {
            facts.push(format!("{} proposed", p.proposed));
        }
        if let Some(pr) = &e.proposal {
            facts.push(format!("plan {} waits on the owner ({} items)", pr.decision_id, pr.items.len()));
        }
        t.push(format!("{} · {}", text::card_line(&e.card), facts.join(" · ")));
        for c in &e.children {
            t.push(format!("  {}", text::card_line(c)));
        }
    }
    if t.is_empty() { "No epics: an epic is a top-level item with children.".into() } else { t.join("\n") }
}

fn handoff(
    app: &mut App,
    id: &str,
    set: Option<PathBuf>,
    append: Option<PathBuf>,
    message: Option<String>,
    history: bool,
) -> Result<Out> {
    use crate::domain::ops::handoff;
    if history {
        let all = app.read(|r, _| handoff::history(r, id))?;
        let text: Vec<String> =
            all.iter().map(|h| format!("v{} {} by {}\n{}", h.version, h.updated_at, h.updated_by, h.body_md)).collect();
        return Out::new(&all, if text.is_empty() { format!("{id} has no handoff yet.") } else { text.join("\n\n") });
    }
    let (text, add) = match (set, append, message) {
        (Some(f), _, _) => (Some(read_text(&f)?), false),
        (_, Some(f), _) => (Some(read_text(&f)?), true),
        (_, _, Some(m)) => (Some(m), false),
        _ => (None, false),
    };
    let h = match text {
        Some(t) => Some(app.write(Source::Cli, |tx, ctx| handoff::write(tx, ctx, id, &t, add))?),
        None => app.read(|r, _| handoff::get(r, id))?,
    };
    let text = match &h {
        Some(h) => format!("{id} handoff v{} ({} by {})\n{}", h.version, h.updated_at, h.updated_by, h.body_md),
        None => format!("{id} has no handoff yet: loom work handoff {id} --set - < note.md"),
    };
    Out::new(&h, text)
}

fn one(
    app: &mut App,
    f: impl FnOnce(&mut dyn crate::store::Tx, &crate::domain::ops::Ctx) -> Result<Work>,
) -> Result<Out> {
    let w = app.write(Source::Cli, f)?;
    Out::new(&w, text::work_line(&w))
}

/// A list flag as an edit takes it: not given leaves the list, `--flag ""` clears it, else the values given.
fn some_if_given(v: Vec<String>) -> Option<Vec<String>> {
    (!v.is_empty()).then(|| v.into_iter().filter(|x| !x.trim().is_empty()).collect())
}

/// Settled decisions `work show` lists before folding the rest into a count.
const SETTLED_SHOWN: usize = 3;

/// Runs that need someone (live, queued, lost or interrupted) one line each; the finished ones one line in all
/// (ITEM-426 printed 41 run ids before anything useful). `--full` lists every run and decision.
fn runs_text(d: &WorkDetail, full: bool) -> Vec<String> {
    let mut all: Vec<&Run> = Vec::new();
    fn walk<'a>(nodes: &'a [RunNode], out: &mut Vec<&'a Run>) {
        for n in nodes {
            out.push(&n.run);
            walk(&n.children, out);
        }
    }
    walk(&d.runs, &mut all);
    let open = |r: &Run| {
        r.exec_state.is_live() || matches!(r.exec_state, ExecState::Queued | ExecState::Lost | ExecState::Interrupted)
    };
    let mut t: Vec<String> =
        all.iter().filter(|r| full || open(r)).map(|r| format!("run {}", text::run_line(r))).collect();
    let done: Vec<&&Run> = all.iter().filter(|r| !open(r)).collect();
    if !full && !done.is_empty() {
        let mut by: std::collections::BTreeMap<&str, usize> = std::collections::BTreeMap::new();
        for r in &done {
            *by.entry(r.kind.as_str()).or_default() += 1;
        }
        let kinds: Vec<String> = by.iter().map(|(k, n)| format!("{n} {k}")).collect();
        let failed = done.iter().filter(|r| r.exec_state != ExecState::Completed).count();
        let failed = if failed > 0 { format!(", {failed} not completed") } else { String::new() };
        t.push(format!("{} finished runs: {}{failed} (`--full` lists them)", done.len(), kinds.join(", ")));
    }
    t
}

fn decisions_text(d: &WorkDetail, full: bool) -> Vec<String> {
    let (open, settled): (Vec<&Decision>, Vec<&Decision>) =
        d.decisions.iter().partition(|x| matches!(x.state, DecisionState::Open));
    let line = |x: &Decision| {
        let note = d.matrix.as_ref().and_then(|m| crate::domain::ops::standing::contradicts(m, &x.what));
        let line = text::decision_line(x);
        note.map_or_else(|| line.clone(), |n| format!("{line} [{n}]"))
    };
    let mut t: Vec<String> = open.iter().map(|x| line(x)).collect();
    let shown = if full { settled.len() } else { SETTLED_SHOWN };
    t.extend(settled.iter().rev().take(shown).rev().map(|x| line(x)));
    if settled.len() > shown {
        t.push(format!("{} earlier settled decisions (`--full` lists them)", settled.len() - shown));
    }
    t
}

fn show_text(d: &WorkDetail, full: bool) -> String {
    let w = &d.work;
    let mut t = vec![text::work_line_as(w, &d.standing.verdict())];
    if let Some(p) = &d.standing.parts {
        t.push(p.words());
    }
    if !d.standing.waits.is_empty() {
        t.push(format!("waits: {}", d.standing.waits.join("; ")));
    }
    if let Some(n) = &d.next {
        t.push(n.line());
    }
    if !d.also_known_as.is_empty() {
        t.push(format!("{}: {}", crate::domain::item_key::ALSO_KNOWN_AS, d.also_known_as.join(", ")));
    }
    t.push(format!(
        "type {} · repo {} · priority {} · risk {} · accountable {}",
        w.kind,
        w.repo.as_deref().unwrap_or("-"),
        w.priority,
        w.risk,
        w.accountable_id.as_deref().unwrap_or("unassigned")
    ));
    if !d.blocks.is_empty() {
        let ids: Vec<&str> = d.blocks.iter().map(|b| b.id.as_str()).collect();
        t.push(format!("holds: {} wait{} on this", ids.join(", "), if ids.len() == 1 { "s" } else { "" }));
    }
    for p in &d.proofs {
        let mark = if p.evidence_id.is_some() { "x" } else { " " };
        t.push(format!("[{mark}] proof {}: {}", p.n, p.text));
    }
    if let Some(m) = &d.matrix {
        t.extend(text::matrix_lines(m));
    }
    t.extend(decisions_text(d, full));
    t.extend(runs_text(d, full));
    for p in &d.proposed_prs {
        let repo = p.repo.rsplit('/').next().unwrap_or(&p.repo);
        t.push(format!(
            "proposed PR link, not applied: {repo}#{} by {} names {}; `loom work link {} {}` if it delivers it, \
             else `loom work unlink {} {} --reason \"...\"`",
            p.number,
            p.author.as_deref().unwrap_or("someone"),
            p.work_id,
            p.work_id,
            p.url,
            p.work_id,
            p.url
        ));
    }
    if !w.body_md.is_empty() {
        t.push(String::new());
        t.push(body_shown(w.body_md.trim_end(), full, &w.id));
    }
    t.join("\n")
}

/// The body `work show` prints whole up to this; longer, it stops at a line before it unless --full.
const BODY_SHOWN: usize = 1200;

fn body_shown(body: &str, full: bool, id: &str) -> String {
    if full || body.len() <= BODY_SHOWN {
        return body.to_string();
    }
    let mut end = BODY_SHOWN;
    while !body.is_char_boundary(end) {
        end -= 1;
    }
    let cut = body[..end].rfind('\n').unwrap_or(end);
    format!("{}\n… (`loom work show {id} --full` shows the whole body)", body[..cut].trim_end())
}

fn decomposition_text(d: &Decomposition) -> String {
    let mut t = vec![if d.applied {
        format!("Created {} children of {}:", d.items.len(), d.parent_id)
    } else {
        format!("Dry run for {} (apply with --apply --approved-by D-n):", d.parent_id)
    }];
    for i in &d.items {
        let deps =
            if i.blocked_by.is_empty() { String::new() } else { format!(" blocked by {}", i.blocked_by.join(", ")) };
        t.push(format!("{:<8} {:<6} {} [{} · {}]{deps}", i.id, i.key, i.title, i.kind, i.risk));
    }
    t.join("\n")
}

fn body(file: Option<PathBuf>, message: Option<String>) -> Result<String> {
    match (file, message) {
        (Some(f), _) => read_text(&f),
        (None, Some(m)) => Ok(m),
        (None, None) => Err(Error::usage("pass -f FILE or -m TEXT")),
    }
}

pub fn comment(app: &mut App, cmd: CommentCmd) -> Result<Out> {
    use crate::domain::ops::comment;
    match cmd.action {
        Some(CommentAction::Edit(a)) => {
            let text = body(a.file, a.message)?;
            let c = app.write(Source::Cli, |tx, ctx| comment::edit(tx, ctx, &a.comment_id, &text))?;
            Out::new(&c, format!("Edited comment {} on {}", c.id, c.work_id))
        }
        Some(CommentAction::Delete { comment_id }) => {
            let c = app.write(Source::Cli, |tx, ctx| comment::delete(tx, ctx, &comment_id))?;
            Out::new(&c, format!("Deleted comment {} on {}", c.id, c.work_id))
        }
        None => {
            let a = cmd.add;
            let id = a.id.ok_or_else(|| Error::usage("loom comment <id> -m TEXT"))?;
            let text = body(a.file, a.message)?;
            let c = app.write(Source::Cli, |tx, ctx| comment::add(tx, ctx, &id, &text, a.github))?;
            let also = c.mirror.as_ref().map(|m| format!("; posting to {} next", m.target)).unwrap_or_default();
            Out::new(&c, format!("Commented on {}{also}", c.work_id))
        }
    }
}

fn brief_text(b: &crate::domain::ops::brief::Brief) -> String {
    let mut t = vec![format!("{} {} [{}]", b.id, b.title, b.standing.label()), b.outcome.clone()];
    for p in &b.proofs {
        t.push(format!("  [{}] {}", if p.met { "x" } else { " " }, p.text));
    }
    for x in &b.blockers {
        t.push(format!("  blocked: {x}"));
    }
    for d in &b.decisions {
        t.push(format!("  {}: {}", d.id, d.what));
    }
    for p in &b.prs {
        t.push(format!("  {} {} ci {} review {}", p.url, p.state.as_str(), p.ci.as_str(), p.review.as_str()));
    }
    for r in &b.recent {
        t.push(format!("  {r}"));
    }
    t.push(b.next.clone());
    if let Some(h) = &b.handoff {
        t.push(format!("handoff:\n{h}"));
    }
    t.join("\n")
}

/// More chunks than this waiting means the backfill is still running, so the meaning check would miss items.
const BACKFILLING: i64 = 200;

/// The meaning check for a new item: existing items whose text is near its own (a warning, never a block). None when
/// meaning search is off or the index is still embedding; the title check (`similar`) then stands.
fn possible_duplicates(app: &App, w: &crate::domain::model::Work) -> Option<Vec<crate::search::related::Duplicate>> {
    use crate::search::{related, sock};
    let text = related::item_text(&w.id, &w.title, &w.body_md);
    let v = sock::query_vector(&sock::path(app.db.path()), &text).ok()?;
    let db = crate::store::search::SearchDb::open(app.db.path(), true).ok()?;
    let (embedded, waiting) = db.embed_counts().ok()?;
    if embedded == 0 || waiting > BACKFILLING {
        return None;
    }
    related::duplicates(&db, &v, &w.id, None).ok()
}

/// `work show --full`'s extra sections, each a one-line summary then its rows.
fn facts_text(f: &crate::domain::ops::item_facts::ItemFacts) -> String {
    let mut out = Vec::new();
    match (f.last_fact_at, f.stale_hours) {
        (_, Some(h)) => out.push(format!("Freshness: stale, no fact for {h}h")),
        (Some(t), None) => out.push(format!("Freshness: last fact {t}")),
        (None, None) => out.push("Freshness: no fact yet".into()),
    }
    if let Some(s) = &f.stage_set_by {
        out.push(format!("Stage set by: {} at {}", s.kind, s.at));
    }
    if f.no_qa_proof {
        out.push("QA proof: none (shipped through its release's prod checks)".into());
    }
    out.push(format!("Waits on ({}):", f.prereqs.len()));
    out.extend(f.prereqs.iter().map(|p| {
        format!("  {} {} ({}, {})", p.work.id, p.work.title, p.owner.as_deref().unwrap_or("no owner"), p.stage.words())
    }));
    out.push(format!("CI ({} runs):", f.ci.len()));
    out.extend(f.ci.iter().take(10).map(|c| {
        let failed = if c.failed.is_empty() { String::new() } else { format!(", failed: {}", c.failed.join(", ")) };
        format!("  {} {} {}{failed}", &c.head[..c.head.len().min(8)], c.state, c.at)
    }));
    out.push(format!("QA deploys ({}):", f.deploys.len()));
    out.extend(
        f.deploys
            .iter()
            .map(|d| format!("  {} {}", d.revision.as_deref().unwrap_or("?"), if d.ok { "ok" } else { "failed" })),
    );
    out.push(format!("Releases ({}):", f.releases.len()));
    out.extend(f.releases.iter().map(|x| {
        format!("  {} {} {}", x.id, x.tags, if x.checked { "prod checks passed" } else { "prod checks not recorded" })
    }));
    if !f.rollback.is_empty() {
        out.push(format!("Rollback: {}", f.rollback.join(" → ")));
    }
    out.push(format!("Commits ({}):", f.commits.len()));
    out.extend(f.commits.iter().map(|c| {
        format!("  {} {} {} ({})", c.repo, &c.sha[..c.sha.len().min(8)], c.message, c.by.as_deref().unwrap_or("?"))
    }));
    out.push(format!("Files ({}): {}", f.files.len(), f.files.iter().take(20).cloned().collect::<Vec<_>>().join(", ")));
    out.push(format!("Areas: {}", f.areas.join(", ")));
    out.push(format!("Overlaps ({}):", f.overlaps.len()));
    out.extend(
        f.overlaps.iter().map(|o| format!("  {}: {} × {}: {}", o.repo, o.a.branch, o.b.branch, o.files.join(", "))),
    );
    out.push(format!(
        "Mistakes ({}): {}",
        f.mistakes.len(),
        f.mistakes.iter().map(|m| m.id.clone()).collect::<Vec<_>>().join(", ")
    ));
    out.push(format!("Room thread ({} messages)", f.room.len()));
    if let Some(j) = &f.jira {
        out.push(format!("Jira: {} {}", j.key, j.url));
        out.extend(j.differs.iter().map(|d| format!("  {d}")));
    }
    out.join("\n")
}

fn why_text(w: &crate::domain::ops::why::Why) -> String {
    let mut lines = vec![format!(
        "{} {}: {}{}",
        w.id,
        w.title,
        w.stage.as_str(),
        w.stage_since.map(|t| format!(" since {t}")).unwrap_or_default()
    )];
    match &w.cause {
        Some(c) => lines.push(format!("set by: {c}{}", if w.cause_own { "" } else { " (not one of its own facts)" })),
        None => lines.push("set by: no recorded fact".to_string()),
    }
    for f in &w.facts {
        lines.push(format!(
            "  {} {} {}{}",
            if f.own { "own   " } else { "linked" },
            f.kind,
            f.what,
            f.note.as_deref().map(|n| format!(" ({n})")).unwrap_or_default()
        ));
    }
    for warn in &w.warnings {
        lines.push(format!("warning: {warn}"));
    }
    lines.join("\n")
}

/// `loom where`: per own PR, merged / QA image / prod tag.
pub fn where_cmd(app: &mut App, id: &str) -> Result<Out> {
    let w = app.read(|r, ctx| crate::domain::ops::why::where_(r, ctx, id))?;
    let mut lines = Vec::new();
    for p in &w.places {
        lines.push(format!(
            "{}: merged {} · QA image {} · prod {}",
            p.pr,
            p.merged.as_deref().unwrap_or("no"),
            p.qa.as_deref().unwrap_or("no"),
            p.prod.as_deref().unwrap_or("no")
        ));
    }
    if w.places.is_empty() {
        lines.push(format!("{} has no PR of its own", w.id));
    }
    for l in &w.linked {
        lines.push(format!("left out: {l} is another item's PR"));
    }
    Out::new(&w, lines.join("\n"))
}

/// `loom digest`: the owner's day in sections, each line an item or decision with what is true of it.
pub fn digest_cmd(app: &mut App) -> Result<Out> {
    let d = app.read(crate::domain::ops::digest::digest)?;
    let mut lines = Vec::new();
    for (title, rows) in [
        ("Reached prod today", &d.reached_prod),
        ("QA verified, waiting for a release", &d.verified_waiting),
        ("Blocked", &d.blocked),
        ("Decisions open a day or more", &d.aging_decisions),
        ("Yours, untouched a week", &d.stale_owned),
        ("Decided for you (not critical)", &d.decided_for_you),
    ] {
        lines.push(format!("{title}: {}", rows.len()));
        for l in rows.iter() {
            lines.push(format!("  {} {}: {}", l.id, l.title, l.note));
        }
    }
    Out::new(&d, lines.join("\n"))
}

#[cfg(test)]
mod some_if_given_tests {
    use super::some_if_given;

    #[test]
    fn an_empty_value_clears_and_no_flag_leaves() {
        assert_eq!(some_if_given(vec![]), None);
        assert_eq!(some_if_given(vec![String::new()]), Some(vec![]));
        assert_eq!(some_if_given(vec!["ITEM-12".into()]), Some(vec!["ITEM-12".to_string()]));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_body_stops_at_a_line_unless_full() {
        let body = (0..100).map(|i| format!("line {i} of the plan")).collect::<Vec<_>>().join("\n");
        let short = body_shown(&body, false, "ITEM-7");
        assert!(short.len() < BODY_SHOWN + 80, "{}", short.len());
        assert!(short.ends_with("… (`loom work show ITEM-7 --full` shows the whole body)"), "{short}");
        assert!(short.lines().rev().nth(1).is_some_and(|l| l.ends_with("of the plan")), "whole lines: {short}");
        assert_eq!(body_shown(&body, true, "ITEM-7"), body);
        assert_eq!(body_shown("short", false, "ITEM-7"), "short");
    }
}
