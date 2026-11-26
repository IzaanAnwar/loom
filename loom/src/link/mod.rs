//! This laptop's link to the team hub (CER-561). loom.db stays the source of truth and keeps working offline; the
//! link only pushes copies of the facts the outbound rules let out and pulls what is addressed to this laptop's
//! person: the outcomes assigned to them, which appear here as the parent items of their agent tasks with the same
//! id as on the team board, and team room envelopes.
//!
//! The outbox is the event log itself: a pass sends the shared facts after the cursor (meta `link.cursor`) and moves
//! the cursor only when the hub took them, so an offline laptop queues by doing nothing and a retry after a lost
//! answer is deduped by the hub (a fact's id is its event's id).

pub mod rules;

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
use crate::store::{EventQuery, Reader, Tx};

const URL: &str = "link.hub";
const PERSON: &str = "link.person";
const PREFIX: &str = "link.prefix";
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
}
/// The token file next to loom.db (0600): the hooks keep agents out of that directory.
pub const TOKEN_FILE: &str = "hub.token";
/// Events read per pass; a long offline spell catches up over several passes.
const BATCH: usize = 1_000;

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
    tx.set_meta(URL, &l.url)?;
    tx.set_meta(PERSON, &l.person)?;
    tx.set_meta(PREFIX, &l.prefix)
}

fn token_path(app: &App) -> PathBuf {
    app.db.path().parent().map(|d| d.join(TOKEN_FILE)).unwrap_or_else(|| PathBuf::from(TOKEN_FILE))
}

fn read_token(app: &App) -> Result<String> {
    let t = std::fs::read_to_string(token_path(app))
        .map_err(|_| Error::usage("this laptop has no hub token: the owner runs `loom link join <hub url>`"))?;
    Ok(t.trim().to_string())
}

fn write_token(path: &std::path::Path, token: &str) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path)?;
    f.write_all(token.as_bytes())?;
    Ok(())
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
        let v = self.call("GET", "/hub/v1/whoami", None)?;
        let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
        match (s("person"), s("prefix")) {
            (Some(p), Some(x)) => Ok((p, x)),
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
    fn room(&self) -> Option<HttpTransport> {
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
    fn room(&self) -> Option<HttpTransport> {
        Some(self.clone())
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

/// The outcomes assigned to this person become local items with the same id (their agent tasks hang under them);
/// one already here keeps its local facts and gets the team board's title.
pub fn adopt(tx: &mut dyn Tx, ctx: &Ctx, outcomes: &[Outcome]) -> Result<Vec<String>> {
    let mut made = Vec::new();
    for o in outcomes {
        match tx.work(&o.id)? {
            Some(_) => {}
            None => {
                let input = crate::domain::input::WorkCreate {
                    title: o.title.clone(),
                    body_md: format!("Assigned on the team board ({}). Its stage rolls up from the items under it.", o.id),
                    kind: Some(WorkType::Feature),
                    repo: o.repo.clone(),
                    horizon: Some(Horizon::Now),
                    ..Default::default()
                };
                let num: i64 = o.id.rsplit_once('-').and_then(|(_, n)| n.parse().ok()).unwrap_or(0);
                ops::work::create_team(tx, ctx, &input, &o.id, num)?;
                made.push(o.id.clone());
            }
        }
    }
    Ok(made)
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

pub fn pass(app: &mut App, hub: &dyn HubLink, rules: &dyn rules::Outbound) -> Result<Pass> {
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
        return Ok(Pass { offline: Some("another link pass is running; this one waits its turn".into()), ..Default::default() });
    }
    let done = pass_held(app, hub, rules, &holder);
    let _ = app.write(Source::Sync, |tx, _| {
        if tx.meta(LEASE)?.is_some_and(|v| v.starts_with(&format!("{holder}|"))) {
            tx.delete_meta(LEASE)?;
        }
        Ok(())
    });
    done
}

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
    // The hub asked to come back later: nothing is sent before then. A deadline set in the clock's future, or
    // further ahead than the cap, is void (round 6: a clock set back must not hold the queue for years).
    let now = app.clock.now();
    let deadline = app.read(|r, _| Ok(r.meta(RETRY_AT)?))?.and_then(|v| {
        let (set, at) = v.split_once('|')?;
        Some((set.parse::<crate::clock::Ts>().ok()?, at.parse::<crate::clock::Ts>().ok()?))
    });
    if let Some((set, at)) = deadline
        && now >= set
        && now < at
        && at.secs_since(now) <= RETRY_CAP.as_secs() as i64
    {
        out.offline = Some(format!("the hub asked to wait until {at}; facts stay queued"));
        return Ok(out);
    }
    // The batch not yet acknowledged goes again exactly as it was (a lost answer must not turn into a different
    // payload under the same fact ids); otherwise the next one is prepared and kept before it is sent.
    let batch = match app.read(|r, _| r.meta(OUTBOX))?.and_then(|b| serde_json::from_str::<Batch>(&b).ok()) {
        Some(b) => b,
        None => {
            let b = app.read(|r, _| {
                let cursor: i64 = r.meta(CURSOR)?.and_then(|c| c.parse().ok()).unwrap_or(0);
                let q = EventQuery { after_seq: Some(cursor), limit: Some(BATCH), ..Default::default() };
                let events = r.events(&q)?;
                let last = events.last().map(|e| e.seq).unwrap_or(cursor);
                let mut sent = rules::Sent::default();
                let mut facts = Vec::new();
                for e in &events {
                    facts.extend(rules.fact(r, &link, e, &mut sent)?);
                }
                Ok(Batch { id: holder.to_string(), facts, cursor: last, sent: sent.changes() })
            })?;
            let saved = serde_json::to_string(&b)?;
            app.write(Source::Sync, |tx, _| tx.set_meta(OUTBOX, &saved))?;
            b
        }
    };
    out.cursor = batch.cursor;
    let wait = |app: &mut App, e: &Error| -> Result<()> {
        if let Some(secs) = e.details.get("retry_after").and_then(Value::as_u64) {
            let at = now.plus(std::time::Duration::from_secs(secs).min(RETRY_CAP));
            app.write(Source::Sync, |tx, _| tx.set_meta(RETRY_AT, &format!("{now}|{at}")))?;
        }
        Ok(())
    };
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
                            return Ok(out);
                        }
                    }
                }
            }
            Err(e) if e.code == crate::error::ErrorCode::Refused => return Err(e),
            Err(e) => {
                wait(app, &e)?;
                out.offline = Some(e.message);
                return Ok(out);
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
            let row = json!({"kind": f.kind, "work": f.work_id, "outcome": f.outcome_id, "reason": why, "at": now});
            tx.set_meta(&format!("{QUARANTINE}{}", f.id), &row.to_string())?;
        }
        for (work, outcome) in &batch.sent {
            match outcome {
                Some(o) => tx.set_meta(&format!("{}{work}", rules::SENT), o)?,
                None => tx.delete_meta(&format!("{}{work}", rules::SENT))?,
            }
        }
        tx.set_meta(CURSOR, &batch.cursor.to_string())?;
        tx.set_meta(LAST, &now.to_string())?;
        tx.delete_meta(OUTBOX)?;
        tx.delete_meta(RETRY_AT)
    })?;
    // The team room rides the same pass, under the same lease: its outbox goes, what arrived is pulled and passed
    // through this laptop's inbound rules (requests and hand-overs held for the owner by default).
    if let Some(mut t) = hub.room() {
        let room = app.write(Source::Sync, |tx, ctx| ops::team::sync(tx, ctx, &mut t))?;
        if out.offline.is_none() {
            out.offline = room.offline.clone();
        }
        out.room = Some(room);
    }
    Ok(out)
}

/// How often the board's background link runs a pass.
pub const EVERY: std::time::Duration = std::time::Duration::from_secs(60);

/// `loom serve` keeps the link going while the board is open: a pass a minute on a connection of its own (the
/// board's database thread never waits on the network). A laptop that isn't linked does nothing.
pub fn spawn_background(db: PathBuf, cfg: crate::config::Config) {
    let _ = std::thread::Builder::new().name("loom-link".into()).spawn(move || {
        loop {
            let pass_once = || -> Result<Option<Pass>> {
                let mut app = App {
                    db: crate::store::Db::open(&db)?,
                    cfg: cfg.clone(),
                    clock: crate::clock::from_env()?,
                    caller: crate::cli::app::Caller::default(),
                    json: false,
                };
                let Some(link) = app.read(|r, _| linked(r))? else { return Ok(None) };
                let Ok(token) = read_token(&app) else { return Ok(None) };
                pass(&mut app, &HttpTransport::new(&link.url, &token), &rules::AllowList).map(Some)
            };
            if let Err(e) = pass_once() {
                eprintln!("loom serve: team link: {}", e.message);
            }
            std::thread::sleep(EVERY);
        }
    });
}

#[derive(Debug, Subcommand)]
pub enum LinkCmd {
    /// Link this laptop to a team hub; the laptop token (from the team board, or `loom hub token new`) comes on
    /// stdin. The owner's command.
    Join { url: String },
    /// One pass: pull the outcomes assigned to you, push the shared facts queued since the last pass.
    Sync,
    /// Where the link points, the facts queued and the last pass.
    Status,
    /// Reserve a migration number (no key: the next free one) or a repo area team-wide, for a new branch.
    Reserve {
        #[arg(value_parser = ["migration", "area"])]
        kind: String,
        repo: String,
        key: Option<String>,
        #[arg(long)]
        branch: Option<String>,
    },
    /// Stop linking: forget the hub and its token. The owner's command.
    Leave,
}

pub fn run(app: &mut App, cmd: LinkCmd) -> Result<Out> {
    match cmd {
        LinkCmd::Join { url } => {
            app.write(Source::Cli, |_, ctx| ctx.as_owner("only the owner links this laptop to a team hub").map(|_| ()))?;
            let mut token = String::new();
            std::io::Read::read_to_string(&mut std::io::stdin(), &mut token)?;
            let token = token.trim().to_string();
            if !token.starts_with(crate::hub::TOKEN_PREFIX) {
                return Err(Error::usage("give the laptop token on stdin (it starts with lhub_)"));
            }
            let hub = HttpTransport::new(&url, &token);
            let (person, prefix) = hub.whoami()?;
            write_token(&token_path(app), &token)?;
            let l = Linked { url: hub.url.clone(), person: person.clone(), prefix: prefix.clone() };
            app.write(Source::Cli, |tx, _| set_linked(tx, &l))?;
            Out::new(&json!({"hub": hub.url, "person": person, "prefix": prefix}), format!("linked to {} as {person}", hub.url))
        }
        LinkCmd::Sync => {
            let link = app.read(|r, _| linked(r))?.ok_or_else(|| Error::usage("not linked: `loom link join <hub url>`"))?;
            let hub = HttpTransport::new(&link.url, &read_token(app)?);
            let p = pass(app, &hub, &rules::AllowList)?;
            let mut text = match &p.offline {
                Some(why) => format!("the hub is out of reach ({why}); facts stay queued"),
                None => format!("{} outcomes ({} new here), {} facts sent", p.outcomes.len(), p.adopted.len(), p.facts),
            };
            if let Some(r) = &p.room {
                text.push_str(&format!(
                    "; team room: {} sent, {} arrived ({} delivered, {} held for you, {} dropped)",
                    r.pushed, r.pulled, r.delivered, r.held, r.dropped
                ));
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
        LinkCmd::Reserve { kind, repo, key, branch } => {
            let link = app.read(|r, _| linked(r))?.ok_or_else(|| Error::usage("not linked: `loom link join <hub url>`"))?;
            let hub = HttpTransport::new(&link.url, &read_token(app)?);
            let v = hub.reserve(&kind, &repo, key.as_deref(), branch.as_deref())?;
            let k = v.pointer("/reservation/key").and_then(Value::as_str).unwrap_or("?").to_string();
            Out::new(&v, format!("{kind} {repo} {k} is yours team-wide"))
        }
        LinkCmd::Leave => {
            app.write(Source::Cli, |_, ctx| ctx.as_owner("only the owner unlinks this laptop").map(|_| ()))?;
            let _ = std::fs::remove_file(token_path(app));
            app.write(Source::Cli, |tx, _| {
                for k in [URL, PERSON, PREFIX] {
                    tx.delete_meta(k)?;
                }
                Ok(())
            })?;
            Out::new(&json!({"linked": false}), "unlinked")
        }
    }
}
