use std::time::{Duration, Instant};

use clap::Subcommand;
use serde_json::json;

use crate::cli::app::{App, Out};
use crate::clock::{Ts, parse_duration};
use crate::contract::RoomNow;
use crate::domain::model::Source;
use crate::domain::ops::msg::{self, HandoffDetail, Kind, Message, Post, Sent};
use crate::domain::ops::pin::PinKind;
use crate::domain::ops::{artefact, cards, channel, desk, guest, near, pin, request, room, room_now, team, team_chat};
use crate::error::{Error, ErrorCode, Result};

const POLL: Duration = Duration::from_millis(250);
/// The most bytes of unread messages one `room read` prints.
const READ_BYTES: usize = 24 * 1024;

/// The loom room: every live session and its subagents, who can address each other by name.
#[derive(Debug, Subcommand)]
pub enum RoomCmd {
    /// Who is here: busy, idle or quiet, the item each works on, what it is doing in plain words, what it waits on
    /// and owes. Sessions quiet for over a day are listed in one line each with their unread count and who closes
    /// them; --all shows them in full.
    #[command(alias = "list")]
    Who {
        #[arg(long)]
        all: bool,
    },
    /// Every outcome in flight and its lanes, worked out from facts (live runs, armed waits, open asks, blocks, CI,
    /// file claims): what an agent's status message would say, without one.
    Now,
    /// The board's channels (all, owner, repo:NAME, items with talk) with the owner's unread and open counts.
    Channels,
    /// One channel's top-level messages, a page at a time, with reply counts; `--before` pages back.
    Stream {
        #[arg(default_value = "all")]
        channel: String,
        #[arg(long)]
        before: Option<i64>,
    },
    /// Tell a member something (fyi).
    Say {
        /// A session name, id or 6+ character id prefix; session/subagent; parent; repo:NAME; work:ID (the sessions
        /// on that item); all. A subagent without it reaches its parent session.
        #[arg(long)]
        to: Option<String>,
        text: String,
        /// The work item it is about (its thread).
        #[arg(long)]
        work: Option<String>,
        /// Confirm that a local message matched a credential heuristic by mistake.
        #[arg(long)]
        confirm_public: bool,
        /// A screenshot or text file to attach (kept by loom; see `room attach`).
        #[arg(long)]
        attach: Option<std::path::PathBuf>,
    },
    /// Ask a member something that needs a reply; --wait blocks until it arrives.
    #[command(after_help = "Examples:
  loom room ask --to Kaze \"Is ITEM-12 still yours? I would take its PR review.\"
  loom room ask --to Kaze --work ITEM-12 --wait 10m \"Which branch has the fix?\"
  loom room ask \"Done with the tests; shall I push?\"   (a subagent: reaches its parent)
  loom room ask --near --wait 10m \"Who knows the sync's retry rule?\"   (the nearest desk, then the next)
  loom room reply --to M-41 \"yes, push\"   (the answer side)")]
    Ask {
        /// As for `say`; a subagent without it asks its parent session. `near` is `--near`.
        #[arg(long, conflicts_with = "about")]
        to: Option<String>,
        /// Ask the nearest live session on the room map (idle before busy); unanswered when the wait ends, it
        /// moves on to the next nearest.
        #[arg(long, conflicts_with_all = ["to", "about"])]
        near: bool,
        /// Ask whoever knows about this item or decision (ITEM-n, D-n): the live session that holds it, else the last
        /// session that wrote its handoff, else the owner.
        #[arg(long)]
        about: Option<String>,
        /// The question, in plain words.
        text: Option<String>,
        /// The work item it is about (its thread).
        #[arg(long)]
        work: Option<String>,
        /// Confirm that a local message matched a credential heuristic by mistake.
        #[arg(long)]
        confirm_public: bool,
        /// When the reply is needed: a duration from now (30m) or an RFC 3339 time.
        #[arg(long)]
        by: Option<String>,
        /// Block for the reply: `--wait` for --timeout, or `--wait 10m`.
        #[arg(long, num_args = 0..=1, default_missing_value = "", value_name = "DURATION")]
        wait: Option<String>,
        /// How long a bare --wait waits; keep it under the Bash tool's timeout, or run it in the background.
        #[arg(long, default_value = "5m")]
        timeout: String,
        /// The owner decision (D-n) this request acts under: its receiver can check the approval.
        #[arg(long)]
        covered_by: Option<String>,
    },
    /// Who sits near whom on the room map: each desk and who it hears first, and the ties behind it (messages,
    /// shared items, files, overlaps and repos of the last week).
    Near,
    /// The room map's desks: the spots the floor has, and the owner's pins.
    #[command(subcommand)]
    Desk(DeskCmd),
    /// Take on a request you got: its asker sees it accepted and is no longer reminded on your behalf.
    Accept { id: String, text: Option<String> },
    /// Say a request you accepted is being worked on now.
    Running { id: String, text: Option<String> },
    /// Close a request you got with its result (a plain `room reply` does too).
    Done { id: String, text: Option<String> },
    /// Withdraw your request; everyone it reached is told.
    Cancel {
        id: String,
        /// Why it is no longer needed.
        why: Option<String>,
    },
    /// Send your request to someone else instead: the old one is cancelled and its receivers are told where it went.
    Reroute {
        id: String,
        #[arg(long)]
        to: String,
        why: Option<String>,
    },
    /// What you have to read and answer, the requests you wait on with their status, and your questions to the
    /// owner that have waited too long. Marks nothing read.
    Inbox,
    /// Summarize unread messages by thread without marking them read.
    CatchUp,
    /// Answer a request (or any message): it goes to whoever sent M-n.
    Reply {
        /// The message answered (M-n).
        #[arg(long)]
        to: String,
        text: String,
        #[arg(long)]
        confirm_public: bool,
    },
    /// Hand a work item to a member; its ack moves the item's claims (item, PRs, branches) to it.
    Handoff {
        #[arg(long)]
        to: String,
        #[arg(long)]
        work: String,
        #[arg(long = "branch")]
        branches: Vec<String>,
        #[arg(long = "pr")]
        prs: Vec<String>,
        /// Where the handoff ledger is (a file path).
        #[arg(long)]
        ledger: Option<String>,
        text: String,
    },
    /// Acknowledge M-n; for a handoff this accepts it and moves its claims to this session.
    Ack { id: String, text: Option<String> },
    /// Block until M-n gets a reply.
    Wait {
        id: String,
        #[arg(long, default_value = "5m")]
        timeout: String,
    },
    /// Unread messages in full, marked seen; with ids, those (read or not). With none unread, the ones the hooks
    /// already showed you in the last 30 minutes.
    #[command(aliases = ["log", "tail"])]
    Read { ids: Vec<String> },
    /// One message with its receipts (delivered, seen) and replies.
    Show { id: String },
    /// Every message about a work item, with its pins and artefacts.
    #[command(alias = "history")]
    Thread { work: String },
    /// Search every message (all of history), pin and artefact for some text.
    Search {
        text: String,
        /// Only this item's thread.
        #[arg(long)]
        work: Option<String>,
        #[arg(long, default_value_t = 30)]
        limit: usize,
    },
    /// Pin a short fact for everyone (or on one item): an owner rule, where credentials live (never the value),
    /// a release owner, a frozen branch.
    Pin {
        text: String,
        #[arg(long, value_enum, default_value = "note")]
        kind: PinKind,
        #[arg(long)]
        work: Option<String>,
    },
    /// Take a pin down.
    Unpin {
        id: String,
        #[arg(long)]
        why: Option<String>,
    },
    /// The pins in place: global ones, or one item's with --work.
    Pins {
        #[arg(long)]
        work: Option<String>,
    },
    /// Attach a screenshot or a text file to an item or a message; loom keeps it, with credential-looking lines
    /// of text withheld.
    Attach {
        file: std::path::PathBuf,
        /// A teammate (`person` or `person/session`): the file goes to their session as data, end-to-end
        /// encrypted, on the next link pass of both laptops.
        #[arg(long, conflicts_with_all = ["work", "msg"])]
        to: Option<String>,
        #[arg(long)]
        work: Option<String>,
        /// The message it belongs to (M-n).
        #[arg(long)]
        msg: Option<String>,
        #[arg(long)]
        note: Option<String>,
    },
    /// Copy an artefact (A-n) out of loom, to --out or the current directory under its name.
    Artefact {
        id: String,
        #[arg(long)]
        out: Option<std::path::PathBuf>,
    },
    /// Artefacts: all, or one item's.
    Artefacts {
        #[arg(long)]
        work: Option<String>,
    },
    /// "Owner away, supervisor X": owner-bound questions also go to that session. `--clear` ends it.
    Supervisor {
        session: Option<String>,
        /// How long: a duration (8h) or an RFC 3339 time.
        #[arg(long)]
        until: Option<String>,
        #[arg(long)]
        why: Option<String>,
        #[arg(long)]
        clear: bool,
    },
    /// Guests: room members that reach the board over HTTP with their own token (the owner's Desk session).
    #[command(subcommand)]
    Guest(GuestCmd),
    /// The team room across laptops: `room say|ask --to <teammate>[/<session>]` queues a team message;
    /// these show what is held for the owner, release or drop it, ask a teammate's laptop for its status, and list
    /// what waits to leave.
    #[command(subcommand)]
    Team(TeamCmd),
    /// Ask the owner to paste a secret into a session (`--for`); loom never carries that secret itself. Between
    /// people: `send` one to a teammate end-to-end encrypted, `list` what teammates sent you, `show` one once.
    Secret(SecretArgs),
    /// Files between people, end-to-end encrypted (up to 10 MB): `send` one to a teammate, `list`, `get` one.
    #[command(subcommand)]
    File(FileCmd),
}

/// `loom room desk`: where sessions sit. Placing a desk is the owner's (or the app's, when he drags a roommate).
#[derive(Debug, Subcommand)]
pub enum DeskCmd {
    /// The desk spots of the floor's lot grid, in metres, and who sits at each.
    Spots,
    /// Put a session's desk at a point on the floor and pin it there: loom never moves it. A desk already on that
    /// spot takes this one's old place.
    Pin {
        session: String,
        /// The point, in metres: `x,z` (`loom room desk spots` lists the spots).
        #[arg(long, value_name = "X,Z", allow_hyphen_values = true)]
        at: String,
    },
    /// Let loom place a session's desk again.
    Unpin { session: String },
    /// Hold the seating still (a drag on the map): loom moves no desk until then, at most 10 minutes.
    Hold {
        #[arg(long = "for", default_value = "2m")]
        for_: String,
    },
}

#[derive(Debug, clap::Args)]
#[command(args_conflicts_with_subcommands = true)]
pub struct SecretArgs {
    #[command(subcommand)]
    cmd: Option<SecretCmd>,
    /// The session that needs it.
    #[arg(long = "for")]
    for_session: Option<String>,
    /// What it is ("the QA DB password"), never its value.
    what: Option<String>,
    #[arg(long)]
    why: Option<String>,
    #[arg(long)]
    work: Option<String>,
}

/// `loom room secret` between people: the person's, never an agent's.
#[derive(Debug, Subcommand)]
pub enum SecretCmd {
    /// Send a secret to a teammate, end-to-end encrypted to each of their linked laptops; the value comes on stdin.
    Send {
        #[arg(long)]
        to: String,
        /// What it is ("the staging DB password"), never its value.
        label: String,
    },
    /// The secrets and files teammates sent you that wait to be opened.
    List,
    /// Show a secret a teammate sent you, once: the hub deletes it as it hands it out.
    Show { id: String },
}

/// `loom room file`.
#[derive(Debug, Subcommand)]
pub enum FileCmd {
    /// Send a file (up to 10 MB) to a teammate, end-to-end encrypted to each of their linked laptops.
    Send {
        #[arg(long)]
        to: String,
        file: std::path::PathBuf,
        /// What it is; the file's name when not given.
        #[arg(long)]
        label: Option<String>,
    },
    /// The files and secrets teammates sent you that wait to be opened.
    List,
    /// Save a file a teammate sent you into --out (the current directory when not given), once.
    Get {
        id: String,
        #[arg(long)]
        out: Option<std::path::PathBuf>,
    },
}

fn waiting_text(app: &mut App) -> Result<Out> {
    let now = app.clock.now();
    let list = app.read(|r, ctx| {
        if !ctx.is_human() {
            return Err(Error::refused("what teammates sent you is for you, never an agent"));
        }
        crate::link::sealed::waiting(r, now)
    })?;
    let text = if list.is_empty() {
        "Nothing waits for you.".to_string()
    } else {
        list.iter()
            .map(|w| {
                format!("{} {} \"{}\" from {} ({} bytes, expires {})", w.id, w.kind.as_str(), w.label, w.from, w.size, w.expires_at)
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    Out::new(&list, text)
}

fn sealed_secret(app: &mut App, cmd: SecretCmd) -> Result<Out> {
    use crate::domain::team::sealed::SealedKind;
    match cmd {
        SecretCmd::Send { to, label } => {
            let value = crate::sys::read_secret("The value")?;
            let s = crate::link::sealed::send(app, Source::Cli, SealedKind::Secret, &to, &label, None, value.into_bytes())?;
            let line = format!(
                "{}: \"{}\" sent to {}, end-to-end encrypted to {} laptop(s); it waits 24h for them",
                s.id, s.label, s.to, s.laptops
            );
            Out::new(&s, line)
        }
        SecretCmd::List => waiting_text(app),
        SecretCmd::Show { id } => {
            let now = app.clock.now();
            if app.read(|r, _| crate::link::sealed::find(r, now, &id))?.kind != SealedKind::Secret {
                return Err(Error::usage(format!("{id} is a file: `loom room file get {id}`")));
            }
            let o = crate::link::sealed::take(app, Source::Cli, &id)?;
            let value = String::from_utf8_lossy(&o.bytes).to_string();
            let text = format!(
                "\"{}\" from {} (shown once; the hub no longer has it):\n{value}",
                o.waiting.label, o.waiting.from
            );
            Out::new(&json!({"id": o.waiting.id, "label": o.waiting.label, "from": o.waiting.from, "value": value}), text)
        }
    }
}

fn sealed_file(app: &mut App, cmd: FileCmd) -> Result<Out> {
    use crate::domain::team::sealed::SealedKind;
    match cmd {
        FileCmd::Send { to, file, label } => {
            let meta = std::fs::metadata(&file).map_err(|e| Error::usage(format!("cannot read {}: {e}", file.display())))?;
            if meta.len() as usize > crate::domain::team::sealed::MAX_FILE {
                return Err(Error::usage("a file is at most 10 MB"));
            }
            let bytes = std::fs::read(&file)?;
            let name = file.file_name().map(|n| n.to_string_lossy().to_string());
            let label = label.or_else(|| name.clone()).unwrap_or_else(|| "a file".into());
            let s = crate::link::sealed::send(app, Source::Cli, SealedKind::File, &to, &label, name.as_deref(), bytes)?;
            let line = format!(
                "{}: \"{}\" ({} bytes) sent to {}, end-to-end encrypted to {} laptop(s); it waits 24h for them",
                s.id, s.label, s.size, s.to, s.laptops
            );
            Out::new(&s, line)
        }
        FileCmd::List => waiting_text(app),
        FileCmd::Get { id, out } => {
            let dir = match out {
                Some(d) => d,
                None => std::env::current_dir()?,
            };
            let now = app.clock.now();
            let w = app.read(|r, _| crate::link::sealed::find(r, now, &id))?;
            if w.kind != SealedKind::File {
                return Err(Error::usage(format!("{id} is a secret: `loom room secret show {id}`")));
            }
            let (o, path) = crate::link::sealed::take_into(app, Source::Cli, &w, &dir)?;
            let line = format!("\"{}\" from {} saved to {} (the hub no longer has it)", o.waiting.label, o.waiting.from, path.display());
            Out::new(&json!({"id": o.waiting.id, "path": path, "from": o.waiting.from}), line)
        }
    }
}

/// `loom room team`.
#[derive(Debug, Subcommand)]
pub enum TeamCmd {
    /// Teammates' messages held for you by this laptop's inbound rules (the owner only).
    Held,
    /// Let a held message in: it reaches the session it names as a teammate's data (the owner only).
    Release { id: String },
    /// Turn a held message away; its text is not kept (the owner only).
    Drop {
        id: String,
        #[arg(long)]
        why: Option<String>,
    },
    /// Ask a teammate's laptop what it works on; it answers by itself with what its outbound rules allow. Waits for
    /// the answer (syncing with the hub meanwhile) and prints it; `--timeout 0s` only sends the question.
    Status {
        person: String,
        #[arg(long, default_value = "90s")]
        timeout: String,
    },
    /// What waits to leave this laptop for the team hub.
    Outbox,
    /// Teammates' sessions' claims (items, branches, PRs, repo areas) and who owns what on the team board, as of the
    /// last link pass.
    Claims,
}

fn team_cmd(app: &mut App, cmd: TeamCmd) -> Result<Out> {
    let env_line = |e: &crate::domain::team::Envelope| {
        format!("{} {} {} → {}: {}", e.id, e.kind.as_str(), e.from.label(), e.to.label(), e.text)
    };
    match cmd {
        TeamCmd::Held => {
            let held = app.read(|r, ctx| team::held(r, ctx))?;
            let text = if held.is_empty() {
                "Nothing held.".to_string()
            } else {
                held.iter().map(|h| format!("{} ({})", env_line(&h.envelope), h.why)).collect::<Vec<_>>().join("\n")
            };
            Out::new(&held, text)
        }
        TeamCmd::Release { id } => {
            let a = app.write(Source::Cli, |tx, ctx| team::release(tx, ctx, &id))?;
            let line = match &a {
                team::Admitted::Delivered { sent } => format!("{id} released as {}", sent_line(sent)),
                team::Admitted::Answered => format!("{id} released: a status question, which loom answered"),
                team::Admitted::Cancelled => format!("{id} released: a cancel of a message nobody here had"),
            };
            Out::new(&a, line)
        }
        TeamCmd::Drop { id, why } => {
            app.write(Source::Cli, |tx, ctx| team::drop_held(tx, ctx, &id, why.as_deref()))?;
            Out::new(&json!({"dropped": id}), format!("{id} dropped; its text is not kept"))
        }
        TeamCmd::Status { person, timeout } => {
            let to = crate::domain::team::Address::parse(&person)
                .filter(|a| team::teammate(&app.cfg, &a.label()).is_some())
                .ok_or_else(|| Error::usage(format!("{person:?} is not a [team] member")))?;
            let timeout = parse_duration(&timeout)?;
            let out = team::Outgoing { kind: crate::domain::team::TeamKind::Status, ..Default::default() };
            let e = app.write(Source::Cli, |tx, ctx| team::queue(tx, ctx, &to, &out))?;
            if timeout.is_zero() {
                let line = format!("asked {}'s laptop; its answer reaches your room after the next team sync", to.label());
                return Out::new(&e, line);
            }
            match status_answer(app, &e.id, timeout)? {
                Some(m) => Out::new(&m, format!("{}: {}", m.id, m.text)),
                None => Out::new(
                    &e,
                    format!(
                        "no answer from {}'s laptop after {}s (it may be offline or not linked); a late answer \
                         reaches your room",
                        to.label(),
                        timeout.as_secs()
                    ),
                ),
            }
        }
        TeamCmd::Outbox => {
            let queued = app.read(|r, _| team::pending(r))?;
            let text = if queued.is_empty() {
                "Nothing waits to leave.".to_string()
            } else {
                queued.iter().map(env_line).collect::<Vec<_>>().join("\n")
            };
            Out::new(&queued, text)
        }
        TeamCmd::Claims => {
            let k = app.read(|r, ctx| crate::domain::ops::team_reach::claims(r, ctx))?;
            let mut lines: Vec<String> = k
                .claims
                .iter()
                .map(|c| {
                    let repo = c.repo.as_deref().map(|r| format!(" in {r}")).unwrap_or_default();
                    format!("{} {}{repo}: {} (since {})", c.kind, c.key, c.holder(), c.at)
                })
                .collect();
            if lines.is_empty() {
                lines.push("No teammate's session claims anything (as of the last link pass).".into());
            }
            if let Some(at) = k.at {
                lines.push(format!("as of the link pass at {at}"));
            }
            Out::new(&k, lines.join("\n"))
        }
    }
}

/// `loom room guest`: the owner's (agents only under full access).
#[derive(Debug, Subcommand)]
pub enum GuestCmd {
    /// Add a guest, or give it a new token (the old one stops working); prints its link and token once.
    Add {
        name: String,
        /// When its access ends: a duration (`12h`, `7d`), an RFC 3339 time, or a date.
        #[arg(long, default_value = "12h")]
        until: String,
        /// The board's port, for the link.
        #[arg(long, default_value_t = crate::server::DEFAULT_PORT)]
        port: u16,
    },
    /// End a guest's access at once.
    Revoke { name: String },
    /// Every guest: name, created, until, last seen, state; never a token.
    List,
}

fn guest_line(g: &guest::Guest) -> String {
    let until = g.until.map(|u| u.to_string()).unwrap_or_else(|| "-".into());
    let seen = g.last_seen.map(|t| t.to_string()).unwrap_or_else(|| "never".into());
    format!("{} {} · created {} · until {until} · last seen {seen}", g.name, g.state, g.created)
}

fn guest(app: &mut App, cmd: GuestCmd) -> Result<Out> {
    match cmd {
        GuestCmd::Add { name, until, port } => {
            let until = crate::cli::core::grant::parse_until(&until, app.clock.now())?;
            let token = format!("{}{}", guest::TOKEN_PREFIX, crate::server::token::random_hex(32)?);
            let hash = guest::hash(&token);
            let g = app.write(Source::Cli, |tx, ctx| guest::add(tx, ctx, &name, Some(until), &hash))?;
            let link = format!("http://127.0.0.1:{port}/guest#{token}");
            let text = format!(
                "{}\nOpen this link once in the guest's browser (shown only now):\n  {link}\nOr send the token as \
                 `Authorization: Bearer <token>` to /api/guest/*:\n  {token}",
                guest_line(&g)
            );
            Out::new(&guest::Added { guest: g, token, link }, text)
        }
        GuestCmd::Revoke { name } => {
            let g = app.write(Source::Cli, |tx, ctx| guest::revoke(tx, ctx, &name))?;
            let line = format!("{}: its token no longer works", guest_line(&g));
            Out::new(&g, line)
        }
        GuestCmd::List => {
            let list = app.read(|r, ctx| guest::list(r, ctx.now))?;
            let text = if list.is_empty() {
                "No guests. Add one with `loom room guest add <name>`.".to_string()
            } else {
                list.iter().map(guest_line).collect::<Vec<_>>().join("\n")
            };
            Out::new(&list, text)
        }
    }
}

fn by(s: Option<&str>, now: Ts) -> Result<Option<Ts>> {
    let Some(s) = s else { return Ok(None) };
    Ok(Some(match parse_duration(s) {
        Ok(d) => now.plus(d),
        Err(_) => s
            .parse()
            .map_err(|_| Error::usage(format!("--by takes a duration (30m) or an RFC 3339 time, not {s:?}")))?,
    }))
}

/// `room ask`'s text, whether it blocks, and for how long. `--wait 10m` gives the wait; a bare `--wait` before the
/// text would take the text as its value, so a value that isn't a duration is the text.
fn ask_wait(text: Option<String>, wait: Option<String>, timeout: &str) -> Result<(String, bool, Duration)> {
    let given = wait.as_deref().map(str::trim).filter(|w| !w.is_empty());
    let (text, wait_for) = match (text, given.map(|w| (w, parse_duration(w)))) {
        (text, Some((_, Ok(d)))) => (text, Some(d)),
        (None, Some((w, Err(_)))) => (Some(w.to_string()), None),
        (Some(_), Some((w, Err(e)))) => {
            return Err(Error::usage(format!("--wait takes a duration such as 10m, not {w:?}: {}", e.message)));
        }
        (text, None) => (text, None),
    };
    let text = text.ok_or_else(|| Error::usage("room ask needs the question text"))?;
    let timeout = match wait_for {
        Some(d) => d,
        None => parse_duration(timeout)?,
    };
    Ok((text, wait.is_some(), timeout))
}

fn sent_line(s: &Sent) -> String {
    let reached = match (s.for_owner, s.recipients.len()) {
        (true, 0) => "in the owner's inbox on the board".to_string(),
        (true, n) => format!("in the owner's inbox on the board, and the supervisor ({n} member(s))"),
        (false, 0) => "no live member got it yet; it waits for one to start or take the name".to_string(),
        (false, n) => format!("{n} member(s)"),
    };
    match &s.note {
        Some(n) => format!("{} to {}: {reached}\nloom: {n}", s.id, s.to),
        None => format!("{} to {}: {reached}", s.id, s.to),
    }
}

fn confirm_public(app: &mut App, confirm: bool) -> Result<()> {
    if !confirm { return Ok(()) }
    app.read(|_, ctx| {
        if !ctx.is_human() || !ctx.actor.is_self || !crate::owner::at_terminal() {
            return Err(Error::refused("confirm a false positive from the owner's terminal"));
        }
        ctx.prove_owner_for(crate::owner::Act::Secret, "send a message that looked like it carried a credential")
    })
}

fn sync_send(app: &mut App, message: &Sent) {
    let queue = app.read(|r, ctx| team::queued_for(r, &message.id, ctx.now.minus(msg::WAITS_FOR)));
    if matches!(queue, Ok(Some(_)))
        && let Ok(Some(hub)) = crate::link::linked_hub(app)
    {
        let _ = crate::link::room_pass(app, &hub);
    }
}

fn catch_up_lines(summary: &team_chat::CatchUp) -> Vec<String> {
    summary.threads.iter().map(|thread| {
        format!("{} · {} unread · {} to {}", thread.title, thread.unread, thread.oldest, thread.latest)
    }).collect()
}

fn post(app: &mut App, p: Post) -> Result<Sent> {
    app.write(Source::Cli, |tx, ctx| msg::post(tx, ctx, &p))
}

/// How often a wait on a teammate passes with the hub.
const TEAM_PASS: Duration = Duration::from_secs(10);

/// A link pass when one is due; a hub out of reach is no error here, the next pass retries.
fn team_pass(app: &mut App, last: &mut Option<Instant>) {
    if last.is_none_or(|t| t.elapsed() >= TEAM_PASS) {
        *last = Some(Instant::now());
        let _ = crate::link::pass_if_linked(app);
    }
}

/// Waits for a teammate laptop's answer to the status question `envelope`, passing with the hub meanwhile.
fn status_answer(app: &mut App, envelope: &str, timeout: Duration) -> Result<Option<Message>> {
    let started = Instant::now();
    let mut last = None;
    loop {
        team_pass(app, &mut last);
        let found = app.read(|r, _| {
            let q = crate::store::EventQuery { kinds: vec![crate::domain::event::ty::MSG_SENT.to_string()], ..Default::default() };
            Ok(r.events(&q)?.iter().rev().take(200).find(|e| {
                e.data.get("team").and_then(|t| t.get("reply_to")).and_then(serde_json::Value::as_str) == Some(envelope)
            }).map(msg::incoming))
        })?;
        if found.is_some() || started.elapsed() >= timeout {
            return Ok(found);
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// Polls until `id` has a reply; the caller's run keeps its heartbeat meanwhile. A request to a teammate passes with
/// the hub while it waits, so their answer can arrive.
fn wait(app: &mut App, id: &str, timeout: Duration) -> Result<Message> {
    let started = Instant::now();
    let mut heartbeat = super::run::Heartbeat::start(app.clock.now());
    let mut last = None;
    let to_team = app.read(|r, _| Ok(msg::original(r, id).ok().is_some_and(|e| e.data.get("team_to").is_some())))?;
    loop {
        if to_team {
            team_pass(app, &mut last);
        }
        let has = app.read(|r, ctx| {
            let mut desks = desk::Memo::default();
            let orig = room::readable(r, ctx, id, &mut desks)?;
            Ok(!room::readable_replies(r, ctx, &orig, &mut desks)?.is_empty())
        })?;
        if has && let Some(m) = app.write(Source::Cli, |tx, ctx| room::take_reply(tx, ctx, id))? {
            return Ok(m);
        }
        if started.elapsed() >= timeout {
            return Err(timed_out(app, id, timeout));
        }
        heartbeat.beat(app)?;
        std::thread::sleep(POLL);
    }
}

/// A wait that ended with no reply. A `--near` question moves on to the next nearest live session first.
fn timed_out(app: &mut App, id: &str, timeout: Duration) -> Error {
    let secs = timeout.as_secs();
    match app.write(Source::Cli, |tx, ctx| near::route::outward(tx, ctx, id)) {
        Ok(Some(r)) => Error::new(
            ErrorCode::Timeout,
            format!(
                "no reply to {id} after {secs}s; asked the next nearest, {}, as {}: `loom room wait {}` waits for it",
                r.asked.to, r.asked.id, r.asked.id
            ),
        ),
        _ => Error::new(
            ErrorCode::Timeout,
            format!(
                "no reply to {id} after {secs}s; `loom room wait {id}` waits again, and the reply also reaches you \
                 after a tool call"
            ),
        ),
    }
}

fn member_line(m: &room::RoomMember, words: Option<&str>) -> String {
    let indent = if m.parent.is_some() { "  └ " } else { "" };
    let id = if m.parent.is_none() {
        format!(" ({})", m.session_id.chars().take(8).collect::<String>())
    } else {
        String::new()
    };
    let mut parts = vec![format!("{indent}{}{id} {}", m.handle, m.status)];
    if let Some(s) = m.since {
        parts[0].push_str(&format!(" since {s}"));
    }
    if m.is_orchestrator {
        parts.push("orchestrator".into());
    }
    if m.kind == "guest" {
        parts.push("guest (over HTTP)".into());
    }
    if !m.work.is_empty() {
        parts.push(m.work.join(", "));
    }
    if let Some(d) = &m.described {
        parts.push(format!("on: {}", d.replace('\n', " ")));
    }
    match (words, &m.running, &m.doing) {
        (Some(w), _, _) if !w.is_empty() => parts.push(w.to_string()),
        (_, Some(r), _) => parts.push(format!("running since {}: {}", r.since, r.command)),
        (_, None, Some(d)) => parts.push(format!("last: {d}")),
        _ => {}
    }
    if !m.waiting_on.is_empty() {
        parts.push(format!("waiting on: {}", m.waiting_on.join("; ")));
    }
    if !m.owes.is_empty() {
        parts.push(format!("owes: {}", m.owes.join("; ")));
    }
    if m.unread > 0 {
        parts.push(format!("{} unread", m.unread));
    }
    parts.join(" · ")
}

fn advance(app: &mut App, id: &str, to: request::Status, text: Option<String>) -> Result<Out> {
    let s = app.write(Source::Cli, |tx, ctx| request::advance(tx, ctx, id, to, text.as_deref()))?;
    let line = format!("{id} is {} (told its asker as {})", to.as_str(), s.id);
    Out::new(&s, line)
}

fn request_line(q: &request::Request) -> String {
    let by = q.by.map(|b| format!(", reply by {b}")).unwrap_or_default();
    let cov = q.covered_by.as_ref().map(|d| format!(", covered by {d}")).unwrap_or_default();
    format!("{} [{}] {} → {}{by}{cov}: {}", q.id, q.status.as_str(), q.from, q.to, q.text)
}

fn inbox_text(i: &request::RoomInbox) -> String {
    let mut lines = vec![format!("loom room inbox for \"{}\"", i.me)];
    let section = |lines: &mut Vec<String>, head: &str, rows: Vec<String>, none: &str| {
        lines.push(format!("{head}:"));
        if rows.is_empty() {
            lines.push(format!("  {none}"));
        }
        lines.extend(rows.into_iter().map(|r| format!("  {r}")));
    };
    section(&mut lines, "Unread", catch_up_lines(&team_chat::summarize(&i.unread)), "nothing unread");
    section(
        &mut lines,
        "Requests to you (answer with `loom room reply --to M-n`, or accept, running, done)",
        i.owes.iter().map(request_line).collect(),
        "none open",
    );
    section(
        &mut lines,
        "Your requests (cancel or reroute them with `loom room cancel|reroute M-n`)",
        i.asked.iter().map(request_line).collect(),
        "none open",
    );
    section(
        &mut lines,
        "Your questions to the owner waiting too long (put them to the owner again)",
        i.stuck.iter().map(|s| format!("{} waiting {}: {}", s.id, s.waiting, s.what)).collect(),
        "none",
    );
    lines.join("\n")
}

fn message_line(m: &Message) -> String {
    let from = m.from_name.clone().unwrap_or_else(|| m.from_actor.clone());
    let re = m.reply_to.as_ref().map(|r| format!(" re {r}")).unwrap_or_default();
    format!("{} {} {} {from} → {}{re}: {}", m.id, m.at, m.kind.as_str(), m.to, m.text)
}

pub(super) fn store_file(app: &App, path: &std::path::Path) -> Result<artefact::Stored> {
    let content = std::fs::read(path).map_err(|e| Error::usage(format!("cannot read {}: {e}", path.display())))?;
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    artefact::store(&artefact::dir(app.db.path()), name, &content)
}

fn pin_line(p: &pin::Pin) -> String {
    let on = p.work.as_ref().map(|w| format!(" on {w}")).unwrap_or_default();
    format!("{} [{}{on}] {} ({}, {})", p.id, p.kind.as_str(), p.text, p.by_handle.as_deref().unwrap_or(&p.by), p.at)
}

fn artefact_line(a: &artefact::Artefact) -> String {
    let mut s = format!("{} {} ({}, {} bytes)", a.id, a.name, a.stored.mime, a.stored.bytes);
    if let Some(w) = &a.work {
        s.push_str(&format!(" on {w}"));
    }
    if let Some(m) = &a.msg {
        s.push_str(&format!(" with {m}"));
    }
    if a.stored.withheld > 0 {
        s.push_str(&format!("; {} line(s) withheld as credential-like", a.stored.withheld));
    }
    s.push_str(&format!("; `loom room artefact {}` copies it out", a.id));
    s
}

fn supervisor_line(s: &room::Supervisor) -> String {
    let until = s.until.map(|u| format!(" until {u}")).unwrap_or_default();
    format!(
        "\"{}\" supervises since {}{until} (set by {}): owner questions also go to it; gates stay the owner's",
        s.handle, s.since, s.by
    )
}

fn near_text(n: &near::view::Near) -> String {
    if n.desks.is_empty() {
        return "Nobody sits in the room.".into();
    }
    let mut lines: Vec<String> = n
        .desks
        .iter()
        .map(|d| {
            let pin = if d.desk.pinned { ", pinned" } else { "" };
            let first: Vec<&str> = d.hears_first.iter().take(3).map(String::as_str).collect();
            format!("{} at ({:.1}, {:.1}){pin}; hears first: {}", d.handle, d.desk.x, d.desk.z, first.join(", "))
        })
        .collect();
    for p in &n.pairs {
        let s = &p.sources;
        let parts: Vec<String> = [
            ("requests", s.requests),
            ("messages", s.messages),
            ("items", s.items),
            ("files", s.files),
            ("overlaps", s.overlaps),
            ("repos", s.repos),
        ]
        .iter()
        .filter(|(_, v)| *v > 0.0)
        .map(|(k, v)| format!("{k} {v:.2}"))
        .collect();
        lines.push(format!("{}–{} w {:.2} ({})", p.a, p.b, p.w, parts.join(", ")));
    }
    lines.join("\n")
}

/// `x,z` in metres.
fn point(at: &str) -> Result<(f64, f64)> {
    let bad = || Error::usage(format!("--at takes x,z in metres, like 6.6,0 (`loom room desk spots`), not {at:?}"));
    let (x, z) = at.split_once(',').ok_or_else(bad)?;
    Ok((x.trim().parse().map_err(|_| bad())?, z.trim().parse().map_err(|_| bad())?))
}

fn desk_cmd(app: &mut App, cmd: DeskCmd) -> Result<Out> {
    match cmd {
        DeskCmd::Spots => {
            let spots = app.read(near::view::spots)?;
            let text = spots
                .iter()
                .map(|s| {
                    let who = s.taken_by.as_deref().map(|h| format!(" {h}")).unwrap_or_default();
                    format!("({:.1}, {:.1}){who}", s.x, s.z)
                })
                .collect::<Vec<_>>()
                .join("\n");
            Out::new(&spots, text)
        }
        DeskCmd::Pin { session, at } => {
            let (x, z) = point(&at)?;
            let p = app.write(Source::Cli, |tx, ctx| near::pin(tx, ctx, &session, x, z))?;
            let swap = p.swapped.as_ref().map(|s| format!("; {} moved to its old place", s.handle)).unwrap_or_default();
            let text = format!("{}'s desk is pinned at ({:.1}, {:.1}){swap}", p.handle, p.desk.x, p.desk.z);
            Out::new(&p, text)
        }
        DeskCmd::Unpin { session } => {
            let d = app.write(Source::Cli, |tx, ctx| near::unpin(tx, ctx, &session))?;
            Out::new(&d, format!("{session}'s desk is loom's to place again"))
        }
        DeskCmd::Hold { for_ } => {
            let span = parse_duration(&for_)?;
            let until = app.write(Source::Cli, |tx, ctx| near::hold(tx, ctx, span))?;
            Out::new(&json!({"until": until}), format!("loom moves no desk until {until}"))
        }
    }
}

pub fn run(app: &mut App, cmd: RoomCmd) -> Result<Out> {
    match cmd {
        RoomCmd::Now => {
            let now = app.read(room_now::now)?;
            let text = now_text(&now);
            Out::new(&now, text)
        }
        RoomCmd::Who { all } => {
            let room = app.read(near::view::map)?;
            let now = app.clock.now();
            let gone = |m: &room::RoomMember| m.gone(now);
            let parent =
                room.members.iter().find(|m| room.me.as_ref() == Some(&m.handle)).and_then(|m| m.parent.clone());
            let header = match (&room.me, parent) {
                (Some(me), Some(p)) => format!(
                    "loom room: you are \"{me}\"; your parent is \"{p}\" (no --to reaches it); {} member(s) here",
                    room.members.len()
                ),
                (Some(me), None) => format!("loom room: you are \"{me}\"; {} member(s) here", room.members.len()),
                (None, _) => format!("loom room: {} member(s) here", room.members.len()),
            };
            let mut lines = vec![format!("{header}. Sessions are peers, with their subagents beneath them.")];
            if let Some(s) = &room.supervisor {
                lines.push(supervisor_line(s));
            }
            let words = |m: &room::RoomMember| m.action.clone();
            let hidden: Vec<&room::RoomMember> = room.members.iter().filter(|m| !all && gone(m)).collect();
            lines.extend(
                room.members
                    .iter()
                    .filter(|m| all || !gone(m))
                    .map(|m| member_line(m, words(m).as_deref())),
            );
            let owner = app.cfg.me.name.clone().unwrap_or_else(|| app.cfg.me.id.clone());
            let quiet: Vec<(String, String, usize)> =
                hidden.iter().map(|m| (m.handle.clone(), cards::ago(now, m.last_seen_at), m.unread)).collect();
            lines.extend(quiet_lines(&owner, &quiet));
            lines.extend(room.teammates.iter().map(|session| format!("{} · {}", session.address, session.status)));
            Out::new(&room, lines.join("\n"))
        }
        RoomCmd::Channels => {
            let list = app.read(channel::channels)?;
            let lines: Vec<String> = list
                .iter()
                .map(|c| {
                    let unread = if c.unread > 0 { format!(" · {} unread", c.unread) } else { String::new() };
                    let open = if c.open > 0 { format!(" · {} open", c.open) } else { String::new() };
                    format!("{}  {} · {} message(s){unread}{open}", c.id, c.label, c.messages)
                })
                .collect();
            Out::new(&list, lines.join("\n"))
        }
        RoomCmd::Stream { channel: id, before } => {
            let page = app.read(|r, ctx| channel::stream(r, ctx, &id, before, !ctx.is_human()))?;
            let mut lines: Vec<String> = page
                .posts
                .iter()
                .map(|p| {
                    let thread = if p.replies > 0 { format!(" ({} replies)", p.replies) } else { String::new() };
                    format!("{}{thread}", message_line(&p.message))
                })
                .collect();
            if lines.is_empty() {
                lines.push(format!("No messages in {id}."));
            }
            if let Some(b) = page.before {
                lines.push(format!("older: `loom room stream {id} --before {b}`"));
            }
            Out::new(&page, lines.join("\n"))
        }
        RoomCmd::Say { to, text, work, attach, confirm_public: confirmed } => {
            confirm_public(app, confirmed)?;
            let stored = match &attach {
                Some(path) => Some(store_file(app, path)?),
                None => None,
            };
            let (s, a) = app.write(Source::Cli, |tx, ctx| {
                let s = msg::post(tx, ctx, &Post { to, text, work: work.clone(), confirm_public: confirmed, ..Default::default() })?;
                let a = match (&stored, &attach) {
                    (Some(st), Some(path)) => {
                        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
                        Some(artefact::record(
                            tx,
                            ctx,
                            name,
                            st,
                            &artefact::On { work: work.as_deref(), msg: Some(&s.id), decision: None, desk: None },
                            None,
                        )?)
                    }
                    _ => None,
                };
                Ok((s, a))
            })?;
            sync_send(app, &s);
            let line = sent_line(&s);
            match &a {
                Some(a) => Out::new(&json!({"sent": s, "artefact": a}), format!("{line}\n{}", artefact_line(a))),
                None => Out::new(&s, line),
            }
        }
        RoomCmd::Ask { to, near, about, text, work, by: deadline, wait: wait_arg, timeout, covered_by, confirm_public: confirmed } => {
            confirm_public(app, confirmed)?;
            let (text, block, timeout) = ask_wait(text, wait_arg, &timeout)?;
            let near = near || to.as_deref().is_some_and(|t| t.eq_ignore_ascii_case("near"));
            let (s, routed) = app.write(Source::Cli, |tx, ctx| {
                let by = by(deadline.as_deref(), ctx.now)?;
                let routed = about.as_deref().map(|id| msg::about(&*tx, ctx, id)).transpose()?;
                let (to, detail) = if near {
                    (Some(near::route::nearest_for(&*tx, ctx)?.session_id), Some(json!({"near": true})))
                } else {
                    (routed.as_ref().map(|a| a.to.clone()).or(to), None)
                };
                let work = work.or_else(|| about.as_ref().filter(|id| !id.to_uppercase().starts_with("D-")).cloned());
                let p = Post { kind: Kind::Request, to, text, work, by, covered_by, detail, confirm_public: confirmed, ..Default::default() };
                Ok((msg::post(tx, ctx, &p)?, routed))
            })?;
            sync_send(app, &s);
            let via = routed.as_ref().map(|a| {
                let handoff = a.handoff.as_deref().map(|h| format!("\nits handoff: {h}")).unwrap_or_default();
                format!(" (to {}: {}){handoff}", a.to, a.why)
            });
            let via = via.unwrap_or_default();
            if !block {
                let line = format!("{}{via}; `loom room wait {}` blocks for the reply", sent_line(&s), s.id);
                return Out::new(&s, line);
            }
            let reply = wait(app, &s.id, timeout)?;
            let line = msg::line(&reply);
            Out::new(&json!({"asked": s, "reply": reply}), line)
        }
        RoomCmd::Near => {
            let n = app.read(near::view::near)?;
            let text = near_text(&n);
            Out::new(&n, text)
        }
        RoomCmd::Desk(cmd) => desk_cmd(app, cmd),
        RoomCmd::Accept { id, text } => advance(app, &id, request::Status::Accepted, text),
        RoomCmd::Running { id, text } => advance(app, &id, request::Status::Running, text),
        RoomCmd::Done { id, text } => advance(app, &id, request::Status::Done, text),
        RoomCmd::Cancel { id, why } => {
            let s = app.write(Source::Cli, |tx, ctx| request::cancel(tx, ctx, &id, why.as_deref()))?;
            let line = match (s.recipients.is_empty(), &s.note) {
                (_, Some(n)) if s.recipients.is_empty() => format!("{id} cancelled; {n}"),
                (true, None) => format!("{id} cancelled; nobody had it yet"),
                _ => format!("{id} cancelled; told: {}", s.recipients.join(", ")),
            };
            Out::new(&s, line)
        }
        RoomCmd::Reroute { id, to, why } => {
            let r = app.write(Source::Cli, |tx, ctx| request::reroute(tx, ctx, &id, &to, why.as_deref()))?;
            let line = format!("{id} cancelled and sent again as {}\n{}", r.asked.id, sent_line(&r.asked));
            Out::new(&r, line)
        }
        RoomCmd::Inbox => {
            let i = app.read(|r, ctx| request::inbox(r, ctx))?;
            let text = inbox_text(&i);
            Out::new(&i, text)
        }
        RoomCmd::CatchUp => {
            let summary = app.read(team_chat::catch_up)?;
            let text = if summary.messages == 0 { "No unread messages.".into() } else { catch_up_lines(&summary).join("\n") };
            Out::new(&summary, text)
        }
        RoomCmd::Reply { to, text, confirm_public: confirmed } => {
            confirm_public(app, confirmed)?;
            let s = post(app, Post { kind: Kind::Reply, reply_to: Some(to), text, confirm_public: confirmed, ..Default::default() })?;
            sync_send(app, &s);
            let line = sent_line(&s);
            Out::new(&s, line)
        }
        RoomCmd::Handoff { to, work, branches, prs, ledger, text } => {
            let detail = serde_json::to_value(HandoffDetail { branches, prs, ledger, ..Default::default() })?;
            let s = post(
                app,
                Post {
                    kind: Kind::Handoff,
                    to: Some(to),
                    text,
                    work: Some(work),
                    detail: Some(detail),
                    ..Default::default()
                },
            )?;
            let line = format!("{}; its claims move when the receiver runs `loom room ack {}`", sent_line(&s), s.id);
            Out::new(&s, line)
        }
        RoomCmd::Ack { id, text } => {
            let a = app.write(Source::Cli, |tx, ctx| room::ack(tx, ctx, &id, text.as_deref()))?;
            let mut line = sent_line(&a.sent);
            if let Some(t) = &a.transfer {
                line.push_str(&format!("; moved {} claim(s) to this session", t.moved.len()));
                for k in &t.kept {
                    line.push_str(&format!(
                        "\n  kept: {} {} is held by live session {}",
                        k.claim.kind.as_str(),
                        k.claim.target,
                        k.session_name.clone().unwrap_or_else(|| k.claim.session_id.clone())
                    ));
                }
            }
            Out::new(&a, line)
        }
        RoomCmd::Wait { id, timeout } => {
            let reply = wait(app, &id, parse_duration(&timeout)?)?;
            let line = msg::line(&reply);
            Out::new(&reply, line)
        }
        RoomCmd::Read { ids } => {
            let (list, more) = app.write(Source::Cli, |tx, ctx| {
                let me = msg::me(&*tx, ctx)?.ok_or_else(|| Error::usage("read from inside a session"))?;
                let mut more = 0;
                let list: Vec<Message> = if ids.is_empty() {
                    msg::deliver_pending(tx, ctx, &me.session)?;
                    let unread = msg::list_for(&*tx, ctx.now, &me, false)?;
                    let mut unread = near::route::in_order(&*tx, ctx, &me, unread);
                    let shown = msg::within(READ_BYTES, unread.iter().map(|m| msg::line(m).len()));
                    more = unread.len() - shown;
                    unread.truncate(shown);
                    unread
                } else {
                    let all = msg::list_for(&*tx, ctx.now, &me, true)?;
                    let mut picked: Vec<Message> = all.into_iter().filter(|m| ids.contains(&m.id)).collect();
                    let mut desks = desk::Memo::default();
                    for id in &ids {
                        if !picked.iter().any(|m| &m.id == id) {
                            picked.push(msg::outgoing(&room::readable(&*tx, ctx, id, &mut desks)?));
                        }
                    }
                    picked
                };
                msg::mark_seen(tx, ctx, &me, &list.iter().map(|m| m.id.clone()).collect::<Vec<_>>())?;
                Ok((list, more))
            })?;
            if list.is_empty() && ids.is_empty() {
                let seen = app.read(|r, ctx| match msg::me(r, ctx)? {
                    Some(me) => msg::recently_seen(r, ctx.now, &me),
                    None => Ok(Vec::new()),
                })?;
                let text = if seen.is_empty() {
                    "No unread messages.".to_string()
                } else {
                    let mut t = vec![format!(
                        "No unread messages. Already put in your context in the last {} min (by a hook after a tool \
                         call or with your prompt):",
                        msg::RECENT.as_secs() / 60
                    )];
                    t.extend(seen.iter().map(msg::line));
                    t.join("\n")
                };
                return Out::new(&seen, text);
            }
            let mut lines: Vec<String> = list.iter().map(msg::line).collect();
            if more > 0 {
                lines.push(format!("+{more} more, still unread: run `loom room read` again"));
            }
            Out::new(&list, lines.join("\n"))
        }
        RoomCmd::Show { id } => {
            let v = app.read(|r, ctx| room::show(r, ctx, &id))?;
            let mut lines = vec![message_line(&v.message)];
            for rc in &v.receipts {
                let seen = rc.seen_at.map(|s| format!("seen {s}")).unwrap_or_else(|| "not seen yet".into());
                lines.push(format!("  {} delivered {} · {seen}", rc.to, rc.delivered_at));
            }
            for d in &v.team {
                let at = d.at.map(|a| format!(" {a}")).unwrap_or_default();
                let session = d.session.as_deref().map(|s| format!(" ({s})")).unwrap_or_default();
                lines.push(format!("  {} on a teammate's laptop: {}{at}{session}", d.to, d.state));
            }
            lines.extend(v.replies.iter().map(|m| format!("  ↳ {}", message_line(m))));
            Out::new(&v, lines.join("\n"))
        }
        RoomCmd::Thread { work } => {
            if let Ok(shared) = work.parse() {
                let list = app.read(|r, ctx| team_chat::thread(r, ctx, shared))?;
                let text = if list.is_empty() { format!("No messages about {work}.") } else { list.iter().map(message_line).collect::<Vec<_>>().join("\n") };
                return Out::new(&list, text);
            }
            let (list, pins, files) = app.read(|r, ctx| {
                let id = crate::domain::ops::need_work(r, &work)?.id;
                Ok((room::thread(r, ctx, &id)?, pin::list(r, Some(&id), false)?, artefact::list(r, Some(&id))?))
            })?;
            let mut lines: Vec<String> = pins.iter().map(pin_line).collect();
            lines.extend(files.iter().map(artefact_line));
            if list.is_empty() {
                lines.push(format!("No messages about {work}."));
            }
            lines.extend(list.iter().map(message_line));
            Out::new(&list, lines.join("\n"))
        }
        RoomCmd::Search { text, work, limit } => {
            let found =
                app.read(|r, ctx| room::search(r, ctx, &text, work.as_deref(), limit.min(room::SEARCH_LIMIT)))?;
            let mut lines: Vec<String> = found.pins.iter().map(pin_line).collect();
            lines.extend(found.artefacts.iter().map(artefact_line));
            lines.extend(found.messages.iter().map(message_line));
            if lines.is_empty() {
                lines.push(format!("Nothing in the room mentions {text:?}."));
            }
            Out::new(&found, lines.join("\n"))
        }
        RoomCmd::Pin { text, kind: PinKind::Rule, work: None } => {
            let n = crate::domain::ops::rule::NewRule {
                text: text.clone(),
                source: text,
                scope: "all".into(),
                ..Default::default()
            };
            let r = app.write(Source::Cli, |tx, ctx| crate::domain::ops::rule::add(tx, ctx, &n))?;
            let line = format!("owner rules are rules now: recorded {}", crate::domain::ops::rule::line(&r));
            Out::new(&r, line)
        }
        RoomCmd::Pin { text, kind, work } => {
            let p = app.write(Source::Cli, |tx, ctx| pin::add(tx, ctx, kind, &text, work.as_deref()))?;
            let line = format!("pinned {}", pin_line(&p));
            Out::new(&p, line)
        }
        RoomCmd::Unpin { id, why } => {
            let p = app.write(Source::Cli, |tx, ctx| pin::remove(tx, ctx, &id, why.as_deref()))?;
            let line = format!("unpinned {}", pin_line(&p));
            Out::new(&p, line)
        }
        RoomCmd::Pins { work } => {
            let pins = app.read(|r, _| {
                Ok(match &work {
                    Some(w) => pin::list(r, Some(&crate::domain::ops::need_work(r, w)?.id), true)?,
                    None => pin::list(r, None, true)?.into_iter().filter(|p| p.work.is_none()).collect(),
                })
            })?;
            let text = if pins.is_empty() {
                "No pins. Pin with `loom room pin \"...\" --kind rule|credentials|release-owner|frozen-branch`.".into()
            } else {
                pins.iter().map(pin_line).collect::<Vec<_>>().join("\n")
            };
            Out::new(&pins, text)
        }
        RoomCmd::Attach { file, to: Some(to), note, .. } => {
            let addr = crate::domain::ops::team::teammate(&app.cfg, &to)
                .ok_or_else(|| Error::usage(format!("{to:?} is not a [team] member (person or person/session)")))?;
            let content =
                std::fs::read(&file).map_err(|e| Error::usage(format!("cannot read {}: {e}", file.display())))?;
            let name = file.file_name().and_then(|n| n.to_str()).unwrap_or("file").to_string();
            let a = crate::link::attach::send(app, Source::Cli, &addr, &name, &content, note.as_deref())?;
            let withheld = match a.withheld {
                0 => String::new(),
                n => format!("; {n} line(s) that looked like a credential were withheld"),
            };
            let line = format!(
                "{} ({} bytes) sealed for {} on {} laptop(s); it reaches them on their next link pass{withheld}",
                a.name, a.bytes, a.to, a.laptops
            );
            Out::new(&a, line)
        }
        RoomCmd::Attach { file, work, msg: message, note, to: None } => {
            let stored = store_file(app, &file)?;
            let name = file.file_name().and_then(|n| n.to_str()).unwrap_or("file").to_string();
            let a = app.write(Source::Cli, |tx, ctx| {
                let on = artefact::On { work: work.as_deref(), msg: message.as_deref(), decision: None, desk: None };
                artefact::record(tx, ctx, &name, &stored, &on, note.as_deref())
            })?;
            let line = artefact_line(&a);
            Out::new(&a, line)
        }
        RoomCmd::Artefact { id, out } => {
            let a = app.read(|r, _| artefact::get(r, &id))?;
            let from = artefact::file(&artefact::dir(app.db.path()), &a.stored);
            let to = crate::link::attach::copy_out(&a, &from, out)?;
            let line = format!("{} copied to {}", a.id, to.display());
            Out::new(&json!({"artefact": a, "path": to.display().to_string()}), line)
        }
        RoomCmd::Artefacts { work } => {
            let list = app.read(|r, _| artefact::list(r, work.as_deref()))?;
            let text = if list.is_empty() {
                "No artefacts.".to_string()
            } else {
                list.iter().map(artefact_line).collect::<Vec<_>>().join("\n")
            };
            Out::new(&list, text)
        }
        RoomCmd::Supervisor { session, until, why, clear } => {
            if clear {
                let was = app.write(Source::Cli, |tx, ctx| room::clear_supervisor(tx, ctx))?;
                let line = match &was {
                    Some(s) => format!("\"{}\" no longer supervises; owner questions go to the owner only", s.handle),
                    None => "No supervisor was set.".to_string(),
                };
                return Out::new(&was, line);
            }
            let Some(session) = session else {
                let sup = app.read(|r, ctx| room::supervisor(r, ctx.now))?;
                let line = match &sup {
                    Some(s) => supervisor_line(s),
                    None => {
                        "No supervisor: owner questions go to the owner. Set one with `loom room supervisor <session> \
                             [--until 8h]`."
                            .to_string()
                    }
                };
                return Out::new(&sup, line);
            };
            let sup = app.write(Source::Cli, |tx, ctx| {
                let until = by(until.as_deref(), ctx.now)?;
                room::set_supervisor(tx, ctx, &session, until, why.as_deref())
            })?;
            let line = supervisor_line(&sup);
            Out::new(&sup, line)
        }
        RoomCmd::Guest(cmd) => guest(app, cmd),
        RoomCmd::Team(cmd) => team_cmd(app, cmd),
        RoomCmd::File(cmd) => sealed_file(app, cmd),
        RoomCmd::Secret(SecretArgs { cmd: Some(cmd), .. }) => sealed_secret(app, cmd),
        RoomCmd::Secret(SecretArgs { cmd: None, for_session, what, why, work }) => {
            let (Some(for_session), Some(what)) = (for_session, what) else {
                return Err(Error::usage(
                    "`loom room secret --for <session> \"<what it is>\"` asks you to paste one into a session; \
                     `loom room secret send --to <teammate> \"<label>\"` sends one to a teammate",
                ));
            };
            let (d, s) = app.write(Source::Cli, |tx, ctx| {
                room::secret(tx, ctx, &for_session, &what, why.as_deref(), work.as_deref())
            })?;
            let line =
                format!("{}: the owner is asked to paste it into {} ({}); {}", d.id, s.to, d.what, sent_line(&s));
            Out::new(&json!({"decision": d, "sent": s}), line)
        }
    }
}

/// Sessions quiet for over a day, one line each with what piled up, and the person who closes them (they
/// were only counted while 199 messages piled up unread).
fn quiet_lines(owner: &str, quiet: &[(String, String, usize)]) -> Vec<String> {
    if quiet.is_empty() {
        return Vec::new();
    }
    let mut out = vec![format!(
        "Quiet for over a day ({owner} closes them: exit each in its terminal, its end hook leaves the room; `loom \
         room who --all` shows them in full):"
    )];
    out.extend(quiet.iter().map(|(handle, ago, unread)| format!("  {handle} · last seen {ago} · {unread} unread")));
    out
}

/// `room now` in plain text: the summary, then each outcome with a line per lane.
fn now_text(now: &RoomNow) -> String {
    let mut out = vec![now.summary.clone()];
    for o in &now.outcomes {
        out.push(format!("{} {}", o.work, o.title));
        for l in &o.lanes {
            let files = match l.files.len() {
                0 => String::new(),
                n => format!(" · {n} file{}", if n == 1 { "" } else { "s" }),
            };
            let waits: Vec<&str> = l.waits.iter().map(|w| w.id.as_str()).collect();
            let waits = if waits.is_empty() { String::new() } else { format!(" · {}", waits.join(", ")) };
            out.push(format!("  {}: {}{files}{waits}", l.holder, l.line));
        }
    }
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::{ask_wait, quiet_lines};

    #[test]
    fn quiet_sessions_are_listed_with_who_closes_them() {
        let quiet =
            vec![("Mika".to_string(), "13 d ago".to_string(), 110), ("f8e89fdc".into(), "13 d ago".into(), 89)];
        let lines = quiet_lines("Ana", &quiet);
        assert!(lines[0].starts_with("Quiet for over a day (Ana closes them"), "{lines:?}");
        assert_eq!(
            &lines[1..],
            &["  Mika · last seen 13 d ago · 110 unread", "  f8e89fdc · last seen 13 d ago · 89 unread"]
        );
        assert!(quiet_lines("Ana", &[]).is_empty());
    }
    use std::time::Duration;

    /// `room ask --wait 10m` waits ten minutes; a bare --wait still takes --timeout.
    #[test]
    fn wait_takes_a_duration_or_stands_alone() {
        let some = |s: &str| Some(s.to_string());
        let (text, block, t) = ask_wait(some("ok?"), some("10m"), "5m").unwrap();
        assert_eq!((text.as_str(), block, t), ("ok?", true, Duration::from_secs(600)));
        let (text, block, t) = ask_wait(some("ok?"), some(""), "5m").unwrap();
        assert_eq!((text.as_str(), block, t), ("ok?", true, Duration::from_secs(300)));
        let (text, block, _) = ask_wait(None, some("ok?"), "5m").unwrap();
        assert_eq!((text.as_str(), block), ("ok?", true), "a bare --wait before the text");
        let (_, block, _) = ask_wait(some("ok?"), None, "5m").unwrap();
        assert!(!block);
        assert_eq!(ask_wait(some("ok?"), some("soon"), "5m").unwrap_err().exit, 2);
        assert_eq!(ask_wait(None, None, "5m").unwrap_err().exit, 2);
    }
}

