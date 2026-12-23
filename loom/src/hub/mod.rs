//! `loom hub`: the team layer's server, the same binary in another mode with its own database. Laptops
//! stay the source of truth: the hub holds only the shared copies they send (team room envelopes, summarised facts)
//! and the shared board people plan on, so it can be rebuilt from the laptops. Laptops and the desktop app use
//! revocable tokens the hub admin makes (`loom hub token new`); the hub keeps only their hash.

pub mod api;
pub mod board;
pub mod cards;
pub mod charts;
pub mod desktop;
pub mod http;
pub mod insights;
pub mod jira;
pub mod model;
pub mod sealed;
pub mod story;
pub mod team;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use axum::Router;
use axum::routing::{get, post};
use clap::Subcommand;
use serde_json::json;

use crate::cli::app::Out;
use crate::clock::{Clock, Ts};
use crate::error::{Error, Result};
use crate::store::hub::{HubStore, SqliteHub};
use model::*;

/// Every laptop token starts with this, so a leaked one is easy to spot and a scanner can match it.
pub const TOKEN_PREFIX: &str = "lhub_";
/// The fact kinds the hub keeps; anything else is refused whatever a laptop sends.
pub const FACT_KINDS: [&str; 19] = [
    board::ITEM_STAGE,
    board::ITEM_LEFT,
    cards::PR_OPENED,
    insights::PR_MERGED,
    cards::PR_CLOSED,
    cards::PR_REVIEWED,
    cards::PR_CI,
    "deploy.qa",
    cards::RELEASE_PROD,
    board::DECISION_ASKED,
    board::DECISION_ANSWERED,
    insights::MISTAKE,
    insights::USAGE,
    insights::FLAKE,
    cards::SNAP_CARD,
    cards::SNAP_PERSON,
    cards::SNAP_CI,
    cards::SNAP_USAGE,
    cards::RED_AFTER_MERGE,
];

#[derive(Clone, Debug)]
pub struct HubConfig {
    /// The outcome id prefix on every board: `TEAM-12`.
    pub prefix: String,
}

pub struct HubState {
    pub db: Arc<dyn HubStore>,
    pub cfg: HubConfig,
    pub clock: Box<dyn Clock + Send + Sync>,
}

impl HubState {
    pub fn now(&self) -> Ts {
        self.clock.now()
    }

    /// A card asked for a Jira story: the server's sync runs now.
    pub fn wake_jira(&self) {
        jira::wake();
    }
}

pub fn router(state: Arc<HubState>) -> Router {
    Router::new()
        .route("/healthz", get(api::health))
        .route("/hub/v1/whoami", get(api::whoami))
        .route("/hub/v1/envelopes", post(api::send).get(api::pull))
        .route("/hub/v1/facts", post(api::facts))
        .route("/hub/v1/outcomes", get(api::my_outcomes))
        // Laptops older than the shared board read the commitment board here, in its own shape.
        .route("/hub/v1/cards", get(api::laptop_cards))
        .route("/hub/v1/items", get(desktop::list).post(desktop::create))
        .route("/hub/v1/items/order", post(desktop::order))
        .route("/hub/v1/items/jira", post(desktop::jira))
        .route("/hub/v1/items/edit", post(desktop::edit))
        .route("/hub/v1/items/archive", post(desktop::archive))
        .route("/hub/v1/items/{id}/comments", post(desktop::comment))
        .route("/hub/v1/parts", post(desktop::parts))
        .route("/hub/v1/presence", post(desktop::presence))
        .route("/hub/v1/events", get(desktop::events))
        .route("/hub/v1/socket", get(desktop::socket))
        .route("/hub/v1/reservations", post(api::reserve).delete(api::release))
        .route("/hub/v1/key", axum::routing::put(sealed::put_key))
        .route("/hub/v1/keys/{person}", get(sealed::keys))
        .route(
            "/hub/v1/sealed",
            post(sealed::send).get(sealed::waiting).layer(axum::extract::DefaultBodyLimit::max(sealed::BODY_MAX)),
        )
        .route("/hub/v1/sealed/{id}/take", post(sealed::take))
        .route("/hub/v1/sealed/{id}", axum::routing::delete(sealed::withdraw))
        .route("/hub/v1/team", post(team::exchange))
        .route("/hub/v1/outcomes/{id}/split", post(api::laptop_split))
        .route("/hub/v1/overview", get(api::overview))
        .route("/hub/v1/people", get(api::people))
        .route("/hub/v1/charts", get(api::charts))
        .route("/hub/v1/insights", get(api::team_insights))
        .route("/hub/v1/report", get(api::daily))
        .route("/hub/open/{id}", get(desktop::open))
        .with_state(state)
}

/// Random hex from the system's generator.
pub fn random(bytes: usize) -> Result<String> {
    crate::server::random_hex(bytes)
}

/// A new laptop token for `person`: the row (hash only) and the token, shown once.
pub fn issue_token(db: &dyn HubStore, person: &str, name: &str, now: Ts) -> Result<(LaptopToken, String)> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 80 {
        return Err(Error::usage("a laptop token needs a name of up to 80 characters"));
    }
    if db.person(person)?.is_none() {
        return Err(Error::usage(format!("no person {person} on this hub: `loom hub person add`")));
    }
    let raw = format!("{TOKEN_PREFIX}{}", random(32)?);
    let row = LaptopToken {
        id: format!("LT-{}", crate::domain::ops::new_id(now)),
        person_id: person.to_string(),
        name: name.to_string(),
        hash: http::sha256_hex(&raw),
        created_at: now,
        last_used_at: None,
        revoked_at: None,
    };
    db.insert_token(&row)?;
    Ok((row, raw))
}

fn person_id_ok(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
}

pub fn create_outcome(
    db: &dyn HubStore,
    prefix: &str,
    by: &str,
    title: &str,
    repo: Option<String>,
    assignee: Option<String>,
    now: Ts,
) -> Result<Outcome> {
    let mut made =
        new_outcomes(db, prefix, by, vec![NewOutcome { title: title.into(), repo, assignee, jira_key: None }], now)?;
    Ok(made.remove(0))
}

/// What a new outcome starts with.
pub(crate) struct NewOutcome {
    pub title: String,
    pub repo: Option<String>,
    pub assignee: Option<String>,
    /// The Jira story it starts linked to.
    pub jira_key: Option<String>,
}

/// New outcomes, numbered in order and written in one transaction: all of them, or none when one's Jira story is
/// another outcome's.
pub(crate) fn new_outcomes(
    db: &dyn HubStore,
    prefix: &str,
    by: &str,
    new: Vec<NewOutcome>,
    now: Ts,
) -> Result<Vec<Outcome>> {
    let outcomes = draft_outcomes(db, prefix, by, new, now)?;
    db.insert_outcomes(&outcomes)?;
    Ok(outcomes)
}

/// New outcomes, checked and numbered in order, not written yet.
pub(crate) fn draft_outcomes(
    db: &dyn HubStore,
    prefix: &str,
    by: &str,
    new: Vec<NewOutcome>,
    now: Ts,
) -> Result<Vec<Outcome>> {
    let first = db.max_outcome_num()? + 1;
    let mut outcomes = Vec::with_capacity(new.len());
    for (num, n) in (first..).zip(new) {
        let title = n.title.trim();
        if title.is_empty() || title.chars().count() > 300 {
            return Err(Error::usage("an outcome needs a title of up to 300 characters"));
        }
        if let Some(a) = &n.assignee
            && db.person(a)?.is_none()
        {
            return Err(Error::usage(format!("no person {a} on this hub")));
        }
        outcomes.push(Outcome {
            id: format!("{prefix}-{num}"),
            num,
            title: title.to_string(),
            repo: n.repo.filter(|r| !r.trim().is_empty()),
            assigned_at: n.assignee.as_ref().map(|_| now),
            assignee_id: n.assignee,
            created_by: by.to_string(),
            created_at: now,
            jira_status: n.jira_key.as_ref().map(|_| String::new()),
            jira_key: n.jira_key,
            closed_at: None,
            ended: None,
            end_reason: None,
            ended_by: None,
            card: None,
        });
    }
    Ok(outcomes)
}

pub fn assign_outcome(db: &dyn HubStore, id: &str, assignee: Option<String>, now: Ts) -> Result<Outcome> {
    let mut o = db.outcome(id)?.ok_or_else(|| Error::usage(format!("no outcome {id}")))?;
    if let Some(a) = &assignee
        && db.person(a)?.is_none()
    {
        return Err(Error::usage(format!("no person {a} on this hub")));
    }
    if o.assignee_id != assignee {
        let at = assignee.as_ref().map(|_| now);
        db.set_assignee(&o.id, assignee.as_deref(), at)?;
        o = db.outcome(id)?.ok_or_else(|| Error::usage(format!("no outcome {id}")))?;
    }
    Ok(o)
}

/// An ack that accepts a hand-over.
pub fn accepts_handoff(e: &crate::domain::team::Envelope) -> bool {
    e.kind == crate::domain::team::TeamKind::Ack
        && e.reply_to.is_some()
        && e.detail.as_ref().and_then(|d| d.get("accepted")).and_then(serde_json::Value::as_bool) == Some(true)
}

/// A teammate accepted a hand-over of a team outcome: the outcome moves to them, when the hand-over came
/// from the person it was assigned to and went to the person who accepts it. Anything else changes nothing.
pub fn reassign_on_accept(db: &dyn HubStore, ack: &crate::domain::team::Envelope, now: Ts) -> Result<()> {
    let Some(orig) = ack.reply_to.as_deref().map(|id| db.envelope(id)).transpose()?.flatten() else { return Ok(()) };
    let Ok(h) = serde_json::from_value::<crate::domain::team::Envelope>(orig) else { return Ok(()) };
    if h.kind != crate::domain::team::TeamKind::Handoff
        || h.from.person != ack.to.person
        || h.to.person != ack.from.person
    {
        return Ok(());
    }
    let Some(o) = h.work.as_deref().map(|w| db.outcome(w)).transpose()?.flatten() else { return Ok(()) };
    if o.assignee_id.as_deref() == Some(h.from.person.as_str()) {
        db.set_assignee(&o.id, Some(&ack.from.person), Some(now))?;
    }
    Ok(())
}

#[derive(Debug, Subcommand)]
pub enum HubCmd {
    /// Run the hub: its HTTP API and the team board, on its own database.
    Serve {
        #[arg(long)]
        db: PathBuf,
        #[arg(long, default_value = "127.0.0.1:7979")]
        bind: SocketAddr,
        /// The outcome id prefix on every board.
        #[arg(long, default_value = "TEAM")]
        prefix: String,
        /// Where people reach the hub: stories in Jira link back to it.
        #[arg(long)]
        public_url: Option<String>,
        /// Browser sign-in was removed: these are accepted so an older deployment still starts, and ignored.
        #[arg(long, hide = true)]
        oidc_issuer: Option<String>,
        #[arg(long, hide = true)]
        oidc_client_id: Option<String>,
        #[arg(long = "allow-domain", hide = true)]
        allow_domains: Vec<String>,
        #[arg(long, hide = true)]
        oidc_trust_email: bool,
        /// Keep this Jira project in sync for the team (every 15 minutes, and right after a card asks for a story,
        /// through `acli` on the hub's host). Without it the hub makes no Jira stories.
        #[arg(long)]
        jira_project: Option<String>,
        /// Other Jira projects whose keys people may link to a card by hand, comma-separated (ENG,OPS). The hub
        /// writes its section into every linked story, so it links keys of `--jira-project` and these only.
        #[arg(long, value_delimiter = ',')]
        jira_projects: Vec<String>,
    },
    /// The team hub's cards, read from this laptop with its hub token (`loom link join`): id, title,
    /// assignee, column, target date and the card's link.
    Cards {
        #[arg(long, value_parser = ["shaping", "building", "waiting", "on_qa", "verified", "shipped"])]
        column: Option<String>,
        /// Only the cards assigned to this person id.
        #[arg(long)]
        person: Option<String>,
    },
    /// Copy the hub's database, consistent while the hub runs, to a new file (`VACUUM INTO`).
    Backup {
        #[arg(long)]
        db: PathBuf,
        file: PathBuf,
    },
    /// People on the hub (run on the hub's host).
    #[command(subcommand)]
    Person(PersonCmd),
    /// Laptop tokens: the hub admin makes one per laptop and revokes it when the laptop leaves (run on the hub's
    /// host).
    #[command(subcommand)]
    Token(TokenCmd),
    /// Keep Jira in sync for the team once: a story for each card that asked for one, its status from the rolled-up
    /// stage, and the cross-link between the card and its story.
    Jira {
        #[arg(long)]
        db: PathBuf,
        #[arg(long)]
        project: String,
        #[arg(long = "type", default_value = "Story")]
        issue_type: String,
    },
    /// Who sent which secret or file label to whom and when, and when it was opened or expired; never a
    /// value (run on the hub's host).
    Audit {
        #[arg(long)]
        db: PathBuf,
        /// Only what this person sent or got.
        #[arg(long)]
        person: Option<String>,
    },
    /// Rebuild the outcome projection from the stored facts (open does it by itself when the projection is older).
    Rebuild {
        #[arg(long)]
        db: PathBuf,
    },
    /// Create an outcome and, optionally, assign it (run on the hub's host; the team board does the same).
    Assign {
        #[arg(long)]
        db: PathBuf,
        title: String,
        #[arg(long)]
        to: Option<String>,
        #[arg(long)]
        repo: Option<String>,
        #[arg(long, default_value = "TEAM")]
        prefix: String,
    },
    /// Cancel a card (run on the hub's host; the team board does the same): it leaves the board's
    /// columns, and its assignee's item is cancelled on their laptop's next sync.
    Cancel {
        #[arg(long)]
        db: PathBuf,
        id: String,
        #[arg(long)]
        reason: String,
    },
    /// Close a card as done without shipping, with why.
    Close {
        #[arg(long)]
        db: PathBuf,
        id: String,
        #[arg(long)]
        reason: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum PersonCmd {
    Add {
        #[arg(long)]
        db: PathBuf,
        #[arg(long)]
        id: String,
        #[arg(long)]
        email: Option<String>,
        #[arg(long)]
        name: Option<String>,
    },
    List {
        #[arg(long)]
        db: PathBuf,
    },
}

#[derive(Debug, Subcommand)]
pub enum TokenCmd {
    /// Prints the new token once; the hub keeps only its hash.
    New {
        #[arg(long)]
        db: PathBuf,
        #[arg(long)]
        person: String,
        #[arg(long, default_value = "laptop")]
        name: String,
    },
    List {
        #[arg(long)]
        db: PathBuf,
        #[arg(long)]
        person: String,
    },
    Revoke {
        #[arg(long)]
        db: PathBuf,
        #[arg(long)]
        person: String,
        id: String,
    },
}

impl HubCmd {
    /// Whether this command runs on a laptop (its database and hub token) rather than on the hub's host.
    pub fn on_laptop(&self) -> bool {
        matches!(self, HubCmd::Cards { .. })
    }
}

pub fn run(cmd: HubCmd) -> Result<Out> {
    let clock = crate::clock::from_env()?;
    match cmd {
        HubCmd::Serve {
            db,
            bind,
            prefix,
            oidc_issuer,
            oidc_client_id,
            public_url,
            allow_domains,
            oidc_trust_email,
            jira_project,
            jira_projects,
        } => {
            let jira_projects: Vec<String> =
                jira_projects.iter().map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect();
            if let Some(bad) = jira_project
                .iter()
                .chain(&jira_projects)
                .find(|p| p.is_empty() || !p.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()))
            {
                return Err(Error::usage(format!("{bad:?} is no Jira project key, such as ENG")));
            }
            if !prefix.chars().all(|c| c.is_ascii_alphanumeric()) || prefix.is_empty() {
                return Err(Error::usage("--prefix is letters and digits, such as TEAM"));
            }
            if oidc_issuer.is_some() || oidc_client_id.is_some() || !allow_domains.is_empty() || oidc_trust_email {
                crate::errln!(
                    "loom hub: browser sign-in was removed; the --oidc-* and --allow-domain flags are ignored. \
                           Laptops link with tokens from `loom hub token new`"
                );
            }
            let store: Arc<dyn HubStore> = Arc::new(SqliteHub::open(&db)?);
            // The board offers Jira stories only with a project, and a story links back to the hub.
            store.set_meta(cards::META_JIRA_PROJECT, jira_project.as_deref().unwrap_or(""))?;
            store.set_meta(cards::META_JIRA_PROJECTS, &jira_projects.join(","))?;
            store.set_meta(jira::META_HUB_URL, public_url.as_deref().unwrap_or(""))?;
            let feed = store.clone();
            std::thread::Builder::new().name("loom-hub-feed".into()).spawn(move || {
                loop {
                    if let Err(e) = feed.desktop_compact(desktop::FEED_KEEP) {
                        crate::errln!("loom hub: live feed: {}", e.message);
                    }
                    std::thread::sleep(std::time::Duration::from_secs(600));
                }
            })?;
            if let Some(project) = jira_project {
                let jira_db = store.clone();
                std::thread::Builder::new().name("loom-hub-jira".into()).spawn(move || {
                    // Cards left alone are said once each time the set changes, not every pass.
                    let mut skipped: Vec<String> = Vec::new();
                    loop {
                        match jira::sync(&*jira_db, &project, "Story", &crate::clock::SystemClock) {
                            Ok(s) => {
                                if !s.failed.is_empty() {
                                    crate::errln!("loom hub: jira: {}", s.failed.join("; "));
                                }
                                if s.skipped != skipped {
                                    if !s.skipped.is_empty() {
                                        crate::errln!(
                                            "loom hub: jira: left alone (a project this hub doesn't write to): {}",
                                            s.skipped.join("; ")
                                        );
                                    }
                                    skipped = s.skipped;
                                }
                            }
                            Err(e) => crate::errln!("loom hub: jira: {}", e.message),
                        }
                        jira::sleep(std::time::Duration::from_secs(900));
                    }
                })?;
            }
            let state =
                Arc::new(HubState { db: store, cfg: HubConfig { prefix }, clock: Box::new(crate::clock::SystemClock) });
            drop(clock);
            let listener = std::net::TcpListener::bind(bind)
                .map_err(|e| Error::refused(format!("cannot listen on {bind}: {e}")))?;
            listener.set_nonblocking(true)?;
            crate::errln!("loom hub: http://{}", listener.local_addr()?);
            serve_on(listener, state)?;
            Out::new(&json!({"stopped": true}), "loom hub: stopped")
        }
        HubCmd::Cards { .. } => {
            Err(Error::internal("`loom hub cards` reads the laptop's database: it runs after it opens"))
        }
        HubCmd::Backup { db, file } => {
            crate::store::readonly::backup(&db, &file)?;
            let bytes = std::fs::metadata(&file).map(|m| m.len()).unwrap_or(0);
            let text = format!("backed up the hub's database to {} ({bytes} bytes)", file.display());
            Out::new(&json!({"file": file, "bytes": bytes}), text)
        }
        HubCmd::Person(PersonCmd::Add { db, id, email, name }) => {
            if !person_id_ok(&id) {
                return Err(Error::usage("a person id is letters, digits, `-`, `_` and `.`"));
            }
            let h = SqliteHub::open(&db)?;
            let p = Person {
                id: id.clone(),
                name,
                email: email.map(|e| e.trim().to_ascii_lowercase()),
                issuer: None,
                subject: None,
                created_at: clock.now(),
            };
            h.upsert_person(&p)?;
            Out::new(
                &p,
                format!("{id} can sign in{}", p.email.as_deref().map(|e| format!(" as {e}")).unwrap_or_default()),
            )
        }
        HubCmd::Person(PersonCmd::List { db }) => {
            let people = SqliteHub::open(&db)?.people()?;
            let text = people.iter().map(|p| p.id.clone()).collect::<Vec<_>>().join("\n");
            Out::new(&people, text)
        }
        HubCmd::Token(TokenCmd::New { db, person, name }) => {
            let h = SqliteHub::open(&db)?;
            let (row, raw) = issue_token(&h, &person, &name, clock.now())?;
            Out::new(
                &json!({"id": row.id, "token": raw}),
                format!("{raw}\n(shown once; `loom link join <hub url>` asks for it)"),
            )
        }
        HubCmd::Token(TokenCmd::List { db, person }) => {
            let rows = SqliteHub::open(&db)?.tokens_of(&person)?;
            let text = rows
                .iter()
                .map(|t| format!("{} {} {}", t.id, t.name, if t.revoked_at.is_some() { "revoked" } else { "live" }))
                .collect::<Vec<_>>()
                .join("\n");
            Out::new(&rows, text)
        }
        HubCmd::Token(TokenCmd::Revoke { db, person, id }) => {
            let done = SqliteHub::open(&db)?.revoke_token(&person, &id, clock.now())?;
            Out::new(
                &json!({"revoked": done}),
                if done { format!("{id} revoked") } else { format!("{id}: no live token of {person}") },
            )
        }
        HubCmd::Jira { db, project, issue_type } => {
            // One pass only: the board's Jira project stays what the server set (none without --jira-project).
            let h = SqliteHub::open(&db)?;
            let s = jira::sync(&h, &project, &issue_type, &*clock)?;
            let text = format!(
                "{} created, {} written, {} moved, {} failed, {} later",
                s.created.len(),
                s.linked.len(),
                s.moved.len(),
                s.failed.len(),
                s.later.len()
            );
            Out::new(&s, text)
        }
        HubCmd::Audit { db, person } => {
            let rows = SqliteHub::open(&db)?.sealed_audit(person.as_deref())?;
            let text = rows
                .iter()
                .map(|r| {
                    let state = match (r.taken_at, r.expired_at, r.withdrawn_at) {
                        (Some(t), _, _) => format!("opened {t}"),
                        (None, _, Some(t)) => format!("withdrawn {t}"),
                        (None, Some(t), None) => format!("expired {t}"),
                        _ => "waiting".into(),
                    };
                    format!(
                        "{} {} {:?} {} -> {} ({} bytes) sent {} · {state}",
                        r.send_id, r.kind, r.label, r.from_person, r.to_person, r.size, r.sent_at
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
            Out::new(&rows, if text.is_empty() { "No secrets or files sent yet.".to_string() } else { text })
        }
        HubCmd::Rebuild { db } => {
            let n = SqliteHub::open(&db)?.rebuild_projection()?;
            Out::new(&json!({"facts": n}), format!("rebuilt the outcome projection from {n} facts"))
        }
        HubCmd::Assign { db, title, to, repo, prefix } => {
            let h = SqliteHub::open(&db)?;
            let o = create_outcome(&h, &prefix, "hub-admin", &title, repo, to, clock.now())?;
            Out::new(&o, format!("{} {}", o.id, o.title))
        }
        HubCmd::Cancel { db, id, reason } => {
            let c = cards::end(&SqliteHub::open(&db)?, cards::HUB_ADMIN, &id, cards::CANCELLED, &reason, clock.now())?;
            Out::new(&c, format!("{} cancelled: {reason}", c.id))
        }
        HubCmd::Close { db, id, reason } => {
            let c = cards::end(&SqliteHub::open(&db)?, cards::HUB_ADMIN, &id, cards::CLOSED, &reason, clock.now())?;
            Out::new(&c, format!("{} closed without shipping: {reason}", c.id))
        }
    }
}

/// Serves the hub on `listener` until the process stops (tests run it on a thread of their own).
pub fn serve_on(listener: std::net::TcpListener, state: Arc<HubState>) -> Result<()> {
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()?;
    rt.block_on(async move {
        let l = tokio::net::TcpListener::from_std(listener)?;
        axum::serve(l, router(state)).await
    })?;
    Ok(())
}
