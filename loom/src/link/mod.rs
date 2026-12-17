//! This laptop's link to the team hub (CER-561). loom.db stays the source of truth and keeps working offline; the
//! link only pushes copies of the facts the outbound rules let out and pulls what is addressed to this laptop's
//! person: the outcomes assigned to them, which appear here as the parent items of their agent tasks with the same
//! id as on the team board, and team room envelopes.
//!
//! The outbox is the event log itself: a pass sends the shared facts after the cursor (meta `link.cursor`) and moves
//! the cursor only when the hub took them, so an offline laptop queues by doing nothing and a retry after a lost
//! answer is deduped by the hub (a fact's id is its event's id).

pub mod attach;
pub mod desktop;
pub mod pins;
pub mod rules;
pub mod sealed;
pub mod snapshots;
pub mod team;

use std::path::PathBuf;

use clap::Subcommand;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::cli::app::{App, Out};
use crate::domain::model::*;
use crate::domain::ops::{self, Ctx};
use crate::domain::team::{Envelope, Pulled, TeamTransport};
use crate::error::{Error, Result};
use crate::hub::http;
use crate::hub::model::{Fact, Outcome};
use crate::store::{EventQuery, Reader, Store as _, Tx};
use crate::system_store::{self, Held, Secret, Store};

const URL: &str = "link.hub";
const PERSON: &str = "link.person";
const PREFIX: &str = "link.prefix";
/// The hub's id of this laptop's token: what this laptop sent under it is remembered per token.
pub const TOKEN_ID: &str = "link.token_id";
/// A fresh value at each `link join`: a process's copy of the hub token read under another value is stale.
const TOKEN_GEN: &str = "link.token_gen";
const CURSOR: &str = "link.cursor";
const LAST: &str = "link.last";
/// The batch prepared for the hub and not yet acknowledged: its exact facts, the cursor and the sent outcomes it
/// moves to. A retry sends this batch again; the next one is prepared only once it is through (round 5).
const OUTBOX: &str = "link.outbox";
/// When the hub said to come back (Retry-After).
const RETRY_AT: &str = "link.retry_at";

/// One link pass at a time across processes (round 6: the board's loop and a manual `loom link sync`).
const LEASE: &str = "link.lease";
const LEASE_FOR: std::time::Duration = std::time::Duration::from_secs(10 * 60);
/// The longest a hub's Retry-After is honoured.
const RETRY_CAP: std::time::Duration = std::time::Duration::from_secs(3_600);

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Batch {
    /// Which pass prepared it: only that batch's acknowledgement commits or clears it.
    #[serde(default)]
    id: String,
    facts: Vec<Fact>,
    cursor: i64,
    sent: std::collections::BTreeMap<String, Option<String>>,
    /// CER-638: the snapshots in this batch, recorded sent (meta key, hash) once the hub took it.
    #[serde(default)]
    snaps: std::collections::BTreeMap<String, String>,
}
/// The hub token lives in the system's credential store (`system_store`). This file next to loom.db (0600) holds it
/// on a test database or where the store can't be used; an old one is moved into the store and deleted.
pub const TOKEN_FILE: &str = "hub.token";
/// Events read per pass; a long offline spell catches up over several passes.
const BATCH: usize = 1_000;
/// How long one pass may read past events that share nothing before it sends what it has.
const SCAN_FOR: std::time::Duration = std::time::Duration::from_secs(5);

/// Where this laptop's link points, from the meta `link join` wrote.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Linked {
    pub url: String,
    pub person: String,
    pub prefix: String,
}

pub fn linked(r: &dyn Reader) -> Result<Option<Linked>> {
    let (Some(url), Some(person), Some(prefix)) = (r.meta(URL)?, r.meta(PERSON)?, r.meta(PREFIX)?) else {
        return Ok(None);
    };
    Ok(Some(Linked { url, person, prefix }))
}

/// Records where the link points (`link join` does, after the hub confirmed the token).
pub fn set_linked(tx: &mut dyn Tx, l: &Linked) -> Result<()> {
    if let Some(before) = linked(&*tx)? {
        crate::domain::ops::today_board::scope_links(tx, &before.url)?;
    }
    tx.set_meta(URL, &l.url)?;
    tx.set_meta(PERSON, &l.person)?;
    tx.set_meta(PREFIX, &l.prefix)
}

fn token_secret(db: &std::path::Path) -> Secret {
    Secret::new(db, TOKEN_FILE, "the hub token", |t| token_record(t).is_some())
    // Only a `link join` while the store can't be used writes the file.
    .newer_in_file()
}

/// A hub token record's hub URL and token, as `link join` keeps it: `<url>\n<token>`, or an older record's token
/// alone. The token is `lhub_` and no whitespace; anything else is no record.
fn token_record(record: &str) -> Option<(Option<&str>, &str)> {
    let (url, token) = match record.trim().split_once('\n') {
        Some((url, token)) => (Some(url.trim()), token.trim()),
        None => (None, record.trim()),
    };
    let one_word = |s: &str| !s.is_empty() && !s.contains(char::is_whitespace);
    (token.starts_with(crate::hub::TOKEN_PREFIX) && one_word(token) && url.is_none_or(one_word)).then_some((url, token))
}

/// The record `link join` kept: the hub's URL, then its token, so a reader that sees the new token before the new
/// URL is committed (or the reverse) never sends one hub's token to another.
fn read_token(app: &mut App, url: &str) -> Result<String> {
    let store = app.secret_store()?;
    let generation = app.db.read(|r| r.meta(TOKEN_GEN))?.unwrap_or_default();
    let secret = token_secret(app.db.path()).under(generation);
    let mut record = read_token_in(store, &secret)?;
    if matches!(token_record(&record), Some((Some(bound), _)) if bound != url) {
        // A copy read before a `link join` (one that kept no TOKEN_GEN, say) named another hub: read the store again.
        system_store::forget(&secret);
        record = read_token_in(store, &secret)?;
    }
    match token_record(&record) {
        Some((Some(bound), _)) if bound != url => Err(Error::usage(
            "this laptop's hub token belongs to another hub than its link: the owner runs `loom link join <hub url>`",
        )),
        Some((_, token)) => Ok(token.to_string()),
        None => Err(no_token()),
    }
}

/// The hub token's record from `store`, or from its file without a store (a test database) or, with a warning,
/// where the store can't be used.
fn read_token_in(store: Option<&dyn Store>, secret: &Secret) -> Result<String> {
    if let Some(store) = store {
        match system_store::load(store, secret)? {
            Held::Value(t) => return Ok(t),
            Held::Missing => return Err(no_token()),
            Held::NoStore => system_store::warn_file(secret),
        }
    }
    secret.read_file()?.ok_or_else(no_token)
}

fn no_token() -> Error {
    Error::usage("this laptop has no hub token: the owner runs `loom link join <hub url>`")
}

/// Keeps the token with the URL of the hub it is for: in `store`, else in its file.
fn write_token_in(store: Option<&dyn Store>, secret: &Secret, url: &str, token: &str) -> Result<()> {
    if let Some(store) = store {
        if system_store::keep(store, secret, &format!("{url}\n{token}"))? {
            return Ok(());
        }
        system_store::warn_file(secret);
    }
    write_token(&secret.file, url, token)
}

/// Writes the token's file (0600) with the URL of the hub it is for, replacing the old record in one rename. The
/// temporary copy is made beside it, in the vault folder (0700), so no copy of the token is ever outside it.
fn write_token(path: &std::path::Path, url: &str, token: &str) -> Result<()> {
    use std::io::Write;
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        system_store::private_folder(dir)?;
    }
    let fresh = path.with_file_name(format!("{TOKEN_FILE}.new.{}.{}", std::process::id(), crate::server::random_hex(4)?));
    let written = crate::sys::open_private(std::fs::OpenOptions::new().write(true).create_new(true), &fresh)
        .and_then(|mut f| {
            f.write_all(format!("{url}\n{token}").as_bytes())?;
            f.sync_all()
        })
        .and_then(|()| std::fs::rename(&fresh, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&fresh);
    }
    Ok(written?)
}

/// Removes token writes a crash left before their rename (`hub.token.new*`), in the vault folder and where older
/// builds made them, beside the database: each holds a bearer token.
fn remove_unfinished_tokens(token: &Secret) {
    for dir in [token.file.parent(), token.legacy().parent()].into_iter().flatten() {
        let Ok(entries) = std::fs::read_dir(dir) else { continue };
        for entry in entries.flatten() {
            if entry.file_name().to_string_lossy().starts_with(&format!("{TOKEN_FILE}.new")) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
}

/// Keeps the token `link join` was given with where it points. The fresh TOKEN_GEN tells every running process (the
/// board, the desktop) that its copy of the old token is stale.
fn keep_link(app: &mut App, l: &Linked, token: &str, token_id: Option<&str>) -> Result<()> {
    let generation = crate::server::random_hex(8)?;
    write_token_in(app.secret_store()?, &token_secret(app.db.path()).under(generation.clone()), &l.url, token)?;
    app.write(Source::Cli, |tx, _| {
        set_linked(tx, l)?;
        tx.set_meta(TOKEN_GEN, &generation)?;
        match token_id {
            Some(id) => tx.set_meta(TOKEN_ID, id),
            None => tx.delete_meta(TOKEN_ID),
        }
    })
}

/// The hub this laptop is linked to, with its token; None when it is not linked.
pub fn linked_hub(app: &mut App) -> Result<Option<HttpTransport>> {
    let Some(link) = app.read(|r, _| linked(r))? else { return Ok(None) };
    Ok(Some(HttpTransport::new(&link.url, &read_token(app, &link.url)?)))
}

/// The linked hub, or the usage error that says how to link.
pub(crate) fn need_hub(app: &mut App) -> Result<HttpTransport> {
    linked_hub(app)?.ok_or_else(|| Error::usage("not linked: `loom link join <hub url>`"))
}

/// The hub's client for one laptop: its envelopes, facts and outcomes over HTTPS.
#[derive(Clone)]
pub struct HttpTransport {
    pub url: String,
    token: String,
}

impl HttpTransport {
    pub fn new(url: &str, token: &str) -> HttpTransport {
        HttpTransport { url: url.trim_end_matches('/').to_string(), token: token.to_string() }
    }

    fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value> {
        let r = http::call(method, &format!("{}{path}", self.url), Some(&self.token), body, &[])?;
        match r.status {
            200..=299 => r.json().or(Ok(Value::Null)),
            401 => Err(Error::refused("the hub refused this laptop's token (revoked or unknown): `loom link join` again")),
            409 => Ok(r.json().unwrap_or(Value::Null)),
            s => {
                let why = r.json().ok().and_then(|v| v.pointer("/error/message").and_then(Value::as_str).map(str::to_string));
                let why = why.unwrap_or_default();
                match s {
                    // The hub read the request and said no for good: the request's fault, not an outage.
                    400 | 403 | 404 | 409 | 413 | 422 => Err(Error::usage(format!("the hub refused it ({s}): {why}"))
                        .with_details(json!({"status": s, "reason": why}))),
                    // Busy, slow or anything else: try again later with the same batch (round 5: 408, 425, 429).
                    _ => Err(Error::internal(format!("the hub answered {s}: {why}"))
                        .with_details(json!({"status": s, "retry_after": r.retry_after}))),
                }
            }
        }
    }

    pub fn whoami(&self) -> Result<(String, String)> {
        self.whoami_token().map(|(person, prefix, _)| (person, prefix))
    }

    /// The person, the board prefix and the token's id (a hub older than the desktop sends no id).
    pub fn whoami_token(&self) -> Result<(String, String, Option<String>)> {
        let v = self.call("GET", "/hub/v1/whoami", None)?;
        let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
        match (s("person"), s("prefix")) {
            (Some(p), Some(x)) => Ok((p, x, s("token"))),
            _ => Err(Error::internal("the hub's whoami is not the shape loom reads")),
        }
    }

    pub fn push_facts(&self, facts: &[Fact]) -> Result<()> {
        for chunk in facts.chunks(crate::hub::api::BATCH_MAX) {
            self.call("POST", "/hub/v1/facts", Some(&serde_json::to_value(chunk)?))?;
        }
        Ok(())
    }

    pub fn outcomes(&self) -> Result<Vec<Outcome>> {
        Ok(serde_json::from_value(self.call("GET", "/hub/v1/outcomes", None)?)?)
    }

    /// The shared board's items (`GET /hub/v1/items`).
    pub fn shared_items(&self) -> Result<Vec<crate::contract::SharedItem>> {
        Ok(serde_json::from_value(self.call("GET", "/hub/v1/items", None)?)?)
    }

    /// CER-646: splits a card into modules as this laptop's person, with one Jira story each when `jira`.
    /// Splits a card, named by its id (TEAM-4) or its shared id as `loom hub cards` prints it.
    pub fn split(&self, card: &str, modules: &[Value], jira: bool) -> Result<Value> {
        let legacy = !card.is_empty() && card.len() <= 64 && card.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
        if !legacy && card.parse::<crate::contract::SharedId>().is_err() {
            return Err(Error::usage(format!("{card:?} is no card id such as TEAM-4 or shared:<id>")));
        }
        let path = format!("/hub/v1/outcomes/{card}/split");
        self.call("POST", &path, Some(&json!({"modules": modules, "jira_stories": jira})))
    }

    /// Reserves a migration number (`key` None: the next free one) or an area team-wide; Err names the holder.
    pub fn reserve(&self, kind: &str, repo: &str, key: Option<&str>, branch: Option<&str>) -> Result<Value> {
        let v = self.call("POST", "/hub/v1/reservations", Some(&json!({"kind": kind, "repo": repo, "key": key, "branch": branch})))?;
        if v.get("taken") == Some(&json!(false)) {
            let h = &v["held_by"];
            return Err(Error::refused(format!(
                "{} {} {} is {}'s (branch {})",
                kind,
                repo,
                h["key"].as_str().unwrap_or("?"),
                h["person_id"].as_str().unwrap_or("?"),
                h["branch"].as_str().unwrap_or("-")
            )));
        }
        Ok(v)
    }
}

/// What a pass needs from the hub: the outcomes assigned to this person, and taking facts.
pub trait HubLink {
    fn outcomes(&self) -> Result<Vec<Outcome>>;
    fn push_facts(&self, facts: &[Fact]) -> Result<()>;
    /// The team room's transport over the same hub, when there is one.
    fn room(&self) -> Option<Box<dyn TeamTransport + '_>> {
        None
    }
    /// The hub's end-to-end sends (CER-632), when there is one.
    fn sealed(&self) -> Option<&HttpTransport> {
        None
    }
    /// The team exchange (CER-632), when the hub has one.
    fn team(&self, _req: &crate::domain::team::shared::TeamSync) -> Option<Result<crate::domain::team::shared::TeamState>> {
        None
    }
}

impl HubLink for HttpTransport {
    fn outcomes(&self) -> Result<Vec<Outcome>> {
        HttpTransport::outcomes(self)
    }
    fn push_facts(&self, facts: &[Fact]) -> Result<()> {
        HttpTransport::push_facts(self, facts)
    }
    fn room(&self) -> Option<Box<dyn TeamTransport + '_>> {
        Some(Box::new(self.clone()))
    }
    fn sealed(&self) -> Option<&HttpTransport> {
        Some(self)
    }
    fn team(&self, req: &crate::domain::team::shared::TeamSync) -> Option<Result<crate::domain::team::shared::TeamState>> {
        Some(HttpTransport::team(self, req))
    }
}

impl TeamTransport for HttpTransport {
    fn send(&mut self, envelopes: &[Envelope]) -> Result<()> {
        for chunk in envelopes.chunks(crate::hub::api::BATCH_MAX) {
            self.call("POST", "/hub/v1/envelopes", Some(&serde_json::to_value(chunk)?))?;
        }
        Ok(())
    }

    fn pull(&mut self, _person: &str, cursor: Option<&str>) -> Result<Pulled> {
        // The hub knows the person from the token; it never hands out another person's mail.
        let path = match cursor {
            Some(c) if c.chars().all(|x| x.is_ascii_digit()) => format!("/hub/v1/envelopes?after={c}"),
            Some(c) => return Err(Error::usage(format!("{c:?} is not a cursor of this hub"))),
            None => "/hub/v1/envelopes".to_string(),
        };
        Ok(serde_json::from_value(self.call("GET", &path, None)?)?)
    }
}

/// What one pass did.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Pass {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub joined_existing: bool,
    pub outcomes: Vec<String>,
    pub adopted: Vec<String>,
    pub facts: usize,
    pub cursor: i64,
    /// Set when the hub was out of reach: the facts stay queued for the next pass.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offline: Option<String>,
    /// Facts the hub refused, set aside (`link status` lists them) so the queue moves on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub set_aside: Vec<String>,
    /// The team room's sync in the same pass: envelopes sent, pulled, delivered, held or dropped by this laptop's
    /// inbound rules.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room: Option<ops::team::Synced>,
    /// CER-632: secrets and files from teammates that arrived for the person in this pass.
    #[serde(default)]
    pub sealed: usize,
    /// CER-632: the team exchange: teammates' claims, receipts, waits on teammates' items.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team: Option<team::TeamStep>,
    /// CER-632: teammates' attachments handed to sessions here in this pass.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub attachments: usize,
    /// A room step (envelopes, sealed sends, attachments, the team exchange with its receipts) did not run through:
    /// whatever woke the room is still owed to a room pass.
    #[serde(skip)]
    pub room_owed: bool,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// Meta `link.quarantine.<fact id>`: a fact the hub refused, with its reason, kept on this laptop only.
pub const QUARANTINE: &str = "link.quarantine.";

/// The facts the hub refused, as `(fact id, what and why)`.
pub fn set_aside(r: &dyn Reader) -> Result<Vec<(String, Value)>> {
    Ok(r.meta_prefix(QUARANTINE)?
        .into_iter()
        .filter_map(|(k, v)| Some((k.strip_prefix(QUARANTINE)?.to_string(), serde_json::from_str(&v).ok()?)))
        .collect())
}

/// Meta `link.jira.<card>`: the Jira key this laptop's item last heard its card has ("" for none).
const JIRA_SEEN: &str = "link.jira.";

/// The outcomes assigned to this person become local items with the same id (their agent tasks hang under them);
/// one already here keeps its local facts and gets the team board's title. CER-646: the item carries its card's
/// link and Jira story; a story linked, changed or unlinked later reaches the item as a comment.
pub fn adopt(tx: &mut dyn Tx, ctx: &Ctx, outcomes: &[Outcome]) -> Result<Vec<String>> {
    let mut made = Vec::new();
    let take = ops::settings::flag(&*tx, ctx.cfg, "team.handoffs")?;
    let hub = tx.meta(URL)?;
    for o in outcomes {
        if let Some(ended) = o.ended.as_deref() {
            end_item(tx, ctx, o, ended)?;
            continue;
        }
        let key = o.jira_key.clone().unwrap_or_default();
        match tx.work(&o.id)? {
            Some(_) => {
                let seen = tx.meta(&format!("{JIRA_SEEN}{}", o.id))?.unwrap_or_default();
                if seen != key {
                    let text = match (seen.is_empty(), key.is_empty()) {
                        (_, false) => format!("Jira story {key} linked to {} on the team board.", o.id),
                        (false, true) => format!("Jira story {seen} unlinked from {} on the team board.", o.id),
                        (true, true) => unreachable!("seen differs from key"),
                    };
                    ops::comment::add(tx, ctx, &o.id, &text, false)?;
                    tx.set_meta(&format!("{JIRA_SEEN}{}", o.id), &key)?;
                }
            }
            // CER-632: with hand-overs switched off, an assignment waits for the owner: told once, made later.
            None if !take => {
                if tx.has_dedupe(&format!("team.assign.held:{}", o.id))? {
                    continue;
                }
                let ev = ctx.event("team.assignment.held").subject(o.id.clone()).data(json!({"title": o.title}));
                ops::emit(tx, ctx, ev.dedupe(format!("team.assign.held:{}", o.id)))?;
                ops::team::tell_owner(
                    tx,
                    ctx,
                    &format!(
                        "{} was assigned to you on the team board; it waits for you (team.handoffs = off): `loom \
                         setting set team.handoffs on` brings it onto this board",
                        o.id
                    ),
                )?;
            }
            None => {
                let card = o.card.clone().unwrap_or_default();
                let mut body = format!("Assigned on the team board ({}). Its stage rolls up from the items under it.", o.id);
                if let Some(u) = &hub {
                    body.push_str(&format!(" Card: {}/hub/board/{}.", u.trim_end_matches('/'), o.id));
                }
                if !key.is_empty() {
                    body.push_str(&format!(" Jira story {key}."));
                }
                if let Some(p) = &card.parent_id {
                    body.push_str(&format!(" A module of {p}."));
                }
                if let Some(d) = &card.target_date {
                    body.push_str(&format!(" Target date {d}."));
                }
                if !card.description.is_empty() {
                    body.push_str(&format!("\n\n{}", card.description));
                }
                let input = crate::domain::input::WorkCreate {
                    title: o.title.clone(),
                    body_md: body,
                    priority: card.priority.parse().ok(),
                    kind: Some(WorkType::Feature),
                    repo: o.repo.clone(),
                    horizon: Some(Horizon::Now),
                    ..Default::default()
                };
                let num: i64 = o.id.rsplit_once('-').and_then(|(_, n)| n.parse().ok()).unwrap_or(0);
                ops::work::create_team(tx, ctx, &input, &o.id, num)?;
                tx.set_meta(&format!("{JIRA_SEEN}{}", o.id), &key)?;
                made.push(o.id.clone());
            }
        }
    }
    Ok(made)
}

/// CER-726: a card closed or cancelled on the team board cancels its item here (one never made here stays unmade),
/// recorded as the hub's act with who ended it, never as this laptop's owner's. An item already done or in prod
/// stays, and so does one whose open PR waits on the owner's merge gate: the owner is told once (review S3).
fn end_item(tx: &mut dyn Tx, ctx: &Ctx, o: &Outcome, ended: &str) -> Result<()> {
    let Some(w) = tx.work(&o.id)? else { return Ok(()) };
    if matches!(w.state, WorkState::Cancelled | WorkState::Done) || matches!(w.stage, Stage::Cancelled | Stage::InProd)
    {
        return Ok(());
    }
    let how = if ended == crate::hub::cards::CANCELLED { "cancelled" } else { "closed without shipping" };
    let who = o.ended_by.as_deref().unwrap_or("someone");
    let held = ops::gate::held_prs(&*tx, ctx, &o.id)?;
    if let Some((url, gates)) = held.first() {
        let key = format!("team.end.held:{}", o.id);
        if tx.has_dedupe(&key)? {
            return Ok(());
        }
        let ev = ctx.event("team.end.held").subject(o.id.clone()).data(json!({"pr": url, "gates": gates}));
        ops::emit(tx, ctx, ev.dedupe(key))?;
        let text = format!(
            "{} ({}) was {how} on the team board by {who}, but its PR {url} waits on your merge gate ({}): it stays \
             until you close the PR or cancel the item",
            o.id,
            o.title,
            gates.join(", ")
        );
        return ops::team::tell_owner(tx, ctx, &text);
    }
    let hub = ops::gate::hub_ctx(tx, ctx)?;
    let reason = format!("{how} on the team board by {who}: {}", o.end_reason.as_deref().unwrap_or("no reason given"));
    ops::work::cancel(tx, &hub, &o.id, &reason).map(|_| ())
}

/// One pass: pull the assigned outcomes, then push the shared facts after the cursor. A hub out of reach leaves
/// everything queued and says so; a refused token is an error.
/// `value` = `<holder>|<until>`: free when missing, expired, or set further ahead than a lease can be (a clock set
/// back).
fn lease_free(value: Option<&str>, now: crate::clock::Ts) -> bool {
    match value.and_then(|v| v.split_once('|')).and_then(|(_, t)| t.parse::<crate::clock::Ts>().ok()) {
        None => true,
        Some(until) => until <= now || until.secs_since(now) > LEASE_FOR.as_secs() as i64,
    }
}

/// One link pass when this laptop is linked; None when it isn't. Waits on a teammate run it, since a session blocked
/// in a wait makes no tool calls and so starts no sync of its own.
pub fn pass_if_linked(app: &mut App) -> Result<Option<Pass>> {
    let Some(hub) = linked_hub(app)? else { return Ok(None) };
    pass(app, &hub, &rules::AllowList).map(Some)
}

pub fn pass(app: &mut App, hub: &dyn HubLink, rules: &dyn rules::Outbound) -> Result<Pass> {
    Ok(leased(app, |app, holder| pass_held(app, hub, rules, holder))?
        .unwrap_or_else(|| Pass { joined_existing: true, ..Default::default() }))
}

/// What a room pass left to do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RoomLeft {
    /// Every step ran through.
    Done,
    /// Another pass holds the lease and does it.
    Held,
    /// The room is offline or the hub asked it to wait: what woke it is still owed, at the hub's deadline when it
    /// gave one.
    Retry(Option<crate::clock::Ts>),
}

/// The room's part of a pass, when the hub pushed a message, a receipt or a sealed send, or a session just sent one:
/// the room (its sends through `send_room`), sealed sends and the team exchange, under the same lease and backoff
/// as a full pass. Each step runs whatever the others did.
pub fn room_pass(app: &mut App, hub: &dyn HubLink) -> Result<RoomLeft> {
    let ran = leased(app, |app, holder| {
        let room = match hub.room() {
            Some(mut t) => room_step(app, &mut *t, holder).map(|synced| synced.offline.is_none()),
            None => Ok(true),
        };
        let sealed = hub.sealed().map_or(Ok(()), |h| sealed::step(app, h).map(|_| ()));
        let team = match team::step(app, hub, holder) {
            Err(e) if e.details.get("status").and_then(Value::as_u64) == Some(404) => Ok(()),
            done => done.map(|_| ()),
        };
        let through = room?;
        sealed.and(team)?;
        Ok(through)
    })?;
    Ok(match ran {
        None => RoomLeft::Held,
        Some(true) => RoomLeft::Done,
        Some(false) => {
            let now = app.clock.now();
            RoomLeft::Retry(waiting_until(app, ROOM_RETRY_AT, now)?)
        }
    })
}

/// Runs `f` while this process holds the link lease; None when another pass holds it.
fn leased<T>(app: &mut App, f: impl FnOnce(&mut App, &str) -> Result<T>) -> Result<Option<T>> {
    let holder = crate::server::random_hex(8)?;
    let now = app.clock.now();
    let taken = app.write(Source::Sync, |tx, _| {
        if !lease_free(tx.meta(LEASE)?.as_deref(), now) {
            return Ok(false);
        }
        tx.set_meta(LEASE, &format!("{holder}|{}", now.plus(LEASE_FOR)))?;
        Ok(true)
    })?;
    if !taken {
        return Ok(None);
    }
    let done = f(app, &holder);
    let _ = app.write(Source::Sync, |tx, _| {
        if holds(&*tx, &holder)? {
            tx.delete_meta(LEASE)?;
        }
        Ok(())
    });
    done.map(Some)
}

/// How long a command waits for another pass to end, and how often it looks.
const IN_TURN_WAITS: std::time::Duration = std::time::Duration::from_secs(120);
const IN_TURN_POLL: std::time::Duration = std::time::Duration::from_millis(500);

/// CER-849: `loom link sync`'s pass waits its turn: while another pass holds the link lease, `wait` says whether to
/// keep waiting (it sleeps between looks), and this pass runs once that one ended. Exit 3 when `wait` gives up.
pub fn pass_in_turn(
    app: &mut App,
    hub: &dyn HubLink,
    rules: &dyn rules::Outbound,
    wait: &mut dyn FnMut() -> bool,
) -> Result<Pass> {
    in_turn(app, wait, |app, holder| pass_held(app, hub, rules, holder))
}

/// A command's wait for the link: a note on stderr once, then a look every `IN_TURN_POLL` for `IN_TURN_WAITS`.
fn waiting_in_turn() -> impl FnMut() -> bool {
    let started = std::time::Instant::now();
    let mut said = false;
    move || {
        if !said {
            eprintln!("loom: another link pass is running; this one waits for it to end");
            said = true;
        }
        std::thread::sleep(IN_TURN_POLL);
        started.elapsed() < IN_TURN_WAITS
    }
}

/// Runs `run` under the link lease, waiting for another holder to end while `wait` agrees.
fn in_turn<T>(
    app: &mut App,
    wait: &mut dyn FnMut() -> bool,
    run: impl FnOnce(&mut App, &str) -> Result<T>,
) -> Result<T> {
    let mut run = Some(run);
    loop {
        let ran = leased(app, |app, holder| match run.take() {
            Some(f) => f(app, holder),
            None => Err(Error::internal("a link pass ran twice")),
        })?;
        if let Some(done) = ran {
            return Ok(done);
        }
        if !wait() {
            return Err(Error::new(
                crate::error::ErrorCode::Timeout,
                format!(
                    "another link pass has run for over {}s and still holds the link; nothing was sent this time, \
                     the queue stays (run it again once that pass ends)",
                    IN_TURN_WAITS.as_secs()
                ),
            ));
        }
    }
}

/// What `loom link retry` did with the facts the hub had set aside.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Retried {
    /// Taken by the hub now: off the set-aside list.
    pub sent: Vec<String>,
    /// Refused again: still set aside, with the hub's new reason.
    pub refused: Vec<String>,
    /// Set aside without a copy of the fact, so there is nothing to send.
    pub no_copy: Vec<String>,
    /// Its item (or a parent) is private now: not sent, still set aside.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub private: Vec<String>,
    /// The hub was out of reach: the rest stay set aside.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offline: Option<String>,
}

/// CER-734: sends the facts the hub set aside again (all, or the ids in `only`), one at a time under the link lease:
/// each the hub takes now leaves the set-aside list, and one it refuses again stays with the new reason. The hub
/// keeps the newest per key whatever order facts arrive in, so a resent older fact never undoes a newer one.
pub fn retry(app: &mut App, hub: &dyn HubLink, only: &[String], wait: &mut dyn FnMut() -> bool) -> Result<Retried> {
    let rows = app.read(|r, _| set_aside(r))?;
    if let Some(unknown) = only.iter().find(|id| !rows.iter().any(|(f, _)| f == *id)) {
        return Err(Error::not_found("set-aside fact", unknown));
    }
    let rows: Vec<(String, Value)> = rows.into_iter().filter(|(id, _)| only.is_empty() || only.contains(id)).collect();
    in_turn(app, wait, |app, holder| {
        let mut out = Retried::default();
        for (id, row) in rows {
            let Some(fact) = row.get("fact").cloned().and_then(|f| serde_json::from_value::<Fact>(f).ok()) else {
                out.no_copy.push(id);
                continue;
            };
            // As a pass does: what is private now never leaves, apart from a leave (ids only).
            let hidden = fact.kind != crate::hub::board::ITEM_LEFT
                && app.read(|r, ctx| rules::Private(&ctx.cfg.link.private).hides(r, &fact))?;
            if hidden {
                out.private.push(id);
                continue;
            }
            let answer = hub.push_facts(std::slice::from_ref(&fact));
            let key = format!("{QUARANTINE}{id}");
            let kept = match &answer {
                Ok(()) => None,
                Err(e) if e.code == crate::error::ErrorCode::Usage => {
                    let mut row = row.clone();
                    row["reason"] = json!(e.message);
                    row["at"] = json!(app.clock.now());
                    Some(row.to_string())
                }
                Err(e) if e.code == crate::error::ErrorCode::Refused => return Err(e.clone()),
                Err(e) => {
                    out.offline = Some(e.message.clone());
                    break;
                }
            };
            app.write(Source::Sync, |tx, _| {
                if !holds(&*tx, holder)? {
                    return Err(lost());
                }
                match &kept {
                    None => tx.delete_meta(&key),
                    Some(row) => tx.set_meta(&key, row),
                }
            })?;
            match kept {
                None => out.sent.push(id),
                Some(_) => out.refused.push(id),
            }
        }
        Ok(out)
    })
}

/// The deadline the hub set under `key` (Retry-After), while it holds: one set in the clock's future, or further
/// ahead than the cap, is void (round 6: a clock set back must not hold the queue for years).
fn waiting_until(app: &mut App, key: &str, now: crate::clock::Ts) -> Result<Option<crate::clock::Ts>> {
    let deadline = app.read(|r, _| Ok(r.meta(key)?))?.and_then(|v| {
        let (set, at) = v.split_once('|')?;
        Some((set.parse::<crate::clock::Ts>().ok()?, at.parse::<crate::clock::Ts>().ok()?))
    });
    Ok(deadline
        .filter(|(set, at)| now >= *set && now < *at && at.secs_since(now) <= RETRY_CAP.as_secs() as i64)
        .map(|(_, at)| at))
}

/// Keeps the hub's Retry-After from `e` under `key`, only while `holder` still holds the link lease (CER-565): a
/// pass that lost it on the wire never moves the deadline another pass set.
fn wait_for(app: &mut App, key: &str, e: &Error, now: crate::clock::Ts, holder: &str) -> Result<()> {
    if let Some(secs) = e.details.get("retry_after").and_then(Value::as_u64) {
        let at = now.plus(std::time::Duration::from_secs(secs).min(RETRY_CAP));
        app.write(Source::Sync, |tx, _| {
            if holds(&*tx, holder)? {
                tx.set_meta(key, &format!("{now}|{at}"))?;
            }
            Ok(())
        })?;
    }
    Ok(())
}

/// The pass: outcomes, then facts, then the team room, each on its own and none holding a write transaction across
/// a network call (round 7: a slow hub must never hold the laptop's database, and facts waiting on the hub never
/// hold the room up).
fn pass_held(app: &mut App, hub: &dyn HubLink, rules: &dyn rules::Outbound, holder: &str) -> Result<Pass> {
    let link = app.read(|r, _| linked(r))?.ok_or_else(|| Error::usage("not linked: `loom link join <hub url>`"))?;
    let mut out = Pass::default();
    match hub.outcomes() {
        Ok(os) => {
            out.outcomes = os.iter().map(|o| o.id.clone()).collect();
            out.adopted = app.write(Source::Sync, |tx, ctx| adopt(tx, ctx, &os))?;
        }
        Err(e) if e.code == crate::error::ErrorCode::Refused => return Err(e),
        Err(e) => {
            out.offline = Some(e.message);
        }
    }
    facts_step(app, hub, rules, holder, &link, &mut out)?;
    if let Some(mut t) = hub.room() {
        let room = room_step(app, &mut *t, holder)?;
        out.room_owed |= room.offline.is_some();
        if out.offline.is_none() {
            out.offline = room.offline.clone();
        }
        out.room = Some(room);
    }
    if let Some(h) = hub.sealed() {
        match sealed::step(app, h) {
            Ok(n) => out.sealed = n,
            Err(e) if e.code == crate::error::ErrorCode::Refused => return Err(e),
            Err(e) => {
                out.room_owed = true;
                out.offline.get_or_insert(e.message);
            }
        }
    }
    if let Some(h) = hub.sealed() {
        match attach::step(app, h) {
            Ok(n) => out.attachments = n,
            Err(e) if e.code == crate::error::ErrorCode::Refused => return Err(e),
            Err(e) => {
                out.room_owed = true;
                out.offline.get_or_insert(e.message);
            }
        }
    }
    match team::step(app, hub, holder) {
        Ok(t) => out.team = t,
        Err(e) if e.code == crate::error::ErrorCode::Refused => return Err(e),
        // A hub without the exchange (older than this laptop) answers 404: the rest of the pass stands.
        Err(e) if e.details.get("status").and_then(Value::as_u64) == Some(404) => {}
        Err(e) => {
            out.room_owed = true;
            out.offline.get_or_insert(e.message);
        }
    }
    Ok(out)
}

fn facts_step(
    app: &mut App,
    hub: &dyn HubLink,
    rules: &dyn rules::Outbound,
    holder: &str,
    link: &Linked,
    out: &mut Pass,
) -> Result<()> {
    let now = app.clock.now();
    if let Some(at) = waiting_until(app, RETRY_AT, now)? {
        out.offline = Some(format!("the hub asked to wait until {at}; facts stay queued"));
        return Ok(());
    }
    // The batch not yet acknowledged goes again exactly as it was (a lost answer must not turn into a different
    // payload under the same fact ids); otherwise the next one is prepared and kept before it is sent.
    let batch = match app.read(|r, _| r.meta(OUTBOX))?.and_then(|b| serde_json::from_str::<Batch>(&b).ok()) {
        Some(b) => b,
        None => {
            let laptop = match app.read(|r, _| r.meta(snapshots::LAPTOP))? {
                Some(id) => id,
                None => {
                    let id = crate::server::random_hex(8)?;
                    app.write(Source::Sync, |tx, _| tx.set_meta(snapshots::LAPTOP, &id))?;
                    id
                }
            };
            let b = app.read(|r, ctx| {
                let private = rules::Private(&ctx.cfg.link.private);
                let mut last: i64 = r.meta(CURSOR)?.and_then(|c| c.parse().ok()).unwrap_or(0);
                let mut sent = rules::Sent::default();
                let mut facts = Vec::new();
                // A first link reads a long history in which most events share nothing: runs of them are passed over
                // here, locally, instead of costing a pass each.
                let started = std::time::Instant::now();
                loop {
                    let q = EventQuery { after_seq: Some(last), limit: Some(BATCH), ..Default::default() };
                    let events = r.events(&q)?;
                    let Some(end) = events.last().map(|e| e.seq) else { break };
                    for e in &events {
                        for f in rules.fact(r, link, e, &mut sent)? {
                            // A leave always goes (ids only): an item moved under private work must not stay on
                            // the card it left.
                            if f.kind == crate::hub::board::ITEM_LEFT || !private.hides(r, &f)? {
                                facts.push(f);
                            }
                        }
                    }
                    last = end;
                    if !facts.is_empty() || events.len() < BATCH || started.elapsed() >= SCAN_FOR {
                        break;
                    }
                }
                facts.extend(rules::leave_private(r, &private, &mut sent, ctx.now)?);
                let mut snaps = std::collections::BTreeMap::new();
                for sn in snapshots::changed(r, ctx, link, &private, &laptop)? {
                    if !private.hides(r, &sn.fact)? {
                        snaps.insert(sn.meta, sn.hash);
                        facts.push(sn.fact);
                    }
                }
                Ok(Batch { id: holder.to_string(), facts, cursor: last, sent: sent.changes(), snaps })
            })?;
            let saved = serde_json::to_string(&b)?;
            app.write(Source::Sync, |tx, _| tx.set_meta(OUTBOX, &saved))?;
            b
        }
    };
    out.cursor = batch.cursor;
    let wait = |app: &mut App, e: &Error| wait_for(app, RETRY_AT, e, now, holder);
    // A batch the hub refuses for good is sent fact by fact: the refused ones are set aside with the hub's reason and
    // the rest go, so one bad fact never holds the queue. Anything else (an outage, a busy hub) leaves the batch to
    // go again as it is.
    let mut refused: Vec<(Fact, String)> = Vec::new();
    for chunk in batch.facts.chunks(crate::hub::api::BATCH_MAX) {
        match hub.push_facts(chunk) {
            Ok(()) => out.facts += chunk.len(),
            Err(e) if e.code == crate::error::ErrorCode::Usage => {
                for f in chunk {
                    match hub.push_facts(std::slice::from_ref(f)) {
                        Ok(()) => out.facts += 1,
                        Err(e) if e.code == crate::error::ErrorCode::Usage => refused.push((f.clone(), e.message)),
                        Err(e) if e.code == crate::error::ErrorCode::Refused => return Err(e),
                        Err(e) => {
                            wait(app, &e)?;
                            out.offline = Some(e.message);
                            return Ok(());
                        }
                    }
                }
            }
            Err(e) if e.code == crate::error::ErrorCode::Refused => return Err(e),
            Err(e) => {
                wait(app, &e)?;
                out.offline = Some(e.message);
                return Ok(());
            }
        }
    }
    out.set_aside = refused.iter().map(|(f, _)| f.id.clone()).collect();
    app.write(Source::Sync, |tx, _| {
        // Only the pass that holds this batch acknowledges it: a batch replaced since (never, under the lease) is
        // left alone.
        let current = tx.meta(OUTBOX)?.and_then(|b| serde_json::from_str::<Batch>(&b).ok()).map(|b| b.id);
        if current.as_deref() != Some(batch.id.as_str()) {
            return Ok(());
        }
        for (f, why) in &refused {
            let row =
                json!({"kind": f.kind, "work": f.work_id, "outcome": f.outcome_id, "reason": why, "at": now, "fact": f});
            tx.set_meta(&format!("{QUARANTINE}{}", f.id), &row.to_string())?;
        }
        for (work, outcome) in &batch.sent {
            match outcome {
                Some(o) => tx.set_meta(&format!("{}{work}", rules::SENT), o)?,
                None => tx.delete_meta(&format!("{}{work}", rules::SENT))?,
            }
        }
        for (key, hash) in &batch.snaps {
            tx.set_meta(key, hash)?;
        }
        tx.set_meta(CURSOR, &batch.cursor.to_string())?;
        tx.set_meta(LAST, &now.to_string())?;
        tx.delete_meta(OUTBOX)?;
        tx.delete_meta(RETRY_AT)
    })?;
    Ok(())
}

/// What a pass says when it no longer holds the link lease: it stops without writing (round 8).
const LOST: &str = "this link pass lost its lease to another one; it stopped without writing";

fn lost() -> Error {
    Error::internal(LOST)
}

fn is_lost(e: &Error) -> bool {
    e.message == LOST
}

/// Whether `holder` holds the link lease now.
fn holds(r: &dyn Reader, holder: &str) -> Result<bool> {
    Ok(r.meta(LEASE)?.is_some_and(|v| v.starts_with(&format!("{holder}|"))))
}

/// Extends `holder`'s link lease from now; false when it no longer holds it.
fn renew_link(app: &mut App, holder: &str) -> Result<bool> {
    let until = app.clock.now().plus(LEASE_FOR);
    app.write(Source::Sync, |tx, _| {
        if !holds(&*tx, holder)? {
            return Ok(false);
        }
        tx.set_meta(LEASE, &format!("{holder}|{until}"))?;
        Ok(true)
    })
}

/// When the hub asked the room to come back (its own deadline, apart from the facts').
const ROOM_RETRY_AT: &str = "link.room_retry_at";

/// Sends `envs` to the hub in chunks. A chunk the hub refuses for good goes envelope by envelope, and the refused
/// ones are set aside (with the hub's reason) and counted as taken; an outage or a busy hub stops with the error.
/// The ids taken.
fn send_room(
    app: &mut App,
    t: &mut dyn TeamTransport,
    envs: &[Envelope],
    now: crate::clock::Ts,
    holder: &str,
) -> Result<Vec<String>> {
    let mut taken = Vec::new();
    let mut refused: Vec<(Envelope, String)> = Vec::new();
    for chunk in envs.chunks(crate::hub::api::BATCH_MAX) {
        // CER-565: renewed before every send, so a long run of sends never outlives the lease.
        if !renew_link(app, holder)? {
            return Err(lost());
        }
        match t.send(chunk) {
            Ok(()) => taken.extend(chunk.iter().map(|e| e.id.clone())),
            Err(e) if e.code == crate::error::ErrorCode::Usage => {
                for env in chunk {
                    if !renew_link(app, holder)? {
                        return Err(lost());
                    }
                    match t.send(std::slice::from_ref(env)) {
                        Ok(()) => taken.push(env.id.clone()),
                        Err(e) if e.code == crate::error::ErrorCode::Usage => refused.push((env.clone(), e.message)),
                        Err(e) => return Err(e),
                    }
                }
            }
            Err(e) => return Err(e),
        }
    }
    if !refused.is_empty() || !taken.is_empty() {
        let ids: Vec<String> = taken.iter().cloned().chain(refused.iter().map(|(e, _)| e.id.clone())).collect();
        app.write(Source::Sync, |tx, ctx| {
            if !holds(&*tx, holder)? {
                return Err(lost());
            }
            for (env, why) in &refused {
                let row = json!({"kind": "envelope", "to": env.to.label(), "reason": why, "at": now});
                tx.set_meta(&format!("{QUARANTINE}{}", env.id), &row.to_string())?;
            }
            ops::team::mark_pushed(tx, ctx, &ids)
        })?;
    }
    Ok(taken)
}

/// The team room's sync in short transactions: read what is queued, send it with no transaction open, mark it
/// sent; pull with no transaction open, then apply what arrived and move the cursor in one short local transaction;
/// send the status answers that produced. The same steps and rules as `ops::team::sync`.
fn room_step(app: &mut App, t: &mut dyn TeamTransport, holder: &str) -> Result<ops::team::Synced> {
    let mut out = ops::team::Synced::default();
    let now = app.clock.now();
    if let Some(at) = waiting_until(app, ROOM_RETRY_AT, now)? {
        out.offline = Some(format!("the hub asked the room to wait until {at}; messages stay queued"));
        return Ok(out);
    }
    let offline = |app: &mut App, e: Error, mut out: ops::team::Synced| -> Result<ops::team::Synced> {
        if is_lost(&e) {
            out.offline = Some(e.message);
            return Ok(out);
        }
        if e.code == crate::error::ErrorCode::Refused {
            return Err(e);
        }
        wait_for(app, ROOM_RETRY_AT, &e, now, holder)?;
        out.offline = Some(e.message);
        Ok(out)
    };
    let queued = app.read(|r, _| ops::team::pending(r))?;
    if !queued.is_empty() {
        match send_room(app, t, &queued, now, holder) {
            Ok(taken) => out.pushed = taken.len(),
            Err(e) => return offline(app, e, out),
        }
    }
    let cursor = app.read(|r, _| ops::team::cursor(r))?;
    let me = app.cfg.me.id.clone();
    if !renew_link(app, holder)? {
        return offline(app, lost(), out);
    }
    let pulled = match t.pull(&me, cursor.as_deref()) {
        Ok(p) => p,
        Err(e) => return offline(app, e, out),
    };
    // Applied only while this pass still holds the lease (round 8): one that lost it on the wire writes nothing.
    let counts = app.write(Source::Sync, |tx, ctx| {
        if !holds(&*tx, holder)? {
            return Err(lost());
        }
        let mut c = ops::team::Synced::default();
        for env in &pulled.envelopes {
            c.pulled += 1;
            match ops::team::receive(tx, ctx, env)? {
                Some(crate::domain::team::rules::Action::Deliver) => c.delivered += 1,
                Some(crate::domain::team::rules::Action::Hold) => c.held += 1,
                Some(crate::domain::team::rules::Action::Drop) => c.dropped += 1,
                None => c.answered += 1,
            }
        }
        if let Some(cur) = &pulled.cursor {
            ops::team::set_cursor(tx, cur)?;
        }
        Ok(c)
    });
    let counts = match counts {
        Ok(c) => c,
        Err(e) => return offline(app, e, out),
    };
    out.pulled = counts.pulled;
    out.delivered = counts.delivered;
    out.held = counts.held;
    out.dropped = counts.dropped;
    out.answered = counts.answered;
    // Answers to status questions go out in the same pass.
    // Round 8: an answer the hub can't take now goes through the same backoff as the first sends; the room's deadline
    // is cleared only once everything went.
    let answers = app.read(|r, _| ops::team::pending(r))?;
    if !answers.is_empty() {
        match send_room(app, t, &answers, now, holder) {
            Ok(taken) => out.pushed += taken.len(),
            Err(e) => return offline(app, e, out),
        }
    }
    app.write(Source::Sync, |tx, _| if holds(&*tx, holder)? { tx.delete_meta(ROOM_RETRY_AT) } else { Ok(()) })?;
    Ok(out)
}

/// How often the board's background link runs a pass.
pub const EVERY: std::time::Duration = std::time::Duration::from_secs(60);

/// The background link at start, on a linked laptop: reads the hub token and the team key once, so any prompt of the
/// system's store comes then, not in the middle of a pass, and every pass uses this process's copy (`system_store`).
fn read_secrets_once(app: &mut App) {
    match linked_hub(app) {
        Ok(None) => return,
        Ok(Some(_)) => {}
        Err(e) => eprintln!("loom serve: team link: {}", e.message),
    }
    if let Err(e) = sealed::key(app) {
        eprintln!("loom serve: team key: {}", e.message);
    }
}

/// `loom serve` keeps the link going while the board is open: a pass a minute on a connection of its own (the
/// board's database thread never waits on the network). A laptop that isn't linked does nothing. Its secrets are read
/// here too: after an upgrade macOS asks the person before the new binary may read them, and the board must answer
/// meanwhile.
pub fn spawn_background(db: PathBuf, cfg: crate::config::Config) {
    let _ = std::thread::Builder::new().name("loom-link".into()).spawn(move || {
        let open = || -> Result<App> {
            Ok(App {
                db: crate::store::Db::open(&db)?,
                cfg: cfg.clone(),
                clock: crate::clock::from_env()?,
                caller: crate::cli::app::Caller::default(),
                json: false,
            })
        };
        match open() {
            Ok(mut app) => read_secrets_once(&mut app),
            Err(e) => eprintln!("loom serve: team link: {}", e.message),
        }
        loop {
            let pass_once = || -> Result<Option<Pass>> {
                let mut app = open()?;
                let Ok(Some(hub)) = linked_hub(&mut app) else { return Ok(None) };
                pass(&mut app, &hub, &rules::AllowList).map(Some)
            };
            if let Err(e) = pass_once() {
                // A refused token may have been replaced (`link join` again): the next pass reads the store anew.
                if e.code == crate::error::ErrorCode::Refused {
                    system_store::forget(&token_secret(&db));
                }
                eprintln!("loom serve: team link: {}", e.message);
            }
            std::thread::sleep(EVERY);
        }
    });
}

#[derive(Debug, Subcommand)]
pub enum LinkCmd {
    /// Link this laptop to a team hub; at a terminal it asks for the laptop token (from the team board, or
    /// `loom hub token new`), else the token comes on stdin. The owner's command.
    Join { url: String },
    /// One pass: pull the outcomes assigned to you, push the shared facts queued since the last pass.
    Sync,
    /// Where the link points, the facts queued and the last pass.
    Status,
    /// Send the facts the hub set aside again (all, or the ones named), say after a hub fix: those it takes now leave
    /// the set-aside list, the rest stay with its new reason.
    Retry {
        /// Set-aside fact ids, as `link status` lists them.
        facts: Vec<String>,
    },
    /// Reserve a migration number (no key: the next free one) or a repo area team-wide, for a new branch.
    Reserve {
        #[arg(value_parser = ["migration", "area"])]
        kind: String,
        repo: String,
        key: Option<String>,
        #[arg(long)]
        branch: Option<String>,
    },
    /// Split a team card into modules on the hub (an agent's plan becomes the team's modules), each landing on its
    /// person's laptop; `--jira` asks the hub for one Jira story per module, each naming its card and feature.
    Split {
        /// The feature's card, such as TEAM-4.
        card: String,
        /// A module as `title` or `title@person` (repeat it, one per module).
        #[arg(long = "module", required = true)]
        modules: Vec<String>,
        #[arg(long)]
        jira: bool,
    },
    /// Stop linking: forget the hub and its token. The owner's command.
    Leave,
}

/// `title@person` as a module (the person after the last `@`, when it is an id).
fn module_arg(m: &str) -> Value {
    match m.rsplit_once('@') {
        Some((t, p)) if !t.trim().is_empty() && !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c)) => {
            json!({"title": t.trim(), "assignee": p})
        }
        _ => json!({"title": m.trim()}),
    }
}

/// CER-746: `loom hub cards`: the team hub's cards still on the board (cancelled ones left out), optionally one
/// column's or one person's, each with its link on the hub.
pub fn cards(app: &mut App, column: Option<&str>, person: Option<&str>) -> Result<Out> {
    let hub = need_hub(app)?;
    let board = hub.shared_items()?;
    let column_for = |stage| match stage {
        Stage::Planned => "shaping",
        Stage::Building => "building",
        Stage::InPr | Stage::Merged => "waiting",
        Stage::OnQa => "on_qa",
        Stage::QaVerified => "verified",
        Stage::InProd => "shipped",
        Stage::Cancelled => "cancelled",
    };
    let rows: Vec<_> = board.into_iter()
        .filter(|item| item.stage != Stage::Cancelled)
        .filter(|item| column.is_none_or(|name| column_for(item.stage) == name))
        .filter(|item| person.is_none_or(|person| item.assignee.as_deref() == Some(person)))
        .collect();
    let text = if rows.is_empty() {
        "no cards on the hub match".into()
    } else {
        rows.iter().map(|item| format!(
            "{}  {}  ({}, {})  {}", item.id, item.title,
            item.assignee.as_deref().unwrap_or("-"), column_for(item.stage), item.link,
        )).collect::<Vec<_>>().join("\n")
    };
    Out::new(&json!({"cards": rows}), text)
}

pub fn run(app: &mut App, cmd: LinkCmd) -> Result<Out> {
    match cmd {
        LinkCmd::Join { url } => {
            app.write(Source::Cli, |_, ctx| ctx.as_owner("only the owner links this laptop to a team hub").map(|_| ()))?;
            let token = crate::sys::read_secret("The laptop token")?.trim().to_string();
            if !token.starts_with(crate::hub::TOKEN_PREFIX) {
                return Err(Error::usage("give the laptop token when asked, or on stdin (it starts with lhub_)"));
            }
            let hub = HttpTransport::new(&url, &token);
            let (person, prefix, token_id) = hub.whoami_token()?;
            let l = Linked { url: hub.url.clone(), person: person.clone(), prefix: prefix.clone() };
            keep_link(app, &l, &token, token_id.as_deref())?;
            sealed::register(app, &hub)?;
            Out::new(&json!({"hub": hub.url, "person": person, "prefix": prefix}), format!("linked to {} as {person}", hub.url))
        }
        LinkCmd::Sync => {
            let hub = need_hub(app)?;
            let p = pass_in_turn(app, &hub, &rules::AllowList, &mut waiting_in_turn())?;
            let _ = desktop::publish(app, &hub);
            if desktop::pull(app, &hub).unwrap_or(false) {
                let _ = room_pass(app, &hub);
            }
            let mut text = match &p.offline {
                _ if p.joined_existing => "shared board refreshed; the background link owns the fact pass".into(),
                Some(why) => format!("the hub is out of reach ({why}); facts stay queued"),
                None => format!("{} outcomes ({} new here), {} facts sent", p.outcomes.len(), p.adopted.len(), p.facts),
            };
            if let Some(r) = &p.room {
                text.push_str(&format!(
                    "; team room: {} sent, {} arrived ({} delivered, {} held for you, {} dropped)",
                    r.pushed, r.pulled, r.delivered, r.held, r.dropped
                ));
            }
            if p.sealed > 0 {
                text.push_str(&format!("; {} secret(s) or file(s) arrived for you (`loom room secret list`)", p.sealed));
            }
            if !p.set_aside.is_empty() {
                text.push_str(&format!("; the hub refused {} (set aside: `loom link status`)", p.set_aside.len()));
            }
            Out::new(&p, text)
        }
        LinkCmd::Status => {
            let s = app.read(|r, _| {
                let cursor: i64 = r.meta(CURSOR)?.and_then(|c| c.parse().ok()).unwrap_or(0);
                let aside: Vec<Value> =
                    set_aside(r)?.into_iter().map(|(id, v)| json!({"fact": id, "detail": v})).collect();
                Ok(json!({"link": linked(r)?, "cursor": cursor, "queued_after": r.last_seq()? - cursor, "last": r.meta(LAST)?,
                    "set_aside": aside}))
            })?;
            let mut text = match s["link"].as_object() {
                None => "not linked".to_string(),
                Some(l) => format!(
                    "linked to {} as {}; {} events since the last pass",
                    l["url"].as_str().unwrap_or(""),
                    l["person"].as_str().unwrap_or(""),
                    s["queued_after"]
                ),
            };
            for a in s["set_aside"].as_array().into_iter().flatten() {
                let d = &a["detail"];
                text.push_str(&format!(
                    "\nset aside {} ({} of {}): {}",
                    a["fact"].as_str().unwrap_or(""),
                    d["kind"].as_str().unwrap_or(""),
                    d["work"].as_str().unwrap_or("-"),
                    d["reason"].as_str().unwrap_or("")
                ));
            }
            Out::new(&s, text)
        }
        LinkCmd::Retry { facts } => {
            let hub = need_hub(app)?;
            let r = retry(app, &hub, &facts, &mut waiting_in_turn())?;
            let mut text = format!("{} sent again and off the set-aside list", r.sent.len());
            if !r.refused.is_empty() {
                text.push_str(&format!("; the hub refused {} again: {} (`loom link status`)", r.refused.len(), r.refused.join(", ")));
            }
            if !r.private.is_empty() {
                text.push_str(&format!("; {} private now, not sent: {}", r.private.len(), r.private.join(", ")));
            }
            if !r.no_copy.is_empty() {
                text.push_str(&format!("; no copy kept to send for {}", r.no_copy.join(", ")));
            }
            if let Some(why) = &r.offline {
                text.push_str(&format!("; the hub is out of reach ({why}), the rest stay set aside"));
            }
            Out::new(&r, text)
        }
        LinkCmd::Reserve { kind, repo, key, branch } => {
            let hub = need_hub(app)?;
            let v = hub.reserve(&kind, &repo, key.as_deref(), branch.as_deref())?;
            let k = v.pointer("/reservation/key").and_then(Value::as_str).unwrap_or("?").to_string();
            Out::new(&v, format!("{kind} {repo} {k} is yours team-wide"))
        }
        LinkCmd::Split { card, modules, jira } => {
            let hub = need_hub(app)?;
            let mods: Vec<Value> = modules.iter().map(|m| module_arg(m)).collect();
            let v = hub.split(&card, &mods, jira)?;
            let ids: Vec<String> =
                v.as_array().into_iter().flatten().filter_map(|c| c["id"].as_str().map(str::to_string)).collect();
            let story = if jira { "; the hub makes a Jira story for each" } else { "" };
            Out::new(&v, format!("{card} split into {}{story}", ids.join(", ")))
        }
        LinkCmd::Leave => {
            app.write(Source::Cli, |_, ctx| ctx.as_owner("only the owner unlinks this laptop").map(|_| ()))?;
            let token = token_secret(app.db.path());
            let cleared = system_store::delete(app.secret_store()?, &token)?;
            remove_unfinished_tokens(&token);
            app.write(Source::Cli, |tx, _| {
                if let Some(left) = linked(&*tx)? {
                    crate::domain::ops::today_board::scope_links(tx, &left.url)?;
                }
                for k in [URL, PERSON, PREFIX, TOKEN_ID, TOKEN_GEN] {
                    tx.delete_meta(k)?;
                }
                Ok(())
            })?;
            let text = if cleared {
                "unlinked".to_string()
            } else {
                format!(
                    "unlinked, but the system's credential store may still hold the hub token: it can't be used here \
                     ({}). Run `loom link leave` again where it can, or revoke the token on the hub",
                    system_store::UNAVAILABLE
                )
            };
            Out::new(&json!({"linked": false, "token_maybe_in_store": !cleared}), text)
        }
    }
}

#[cfg(test)]
mod token_tests {
    use super::*;
    use crate::system_store::fake::Fake;

    fn secret(name: &str) -> Secret {
        let dir = std::env::temp_dir().join(format!("loom-hub-token-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        token_secret(&dir.join("loom.db"))
    }

    /// CER-748: an old `hub.token` moves into the system's store on first use and is deleted; `link join` keeps a
    /// new token in the store only.
    #[test]
    fn an_old_hub_token_file_moves_into_the_store_once() {
        let s = secret("move");
        std::fs::write(s.legacy(), "lhub_old\n").unwrap();
        let store = Fake::default();
        assert_eq!(read_token_in(Some(&store), &s).unwrap(), "lhub_old");
        assert!(!s.file.exists() && !s.legacy().exists(), "the old file is gone");
        assert_eq!(store.only().as_deref(), Some("lhub_old"));
        assert_eq!(read_token_in(Some(&store), &s).unwrap(), "lhub_old", "later reads use the store");
        write_token_in(Some(&store), &s, "https://hub.example", "lhub_new").unwrap();
        assert_eq!((store.only().as_deref(), s.file.exists()), (Some("https://hub.example\nlhub_new"), false));
        system_store::delete(Some(&store), &s).unwrap();
        assert!(read_token_in(Some(&store), &s).is_err(), "`link leave` removes it");
        let _ = std::fs::remove_dir_all(s.legacy().parent().unwrap());
    }

    /// A database that proves its owner keeps its hub token and team key in the system's store whichever process
    /// opened it: the desktop's embedded instance reads what the CLI's `link join` and sealed commands kept there,
    /// and makes no file of its own. A test database keeps both in files.
    #[test]
    fn an_embedded_instance_reads_the_secrets_the_cli_kept_in_the_store() {
        use crate::cli::app::Caller;
        use crate::domain::team::sealed::LaptopKey;
        let dir = secret("embedded").legacy().parent().unwrap().to_path_buf();
        let db = dir.join("loom.db");
        crate::store::Db::open(&db).unwrap().write(|tx| tx.delete_meta(crate::owner::META_KEY)).unwrap();
        let cli = system_store::for_db(true);
        write_token_in(cli, &token_secret(&db), "https://hub.example", "lhub_cli").unwrap();
        let key = LaptopKey::load_or_create(cli, &db, &mut sealed::Marked(&mut crate::store::Db::open(&db).unwrap())).unwrap();

        let embedded = |db: &std::path::Path| {
            let cfg = crate::config::Config::layered("", "test").unwrap();
            let clock = Box::new(crate::clock::FixedClock::new("2026-12-01T10:00:00Z".parse().unwrap()));
            let mut app = App::open_embedded(cfg, db, Caller::default(), clock).unwrap();
            let link = Linked { url: "https://hub.example".into(), person: "acme-ana".into(), prefix: "TEAM".into() };
            app.write(Source::Sync, |tx, _| set_linked(tx, &link)).unwrap();
            app
        };
        let mut app = embedded(&db);
        assert_eq!(linked_hub(&mut app).unwrap().unwrap().token, "lhub_cli", "the CLI's token, from the store");
        assert_eq!(sealed::key(&mut app).unwrap().public_hex(), key.public_hex(), "the CLI's team key");
        for f in [dir.join(TOKEN_FILE), dir.join("team.key"), dir.join("vault/hub.token"), dir.join("vault/team.key")] {
            assert!(!f.exists(), "no file beside the database or in its vault folder: {}", f.display());
        }

        let test_db = dir.join("test").join("loom.db");
        std::fs::create_dir_all(test_db.parent().unwrap()).unwrap();
        let mut test_app = embedded(&test_db);
        assert!(test_app.secret_store().unwrap().is_none(), "a test database uses no store");
        assert!(linked_hub(&mut test_app).is_err(), "and the store's token is not its own");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A running process (the board, the desktop) follows a `link join` made elsewhere without restarting: to another
    /// hub, to the same hub with a new token, and by a join that kept no TOKEN_GEN.
    #[test]
    fn a_running_process_follows_a_new_link_join() {
        let dir = secret("rejoin").legacy().parent().unwrap().to_path_buf();
        let db = dir.join("loom.db");
        crate::store::Db::open(&db).unwrap().write(|tx| tx.delete_meta(crate::owner::META_KEY)).unwrap();
        let open = || App {
            db: crate::store::Db::open(&db).unwrap(),
            cfg: crate::config::Config::layered("", "test").unwrap(),
            clock: Box::new(crate::clock::FixedClock::new("2026-12-01T10:00:00Z".parse().unwrap())),
            caller: crate::cli::app::Caller::default(),
            json: false,
        };
        let (mut serve, mut cli) = (open(), open());
        let link = |url: &str| Linked { url: url.into(), person: "acme-ana".into(), prefix: "TEAM".into() };
        let hub = |app: &mut App| linked_hub(app).map(|h| h.map(|h| (h.url, h.token)));
        let generation = |app: &mut App| app.db.read(|r| r.meta(TOKEN_GEN)).unwrap();

        keep_link(&mut cli, &link("https://a.example"), "lhub_a", None).unwrap();
        let first = generation(&mut cli);
        assert!(first.is_some());
        assert_eq!(hub(&mut serve).unwrap(), Some(("https://a.example".into(), "lhub_a".into())));
        keep_link(&mut cli, &link("https://a.example"), "lhub_a", None).unwrap();
        assert_ne!(generation(&mut cli), first, "every join keeps a fresh TOKEN_GEN");

        // A join in another process: the store and the link change, this process's copy doesn't.
        let store = system_store::fake::this_thread();
        let mut joined_elsewhere = |url: &str, token: &str, fresh: Option<&str>| {
            store.put(&token_secret(&db), &format!("{url}\n{token}"));
            cli.write(Source::Cli, |tx, _| {
                set_linked(tx, &link(url))?;
                fresh.map_or(Ok(()), |g| tx.set_meta(TOKEN_GEN, g))
            })
            .unwrap();
        };
        joined_elsewhere("https://b.example", "lhub_b", Some("g-b"));
        assert_eq!(hub(&mut serve).unwrap(), Some(("https://b.example".into(), "lhub_b".into())), "another hub");
        joined_elsewhere("https://b.example", "lhub_b2", Some("g-b2"));
        assert_eq!(hub(&mut serve).unwrap(), Some(("https://b.example".into(), "lhub_b2".into())), "a new token");
        joined_elsewhere("https://c.example", "lhub_c", None);
        assert_eq!(hub(&mut serve).unwrap(), Some(("https://c.example".into(), "lhub_c".into())), "no TOKEN_GEN");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The person answered Deny to macOS's prompt for the hub token. The desktop's link loop and every other
    /// use in this process get that refusal back without asking again, so no prompt comes back every 500 ms and no
    /// command waits on the token's lock behind one; the refusal says what to do.
    #[test]
    fn a_denied_hub_token_is_asked_for_once() {
        let dir = secret("denied").legacy().parent().unwrap().to_path_buf();
        let db = dir.join("loom.db");
        crate::store::Db::open(&db).unwrap().write(|tx| tx.delete_meta(crate::owner::META_KEY)).unwrap();
        let mut app = App {
            db: crate::store::Db::open(&db).unwrap(),
            cfg: crate::config::Config::layered("", "test").unwrap(),
            clock: Box::new(crate::clock::FixedClock::new("2026-12-01T10:00:00Z".parse().unwrap())),
            caller: crate::cli::app::Caller::default(),
            json: false,
        };
        let link = Linked { url: "https://hub.example".into(), person: "acme-ana".into(), prefix: "TEAM".into() };
        keep_link(&mut app, &link, "lhub_denied", None).unwrap();
        let store = system_store::fake::this_thread();
        system_store::forget(&token_secret(&db).under(app.db.read(|r| r.meta(TOKEN_GEN)).unwrap().unwrap_or_default()));
        store.denies.set(true);
        let before = store.reads.get();
        for _ in 0..2 {
            let e = linked_hub(&mut app).err().expect("a refused read is an error");
            assert!(system_store::is_denied(&e), "{}", e.message);
        }
        assert_eq!(store.reads.get(), before + 1, "two linked_hub calls reach the store once");
        store.denies.set(false);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// acme-bo's laptop (its `app`) linked to a hub, and a teammate whose key it trusts on first use.
    struct Receiver {
        dir: std::path::PathBuf,
        app: App,
        hub: HttpTransport,
        ana: HttpTransport,
        ana_key: crate::domain::team::sealed::LaptopKey,
        team_key: Secret,
    }

    impl Receiver {
        fn new(name: &str) -> Receiver {
            use crate::clock::Ts;
            use crate::domain::team::sealed::LaptopKey;
            use crate::hub::{HubConfig, HubState, model::Person};
            use crate::store::hub::{HubStore, SqliteHub};

            struct At(Ts);
            impl crate::clock::Clock for At {
                fn now(&self) -> Ts {
                    self.0
                }
            }
            let dir = secret(name).file.parent().unwrap().to_path_buf();
            let db = dir.join("loom.db");
            let now: Ts = "2026-12-01T10:00:00Z".parse().unwrap();
            crate::store::Db::open(&db).unwrap().write(|tx| tx.delete_meta(crate::owner::META_KEY)).unwrap();

            let hub_db = std::sync::Arc::new(SqliteHub::open(&dir.join("hub.db")).unwrap());
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let cfg = HubConfig { prefix: "TEAM".into() };
            let state = std::sync::Arc::new(HubState { db: hub_db.clone(), cfg, clock: Box::new(At(now)) });
            std::thread::spawn(move || crate::hub::serve_on(listener, state));
            let token = |id: &str| {
                let person = Person { id: id.into(), name: None, email: None, issuer: None, subject: None, created_at: now };
                hub_db.upsert_person(&person).unwrap();
                crate::hub::issue_token(&*hub_db, id, "laptop", now).unwrap().1
            };
            let (ana, bo) = (HttpTransport::new(&url, &token("acme-ana")), token("acme-bo"));

            let mut cfg = crate::config::Config::layered("", "test").unwrap();
            cfg.me.id = "acme-bo".into();
            cfg.team.members =
                vec![crate::config::SelfConfig { id: "acme-ana".into(), name: None, gh_login: None, aliases: vec![] }];
            let mut app = App {
                db: crate::store::Db::open(&db).unwrap(),
                cfg,
                clock: Box::new(crate::clock::FixedClock::new(now)),
                caller: crate::cli::app::Caller::default(),
                json: false,
            };
            let link = Linked { url: url.clone(), person: "acme-bo".into(), prefix: "TEAM".into() };
            keep_link(&mut app, &link, &bo, None).unwrap();
            let hub = HttpTransport::new(&url, &bo);
            sealed::register(&mut app, &hub).unwrap();

            let ana_key = LaptopKey::generate();
            ana.put_key(&ana_key.public_hex(), true, true, true).unwrap();
            let team_key = Secret::new(&db, "team.key", "the team key", |_| true);
            Receiver { dir, app, hub, ana, ana_key, team_key }
        }

        /// Ana seals `bytes` for this laptop as send `id`, and the laptop's pass lists it.
        fn sent(&mut self, id: &str, kind: crate::domain::team::sealed::SealedKind, name: Option<&str>, bytes: &[u8]) {
            let to = self.ana.keys("acme-bo").unwrap().remove(0);
            let payload = crate::domain::team::sealed::Payload {
                kind,
                label: "for QA".into(),
                name: name.map(str::to_string),
                session: None,
                bytes: bytes.to_vec(),
            };
            let boxed = self.ana_key.seal(&to.public_key, &payload).unwrap();
            self.ana
                .send_copy(&json!({
                    "send_id": id, "kind": kind, "to_person": "acme-bo", "to_token": to.token_id, "label": "for QA",
                    "name": name, "size": bytes.len(), "nonce": boxed.nonce, "ciphertext": boxed.ciphertext,
                }))
                .unwrap();
            assert_eq!(sealed::step(&mut self.app, &self.hub).unwrap(), 1);
        }

        /// The next use of the team key asks the store, as a process that starts now.
        fn asks_again(&self) {
            system_store::start_over(&self.team_key);
        }
    }

    impl Drop for Receiver {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    /// The hub deletes every copy of a send as it hands one out, so the laptop's key is made sure of first: refused by
    /// the person, locked away or gone from the store, the send waits on the hub and opens once the key is back.
    #[test]
    fn a_send_stays_on_the_hub_until_this_laptop_can_open_it() {
        let mut bo = Receiver::new("send-waits");
        bo.sent("01SEND", crate::domain::team::sealed::SealedKind::Secret, None, b"v1");
        let store = system_store::fake::this_thread();
        let Held::Value(kept) = system_store::load(store, &bo.team_key).unwrap() else { panic!("no team key") };
        let refused = |bo: &mut Receiver, why: &str| {
            bo.asks_again();
            let e = sealed::take(&mut bo.app, Source::Ui, "01SEND").unwrap_err();
            assert_eq!(e.code, crate::error::ErrorCode::Refused, "{why}: {}", e.message);
            assert_eq!(bo.hub.waiting().unwrap().len(), 1, "{why}: it still waits on the hub");
        };
        store.denies.set(true);
        refused(&mut bo, "the person said no");
        store.denies.set(false);
        store.set_usable(false);
        refused(&mut bo, "the store is locked");
        store.set_usable(true);
        system_store::delete(Some(store), &bo.team_key).unwrap();
        refused(&mut bo, "the key is gone, and a new one opens nothing sealed for it");

        store.put(&bo.team_key, &kept);
        bo.asks_again();
        assert_eq!(sealed::take(&mut bo.app, Source::Ui, "01SEND").unwrap().bytes, b"v1");
        assert!(bo.hub.waiting().unwrap().is_empty());
    }

    /// The folder a file is saved in is the person's, and a key prompt can stay open for long: what they put under the
    /// file's name meanwhile is neither removed by a refusal nor written over. The name is the one the file was sealed
    /// with, whatever the list said.
    #[test]
    fn a_received_file_never_touches_the_persons_own() {
        let mut bo = Receiver::new("file-lands");
        bo.sent("01FILE", crate::domain::team::sealed::SealedKind::File, Some("report.txt"), b"theirs");
        let store = system_store::fake::this_thread();
        let downloads = bo.dir.join("downloads");
        std::fs::create_dir_all(&downloads).unwrap();
        let mine = downloads.join("report.txt");
        let files = || {
            let all = std::fs::read_dir(&downloads).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap());
            all.collect::<std::collections::BTreeSet<_>>().into_iter().collect::<Vec<_>>()
        };
        let mut get = |denies: bool| {
            bo.asks_again();
            let written = mine.clone();
            let write = move || std::fs::write(&written, "mine").unwrap();
            *store.meanwhile.borrow_mut() = Some(Box::new(write));
            store.denies.set(denies);
            let mut w = bo.app.read(|r, ctx| sealed::find(r, ctx.now, "01FILE")).unwrap();
            w.name = Some("renamed.txt".into());
            let got = sealed::take_into(&mut bo.app, Source::Ui, &w, &downloads);
            assert!(store.meanwhile.borrow().is_none(), "the prompt was shown");
            got
        };
        assert!(get(true).is_err());
        assert_eq!((files(), std::fs::read(&mine).unwrap()), (vec!["report.txt".to_string()], b"mine".to_vec()));

        let (_, path) = get(false).unwrap();
        assert_eq!(path, downloads.join("report-1.txt"), "the sealed name, numbered");
        assert_eq!((std::fs::read(&path).unwrap(), std::fs::read(&mine).unwrap()), (b"theirs".to_vec(), b"mine".to_vec()));
        assert_eq!(files(), ["report-1.txt", "report.txt"], "nothing else is left");
    }

    /// With nothing in its way the file has the name it was sealed with, not the one the list gave it.
    #[test]
    fn a_received_file_has_the_name_it_was_sealed_with() {
        let mut bo = Receiver::new("file-name");
        bo.sent("01FILE", crate::domain::team::sealed::SealedKind::File, Some("report.txt"), b"theirs");
        let mut w = bo.app.read(|r, ctx| sealed::find(r, ctx.now, "01FILE")).unwrap();
        w.name = Some("renamed.txt".into());
        let (_, path) = sealed::take_into(&mut bo.app, Source::Ui, &w, &bo.dir).unwrap();
        assert_eq!(path, bo.dir.join("report.txt"));
        assert!(!bo.dir.join("renamed.txt").exists());
    }

    /// A store that is unusable for a while (a locked keychain over ssh, no session bus) costs nothing: once the
    /// team key has been in the store, a process that finds the store unusable refuses instead of making a second
    /// key, and a hub token `link join` kept in a file meanwhile moves into the store when it is back.
    #[test]
    fn a_store_that_comes_back_keeps_one_team_key_and_the_newer_hub_token() {
        let dir = secret("comes-back").legacy().parent().unwrap().to_path_buf();
        let db = dir.join("loom.db");
        crate::store::Db::open(&db).unwrap().write(|tx| tx.delete_meta(crate::owner::META_KEY)).unwrap();
        let mut app = App {
            db: crate::store::Db::open(&db).unwrap(),
            cfg: crate::config::Config::layered("", "test").unwrap(),
            clock: Box::new(crate::clock::FixedClock::new("2026-12-01T10:00:00Z".parse().unwrap())),
            caller: crate::cli::app::Caller::default(),
            json: false,
        };
        let store = system_store::fake::this_thread();
        // Another process: it has no copy of its own yet.
        let team_key = Secret::new(&db, "team.key", "the team key", |_| true);
        let another_process = || system_store::forget(&team_key);

        let key = sealed::key(&mut app).unwrap().public_hex();
        assert!(app.db.read(|r| r.meta("team.key_in_store")).unwrap().is_some(), "marked before any other process sees it");
        store.set_usable(false);
        another_process();
        let refused = sealed::key(&mut app).err().expect("no second key while the store is away");
        assert_eq!(refused.code, crate::error::ErrorCode::Refused, "{}", refused.message);
        assert!(!dir.join("vault/team.key").exists() && !dir.join("team.key").exists(), "no key file was made");
        store.set_usable(true);
        another_process();
        assert_eq!(sealed::key(&mut app).unwrap().public_hex(), key, "the one key, back from the store");

        let link = Linked { url: "https://hub.example".into(), person: "acme-ana".into(), prefix: "TEAM".into() };
        keep_link(&mut app, &link, "lhub_first", None).unwrap();
        store.set_usable(false);
        keep_link(&mut app, &link, "lhub_newer", None).unwrap();
        assert!(dir.join("vault").join(TOKEN_FILE).exists(), "kept in its file while the store is away");
        store.set_usable(true);
        assert_eq!(linked_hub(&mut app).unwrap().unwrap().token, "lhub_newer", "the newer token wins");
        assert!(!dir.join("vault").join(TOKEN_FILE).exists(), "moved into the store");
        assert_eq!(read_token_in(Some(store), &token_secret(&db)).unwrap(), "https://hub.example\nlhub_newer");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The record check takes exactly what `read_token` reads: `lhub_…` alone, or `<url>\nlhub_…`, one word each.
    #[test]
    fn the_record_check_is_the_parser() {
        let s = secret("record");
        system_store::private_folder(s.file.parent().unwrap()).unwrap();
        assert_eq!(token_record("lhub_a"), Some((None, "lhub_a")));
        assert_eq!(token_record("https://hub.example\nlhub_a\n"), Some((Some("https://hub.example"), "lhub_a")));
        for good in ["lhub_a", "https://hub.example\nlhub_a\n"] {
            std::fs::write(&s.file, good).unwrap();
            assert!(s.read_file().unwrap().is_some(), "{good:?}");
        }
        for bad in ["https://hub.example\nlhub_a\nlhub_b", "https://hub.example\nnot-a-token", "lhub_a b", "https://a b\nlhub_a", ""] {
            assert_eq!(token_record(bad), None, "{bad:?}");
            std::fs::write(&s.file, bad).unwrap();
            assert_eq!(s.read_file().unwrap(), None, "{bad:?}");
        }
        let _ = std::fs::remove_dir_all(s.legacy().parent().unwrap());
    }

    /// `link leave` where the store can't be used says the token is still in it: the hub still takes it.
    #[test]
    fn leaving_with_a_store_that_cant_be_used_says_it_may_still_hold_the_token() {
        let dir = secret("leave").legacy().parent().unwrap().to_path_buf();
        let db = dir.join("loom.db");
        crate::store::Db::open(&db).unwrap().write(|tx| tx.delete_meta(crate::owner::META_KEY)).unwrap();
        let mut app = App {
            db: crate::store::Db::open(&db).unwrap(),
            cfg: crate::config::Config::layered("", "test").unwrap(),
            clock: Box::new(crate::clock::FixedClock::new("2026-12-01T10:00:00Z".parse().unwrap())),
            caller: crate::cli::app::Caller::default(),
            json: false,
        };
        let store = system_store::fake::this_thread();
        let link = Linked { url: "https://hub.example".into(), person: "acme-ana".into(), prefix: "TEAM".into() };
        keep_link(&mut app, &link, "lhub_a", None).unwrap();
        store.set_usable(false);
        let out = run(&mut app, LinkCmd::Leave).unwrap();
        assert_eq!(out.json["token_maybe_in_store"], json!(true));
        assert!(out.text.contains("may still hold the hub token"), "{}", out.text);
        assert!(!out.text.contains("start the board"), "a reason that fits any command: {}", out.text);
        store.set_usable(true);
        assert!(store.only().is_some(), "the item is still there");
        keep_link(&mut app, &link, "lhub_a", None).unwrap();
        let out = run(&mut app, LinkCmd::Leave).unwrap();
        assert_eq!((out.json["token_maybe_in_store"].clone(), out.text.as_str()), (json!(false), "unlinked"));
        assert_eq!(store.only(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// CER-748: with no usable store the token stays in its 0600 file; a test database uses the file and no store.
    #[test]
    fn without_a_store_the_hub_token_stays_in_its_0600_file() {
        let s = secret("file");
        let none = Fake::unusable();
        write_token_in(Some(&none), &s, "https://hub.example", "lhub_kept").unwrap();
        assert_eq!(read_token_in(Some(&none), &s).unwrap(), "https://hub.example\nlhub_kept");
        if cfg!(unix) {
            assert_eq!(crate::sys::mode(&std::fs::metadata(&s.file).unwrap()), Some(0o600));
        }
        write_token_in(None, &s, "https://hub.example", "lhub_test").unwrap();
        assert_eq!(read_token_in(None, &s).unwrap(), "https://hub.example\nlhub_test");
        let _ = std::fs::remove_dir_all(s.legacy().parent().unwrap());
    }

    /// Review of #8 round 2, S2 (D-1742): the secrets are protected where they are stored. The hub token's file, and
    /// every temporary copy a write makes, are in the vault folder (0700), never beside the data; an older build's
    /// file beside the database moves in at the next read.
    #[test]
    fn the_hub_tokens_file_and_its_temporary_copies_stay_in_the_vault_folder() {
        let s = secret("at-rest");
        let (vault, data) = (s.file.parent().unwrap().to_path_buf(), s.legacy().parent().unwrap().to_path_buf());
        assert_eq!(vault, data.join("vault"));
        let beside = || {
            let mut names: Vec<String> =
                std::fs::read_dir(&data).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
            names.sort();
            names
        };
        write_token_in(None, &s, "https://hub.example", "lhub_one").unwrap();
        write_token_in(None, &s, "https://hub.example", "lhub_two").unwrap();
        assert_eq!(beside(), vec!["vault".to_string()], "nothing of the token beside the data");
        let in_vault: Vec<_> = std::fs::read_dir(&vault).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(in_vault, vec![std::ffi::OsString::from(TOKEN_FILE)], "the writes left no temporary copy");
        if cfg!(unix) {
            assert_eq!(crate::sys::mode(&std::fs::metadata(&vault).unwrap()), Some(0o700), "only its owner enters it");
            assert_eq!(crate::sys::mode(&std::fs::metadata(&s.file).unwrap()), Some(0o600));
        }

        std::fs::write(s.legacy(), "https://hub.example\nlhub_old_build").unwrap();
        assert_eq!(read_token_in(None, &s).unwrap(), "https://hub.example\nlhub_old_build", "an older build's newer token");
        assert!(!s.legacy().exists(), "moved into the vault folder in one rename");
        if cfg!(unix) {
            assert_eq!(crate::sys::mode(&std::fs::metadata(&s.file).unwrap()), Some(0o600));
        }
        std::fs::write(data.join(format!("{TOKEN_FILE}.new.1.ab")), "x").unwrap();
        std::fs::write(vault.join(format!("{TOKEN_FILE}.new.2.cd")), "x").unwrap();
        remove_unfinished_tokens(&s);
        assert!(beside().iter().all(|n| !n.contains(".new")), "an older build's crashed write goes too");
        assert!(std::fs::read_dir(&vault).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().contains(".new")));
        let _ = std::fs::remove_dir_all(&data);
    }
}

#[cfg(test)]
mod split_tests {
    use serde_json::json;

    #[test]
    fn a_module_is_a_title_with_an_optional_person() {
        assert_eq!(super::module_arg("Send job@ana"), json!({"title": "Send job", "assignee": "ana"}));
        assert_eq!(super::module_arg(" Mail a@b c "), json!({"title": "Mail a@b c"}));
        assert_eq!(super::module_arg("Templates"), json!({"title": "Templates"}));
    }
}
