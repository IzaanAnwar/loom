//! `loom hub` (CER-561): the team layer's server, the same binary in another mode with its own database. Laptops
//! stay the source of truth: the hub holds only the shared copies they send (team room envelopes, summarised facts)
//! and the outcomes people assign to people on the team board, so it can be rebuilt from the laptops. People sign in
//! with any OpenID Connect provider; laptops use revocable tokens of which the hub keeps only the hash.

pub mod api;
pub mod board;
pub mod cards;
pub mod charts;
pub mod http;
pub mod insights;
pub mod jira;
pub mod model;
pub mod oidc;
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
    pub oidc: Option<oidc::OidcConfig>,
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

    /// CER-646: a card asked for a Jira story: the server's sync runs now.
    pub fn wake_jira(&self) {
        jira::wake();
    }

    /// The origin a board write must come from.
    pub fn origin(&self) -> String {
        let url = self.cfg.oidc.as_ref().map(|o| o.public_url.trim_end_matches('/').to_string()).unwrap_or_default();
        match url.split_once("://") {
            Some((scheme, rest)) => format!("{scheme}://{}", rest.split('/').next().unwrap_or(rest)),
            None => url,
        }
    }
}

pub fn router(state: Arc<HubState>) -> Router {
    Router::new()
        .route("/healthz", get(api::health))
        .route("/hub/v1/whoami", get(api::whoami))
        .route("/hub/v1/envelopes", post(api::send).get(api::pull))
        .route("/hub/v1/facts", post(api::facts))
        .route("/hub/v1/outcomes", get(api::my_outcomes))
        .route("/hub/v1/cards", get(api::laptop_cards))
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
        .route("/hub/api/me", get(api::me))
        .route("/hub/api/board", get(api::team_board))
        .route("/hub/api/directory", get(api::directory))
        .route("/hub/api/sealed", get(sealed::audit))
        .route("/hub/api/outcomes", post(api::new_outcome))
        .route("/hub/api/outcomes/{id}", axum::routing::patch(api::edit))
        .route("/hub/api/outcomes/{id}/assign", post(api::assign))
        .route("/hub/api/outcomes/{id}/split", post(api::split))
        .route("/hub/api/outcomes/{id}/story", get(api::card_story))
        .route("/hub/api/outcomes/{id}/comments", post(api::comment))
        .route(
            "/hub/api/outcomes/{id}/comments/{cid}",
            axum::routing::patch(api::edit_comment).delete(api::delete_comment),
        )
        .route("/hub/api/outcomes/{id}/links", post(api::link))
        .route("/hub/api/outcomes/{id}/links/{other}", axum::routing::delete(api::unlink))
        .route("/hub/v1/outcomes/{id}/split", post(api::laptop_split))
        // CER-646: the board's one Markdown renderer (pulldown-cmark + ammonia), for card words and comments.
        .route("/api/render", post(api::render))
        .route("/api/preview", post(api::preview))
        .route("/hub/api/cards", get(api::hub_cards))
        .route("/hub/api/overview", get(api::overview))
        .route("/hub/api/people", get(api::people))
        .route("/hub/api/charts", get(api::charts))
        .route("/hub/api/insights", get(api::team_insights))
        .route("/hub/api/report", get(api::daily))
        .route("/hub/api/tokens", get(api::tokens).post(api::new_token))
        .route("/hub/api/tokens/{id}/revoke", post(api::revoke_token))
        .route("/hub/login", get(api::login))
        .route("/hub/callback", get(api::callback))
        .route("/hub/logout", post(api::logout))
        .fallback(pages)
        .with_state(state)
}

/// The hub's page paths (CER-746): `/hub/<page>` and a card or item under `/hub/board/`.
const PAGES: [&str; 6] = ["overview", "board", "people", "insights", "inbox", "settings"];

fn is_page(path: &str) -> bool {
    let mut parts = path.strip_prefix("/hub/").unwrap_or("").split('/');
    match parts.next() {
        Some("board") => true,
        Some(p) => PAGES.contains(&p) && parts.all(str::is_empty),
        None => false,
    }
}

/// The hub serves only the team pages: the bundle's files as they are and `/hub/...` as the app. Any other page is
/// the laptop board's, which has no API here, so the browser goes to `/hub`; an unknown API path stays a 404. A page
/// path asked for without a session goes to sign-in, which comes back to it.
async fn pages(
    axum::extract::State(s): axum::extract::State<Arc<HubState>>,
    headers: axum::http::HeaderMap,
    uri: axum::http::Uri,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let path = uri.path();
    if s.cfg.oidc.is_some() && is_page(path) && matches!(api::person(&s, &headers, false).await, Ok(None)) {
        let to = api::safe_next(path).map_or_else(|| "/hub/login".to_string(), |n| format!("/hub/login?next={n}"));
        return axum::response::Redirect::to(&to).into_response();
    }
    let file = path.rsplit('/').next().is_some_and(|last| last.contains('.'));
    if path == "/hub" || path.starts_with("/hub/") || path == "/api" || path.starts_with("/api/") || file {
        return crate::server::assets_fallback(uri).await;
    }
    axum::response::Redirect::to("/hub").into_response()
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
    let title = title.trim();
    if title.is_empty() || title.chars().count() > 300 {
        return Err(Error::usage("an outcome needs a title of up to 300 characters"));
    }
    if let Some(a) = &assignee
        && db.person(a)?.is_none()
    {
        return Err(Error::usage(format!("no person {a} on this hub")));
    }
    let num = db.max_outcome_num()? + 1;
    let o = Outcome {
        id: format!("{prefix}-{num}"),
        num,
        title: title.to_string(),
        repo: repo.filter(|r| !r.trim().is_empty()),
        assigned_at: assignee.as_ref().map(|_| now),
        assignee_id: assignee,
        created_by: by.to_string(),
        created_at: now,
        jira_key: None,
        jira_status: None,
        closed_at: None,
        ended: None,
        end_reason: None,
        ended_by: None,
        card: None,
    };
    db.insert_outcome(&o)?;
    Ok(o)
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

/// CER-632: an ack that accepts a hand-over.
pub fn accepts_handoff(e: &crate::domain::team::Envelope) -> bool {
    e.kind == crate::domain::team::TeamKind::Ack
        && e.reply_to.is_some()
        && e.detail.as_ref().and_then(|d| d.get("accepted")).and_then(serde_json::Value::as_bool) == Some(true)
}

/// CER-632: a teammate accepted a hand-over of a team outcome: the outcome moves to them, when the hand-over came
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

/// Who may sign in: the person already known by this provider subject; else a person the admin added with this
/// verified email; else, with a verified email in an allowed domain, a new person. Nobody else.
pub fn admit(db: &dyn HubStore, cfg: &oidc::OidcConfig, who: &oidc::Identity, now: Ts) -> Result<Person> {
    if let Some(p) = db.person_by_subject(&cfg.issuer, &who.subject)? {
        return Ok(p);
    }
    let email = who.email.clone().filter(|_| who.email_verified);
    let Some(email) = email else {
        return Err(Error::refused("sign-in refused: the provider sent no verified email"));
    };
    let added = db.people()?.into_iter().find(|p| p.email.as_deref() == Some(email.as_str()) && p.subject.is_none());
    let mut p = match added {
        Some(p) => p,
        None => {
            let domain = email.rsplit_once('@').map(|(_, d)| d.to_string()).unwrap_or_default();
            if !cfg.allow_domains.iter().any(|d| d.eq_ignore_ascii_case(&domain)) {
                return Err(Error::refused("sign-in refused: ask the hub admin to add you (`loom hub person add`)"));
            }
            let id = oidc::id_from_email(&email).ok_or_else(|| Error::refused("sign-in refused: no usable id"))?;
            if db.person(&id)?.is_some() {
                return Err(Error::refused("sign-in refused: that id is someone else's; ask the hub admin to add you"));
            }
            Person { id, name: who.name.clone(), email: Some(email), issuer: None, subject: None, created_at: now }
        }
    };
    p.issuer = Some(cfg.issuer.clone());
    p.subject = Some(who.subject.clone());
    if p.name.is_none() {
        p.name = who.name.clone();
    }
    db.upsert_person(&p)?;
    Ok(p)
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
        /// The OpenID Connect issuer people sign in with (its discovery document is read from it).
        #[arg(long)]
        oidc_issuer: Option<String>,
        #[arg(long)]
        oidc_client_id: Option<String>,
        /// Where people reach the hub: the sign-in redirect comes back here.
        #[arg(long)]
        public_url: Option<String>,
        /// An email domain whose verified addresses may sign in without being added (repeatable).
        #[arg(long = "allow-domain")]
        allow_domains: Vec<String>,
        /// The provider sends no `email_verified` claim (Microsoft Entra ID does not): count its emails as verified.
        /// Only for a single-tenant issuer, whose emails the directory's admins set.
        #[arg(long)]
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
    /// CER-746: the team hub's cards, read from this laptop with its hub token (`loom link join`): id, title,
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
    /// Laptop tokens (run on the hub's host; people also make them on the team board).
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
    /// CER-632: who sent which secret or file label to whom and when, and when it was opened or expired; never a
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
    /// CER-726: cancel a card (run on the hub's host; the team board does the same): it leaves the board's
    /// columns, and its assignee's item is cancelled on their laptop's next sync.
    Cancel {
        #[arg(long)]
        db: PathBuf,
        id: String,
        #[arg(long)]
        reason: String,
    },
    /// CER-726: close a card as done without shipping, with why.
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
            let jira_projects: Vec<String> = jira_projects.iter().map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect();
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
            let oidc = match (oidc_issuer, oidc_client_id, public_url) {
                (Some(issuer), Some(client_id), Some(public_url)) => Some(oidc::OidcConfig {
                    issuer,
                    client_id,
                    client_secret: std::env::var("LOOM_HUB_OIDC_SECRET").ok().filter(|s| !s.is_empty()),
                    public_url,
                    allow_domains,
                    trust_email: oidc_trust_email,
                }),
                (None, None, _) => None,
                _ => return Err(Error::usage("sign-in needs --oidc-issuer, --oidc-client-id and --public-url together")),
            };
            if oidc_trust_email {
                match &oidc {
                    None => return Err(Error::usage("--oidc-trust-email needs sign-in (--oidc-issuer)")),
                    Some(o) if oidc::multi_tenant(&o.issuer) => {
                        return Err(Error::usage(
                            "--oidc-trust-email needs a single-tenant issuer: a multi-tenant one lets any directory \
                             claim any email",
                        ));
                    }
                    Some(_) => {}
                }
            }
            let store: Arc<dyn HubStore> = Arc::new(SqliteHub::open(&db)?);
            // CER-646: the board offers Jira stories only with a project, and a story links back to the hub.
            store.set_meta(cards::META_JIRA_PROJECT, jira_project.as_deref().unwrap_or(""))?;
            store.set_meta(cards::META_JIRA_PROJECTS, &jira_projects.join(","))?;
            store.set_meta(jira::META_HUB_URL, oidc.as_ref().map(|o| o.public_url.as_str()).unwrap_or(""))?;
            if let Some(project) = jira_project {
                let jira_db = store.clone();
                std::thread::Builder::new().name("loom-hub-jira".into()).spawn(move || {
                    // Cards left alone are said once each time the set changes, not every pass.
                    let mut skipped: Vec<String> = Vec::new();
                    loop {
                        match jira::sync(&*jira_db, &project, "Story", &crate::clock::SystemClock) {
                            Ok(s) => {
                                if !s.failed.is_empty() {
                                    eprintln!("loom hub: jira: {}", s.failed.join("; "));
                                }
                                if s.skipped != skipped {
                                    if !s.skipped.is_empty() {
                                        eprintln!(
                                            "loom hub: jira: left alone (a project this hub doesn't write to): {}",
                                            s.skipped.join("; ")
                                        );
                                    }
                                    skipped = s.skipped;
                                }
                            }
                            Err(e) => eprintln!("loom hub: jira: {}", e.message),
                        }
                        jira::sleep(std::time::Duration::from_secs(900));
                    }
                })?;
            }
            let state = Arc::new(HubState { db: store, cfg: HubConfig { prefix, oidc }, clock: Box::new(crate::clock::SystemClock) });
            drop(clock);
            let listener = std::net::TcpListener::bind(bind).map_err(|e| Error::refused(format!("cannot listen on {bind}: {e}")))?;
            listener.set_nonblocking(true)?;
            eprintln!("loom hub: http://{}", listener.local_addr()?);
            serve_on(listener, state)?;
            Out::new(&json!({"stopped": true}), "loom hub: stopped")
        }
        HubCmd::Cards { .. } => Err(Error::internal("`loom hub cards` reads the laptop's database: it runs after it opens")),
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
            Out::new(&p, format!("{id} can sign in{}", p.email.as_deref().map(|e| format!(" as {e}")).unwrap_or_default()))
        }
        HubCmd::Person(PersonCmd::List { db }) => {
            let people = SqliteHub::open(&db)?.people()?;
            let text = people.iter().map(|p| p.id.clone()).collect::<Vec<_>>().join("\n");
            Out::new(&people, text)
        }
        HubCmd::Token(TokenCmd::New { db, person, name }) => {
            let h = SqliteHub::open(&db)?;
            let (row, raw) = issue_token(&h, &person, &name, clock.now())?;
            Out::new(&json!({"id": row.id, "token": raw}), format!("{raw}\n(shown once; `loom link join` takes it on stdin)"))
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
            Out::new(&json!({"revoked": done}), if done { format!("{id} revoked") } else { format!("{id}: no live token of {person}") })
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
                    format!("{} {} {:?} {} -> {} ({} bytes) sent {} · {state}", r.send_id, r.kind, r.label, r.from_person, r.to_person, r.size, r.sent_at)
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
