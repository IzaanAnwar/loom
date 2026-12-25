use clap::{Args, Subcommand};

use super::text;
use crate::cli::app::{App, Out};
use crate::clock::Ts;
use crate::domain::input::RunStart;
use crate::domain::model::*;
use crate::domain::ops::{self, run};
use crate::error::{Error, Result};
use crate::owner::Act;
use crate::store::RunQuery;

/// How often a blocking command (`room wait`, `decide wait`, `loom wait`) tells loom its caller's run is alive.
const HEARTBEAT: std::time::Duration = std::time::Duration::from_secs(60);

/// A blocking command's run heartbeat: a caller that waits longer than a call may take is not lost while it waits.
/// It runs on loom's clock, the one its deadlines are measured with.
pub struct Heartbeat {
    last: Ts,
}

impl Heartbeat {
    pub fn start(now: Ts) -> Heartbeat {
        Heartbeat { last: now }
    }

    /// Whether a beat is due at `now`; a due beat counts as given.
    pub fn due(&mut self, now: Ts) -> bool {
        let due = now.secs_since(self.last) >= HEARTBEAT.as_secs() as i64;
        if due {
            self.last = now;
        }
        due
    }

    /// Beats the caller's run when a beat is due.
    pub fn beat(&mut self, app: &mut App) -> Result<()> {
        if !self.due(app.clock.now()) {
            return Ok(());
        }
        app.write(Source::Cli, |tx, ctx| match ctx.run_id.clone() {
            Some(run_id) => run::heartbeat(tx, ctx, &run_id),
            None => Ok(()),
        })
    }
}

/// The transcripts the run sweep's verdicts need, read outside any write transaction.
pub fn transcripts(app: &mut App) -> Result<ops::supervise::Transcripts> {
    let candidates = app.read(|r, ctx| ops::supervise::transcript_candidates(r, ctx.cfg, ctx.now))?;
    Ok(ops::supervise::read_transcripts(&candidates, &ops::supervise::transcript_roots()))
}

#[derive(Debug, Subcommand)]
pub enum RunCmd {
    /// Start a run on a work item; checks capacity, dependencies and the retry ceiling.
    Start(StartArgs),
    Stop {
        run: String,
        #[arg(long)]
        outcome: RunOutcome,
        #[arg(long)]
        summary: Option<String>,
    },
    List {
        /// Running, validating, awaiting the owner, stalled or queued.
        #[arg(long)]
        live: bool,
        #[arg(long)]
        lost: bool,
        #[arg(long)]
        work: Option<String>,
        #[arg(long)]
        session: Option<String>,
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    Show {
        run: String,
    },
    /// Print a resume brief and start a child run that continues this one.
    /// Resume a run, or with --all every resumable one: each run that stopped unfinished whose worktree
    /// exists with a clean git status; the rest are listed with why.
    Resume {
        #[arg(required_unless_present = "all")]
        run: Option<String>,
        #[arg(long, conflicts_with = "run")]
        all: bool,
        /// With --all: list what would resume and what wouldn't, resume nothing.
        #[arg(long, requires = "all")]
        dry_run: bool,
    },
    /// Retry an existing GitHub Actions run that failed before its jobs started.
    Rerun {
        /// GitHub Actions run URL.
        url: String,
    },
    /// Link a run (run id or Claude agent id) to a work item.
    Bind {
        run_or_agent: String,
        #[arg(long)]
        work: String,
        #[arg(long)]
        parent: Option<String>,
        /// What an `other` run becomes (default builder).
        #[arg(long)]
        kind: Option<RunKind>,
    },
    /// Register a long-lived process (a dev server, OrbStack for a test run) to this session, so the board shows
    /// who runs it and hints to stop it once the session is idle or gone.
    RegisterProcess {
        /// What it is ("app dev server").
        #[arg(long)]
        name: String,
        #[arg(long)]
        pid: Option<u32>,
        /// The process listening on this port.
        #[arg(long)]
        port: Option<u16>,
        #[arg(long)]
        work: Option<String>,
    },
}

#[derive(Debug, Args)]
pub struct StartArgs {
    #[arg(long)]
    pub work: String,
    #[arg(long, default_value = "builder")]
    pub kind: RunKind,
    #[arg(long = "domain")]
    pub domains: Vec<String>,
    /// Queue instead of refusing when a limit is full.
    #[arg(long)]
    pub queue: bool,
    #[arg(long)]
    pub model: Option<String>,
    #[arg(long)]
    pub cwd: Option<String>,
    #[arg(long)]
    pub branch: Option<String>,
    #[arg(long)]
    pub transcript: Option<String>,
    #[arg(long)]
    pub agent_id: Option<String>,
    /// Dedicated subagent process, if the runtime starts one.
    #[arg(long, requires = "agent_id")]
    pub agent_pid: Option<u32>,
    #[arg(long)]
    pub parent: Option<String>,
}

#[derive(Debug, Args)]
pub struct NextArgs {
    #[arg(long, default_value_t = 3)]
    pub n: usize,
    /// Claim the first item that can start now for this session, in the same transaction.
    #[arg(long)]
    pub claim: bool,
    /// The whole queue, not only the items of the repo you run in (and, for a teammate, their own).
    #[arg(long)]
    pub all: bool,
}

pub fn run(app: &mut App, cmd: RunCmd) -> Result<Out> {
    match cmd {
        RunCmd::Start(a) => {
            let input = RunStart {
                kind: a.kind,
                work_id: Some(a.work),
                domains: a.domains,
                queue: a.queue,
                enforce: true,
                session_id: None,
                agent_id: a.agent_id,
                parent_run_id: a.parent,
                model: a.model,
                cc_version: None,
                cwd: a.cwd,
                branch: a.branch,
                transcript_path: a.transcript,
                promote: None,
            };
            // `ps` is read before the write, so the transaction never waits on it.
            let vouched = crate::cli::hook::system::vouched(a.agent_pid);
            let r = app.write(Source::Cli, |tx, ctx| {
                run::sweep(tx, ctx)?;
                let started = run::start(tx, ctx, &input)?;
                if let (Ok(run), Some(pid)) = (&started, vouched) {
                    run::track_agent_process(tx, run, pid)?;
                }
                Ok(started)
            })??;
            let verb = if r.exec_state == ExecState::Queued { "queued" } else { "started" };
            Out::new(&r, format!("Run {} {verb} on {}", r.id, r.work_id.as_deref().unwrap_or("-")))
        }
        RunCmd::Stop { run: id, outcome, summary } => {
            let r = app.write(Source::Cli, |tx, ctx| run::stop(tx, ctx, &id, outcome, summary.as_deref()))?;
            Out::new(&r, text::run_line(&r))
        }
        RunCmd::List { live, lost, work, session, limit } => {
            let mut states = Vec::new();
            if live {
                states.extend(ops::live_states());
                states.push(ExecState::Queued);
            }
            if lost {
                states.push(ExecState::Lost);
            }
            let q = RunQuery { work_id: work, session_id: session, states, ..Default::default() };
            let mut runs = app.write(Source::Cli, |tx, ctx| {
                run::sweep(tx, ctx)?;
                run::list(&*tx, &q)
            })?;
            if runs.len() > limit {
                runs.drain(..runs.len() - limit);
            }
            Out::new(&runs, text::lines(&runs, text::run_line, "No runs."))
        }
        RunCmd::Show { run: id } => {
            let r = app.read(|r, _| ops::need_run(r, &id))?;
            Out::new(&r, text::run_line(&r))
        }
        RunCmd::Resume { run: Some(id), .. } => {
            let b = app.write(Source::Cli, |tx, ctx| run::resume(tx, ctx, &id))??;
            Out::new(&b, format!("{}\nNew run: {}", b.brief.trim_end(), b.run.id))
        }
        RunCmd::Resume { run: None, dry_run, .. } => resume_all(app, dry_run),
        RunCmd::Rerun { url } => rerun_github(app, &url),
        RunCmd::Bind { run_or_agent, work, parent, kind } => {
            let r =
                app.write(Source::Cli, |tx, ctx| run::bind(tx, ctx, &run_or_agent, &work, parent.as_deref(), kind))?;
            let text = match &r {
                Some(r) => format!("Run {} bound to {work}", r.id),
                None => format!("{run_or_agent} will bind to {work} when its run starts"),
            };
            Out::new(&r, text)
        }
        RunCmd::RegisterProcess { name, pid, port, work } => {
            super::coord::register_process(app, &name, pid, port, work.as_deref())
        }
    }
}

pub fn next(app: &mut App, args: NextArgs) -> Result<Out> {
    let here = std::env::current_dir().ok().and_then(|d| app.cfg.gh.repo_for_path(&d.display().to_string()));
    let scope_of = |ctx: &ops::Ctx| {
        if args.all { ops::next::Scope::default() } else { ops::next::Scope::of_caller(ctx, here.clone()) }
    };
    if args.claim {
        let c = app.write(Source::Cli, |tx, ctx| {
            run::sweep(tx, ctx)?;
            ops::next::claim_next(tx, ctx, args.n, &scope_of(ctx))
        })?;
        let text = match &c.claimed {
            Some(cl) => format!("Claimed {} for session {}", cl.target, cl.session_id),
            None => "Nothing to claim now.".to_string(),
        };
        return Out::new(&c, text);
    }
    let (s, scope) = app.write(Source::Cli, |tx, ctx| {
        run::sweep(tx, ctx)?;
        let scope = scope_of(ctx);
        Ok((ops::next::scoped(&*tx, ctx, args.n, &scope)?, scope))
    })?;
    let (n, hidden) = (&s.next, s.hidden);
    let mut t: Vec<String> = n
        .items
        .iter()
        .map(|it| {
            let now = if s.now.contains(&it.work_id) { "now " } else { "wait" };
            format!("{now} {:<8} {:<7} {:<6} {}", it.work_id, it.reason, it.priority.as_str(), it.title)
        })
        .collect();
    if t.is_empty() {
        t.push("Nothing runnable.".to_string());
    }
    if let Some(h) = &n.held_by {
        t.push(format!("Held: {h}"));
    }
    if let Some(u) = &n.usage_hold {
        t.push(format!("Held: {u}"));
    }
    if !scope.is_all() {
        let whose = match (&scope.person, &scope.repo) {
            (Some(p), Some(r)) => format!("{p}'s items in {r}"),
            (Some(p), None) => format!("{p}'s items"),
            (None, Some(r)) => format!("items in {r}"),
            (None, None) => String::new(),
        };
        if hidden > 0 {
            t.push(format!("Showing {whose}; {hidden} more in the whole queue (`loom next --all`)."));
        }
        t.push(format!(
            "`loom next --claim` takes the first item marked now here ({whose}); `--claim --all` takes from the whole \
             queue."
        ));
    } else if !args.all {
        t.push("Showing the whole queue: run it inside a repo for that repo's items.".into());
    }
    Out::new(n, t.join("\n"))
}

/// One run `resume --all` looked at: resumed (its new run), would resume, or skipped and why.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct ResumeRow {
    pub run: String,
    pub work_id: Option<String>,
    pub cwd: Option<String>,
    pub resumed: Option<String>,
    pub skipped: Option<String>,
}

fn rerun_github(app: &mut App, url: &str) -> Result<Out> {
    let (repo, id) = url.strip_prefix("https://github.com/")
        .and_then(|path| path.split_once("/actions/runs/"))
        .filter(|(_, id)| id.parse::<u64>().is_ok_and(|id| id > 0))
        .ok_or_else(|| Error::usage("expected a GitHub Actions run URL"))?;
    let (key, _) = app.cfg.gh.resolve(repo).ok_or_else(|| Error::usage("the run's repository is not configured"))?;
    let repo = app.cfg.gh.repo_full(&app.cfg.gh.repos[&key])?;
    let deadline = app.read(|r, ctx| Ok(crate::gh::cmd::timeout(r, ctx.cfg)))?;
    // Outside pull_request CI only the owner reruns a workflow; one that deploys is a prod act.
    let owner = |facts: &RunFacts| {
        app.read(|_, ctx| {
            if !ctx.is_human() {
                return Err(Error::refused("only the owner can rerun a workflow outside pull_request CI"));
            }
            let act = rerun_act(&ctx.cfg.deploy, Some(&key), facts);
            let words = format!("rerun the workflow {} on {} in {repo}", facts.name, facts.head_branch);
            ctx.prove_owner_for(act, &words)
        })
    };
    retry_startup_failure(&repo, id, owner, |args| {
        let output = crate::gh::cmd::run(args, None, deadline)
            .map_err(|failure| Error::internal(failure.text("GitHub Actions rerun")))?;
        if output.success { Ok(output.stdout) } else { Err(Error::internal(output.stderr)) }
    })?;
    Out::new(&serde_json::json!({"url": url}), format!("Requested a full rerun of {url}"))
}

/// A workflow run as GitHub describes it, and outside pull_request CI its workflow file's text.
#[derive(Debug, Default, serde::Deserialize)]
struct RunFacts {
    #[serde(default)]
    conclusion: String,
    #[serde(default)]
    event: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    path: String,
    #[serde(default)]
    head_branch: String,
    #[serde(default)]
    head_sha: String,
    #[serde(skip)]
    text: Option<String>,
}

/// What in a workflow file marks a deploy: an environment, a tag trigger, or a step that ships.
const DEPLOY_MARKS: [&str; 11] = [
    "environment:",
    "tags:",
    "deploy",
    "publish",
    "kubectl",
    "helm upgrade",
    "terraform apply",
    "docker push",
    "flyctl",
    "vercel",
    "wrangler",
];

/// A rerun is a prod act when the workflow deploys: a `[deploy]` workflow; a name, path or branch naming deploy,
/// release, prod, publish or cd; a release, deployment or tag trigger; or a file with an environment, a tag trigger
/// or a deploy step. A file loom couldn't read counts as one that deploys.
fn rerun_act(deploy: &crate::config::DeployConfig, repo_key: Option<&str>, run: &RunFacts) -> Act {
    let named = |s: &str| {
        let s = s.to_ascii_lowercase();
        ["deploy", "release", "prod", "publish"].iter().any(|w| s.contains(w))
            || s.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w == "cd")
    };
    let branch = &run.head_branch;
    let tag = branch.strip_prefix('v').is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()));
    let trigger = matches!(run.event.as_str(), "release" | "deployment" | "deployment_status" | "registry_package");
    let file = run.text.as_deref().map(str::to_ascii_lowercase);
    let steps = file.as_deref().is_none_or(|t| DEPLOY_MARKS.iter().any(|m| t.contains(m)));
    let deploys = deploy.is_qa_deploy(repo_key, &run.name)
        || [&run.name, &run.path, branch].into_iter().any(|s| named(s))
        || tag
        || trigger
        || steps;
    if deploys { Act::Prod } else { Act::Ordinary }
}

/// The text of the run's workflow file at its head, when GitHub gives it.
fn workflow_text(gh: &mut impl FnMut(&[&str]) -> Result<Vec<u8>>, repo: &str, run: &RunFacts) -> Option<String> {
    use base64::Engine;
    if run.path.is_empty() || run.head_sha.is_empty() {
        return None;
    }
    let at = format!("repos/{repo}/contents/{}?ref={}", run.path, run.head_sha);
    let out = gh(&["api", &at, "--jq", ".content"]).ok()?;
    let encoded: String = String::from_utf8_lossy(&out).chars().filter(|c| !c.is_whitespace() && *c != '"').collect();
    let bytes = base64::engine::general_purpose::STANDARD.decode(encoded).ok()?;
    String::from_utf8(bytes).ok()
}

fn retry_startup_failure(
    repo: &str,
    id: &str,
    owner: impl FnOnce(&RunFacts) -> Result<()>,
    mut gh: impl FnMut(&[&str]) -> Result<Vec<u8>>,
) -> Result<()> {
    let output = gh(&["api", &format!("repos/{repo}/actions/runs/{id}")])?;
    let mut run: RunFacts = serde_json::from_slice(&output)?;
    if run.conclusion != "startup_failure" {
        return Err(Error::refused(format!("run {id} did not fail at startup")));
    }
    if run.event != "pull_request" {
        run.text = workflow_text(&mut gh, repo, &run);
        owner(&run)?;
    }
    // A startup failure can have zero failed jobs. Omit --failed so GitHub starts the entire workflow again.
    gh(&["run", "rerun", id, "--repo", repo])?;
    Ok(())
}

#[cfg(test)]
#[test]
fn a_startup_failure_reruns_the_whole_workflow() {
    let mut calls = Vec::new();
    retry_startup_failure(
        "acme/project",
        "42",
        |_| panic!("a PR run needs no owner"),
        |args| {
            calls.push(args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>());
            if args[0] == "api" {
                Ok(br#"{"conclusion":"startup_failure","event":"pull_request"}"#.to_vec())
            } else {
                Ok(Vec::new())
            }
        },
    )
    .unwrap();
    assert_eq!(calls[0], ["api", "repos/acme/project/actions/runs/42"]);
    assert_eq!(calls[1], ["run", "rerun", "42", "--repo", "acme/project"]);
}

/// A workflow outside pull_request CI reruns only once the owner is proven; a refused proof reruns nothing.
#[cfg(test)]
#[test]
fn a_rerun_outside_pr_ci_needs_the_owners_proof() {
    let run = br#"{"conclusion":"startup_failure","event":"push","name":"Lint","path":".github/workflows/lint.yml","head_branch":"main","head_sha":"abc"}"#;
    let push = |args: &[&str], calls: &mut Vec<String>| {
        calls.push(args.get(1).map_or("", |a| if a.contains("/contents/") { "file" } else { a }).to_string());
        Ok(match args[0] {
            "api" if args[1].contains("/contents/") => br#""b246IHB1c2gK""#.to_vec(),
            "api" => run.to_vec(),
            _ => Vec::new(),
        })
    };
    let mut calls = Vec::new();
    let refused = retry_startup_failure("acme/project", "42", |_| Err(Error::refused("no")), |a| push(a, &mut calls));
    assert!(refused.is_err() && calls == ["repos/acme/project/actions/runs/42", "file"], "{calls:?}");
    let mut calls = Vec::new();
    let mut seen = None;
    retry_startup_failure(
        "acme/project",
        "42",
        |facts| {
            seen = facts.text.clone();
            Ok(())
        },
        |a| push(a, &mut calls),
    )
    .unwrap();
    assert_eq!(seen.as_deref(), Some("on: push\n"), "the workflow file is read for the owner's check");
    assert_eq!(calls.last().map(String::as_str), Some("rerun"), "{calls:?}");
}

/// Rerunning a workflow that deploys is a prod act; any other rerun is ordinary.
#[cfg(test)]
#[test]
fn rerunning_a_deploy_workflow_is_a_prod_act() {
    let mut deploy = crate::config::DeployConfig::default();
    deploy.repos.insert("app".into(), vec!["Ship QA".into()]);
    let lint = "on: push\njobs:\n  lint:\n    steps:\n      - run: cargo build --release && cargo clippy\n";
    let run = |name: &str, path: &str, event: &str, branch: &str, text: Option<&str>| RunFacts {
        name: name.into(),
        path: path.into(),
        event: event.into(),
        head_branch: branch.into(),
        text: text.map(str::to_string),
        ..Default::default()
    };
    let act = |r: RunFacts| rerun_act(&deploy, Some("app"), &r);
    let plain = ".github/workflows/ci.yml";
    assert_eq!(act(run("Lint", plain, "push", "main", Some(lint))), Act::Ordinary);
    assert_eq!(act(run("Ship QA", plain, "push", "main", Some(lint))), Act::Prod, "a [deploy] workflow");
    assert_eq!(act(run("Deploy web", plain, "push", "main", Some(lint))), Act::Prod);
    assert_eq!(act(run("Build", plain, "push", "release/2.1", Some(lint))), Act::Prod);
    assert_eq!(act(run("CD", plain, "push", "main", Some(lint))), Act::Prod, "a CD workflow");
    assert_eq!(act(run("Build", ".github/workflows/publish.yml", "push", "main", Some(lint))), Act::Prod);
    assert_eq!(act(run("Build", plain, "push", "v1.4.0", Some(lint))), Act::Prod, "a tag push");
    assert_eq!(act(run("Build", plain, "release", "main", Some(lint))), Act::Prod, "a release trigger");
    let env = "on: push\njobs:\n  up:\n    environment: production\n";
    assert_eq!(act(run("Build", plain, "push", "main", Some(env))), Act::Prod, "an environment");
    let tags = "on:\n  push:\n    tags: ['*']\n";
    assert_eq!(act(run("Build", plain, "push", "main", Some(tags))), Act::Prod, "a tag trigger");
    let step = "on: push\njobs:\n  up:\n    steps:\n      - run: kubectl apply -f k8s/\n";
    assert_eq!(act(run("Build", plain, "push", "main", Some(step))), Act::Prod, "a deploy step");
    assert_eq!(act(run("Build", plain, "push", "main", None)), Act::Prod, "an unread file");
}

/// Whether a worktree has uncommitted changes; None when it isn't a git checkout.
fn dirty(dir: &std::path::Path) -> Option<bool> {
    let out = crate::gh::cmd::git(dir, &["status", "--porcelain"], crate::gh::cmd::GIT_DEADLINE).ok()?;
    out.status.success().then_some(!out.stdout.is_empty())
}

/// Where the run really worked. A subagent run's recorded cwd is its parent session's; its worktree is
/// the one it added, else the checkout of its branch, else the recorded cwd.
fn run_worktree(app: &mut App, r: &crate::domain::model::Run) -> Result<Option<String>> {
    let q = crate::store::EventQuery {
        kinds: vec![crate::domain::event::ty::WORKTREE_ADDED.into()],
        run_id: Some(r.id.clone()),
        newest_first: true,
        limit: Some(1),
        ..Default::default()
    };
    if let Some(path) = app.read(|rd, _| rd.events(&q))?.into_iter().find_map(|e| e.subject) {
        return Ok(Some(path));
    }
    if let (Some(branch), Some(cwd)) = (r.branch.as_deref(), r.cwd.as_deref()) {
        let list = crate::gh::cmd::git(
            std::path::Path::new(cwd),
            &["worktree", "list", "--porcelain"],
            crate::gh::cmd::GIT_DEADLINE,
        );
        if let Some(out) = list.ok().filter(|o| o.status.success()) {
            let text = String::from_utf8_lossy(&out.stdout).into_owned();
            let mut path = None;
            for line in text.lines() {
                if let Some(p) = line.strip_prefix("worktree ") {
                    path = Some(p.to_string());
                } else if line.strip_prefix("branch refs/heads/") == Some(branch) {
                    return Ok(path);
                }
            }
        }
    }
    Ok(r.cwd.clone())
}

pub fn resume_all(app: &mut App, dry_run: bool) -> Result<Out> {
    let candidates = app.write(Source::Cli, |tx, ctx| {
        run::sweep(tx, ctx)?;
        run::resumable(&*tx)
    })?;
    let mut rows = Vec::new();
    let mut briefs = Vec::new();
    for (r, why_not) in candidates {
        let cwd = run_worktree(app, &r)?;
        let mut row = ResumeRow { run: r.id.clone(), work_id: r.work_id.clone(), cwd: cwd.clone(), resumed: None, skipped: why_not };
        if row.skipped.is_none() {
            row.skipped = match cwd.as_deref().map(std::path::Path::new) {
                None => Some("no worktree recorded".into()),
                Some(d) if !d.is_dir() => Some(format!("its worktree {} is gone", d.display())),
                Some(d) => match dirty(d) {
                    None => Some(format!("{} is not a git checkout", d.display())),
                    Some(true) => Some(format!("{} has uncommitted changes: look before resuming", d.display())),
                    Some(false) => None,
                },
            };
        }
        if row.skipped.is_none() && !dry_run {
            match app.write(Source::Cli, |tx, ctx| run::resume_queued(tx, ctx, &r.id))? {
                Ok(b) => {
                    row.resumed = Some(b.run.id.clone());
                    let item = b.work.as_ref().map(|w| w.id.clone()).unwrap_or_default();
                    briefs.push(format!(
                        "{}\nSpawn a builder whose prompt starts `Work: {item}` with this brief; it takes run {}.",
                        b.brief.trim_end(),
                        b.run.id
                    ));
                }
                Err(e) => row.skipped = Some(e.message),
            }
        }
        rows.push(row);
    }
    let line = |x: &ResumeRow| {
        let item = x.work_id.as_deref().unwrap_or("-");
        match (&x.resumed, &x.skipped) {
            (Some(new), _) => format!("resumed  {} {item} → {new}", x.run),
            (None, None) => format!("would    {} {item} ({})", x.run, x.cwd.as_deref().unwrap_or("")),
            (None, Some(why)) => format!("skipped  {} {item}: {why}", x.run),
        }
    };
    let text = if rows.is_empty() {
        "Nothing to resume.".to_string()
    } else {
        let mut t = rows.iter().map(line).collect::<Vec<_>>().join("\n");
        for b in &briefs {
            t.push_str("\n\n");
            t.push_str(b);
        }
        t
    };
    Out::new(&rows, text)
}
