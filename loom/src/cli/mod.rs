pub mod ancestry;
pub mod app;
pub mod bench;
pub mod core;
pub mod github;
pub mod hook;
pub mod import;
pub mod kpi;
pub mod pr;
pub mod release;
pub mod search;
pub mod sync;
pub mod transcript;
pub mod weft;

use clap::{Parser, Subcommand};

use crate::error::Result;
use crate::server;
use app::{App, Out};

/// What an agent most often types instead, and the command it meant: (parent, word, did you mean).
const SYNONYMS: &[(&str, &str, &str)] = &[
    ("", "ls", "did you mean `loom work list`?"),
    ("", "show", "did you mean `loom work show CER-n`?"),
    ("", "new", "did you mean `loom work new \"<title>\" --repo R --type T`?"),
    ("", "create", "did you mean `loom work new \"<title>\" --repo R --type T`?"),
    ("", "releases", "did you mean `loom release list`?"),
    ("work", "create", "did you mean `loom work new`?"),
    ("work", "add", "did you mean `loom work new`?"),
    ("work", "view", "did you mean `loom work show CER-n`?"),
    ("work", "get", "did you mean `loom work show CER-n`?"),
    ("work", "update", "did you mean `loom work edit CER-n`?"),
    ("work", "set", "did you mean `loom work edit CER-n`?"),
    ("work", "close", "did you mean `loom work cancel CER-n --reason \"why\"`?"),
    ("work", "ls", "did you mean `loom work list`?"),
    ("work", "after", "did you mean `loom work order CER-a --after CER-b`?"),
    ("release", "ls", "did you mean `loom release list`?"),
    ("pr", "ls", "did you mean `loom pr list`?"),
    ("decide", "get", "did you mean `loom decide show D-n`?"),
    ("decide", "view", "did you mean `loom decide show D-n`?"),
    ("decide", "ls", "did you mean `loom decide list`?"),
    ("room", "send", "did you mean `loom room say \"...\"`?"),
    ("", "msg", "`loom msg` is gone: `loom room say --to <name> \"...\"` (or `room ask` for a question)"),
    ("review", "profile", "did you mean `loom review show <repo>`?"),
    ("qa", "lock", "did you mean `loom qa borrow <pr> --for 45m`?"),
];

/// For a subcommand the group doesn't have: its names that contain the word, are contained in it or share its first
/// three letters ("did you mean"), then every name the group has.
pub fn subcommand_hint(args: &[String], e: &clap::Error) -> Option<String> {
    use clap::CommandFactory;
    if e.kind() != clap::error::ErrorKind::InvalidSubcommand {
        return None;
    }
    let mut cmd = Cli::command();
    cmd.build();
    let mut at = &cmd;
    let mut path = vec!["loom".to_string()];
    let mut words = args.iter().filter(|a| !a.starts_with('-'));
    let bad = loop {
        let w = words.next()?;
        match at.find_subcommand(w) {
            Some(sub) => {
                at = sub;
                path.push(sub.get_name().to_string());
            }
            None => break w.to_lowercase(),
        }
    };
    let names: Vec<&str> =
        at.get_subcommands().filter(|s| !s.is_hide_set() && s.get_name() != "help").map(|s| s.get_name()).collect();
    let stem = |s: &str| s.chars().take(3).collect::<String>();
    let like: Vec<String> = names
        .iter()
        .filter(|n| n.contains(bad.as_str()) || (bad.len() >= 3 && n.starts_with(&stem(&bad))) || bad.contains(**n))
        .map(|n| format!("`{} {n}`", path.join(" ")))
        .collect();
    let mut out = String::new();
    if !like.is_empty() {
        out.push_str(&format!("did you mean {}? ", like.join(" or ")));
    }
    if path.len() > 1 {
        out.push_str(&format!("`{}` has: {}", path.join(" "), names.join(", ")));
    }
    (!out.is_empty()).then(|| out.trim_end().to_string())
}

/// An example of the command that failed to parse, for the flags agents most often miss.
/// CER-584: for a flag the command doesn't take, the flags it does take that look like it (`-f` → `--file`,
/// `--body` → `--message`), and its usage line, so the next try is right without reading `--help`.
pub fn flag_hint(args: &[String], e: &clap::Error) -> Option<String> {
    use clap::CommandFactory;
    use clap::error::{ContextKind, ContextValue, ErrorKind as K};
    if !matches!(e.kind(), K::UnknownArgument | K::MissingRequiredArgument) {
        return None;
    }
    let mut cmd = Cli::command();
    cmd.build();
    let mut at = &cmd;
    let mut path = vec!["loom".to_string()];
    for w in args.iter().filter(|a| !a.starts_with('-')) {
        match at.find_subcommand(w) {
            Some(sub) => {
                at = sub;
                path.push(w.clone());
            }
            None => break,
        }
    }
    if path.len() == 1 {
        return None;
    }
    let longs: Vec<String> =
        at.get_arguments().filter_map(|a| a.get_long().map(str::to_string)).filter(|l| l != "help" && l != "json").collect();
    let bad = match e.get(ContextKind::InvalidArg) {
        Some(ContextValue::String(s)) => s.split('=').next().unwrap_or_default().trim_start_matches('-').to_string(),
        _ => String::new(),
    };
    let like: Vec<String> = if e.kind() == K::UnknownArgument && !bad.is_empty() {
        let synonyms: &[(&str, &str)] = &[("body", "message"), ("text", "message"), ("msg", "message"), ("m", "message"), ("f", "file")];
        longs
            .iter()
            .filter(|l| {
                (bad.len() == 1 && l.starts_with(&bad))
                    || (bad.len() > 1 && (l.starts_with(&bad) || bad.starts_with(l.as_str())))
                    || synonyms.iter().any(|(b, g)| *b == bad && *g == l.as_str())
            })
            .map(|l| format!("--{l}"))
            .collect()
    } else {
        Vec::new()
    };
    let flags = longs.iter().map(|l| format!("--{l}")).collect::<Vec<_>>().join(" ");
    let mut out = String::new();
    if !like.is_empty() {
        out.push_str(&format!("did you mean {}? ", like.join(" or ")));
    }
    out.push_str(&format!("`{}` takes: {flags}", path.join(" ")));
    Some(out)
}

pub fn usage_hint(args: &[String], kind: clap::error::ErrorKind) -> Option<&'static str> {
    use clap::error::ErrorKind as K;
    if !matches!(kind, K::MissingRequiredArgument | K::UnknownArgument | K::InvalidSubcommand | K::TooManyValues) {
        return None;
    }
    let words: Vec<&str> = args.iter().map(String::as_str).filter(|a| !a.starts_with('-')).collect();
    let has = |a: &str, b: &str| words.windows(2).any(|w| w[0] == a && w[1] == b);
    if kind == K::InvalidSubcommand {
        let first = words.first().copied().unwrap_or_default();
        if let Some((_, _, s)) = SYNONYMS.iter().find(|(p, w, _)| {
            (p.is_empty() && *w == first) || (!p.is_empty() && *p == first && words.get(1) == Some(w))
        }) {
            return Some(s);
        }
    }
    if has("work", "cancel") {
        Some("loom work cancel CER-n --reason \"why it is cancelled\"")
    } else if has("work", "plan") {
        Some("loom work plan CER-n --horizon now|next|later [--rank 1]")
    } else if has("work", "block") {
        Some("loom work block CER-n --reason \"what it waits on\"")
    } else if has("work", "unlink") {
        Some("loom work unlink CER-n <owner/repo#n|key#n|PR URL> --reason \"why the PR doesn't deliver it\"")
    } else if has("work", "link") {
        Some("loom work link CER-n https://github.com/<owner>/<repo>/pull/<n>")
    } else if has("room", "say") || has("room", "ask") {
        Some("loom room say --to <name>|all|repo:NAME \"...\" (a subagent may leave out --to: it reaches its parent)")
    } else if has("claim", "topic") {
        Some("loom claim topic \"CER-88 audit\" [--work CER-88]")
    } else if has("reserve", "migration") {
        Some("loom reserve migration <repo key or name> [--branch B]")
    } else if has("room", "reply") {
        Some("loom room reply --to M-n \"...\"")
    } else {
        None
    }
}

#[derive(Debug, Parser)]
#[command(name = "loom", version, about = "Work and run tracker for coding agents and the people who run them")]
pub struct Cli {
    /// Machine-readable output (see CONTRACT.md).
    #[arg(long, global = true)]
    pub json: bool,
    #[command(subcommand)]
    pub cmd: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Work items: create, find, show, edit, block, move, decompose.
    #[command(subcommand)]
    Work(core::work::WorkCmd),
    /// Comment on a work item, or edit or delete a comment.
    Comment(core::work::CommentCmd),
    /// Agent runs: start, stop, list, resume, bind.
    #[command(subcommand)]
    Run(core::run::RunCmd),
    /// Epics with their children and progress, now then next then later.
    Roadmap(core::work::RoadmapArgs),
    /// Runnable work by priority and age, within capacity.
    Next(core::run::NextArgs),
    /// Every commit, PR, CI run, deploy, release, stage change, evidence and decision, newest first.
    Feed(core::feed::FeedArgs),
    /// The team's weekly flow: merged, verified, shipped, time per stage.
    Progress(core::feed::ProgressArgs),
    /// What needs your attention, today’s work and what finished today.
    Today,
    /// Per service: what merged since its last prod tag, each item's proof matrix, the tag order, ready or not.
    Train(core::train::TrainArgs),
    /// The council's checks for a PR or every PR on an item, at each one's current head.
    Council(core::train::CouncilArgs),
    /// Review profiles per repo and a PR's reviewer brief: `loom review brief app#526`.
    #[command(subcommand)]
    Review(core::review::ReviewCmd),
    /// Evidence against a work item and its proofs.
    #[command(subcommand)]
    Evidence(core::evidence::EvidenceCmd),
    /// Decisions, approvals and gates for the owner.
    #[command(subcommand, alias = "decision")]
    Decide(core::decide::DecideCmd),
    /// What waits on you now, oldest first; `now away|back` says where your questions go first.
    Now(core::rule::NowArgs),
    /// Owner rules as data: add, list, confirm, retire, seed (from a memory index).
    #[command(subcommand)]
    Rule(core::rule::RuleCmd),
    /// Runtime settings (limits and policies) with where each value came from: list, set.
    #[command(subcommand)]
    Setting(core::rule::SettingCmd),
    /// Exit 5 while a gate is open.
    #[command(subcommand)]
    Gate(core::gate::GateCmd),
    /// Full access for agents: the owner grants, revokes, anyone reads it.
    #[command(subcommand)]
    Grant(core::grant::GrantCmd),
    /// Claim a topic you are on ("CER-88 audit"), list topics, drop a hold: `loom claim topic "<text>"`.
    #[command(subcommand)]
    Claim(core::coord::ClaimCmd),
    /// Shared numbers handed out once: the next migration number of a repo, a free port.
    #[command(subcommand)]
    Reserve(core::coord::ReserveCmd),
    /// Free memory, swap, disk and load against the heavy-run limits, and the long-lived processes.
    Health(core::coord::HealthArgs),
    /// The management report of an approved plan (CER-491): `loom report plan CER-n [--out F.md] [--pdf F.pdf]`.
    Report {
        #[arg(value_parser = ["plan"])]
        what: String,
        id: String,
        #[arg(long)]
        out: Option<std::path::PathBuf>,
        /// Also print it to PDF with a headless Chrome or Chromium.
        #[arg(long)]
        pdf: Option<std::path::PathBuf>,
        /// Record it as sent: the next report says what moved since this one.
        #[arg(long)]
        record: bool,
    },
    /// loom improves itself (CER-492): `loom improve review [--apply --repo KEY]` proposes changes from its own data,
    /// each with its evidence and metric, and measures the ones that shipped.
    Improve {
        #[arg(value_parser = ["review"])]
        what: String,
        /// Create an item for each new proposal (and a revert for a change that made its metric worse).
        #[arg(long, requires = "repo")]
        apply: bool,
        /// The repo the items belong to (loom's own).
        #[arg(long)]
        repo: Option<String>,
    },
    /// Debug: what the truth check would fix now (`loom audit board`); `loom serve` runs it by itself.
    Audit {
        #[arg(value_parser = ["board"])]
        what: String,
    },
    /// Bring back every stopped run that can resume: `loom resume --all [--dry-run]` (as `run resume --all`).
    Resume {
        #[arg(long, required = true)]
        all: bool,
        #[arg(long)]
        dry_run: bool,
    },
    /// Plans (CER-489): `loom plan show CER-n` (an approved plan, live), `loom plan eval` (the planner's score).
    #[command(subcommand)]
    Plan(core::planning::PlanCmd),
    /// The secrets vault: the owner puts and grants, a granted session runs one command with a secret.
    #[command(subcommand)]
    Secret(core::vault::SecretCmd),
    /// Keep a file or report in loom and send it to a member or an item: `loom share report.md --to Hoshi`.
    Share(core::vault::ShareArgs),
    /// loom's database, read-only: `loom db query "select ..."`, `loom db backup <file>`.
    #[command(subcommand)]
    Db(core::db::DbCmd),
    /// Free disk from what is safe to remove: merged worktrees, orphaned build folders, idle caches (`--apply`).
    Clean(core::clean::CleanArgs),
    /// What sessions share now: file overlaps, topics, reservations, processes and the builder queue.
    Coord(core::coord::CoordArgs),
    /// Leases on exclusive domains (heavy, qa).
    #[command(subcommand)]
    Lock(core::lock::LockCmd),
    /// Weft 1 plumbing: a submission's ids, the op registry, refs, schemas, this device's weft cache and outbox.
    #[command(subcommand)]
    Weft(weft::WeftCmd),
    /// Weft (spec §10.2), not built yet: says which CER-859 package builds it.
    #[command(hide = true)]
    Ask(weft::Stub),
    /// Weft (spec §10.2), not built yet: says which CER-859 package builds it.
    #[command(hide = true)]
    Ruling(weft::Stub),
    /// Weft (spec §10.2), not built yet: says which CER-859 package builds it.
    #[command(hide = true)]
    Fact(weft::Stub),
    /// Weft (spec §10.2), not built yet: says which CER-859 package builds it.
    #[command(hide = true)]
    Probe(weft::Stub),
    /// Weft (spec §10.2), not built yet: says which CER-859 package builds it.
    #[command(hide = true)]
    Wait(weft::Stub),
    /// Weft (spec §10.2), not built yet: says which CER-859 package builds it.
    #[command(hide = true)]
    Promise(weft::Stub),
    /// Weft (spec §10.2), not built yet: says which CER-859 package builds it.
    #[command(hide = true)]
    Dissent(weft::Stub),
    /// Weft (spec §10.2), not built yet: says which CER-859 package builds it.
    #[command(hide = true)]
    Slice(weft::Stub),
    /// Weft (spec §10.2), not built yet: says which CER-859 package builds it.
    #[command(hide = true)]
    Bet(weft::Stub),
    /// Weft (spec §10.2), not built yet: says which CER-859 package builds it.
    #[command(hide = true)]
    Send(weft::Stub),
    /// Weft (spec §10.2), not built yet: says which CER-859 package builds it.
    #[command(hide = true)]
    Reply(weft::Stub),
    /// Weft (spec §10.2), not built yet: says which CER-859 package builds it.
    #[command(hide = true)]
    Readback(weft::Stub),
    /// Weft (spec §10.2), not built yet: says which CER-859 package builds it.
    #[command(hide = true)]
    Accept(weft::Stub),
    /// Weft (spec §10.2), not built yet: says which CER-859 package builds it.
    #[command(hide = true)]
    Presence(weft::Stub),
    /// Weft (spec §10.2), not built yet: says which CER-859 package builds it.
    #[command(hide = true)]
    Who(weft::Stub),
    /// Weft (spec §10.2), not built yet: says which CER-859 package builds it.
    #[command(hide = true)]
    Diff(weft::Stub),
    /// Weft (spec §10.2), not built yet: says which CER-859 package builds it.
    #[command(hide = true)]
    Snapshot(weft::Stub),
    /// Weft (spec §10.2), not built yet: says which CER-859 package builds it.
    #[command(hide = true)]
    Resolve(weft::Stub),
    /// Weft (spec §10.2), not built yet: says which CER-859 package builds it.
    #[command(hide = true)]
    Device(weft::Stub),
    /// Weft (spec §10.2), not built yet: says which CER-859 package builds it.
    #[command(hide = true)]
    Approve(weft::Stub),
    /// Weft (spec §10.2), not built yet: says which CER-859 package builds it.
    #[command(hide = true)]
    Node(weft::Stub),
    /// Weft (spec §10.2), not built yet: says which CER-859 package builds it.
    #[command(hide = true)]
    Mcp(weft::Stub),

    /// The shared QA slot: a PR borrows it for its pre-merge E2E (`loom qa borrow app#526 --for 45m`), then returns it.
    #[command(subcommand)]
    Qa(core::qa::QaCmd),
    /// Owner actions waiting for a session.
    Inbox(core::inbox::InboxArgs),
    /// What this session owns, what changed since it last looked, answers, deaths, messages and neighbours.
    Brief(core::msg::BriefArgs),
    /// The room: who is here, and typed messages (say, ask, reply, handoff, ack) between sessions and subagents.
    #[command(subcommand)]
    Room(core::room::RoomCmd),
    /// The owner's desk: `loom desk say "..."` writes to the owner privately; their answer comes back as theirs.
    #[command(subcommand)]
    Desk(core::desk::DeskCmd),
    /// The mistake history: what went wrong, as hooks saw it or people wrote it (add, note, list, stats, show), and
    /// its classes (classes, class) and per-area counts (areas).
    #[command(subcommand)]
    Mistake(core::mistake::MistakeCmd),
    /// Review findings: a blocker needs a repro, a rerun settles it (add, list, resolve).
    #[command(subcommand)]
    Finding(core::finding::FindingCmd),
    /// Flaky tests: failed, then passed on a rerun of the same commit (add, list, fixed).
    #[command(subcommand)]
    Flake(core::flake::FlakeCmd),
    /// Rate-limit samples and run tokens.
    #[command(subcommand)]
    Usage(core::usage::UsageCmd),
    /// Claude Code sessions.
    #[command(subcommand)]
    Session(core::session::SessionCmd),
    /// Counts for the status line.
    Status(core::status::StatusArgs),
    /// Load against every limit; `capacity set builders 4`, `capacity set heavy 2`, `capacity pool set|rm` change them.
    Capacity(core::status::CapacityArgs),
    /// Recreate every projection column from the event log.
    Rebuild,
    /// The rollups the board reads (CER-574): rebuild and check.
    #[command(subcommand)]
    Rollup(core::rollup::RollupCmd),
    /// CER-589: the owner's daily digest from facts: reached prod, QA verified and waiting, blocked, aging decisions,
    /// items untouched for a week.
    Digest,
    /// CER-583: where an item's own work is: merged, in a QA image, in a prod tag, from commit containment.
    Where { id: String },
    /// How fast the running board answers: p50 and p95 per route, as `loom serve` measured them itself (CER-574).
    Perf,
    /// The user's config: path, show, get, set, unset, edit, import, init (a starter from gh and git).
    #[command(subcommand)]
    Config(core::config::ConfigCmd),
    /// Check the database and config.
    Doctor,
    /// Connect GitHub (browser sign-in, token in the system's store), its status, and picking repos.
    #[command(subcommand)]
    Github(github::GithubCmd),
    /// The team hub: the server mode on its own database, its people and laptop tokens.
    #[command(subcommand)]
    Hub(crate::hub::HubCmd),
    /// This laptop's link to the team hub: join, sync (push shared facts, pull assigned outcomes), status.
    #[command(subcommand)]
    Link(crate::link::LinkCmd),
    /// Teammates' laptop keys for secrets and files: their fingerprints, and trusting a new laptop.
    #[command(subcommand)]
    Team(crate::link::pins::TeamCmd),
    /// Board speed: seed a synthetic database, time every board read on one.
    #[command(subcommand)]
    Bench(bench::BenchCmd),
    /// The loom plugin in every Claude config dir: status, update (the install runs it).
    #[command(subcommand)]
    Plugin(core::plugin::PluginCmd),
    /// Prod releases and the work they shipped.
    #[command(subcommand)]
    Release(release::ReleaseCmd),
    /// Agent runtime hook handlers (read the hook JSON on stdin).
    Hook(hook::HookArgs),
    /// Pull PR state from GitHub.
    #[command(subcommand)]
    Sync(sync::SyncCmd),
    /// The synced PRs (read-only; `sync gh` fills them).
    #[command(subcommand)]
    Pr(pr::PrCmd),
    /// Delivery, quality, agent and load KPIs.
    Kpi(kpi::KpiArgs),
    /// Search items, sessions, PRs, commits, the room and docs: `loom search "words" [--json] [--explain]`.
    Search(search::SearchArgs),
    /// Serve the web board on 127.0.0.1.
    Serve(server::ServeArgs),
    /// Open the web board, starting the server if needed.
    Ui(server::UiArgs),
    /// Show a document rendered in the board, for the owner: `loom doc open <path>`.
    #[command(subcommand)]
    Doc(DocCmd),
    /// One-time import from Linear, GitHub issues and owner-needs files.
    #[command(subcommand)]
    Import(import::ImportCmd),
}

#[derive(Debug, clap::Subcommand)]
pub enum DocCmd {
    /// Open a document (markdown, diagrams, code, CSV, images, PDF, HTML) in the owner's browser, rendered in the
    /// board, and print its reader link. Instead of handing the owner a file path.
    Open(server::DocOpenArgs),
}

pub fn dispatch(app: &mut App, cmd: Command) -> Result<Out> {
    use Command as C;
    match cmd {
        C::Work(c) => core::work::run(app, c),
        C::Comment(a) => core::work::comment(app, a),
        C::Run(c) => core::run::run(app, c),
        C::Roadmap(a) => core::work::roadmap(app, a),
        C::Next(a) => core::run::next(app, a),
        C::Feed(a) => core::feed::feed(app, a),
        C::Progress(a) => core::feed::progress(app, a),
        C::Today => core::feed::today(app),
        C::Train(a) => core::train::train(app, a),
        C::Council(a) => core::train::council(app, a),
        C::Review(c) => core::review::run(app, c),
        C::Evidence(c) => core::evidence::run(app, c),
        C::Decide(c) => core::decide::run(app, c),
        C::Now(a) => core::rule::now(app, a),
        C::Rule(c) => core::rule::run(app, c),
        C::Setting(c) => core::rule::setting(app, c),
        C::Gate(c) => core::gate::run(app, c),
        C::Grant(c) => core::grant::run(app, c),
        C::Claim(c) => core::coord::claim(app, c),
        C::Reserve(c) => core::coord::reserve(app, c),
        C::Health(a) => core::coord::health(app, a),
        C::Db(c) => core::db::run(app, c),
        C::Secret(c) => core::vault::run(app, c),
        C::Plan(c) => core::planning::run(app, c),
        C::Resume { dry_run, .. } => core::run::resume_all(app, dry_run),
        C::Report { id, out, pdf, record, .. } => core::planning::report(app, &id, out, pdf, record),
        C::Improve { apply, repo, .. } => {
            use crate::domain::ops::improve;
            let (proposals, made, measured) = app.write(crate::domain::model::Source::Cli, |tx, ctx| {
                let p = improve::review(&*tx, ctx)?;
                let made = match (&repo, apply) {
                    (Some(r), true) => improve::apply(tx, ctx, r, &p)?,
                    _ => Vec::new(),
                };
                let m = improve::measure(tx, ctx, apply, repo.as_deref().filter(|_| apply))?;
                Ok((p, made, m))
            })?;
            let mut lines: Vec<String> =
                proposals.iter().map(|p| format!("{} ({}): {}", p.title, p.evidence, p.metric)).collect();
            if lines.is_empty() {
                lines.push("Nothing to propose: no repeating class, guard without a path or lost messages.".into());
            }
            lines.extend(made.iter().map(|w| format!("proposed as {w}")));
            lines.extend(
                measured
                    .iter()
                    .map(|m| format!("{}: {} {} → {} ({})", m.work_id, m.metric, m.before, m.after, m.verdict)),
            );
            Out::new(
                &serde_json::json!({"proposals": proposals, "created": made, "measured": measured}),
                lines.join("\n"),
            )
        }
        C::Audit { .. } => {
            let t = app
                .write(crate::domain::model::Source::Cli, |tx, ctx| crate::domain::ops::truth::sweep(tx, ctx, false))?;
            let mut lines = vec![t.line().unwrap_or_default()];
            lines.push(format!(
                "would set to their facts: {}",
                if t.fixed.is_empty() { "none".into() } else { t.fixed.join(", ") }
            ));
            let stale: Vec<String> = t.stale.iter().map(|(k, h)| format!("{k} ({h}h)")).collect();
            lines.push(format!("stale: {}", if stale.is_empty() { "none".into() } else { stale.join(", ") }));
            lines.push(format!("claims of ended or silent sessions: {}", t.claims_released));
            Out::new(&t, lines.join("\n"))
        }
        C::Share(a) => core::vault::share(app, a),
        C::Coord(a) => core::coord::coord(app, a),
        C::Clean(a) => core::clean::run_cmd(app, a),
        C::Lock(c) => core::lock::run(app, c),
        C::Weft(c) => weft::run(app, c),
        C::Ask(a) => weft::not_built("ask", &a),
        C::Ruling(a) => weft::not_built("ruling", &a),
        C::Fact(a) => weft::not_built("fact", &a),
        C::Probe(a) => weft::not_built("probe", &a),
        C::Wait(a) => weft::not_built("wait", &a),
        C::Promise(a) => weft::not_built("promise", &a),
        C::Dissent(a) => weft::not_built("dissent", &a),
        C::Slice(a) => weft::not_built("slice", &a),
        C::Bet(a) => weft::not_built("bet", &a),
        C::Send(a) => weft::not_built("send", &a),
        C::Reply(a) => weft::not_built("reply", &a),
        C::Readback(a) => weft::not_built("readback", &a),
        C::Accept(a) => weft::not_built("accept", &a),
        C::Presence(a) => weft::not_built("presence", &a),
        C::Who(a) => weft::not_built("who", &a),
        C::Diff(a) => weft::not_built("diff", &a),
        C::Snapshot(a) => weft::not_built("snapshot", &a),
        C::Resolve(a) => weft::not_built("resolve", &a),
        C::Device(a) => weft::not_built("device", &a),
        C::Approve(a) => weft::not_built("approve", &a),
        C::Node(a) => weft::not_built("node", &a),
        C::Mcp(a) => weft::not_built("mcp", &a),

        C::Qa(c) => core::qa::run(app, c),
        C::Inbox(a) => core::inbox::run(app, a),
        C::Brief(a) => core::msg::brief(app, a),
        C::Room(c) => core::room::run(app, c),
        C::Desk(c) => core::desk::run(app, c),
        C::Mistake(c) => core::mistake::run(app, c),
        C::Finding(c) => core::finding::run(app, c),
        C::Flake(c) => core::flake::run(app, c),
        C::Usage(c) => core::usage::run(app, c),
        C::Session(c) => core::session::run(app, c),
        C::Status(a) => core::status::status(app, a),
        C::Capacity(a) => core::status::capacity(app, a),
        C::Rebuild => core::status::rebuild(app),
        C::Rollup(c) => core::rollup::run(app, c),
        C::Perf => core::rollup::perf(app),
        C::Where { id } => core::work::where_cmd(app, &id),
        C::Digest => core::work::digest_cmd(app),
        C::Doctor => core::status::doctor(app),
        C::Hub(crate::hub::HubCmd::Cards { column, person }) => crate::link::cards(app, column.as_deref(), person.as_deref()),
        C::Bench(_) | C::Hub(_) => Err(crate::error::Error::internal("this command runs before the database opens")),
        C::Link(c) => crate::link::run(app, c),
        C::Team(c) => crate::link::pins::run(app, c),
        C::Config(c) => core::config::run(c),
        C::Github(c) => github::run(c),
        C::Plugin(c) => core::plugin::run(app, c),
        C::Release(c) => release::run(app, c),
        C::Hook(c) => hook::run(app, c),
        C::Sync(c) => sync::run(app, c),
        C::Pr(c) => pr::run(app, c),
        C::Kpi(a) => kpi::run(app, a),
        C::Search(a) => search::run(app, a),
        C::Serve(a) => server::serve(app, a),
        C::Ui(a) => server::ui(app, a),
        C::Doc(DocCmd::Open(a)) => server::doc_open(app, a),
        C::Import(c) => import::run(app, c),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The loom commands an owner text is checked for (`ask_card::lint`) are the real ones.
    #[test]
    fn the_owner_text_lint_knows_the_real_subcommands() {
        use clap::CommandFactory;
        let cmd = Cli::command();
        for (name, subs) in crate::domain::ops::ask_card::LOOM_SUBCOMMANDS {
            let c = cmd.find_subcommand(name).unwrap_or_else(|| panic!("loom {name}"));
            let real: Vec<&str> = c.get_subcommands().map(|s| s.get_name()).filter(|n| *n != "help").collect();
            let mut want: Vec<&str> = subs.to_vec();
            let mut have = real.clone();
            want.sort_unstable();
            have.sort_unstable();
            assert_eq!(want, have, "loom {name}");
        }
    }

    // CER-584: a wrong or missing flag says which flags the command takes, and the one it most likely meant.
    #[test]
    fn a_wrong_flag_names_the_ones_the_command_takes() {
        use clap::Parser;
        let hint = |a: &[&str]| {
            let args: Vec<String> = a.iter().map(|s| s.to_string()).collect();
            let mut full = vec!["loom".to_string()];
            full.extend(args.iter().cloned());
            let e = Cli::try_parse_from(&full).unwrap_err();
            flag_hint(&args, &e)
        };
        let comment = hint(&["comment", "CER-1", "--text", "hi"]).unwrap();
        assert!(comment.starts_with("did you mean --message?"), "{comment}");
        assert!(comment.contains("`loom comment` takes:") && comment.contains("--file"), "{comment}");
        let unlink = hint(&["work", "unlink", "CER-1", "acme/app#4"]).unwrap();
        assert!(unlink.contains("--reason"), "a missing flag lists what the command takes: {unlink}");
        let evidence = hint(&["evidence", "add", "--work", "CER-1", "--kind", "qa_verified", "--pass", "--fil", "x"]).unwrap();
        assert!(evidence.starts_with("did you mean --file?"), "{evidence}");
        assert!(Cli::try_parse_from(["loom", "comment", "CER-1", "--body", "hi"]).is_ok(), "--body is the message, as gh spells it");
        assert!(Cli::try_parse_from(["loom", "evidence", "add", "--work", "CER-1", "--kind", "qa_verified", "-f", "x"]).is_ok());
    }

    #[test]
    fn did_you_mean_for_the_words_agents_guess() {
        let hint = |a: &[&str]| {
            let args: Vec<String> = a.iter().map(|s| s.to_string()).collect();
            usage_hint(&args, clap::error::ErrorKind::InvalidSubcommand)
        };
        assert_eq!(hint(&["work", "view", "CER-1"]), Some("did you mean `loom work show CER-n`?"));
        assert_eq!(hint(&["--json", "release", "ls"]), Some("did you mean `loom release list`?"));
        assert_eq!(hint(&["ls"]), Some("did you mean `loom work list`?"));
        assert_eq!(hint(&["work", "frobnicate"]), None);
    }

    /// The names agents guess run the command they meant.
    #[test]
    fn the_guessed_names_are_aliases() {
        use clap::Parser;
        let parse = |a: &[&str]| Cli::try_parse_from([&["loom"], a].concat()).map(|c| c.cmd);
        use crate::cli::core::{lock::LockCmd, room::RoomCmd, work::WorkCmd};
        for a in [["lock", "status"], ["lock", "show"]] {
            assert!(matches!(parse(&a), Ok(Command::Lock(LockCmd::List))), "{a:?}");
        }
        for a in [["room", "log"], ["room", "tail"]] {
            assert!(matches!(parse(&a), Ok(Command::Room(RoomCmd::Read { .. }))), "{a:?}");
        }
        assert!(matches!(parse(&["room", "history", "CER-1"]), Ok(Command::Room(RoomCmd::Thread { .. }))));
        assert!(matches!(parse(&["room", "list"]), Ok(Command::Room(RoomCmd::Who { .. }))));
        assert!(matches!(parse(&["work", "search", "login"]), Ok(Command::Work(WorkCmd::Find { .. }))));
        assert!(matches!(parse(&["decision", "list"]), Ok(Command::Decide(_))));
    }

    /// An unknown subcommand lists what its group has, and names the ones that look like it.
    #[test]
    fn an_unknown_subcommand_says_what_the_group_has() {
        use clap::Parser;
        let hint = |a: &[&str]| {
            let args: Vec<String> = a.iter().map(|s| s.to_string()).collect();
            let e = Cli::try_parse_from([&["loom"], a].concat()).unwrap_err();
            subcommand_hint(&args, &e)
        };
        let lock = hint(&["lock", "frobnicate"]).unwrap();
        assert_eq!(lock, "`loom lock` has: run, list");
        let evidence = hint(&["--json", "evidence", "showall", "E-1"]).unwrap();
        assert!(evidence.starts_with("did you mean `loom evidence show`?"), "{evidence}");
        assert!(hint(&["decisions"]).unwrap().contains("`loom decide`"));
    }

    /// The commands agents look up most carry examples and say what each argument is.
    #[test]
    fn the_most_looked_up_commands_have_examples_and_argument_text() {
        use clap::CommandFactory;
        let mut cmd = Cli::command();
        cmd.build();
        for path in [
            &["decide", "ask"][..],
            &["evidence", "add"],
            &["lock", "run"],
            &["work", "new"],
            &["work", "handoff"],
            &["room", "ask"],
            &["mistake", "add"],
            &["release", "record"],
        ] {
            let c = path.iter().fold(&cmd, |c, p| c.find_subcommand(p).unwrap_or_else(|| panic!("{path:?}")));
            let after = c.get_after_help().map(|h| h.to_string()).unwrap_or_default();
            assert!(after.starts_with("Examples:\n  loom "), "{path:?}: {after}");
            for a in c.get_arguments().filter(|a| !matches!(a.get_id().as_str(), "help" | "json" | "version")) {
                assert!(a.get_help().is_some() || a.get_long_help().is_some(), "{path:?} {} has no text", a.get_id());
            }
        }
    }
}
