//! The synced PRs, read-only (`loom sync gh` fills them).

use clap::{Subcommand, ValueEnum};

use crate::cli::app::{App, Out};
use crate::cli::hook;
use crate::domain::model::{PrState, Source};
use crate::domain::ops::{merge, proven};
use crate::error::{Error, Result};
use crate::gh::SyncedPr;
use crate::store::{PrQuery, Reader};

mod prove;

#[derive(Debug, Subcommand)]
pub enum PrCmd {
    /// PRs as last synced, newest opened first. No GitHub call.
    List {
        /// Only the self actor's PRs.
        #[arg(long)]
        mine: bool,
        /// Default: open and draft.
        #[arg(long)]
        state: Option<StateFilter>,
        /// `owner/name` or just `name`.
        #[arg(long)]
        repo: Option<String>,
        #[arg(long)]
        limit: Option<usize>,
    },
    /// Merge a PR once it is ready (its checks pass on a head that has the current base) and you may merge it:
    /// runs loom's merge-when-green.sh with the PR's repo and number, from any folder. Its flags go after `--`.
    /// `--relayed --context` records the owner's "merge it" for this one PR first, once he confirms it with his
    /// system check: its agent merges it once ready.
    #[command(after_help = "Examples:
  loom pr merge app#41
  loom pr merge app#41 --relayed --context \"owner in chat, 14:02: merge it\"
  loom pr merge acme/acme-app#41 -- --owner-skip-ci
  loom pr merge https://github.com/acme/acme-app/pull/41 -- --no-ci")]
    Merge {
        /// The PR: its URL, owner/name#N, or a [gh.repos] key or repo name with #N.
        pr: String,
        /// The owner's words, relayed: he said to merge this PR.
        #[arg(long, requires = "context")]
        relayed: bool,
        /// Where and when the owner said it, in his words.
        #[arg(long, requires = "relayed")]
        context: Option<String>,
        /// merge-when-green.sh's flags: --no-ci, --ignore-check NAME, --keep-branch, --owner-skip-ci, an issue URL.
        #[arg(last = true)]
        args: Vec<String>,
    },
    /// Put a PR on hold with why: its Needs-you merge row shows "on hold: <why>" and no Merge button until `--off`.
    #[command(after_help = "Examples:
  loom pr hold app#41 --reason \"waits for the schema PR to ship first\"
  loom pr hold app#41 --off")]
    Hold {
        /// The PR: its URL, owner/name#N, or a [gh.repos] key or repo name with #N.
        pr: String,
        /// Why it must wait.
        #[arg(long, required_unless_present = "off")]
        reason: Option<String>,
        /// Take the hold off.
        #[arg(long, conflicts_with = "reason")]
        off: bool,
    },
    /// Run the PR's local-proof checks (loom.toml `[local_proof]`, as the owner allowed them with
    /// `merge.local_proof_repos`) on exactly its head commit, and record each run: what lets it merge on local proof
    /// when GitHub refuses to start its CI. Each check runs in a fresh read-only export of the commit, never a working
    /// checkout, with only the environment it names, under the heavy lock. Exit 1 when a check failed.
    #[command(after_help = "Examples:
  loom pr prove app#41
  loom pr prove https://github.com/acme/acme-app/pull/41 --wait 2h")]
    Prove {
        /// The PR: its URL, owner/name#N, or a [gh.repos] key or repo name with #N.
        pr: String,
        /// Give up waiting for a heavy slot after this long (exit 3); default waits forever.
        #[arg(long)]
        wait: Option<String>,
    },
}

/// The merge script, built in so `loom pr merge` runs the same one from any folder.
const MERGE_WHEN_GREEN: &str = include_str!("../../../scripts/merge-when-green.sh");

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum StateFilter {
    Open,
    Draft,
    Merged,
    Closed,
    All,
}

pub fn run(app: &mut App, cmd: PrCmd) -> Result<Out> {
    let (mine, state, repo, limit) = match cmd {
        PrCmd::List { mine, state, repo, limit } => (mine, state, repo, limit),
        PrCmd::Prove { pr, wait } => {
            let url = app.cfg.gh.pr_url(&pr)?;
            let wait = wait.as_deref().map(crate::clock::parse_duration).transpose()?;
            return prove::prove(app, &url, wait);
        }
        PrCmd::Merge { pr, relayed, context, args } => {
            return merge(app, &pr, context.as_deref().filter(|_| relayed), &args);
        }
        PrCmd::Hold { pr, reason, off } => return hold(app, &pr, reason.as_deref(), off),
    };
    let states = match state {
        None => vec![PrState::Open, PrState::Draft],
        Some(StateFilter::All) => PrState::ALL.to_vec(),
        Some(StateFilter::Open) => vec![PrState::Open],
        Some(StateFilter::Draft) => vec![PrState::Draft],
        Some(StateFilter::Merged) => vec![PrState::Merged],
        Some(StateFilter::Closed) => vec![PrState::Closed],
    };
    let prs = app.read(|r, ctx| {
        let me = ctx.cfg.me.id.as_str();
        let mut rows: Vec<SyncedPr> = r
            .prs(&PrQuery { states, ..Default::default() })?
            .into_iter()
            .filter(|p| repo.as_deref().is_none_or(|want| p.repo == want || p.repo.rsplit('/').next() == Some(want)))
            .map(|p| SyncedPr { own: p.author_id.as_deref() == Some(me), pr: p })
            .filter(|p| !mine || p.own)
            .collect();
        rows.sort_by(|a, b| b.pr.opened_at.cmp(&a.pr.opened_at).then_with(|| a.pr.url.cmp(&b.pr.url)));
        rows.truncate(limit.unwrap_or(usize::MAX));
        Ok(rows)
    })?;
    let text = prs
        .iter()
        .map(|p| {
            let title = p.pr.title.as_deref().unwrap_or_default();
            format!("{} {} ci {} {}{}", p.pr.url, p.pr.state, p.pr.ci, title, if p.own { "" } else { " (read-only)" })
        })
        .collect::<Vec<_>>()
        .join("\n");
    Out::new(&prs, text)
}

/// The built-in merge-when-green.sh on `repo` (`owner/name`) and PR `n`, with its flags: `loom pr merge` and the app's
/// Merge button run the same one.
pub fn merge_command(repo: &str, n: i64, args: &[String]) -> std::process::Command {
    let mut cmd = std::process::Command::new("bash");
    cmd.arg("-c").arg(MERGE_WHEN_GREEN).arg("merge-when-green.sh").arg(repo).arg(n.to_string()).args(args);
    cmd
}

/// `loom pr hold`: the PR's merge row waits, with why, or stops waiting.
fn hold(app: &mut App, pr: &str, reason: Option<&str>, off: bool) -> Result<Out> {
    let url = app.cfg.gh.pr_url(pr)?;
    app.write(Source::Cli, |tx, ctx| crate::domain::ops::needs_you::set_hold(tx, ctx, &url, !off, reason))?;
    let text = match off {
        true => format!("{url} is off hold"),
        false => format!("{url} is on hold: {}", reason.unwrap_or_default()),
    };
    Out::new(&serde_json::json!({"pr": url, "on_hold": !off}), text)
}

/// `loom pr merge`: the built-in merge-when-green.sh on `<owner/name> <N>`, its output and exit code passed through.
/// The script works on github.com, so a GitHub Enterprise host is refused before it runs. A session gets what the hook
/// gives one that runs the script itself: a refusal of another live session's PR (exit 5, as the script's), and a
/// warning for each claimed area the merge lands in.
/// Why `url` can't merge until someone acts (evidence, a review, the owner's check), each with who clears it; None
/// when it is ready or only its checks still run.
fn stuck(r: &dyn Reader, ctx: &crate::domain::ops::Ctx, url: &str) -> Result<Option<String>> {
    let Some(pr) = r.pr(url)? else { return Ok(None) };
    let throttled = crate::domain::ops::throttle::covers(r, ctx.cfg, &pr, ctx.now)?;
    let ready = merge::readiness(r, ctx.cfg, &pr, merge::Merger::Owner, false, throttled)?;
    Ok((!ready.stuck.is_empty()).then(|| {
        let lines: Vec<String> = ready.stuck.iter().map(|m| format!("  {m}")).collect();
        format!("{} is not ready to merge, and waiting will not clear it:\n{}", ready.label, lines.join("\n"))
    }))
}

fn merge(app: &mut App, pr: &str, handover: Option<&str>, args: &[String]) -> Result<Out> {
    let url = app.cfg.gh.pr_url(pr)?;
    if !url.starts_with("https://github.com/") {
        return Err(Error::usage(format!("`loom pr merge` merges github.com PRs only; {url} is on another host")));
    }
    if let Some(words) = handover {
        // Read fresh: the owner is asked for nothing on a PR that can't merge yet.
        crate::cli::sync::sync_pr(app, &url)?;
        if let Some(why) = app.read(|r, ctx| stuck(r, ctx, &url))? {
            return Err(Error { exit: 5, ..Error::refused(why) });
        }
        // The owner confirms with his system check, which shows loom's words for this PR; relayed words alone never do.
        let (confirmation, human) =
            app.read(|r, ctx| Ok((merge::handover(r, ctx, &url)?.confirmation, ctx.is_human())))?;
        let proven = match human {
            true => {
                crate::owner::prove_act(crate::owner::Act::Merge, &confirmation.words)?;
                None
            }
            false => Some(proven::Proven::handover(confirmation.words.clone())?),
        };
        app.write(Source::Cli, |tx, ctx| merge::hand_over(tx, ctx, &url, words, &confirmation, proven.as_ref()))?;
        crate::errln!("Recorded the owner's word: {url} merges once ready.");
    }
    let (owner, name, n) = crate::gh::parse_pr_url(&url)?;
    let (refusal, warnings) = app.read(|r, ctx| {
        let Some(sid) = ctx.session_id.as_deref() else { return Ok((None, Vec::new())) };
        Ok((hook::merge_refusal(r, ctx, &url, sid)?, hook::merge_warnings(r, ctx, &url, sid)?))
    })?;
    if let Some(reason) = refusal {
        return Err(Error { exit: 5, ..Error::refused(reason) });
    }
    for warning in warnings {
        crate::errln!("{warning}");
    }
    let status = merge_command(&format!("{owner}/{name}"), n, args)
        .status()
        .map_err(|e| Error::internal(format!("cannot run bash for merge-when-green.sh: {e}")))?;
    Ok(Out::silent().exit(status.code().unwrap_or(1)))
}
