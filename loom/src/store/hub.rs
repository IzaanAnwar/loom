//! The hub's database (CER-561): SQLite on a volume for a first version, behind `HubStore` so another backend can
//! take its place. Every query names the index it uses; every list is bounded.

use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, Row, params};
use serde_json::Value;

use crate::clock::Ts;
use crate::domain::team::shared::{DepRef, DepState, MAX_CLAIMS, MAX_DEPS, MAX_LIST, Receipt, ReceiptState, TeamClaim, WorkOwner};
use crate::error::{Error, Result};
use crate::hub::board::{DECISION_ANSWERED, DECISION_ASKED, ITEM_LEFT, ITEM_STAGE};
use crate::hub::model::*;

mod desktop;

use crate::contract::{AgentPart, Frame, SharedDraft, SharedEdit, SharedId, SharedItem, SharedOrder};
use crate::domain::team::rules::PresenceRow;

pub const HUB_SCHEMA: &str = include_str!("../../hub_schema.sql");
/// The most rows one list returns.
pub const LIST_MAX: usize = 5_000;

/// What the hub needs from its database.
pub trait HubStore: Send + Sync {
    fn shared_items(&self) -> Result<Vec<SharedItem>>;
    fn shared_create(&self, person: &str, draft: SharedDraft, now: Ts) -> Result<SharedItem>;
    fn shared_order(&self, person: &str, order: SharedOrder, now: Ts) -> Result<SharedItem>;
    fn shared_comment(&self, person: &str, id: SharedId, text: &str, now: Ts) -> Result<SharedItem>;
    fn shared_edit(&self, person: &str, edit: SharedEdit, now: Ts) -> Result<SharedItem>;
    fn shared_archive(&self, person: &str, id: SharedId, archived: bool, now: Ts) -> Result<SharedItem>;
    fn shared_parts(&self, laptop: &LaptopToken, parts: Vec<AgentPart>, now: Ts) -> Result<()>;
    fn shared_stage(&self, outcome: &str) -> Result<Option<crate::domain::model::Stage>>;
    /// The card behind a shared item.
    fn shared_outcome(&self, id: SharedId) -> Result<Option<String>>;
    /// One shared item, cancelled ones included.
    fn shared_item(&self, id: SharedId) -> Result<SharedItem>;
    /// Each card's shared id (outcome id to `shared:<ULID>`), for links that open the desktop app.
    fn shared_ids(&self) -> Result<std::collections::BTreeMap<String, SharedId>>;
    /// The feed after `after` for this laptop; sealed wakes only when it takes them (`sealed_wakes`).
    fn desktop_frames(&self, laptop: &LaptopToken, after: i64, now: Ts, sealed_wakes: bool) -> Result<(Vec<Frame>, i64)>;
    fn desktop_presence(&self, laptop: &LaptopToken, sessions: &[PresenceRow], now: Ts) -> Result<()>;
    /// Each person's live sessions now (presence frames, outside the feed's sequence).
    fn desktop_presence_now(&self, now: Ts) -> Result<Vec<Frame>>;
    /// Keeps the newest `keep` feed rows; an older cursor reads a snapshot.
    fn desktop_compact(&self, keep: i64) -> Result<()>;
    fn upsert_person(&self, p: &Person) -> Result<()>;
    fn person(&self, id: &str) -> Result<Option<Person>>;
    fn person_by_subject(&self, issuer: &str, subject: &str) -> Result<Option<Person>>;
    fn people(&self) -> Result<Vec<Person>>;

    fn insert_token(&self, t: &LaptopToken) -> Result<()>;
    /// The live (not revoked) token with this hash, its last use stamped.
    fn use_token(&self, hash: &str, now: Ts) -> Result<Option<LaptopToken>>;
    fn tokens_of(&self, person: &str) -> Result<Vec<LaptopToken>>;
    /// Revokes one of `person`'s tokens; false when it isn't theirs or was revoked already.
    fn revoke_token(&self, person: &str, id: &str, now: Ts) -> Result<bool>;


    /// Stores envelopes once per id; returns how many were new.
    fn insert_envelopes(&self, rows: &[(String, String, String, String)], now: Ts) -> Result<usize>;
    /// Envelopes for `person` after `after`, oldest first, at most `limit`, and the highest seq looked at.
    fn envelopes_for(&self, person: &str, after: i64, limit: usize) -> Result<(Vec<Value>, i64)>;

    /// Stores facts once per id and keeps each outcome's current state (`outcome_item`, `outcome_decision`) with
    /// them in one transaction; returns how many were new.
    fn insert_facts(&self, facts: &[Fact]) -> Result<usize>;
    /// Rebuilds the outcome projection from every stored fact, in one transaction; the facts replayed.
    fn rebuild_projection(&self) -> Result<usize>;
    /// The items under an outcome as their newest stage facts left them.
    fn outcome_items(&self, outcome: &str) -> Result<Vec<ItemState>>;
    /// The owner questions asked under an outcome that no answer closed.
    fn open_decisions(&self, outcome: &str) -> Result<Vec<String>>;
    /// Every fact of these kinds at or after `since`, oldest first (read in pages, never cut short).
    fn facts_since(&self, kinds: &[&str], since: Ts) -> Result<Vec<Fact>>;

    /// New outcomes in one transaction: all of them, or none when one's Jira key is another outcome's.
    fn insert_outcomes(&self, outcomes: &[Outcome]) -> Result<()>;
    /// New cards, each with its outcome, card fields, labels and history, and `events` (a split's own line), all in
    /// one transaction: all of them, or nothing when one's Jira key is another outcome's or any write fails.
    fn insert_cards(&self, cards: &[NewCardRows], events: &[CardEvent]) -> Result<()>;
    /// Each writer changes only its own columns, so none undoes another's write from a stale read (the Jira sync
    /// waits on Jira between its read and its write). Only a person changes a key once set (`set_jira_key`).
    /// Sets the outcome's card: claims `key` when it has none and no other outcome holds it, else records `status`
    /// only when `key` is its card. Whether it applied (false: the outcome holds another card, or another outcome
    /// holds this one).
    fn set_jira(&self, id: &str, key: &str, status: &str) -> Result<bool>;
    /// Records `status` for the outcome's story only while `key` is still its story: a sync that read the key before
    /// a person unlinked it never links it again. Whether it applied.
    fn set_jira_status(&self, id: &str, key: &str, status: &str) -> Result<bool>;
    /// Renames the outcome to `title` only while it still has `expected` as its title and `key` as its story (a
    /// Jira title brought in); nothing else of it changes. Whether it applied.
    fn retitle_from_jira(&self, id: &str, key: &str, expected: &str, title: &str) -> Result<bool>;
    /// The outcome that holds Jira story `key`, if one does.
    fn jira_holder(&self, key: &str) -> Result<Option<String>>;
    /// Jira stories more than one outcome holds (ended ones too), each with its outcomes in number order: hubs from
    /// before one card per story was kept.
    fn jira_shared(&self) -> Result<std::collections::BTreeMap<String, Vec<String>>>;
    /// Takes the named lease for `holder` until `until` when it is free or expired; whether it was taken.
    fn take_lease(&self, name: &str, holder: &str, until: Ts, now: Ts) -> Result<bool>;
    fn drop_lease(&self, name: &str, holder: &str) -> Result<()>;
    /// Extends `holder`'s lease to `until`; false when someone else holds it now.
    fn renew_lease(&self, name: &str, holder: &str, until: Ts) -> Result<bool>;
    fn set_closed(&self, id: &str, at: Option<Ts>) -> Result<()>;
    /// CER-726: closes or cancels an outcome by hand (`ended` = closed or cancelled), with why.
    fn end_outcome(&self, id: &str, ended: &str, reason: &str, by: &str, at: Ts) -> Result<()>;
    fn set_assignee(&self, id: &str, who: Option<&str>, at: Option<Ts>) -> Result<()>;
    /// CER-638: a card's title and repo as people edit them on the board.
    fn edit_outcome(&self, id: &str, title: &str, repo: Option<&str>) -> Result<()>;
    fn outcome(&self, id: &str) -> Result<Option<Outcome>>;
    /// Open outcomes and those closed since `closed_since`, newest first.
    fn outcomes(&self, closed_since: Ts) -> Result<Vec<Outcome>>;
    fn outcomes_of(&self, assignee: &str) -> Result<Vec<Outcome>>;
    fn max_outcome_num(&self) -> Result<i64>;

    /// Takes a reservation: None when it's free (now taken), else the holder's row.
    fn reserve(&self, r: &Reservation) -> Result<Option<Reservation>>;
    fn release(&self, kind: ReservationKind, repo: &str, key: &str, person: &str) -> Result<bool>;
    fn reservations(&self, repo: Option<&str>) -> Result<Vec<Reservation>>;
    /// The highest migration number reserved in `repo`.
    fn max_migration(&self, repo: &str) -> Result<Option<u64>>;

    fn meta(&self, key: &str) -> Result<Option<String>>;
    fn set_meta(&self, key: &str, value: &str) -> Result<()>;

    /// One stored envelope's JSON, by id.
    fn envelope(&self, id: &str) -> Result<Option<Value>>;
    /// CER-632: registers (or replaces) a laptop's public key and what it takes.
    fn put_key(&self, k: &LaptopKey) -> Result<()>;
    /// The keys of `person`'s live (not revoked) laptops.
    fn keys_of(&self, person: &str) -> Result<Vec<LaptopKey>>;
    /// The key of one live laptop token.
    fn key_of_token(&self, token: &str) -> Result<Option<LaptopKey>>;
    /// Stores one copy, and the send's audit row once. False when this copy was stored already.
    fn insert_sealed(&self, c: &SealedCopy) -> Result<bool>;
    /// The sends waiting for laptop `token`, oldest first.
    fn sealed_for(&self, token: &str) -> Result<Vec<SealedWaiting>>;
    /// Takes `token`'s copy of a send: returns it and deletes every copy of the send, recording when.
    fn take_sealed(&self, send_id: &str, token: &str, now: Ts) -> Result<Option<SealedCopy>>;
    /// Deletes every copy past its expiry and records it in the audit; how many sends expired.
    fn purge_sealed(&self, now: Ts) -> Result<usize>;
    /// The audit rows a person sent or received, newest first.
    fn sealed_audit(&self, person: Option<&str>) -> Result<Vec<SealedAudit>>;
    /// What waits for laptop `token`: how many sends from `from_person`, and the ciphertext bytes from everyone.
    fn sealed_load(&self, token: &str, from_person: &str) -> Result<(i64, i64)>;
    /// The sender takes a send back: every copy goes, and the audit says so. How many copies went.
    fn withdraw_sealed(&self, send_id: &str, from_person: &str, now: Ts) -> Result<usize>;

    /// CER-632: replaces the claims one laptop (its token) shares.
    fn put_team_claims(&self, token: &str, person: &str, claims: &[TeamClaim], now: Ts) -> Result<()>;
    /// The claims laptops other than `person`'s put since `since`, newest first.
    fn team_claims(&self, except: &str, since: Ts) -> Result<Vec<TeamClaim>>;
    /// Who owns what on the team board: open outcomes' assignees, their items with PRs, area reservations.
    fn team_owners(&self) -> Result<Vec<WorkOwner>>;
    /// Records receipts `person`'s laptop reports for envelopes sent to them; a state never moves back. How many
    /// changed.
    fn put_receipts(&self, person: &str, receipts: &[Receipt]) -> Result<usize>;
    /// The receipts of `ids` that `from` sent.
    fn receipts_for(&self, from: &str, ids: &[String]) -> Result<Vec<Receipt>>;
    /// When each watched item first merged and reached prod, as its facts say.
    fn dep_states(&self, deps: &[DepRef]) -> Result<Vec<DepState>>;

    /// CER-638: a card's hub fields; every card that has them.
    fn card(&self, id: &str) -> Result<Option<CardRow>>;
    fn cards(&self) -> Result<Vec<CardRow>>;
    fn put_card(&self, c: &CardRow) -> Result<()>;
    fn add_card_event(&self, e: &CardEvent) -> Result<()>;
    /// A card's events, newest first, at most `limit`.
    fn card_events(&self, card: &str, limit: usize) -> Result<Vec<CardEvent>>;
    /// CER-646: a person's Jira change to a card (an ask, or a key linked by hand): never touched by `put_card`,
    /// so an edit can't undo it. It clears the card's Jira back-off.
    fn set_card_jira(&self, id: &str, want: bool, made: bool, note: Option<&str>) -> Result<()>;
    /// CER-646: the sync wrote (or found) `note` in the story's hub section; `made`: it made the story, so the ask
    /// is met. Only these columns, so an ask taken back meanwhile stands.
    fn jira_written(&self, id: &str, note: &str, made: bool) -> Result<()>;
    /// CER-646: the card's Jira back-off: `tries` failures in a row, the next try not before `retry_at`.
    fn set_jira_retry(&self, id: &str, tries: i64, retry_at: Option<Ts>) -> Result<()>;
    /// CER-646: sets, changes or clears a card's Jira key by hand (its status goes until the next sync). A key
    /// another outcome holds, or one for a cancelled card, is refused in the same statement that would write it.
    fn set_jira_key(&self, id: &str, key: Option<&str>) -> Result<()>;
    /// A card's labels, sorted.
    fn card_labels(&self, card: &str) -> Result<Vec<String>>;
    fn set_card_labels(&self, card: &str, labels: &[String]) -> Result<()>;
    /// A card's comments, oldest first, deleted ones included.
    fn card_comments(&self, card: &str) -> Result<Vec<CardComment>>;
    fn card_comment(&self, id: &str) -> Result<Option<CardComment>>;
    /// How many of a card's comments are not deleted.
    fn card_comment_count(&self, card: &str) -> Result<usize>;
    fn add_card_comment(&self, c: &CardComment) -> Result<()>;
    fn edit_card_comment(&self, id: &str, body: &str, at: Ts) -> Result<()>;
    fn delete_card_comment(&self, id: &str, at: Ts) -> Result<()>;
    /// The links from or to a card.
    fn card_links(&self, card: &str) -> Result<Vec<CardLinkRow>>;
    fn add_card_link(&self, l: &CardLinkRow) -> Result<()>;
    /// Drops the link between two cards, whichever way it points.
    fn drop_card_link(&self, a: &str, b: &str) -> Result<bool>;
    /// Every laptop item's newest stage, under a card or not.
    fn person_items(&self) -> Result<Vec<PersonItem>>;
    /// Owner questions open now or asked since `since`.
    fn person_decisions(&self, since: Ts) -> Result<Vec<PersonDecision>>;
    /// The newest snapshot of each thing of this kind, from every laptop.
    fn snapshots(&self, kind: &str) -> Result<Vec<Snapshot>>;
    /// Every fact of these kinds under these outcomes, oldest first.
    fn facts_of(&self, outcomes: &[String], kinds: &[&str]) -> Result<Vec<Fact>>;
    /// Each person's newest fact time.
    fn last_seen(&self) -> Result<std::collections::BTreeMap<String, Ts>>;
}

pub struct SqliteHub {
    c: Mutex<Connection>,
}

impl From<std::sync::PoisonError<std::sync::MutexGuard<'_, Connection>>> for Error {
    fn from(_: std::sync::PoisonError<std::sync::MutexGuard<'_, Connection>>) -> Error {
        Error::internal("the hub database lock was poisoned")
    }
}

impl SqliteHub {
    pub fn open(path: &Path) -> Result<SqliteHub> {
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            crate::sys::create_private_dir(dir)?;
        }
        match crate::sys::open_private(std::fs::OpenOptions::new().write(true).create_new(true), path) {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.into()),
        }
        let c = Connection::open(path)?;
        c.busy_timeout(Duration::from_secs(5))?;
        c.pragma_update(None, "journal_mode", "WAL")?;
        c.pragma_update(None, "synchronous", "NORMAL")?;
        c.pragma_update(None, "foreign_keys", "ON")?;
        // CER-632: deleted ciphertext is overwritten, not left in free pages.
        c.pragma_update(None, "secure_delete", "ON")?;
        c.execute_batch(HUB_SCHEMA)?;
        add_columns(&c)?;
        one_card_per_story(&c)?;
        desktop::migrate(&c)?;
        let hub = SqliteHub { c: Mutex::new(c) };
        // F-74: a hub whose projection is older than this binary's (or missing) rebuilds it from its facts.
        if hub.meta(PROJECTION_KEY)?.as_deref() != Some(PROJECTION_VERSION) {
            hub.rebuild_projection()?;
        }
        Ok(hub)
    }
}

/// CER-646: `hub_meta` key set when an older hub gets the Jira note or tries column: the next Jira sync records
/// each linked story's note as written without writing it (whatever note it held), so the upgrade edits no story.
pub const META_JIRA_SEED: &str = "jira.note.seed";

/// CER-646: columns added to the hub's own tables since they shipped, added to an older hub on open.
fn add_columns(c: &Connection) -> Result<()> {
    const CARD: [(&str, &str); 6] = [
        ("estimate", "TEXT"),
        ("jira_want", "INTEGER NOT NULL DEFAULT 0"),
        ("jira_made", "INTEGER NOT NULL DEFAULT 0"),
        ("jira_note", "TEXT"),
        ("jira_tries", "INTEGER NOT NULL DEFAULT 0"),
        ("jira_retry_at", "TEXT"),
    ];
    let columns = |table: &str| -> Result<Vec<String>> {
        let mut st = c.prepare(&format!("SELECT name FROM pragma_table_info('{table}')"))?;
        Ok(st.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
    };
    let outcome = columns("outcome")?;
    for col in ["ended", "end_reason", "ended_by"] {
        if !outcome.iter().any(|h| h == col) {
            c.execute_batch(&format!("ALTER TABLE outcome ADD COLUMN {col} TEXT"))?;
        }
    }
    let have = columns("card")?;
    for (col, ty) in CARD {
        if !have.iter().any(|h| h == col) {
            c.execute_batch(&format!("ALTER TABLE card ADD COLUMN {col} {ty}"))?;
            // A hub from before the note, or from before the fenced section (it has the note, not the tries).
            if col == "jira_note" || col == "jira_tries" {
                c.execute("INSERT OR REPLACE INTO hub_meta (key, value) VALUES (?, '1')", [META_JIRA_SEED])?;
            }
        }
    }
    Ok(())
}

/// A new card for `HubStore::insert_cards`: its outcome, its fields, its labels and its history lines.
pub struct NewCardRows {
    pub outcome: Outcome,
    pub row: CardRow,
    pub labels: Vec<String>,
    pub events: Vec<CardEvent>,
}

/// Inserts an outcome; a Jira key goes in with it only when no other outcome holds it, in the same statement.
fn insert_outcome(c: &Connection, o: &Outcome) -> Result<()> {
    let inserted = c.execute(
        &format!(
            "INSERT INTO outcome ({OUTCOME}) SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14 \
             WHERE ?9 IS NULL OR NOT EXISTS (SELECT 1 FROM outcome WHERE jira_key = ?9)"
        ),
        params![
            o.id,
            o.num,
            o.title,
            o.repo,
            o.assignee_id,
            o.created_by,
            o.created_at,
            o.assigned_at,
            o.jira_key,
            o.jira_status,
            o.closed_at,
            o.ended,
            o.end_reason,
            o.ended_by
        ],
    )?;
    if inserted == 0 {
        let key = o.jira_key.as_deref().unwrap_or_default();
        return Err(Error::refused(format!(
            "Jira story {key} is linked to another card: unlink it there first (one card per story)"
        )));
    }
    desktop::identity(c, &o.id, o.num)
}

fn put_card(c: &Connection, row: &CardRow) -> Result<()> {
    // The Jira columns are written on insert only; after that `set_card_jira` keeps them.
    c.execute(
        "INSERT INTO card (id, parent_id, description, priority, target_date, release_notes, pause, estimate, \
         jira_want, jira_made, jira_note) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT (id) DO UPDATE SET \
         parent_id = excluded.parent_id, description = excluded.description, priority = excluded.priority, \
         target_date = excluded.target_date, release_notes = excluded.release_notes, pause = excluded.pause, \
         estimate = excluded.estimate",
        params![
            row.id,
            row.parent_id,
            row.description,
            row.priority,
            row.target_date,
            row.release_notes,
            row.pause.as_ref().map(Value::to_string),
            row.estimate,
            row.jira_want,
            row.jira_made,
            row.jira_note
        ],
    )?;
    Ok(())
}

fn set_labels(c: &Connection, card: &str, labels: &[String]) -> Result<()> {
    c.execute("DELETE FROM card_label WHERE card_id = ?", [card])?;
    for l in labels {
        c.execute("INSERT OR IGNORE INTO card_label (card_id, label) VALUES (?, ?)", params![card, l])?;
    }
    Ok(())
}

fn add_event(c: &Connection, e: &CardEvent) -> Result<()> {
    c.execute(
        "INSERT INTO card_event (card_id, at, by_person, kind, text) VALUES (?, ?, ?, ?, ?)",
        params![e.card_id, e.at, e.by, e.kind, e.text],
    )?;
    Ok(())
}

/// One outcome per Jira story, kept by the database. A hub whose cards already share a story (ended cards count, as
/// they do for a new link) keeps running without the index: its Jira sync leaves those cards alone and names them
/// (`Synced::skipped`) until all but one are unlinked, and the next start adds the index.
fn one_card_per_story(c: &Connection) -> Result<()> {
    if jira_shared(c)?.is_empty() {
        c.execute_batch("CREATE UNIQUE INDEX IF NOT EXISTS outcome_jira_key ON outcome (jira_key) WHERE jira_key IS NOT NULL")?;
    }
    Ok(())
}

fn jira_shared(c: &Connection) -> Result<std::collections::BTreeMap<String, Vec<String>>> {
    let mut shared: std::collections::BTreeMap<String, Vec<String>> = std::collections::BTreeMap::new();
    let mut st = c.prepare(
        "SELECT jira_key, id FROM outcome WHERE jira_key IN \
         (SELECT jira_key FROM outcome WHERE jira_key IS NOT NULL GROUP BY jira_key HAVING count(*) > 1) ORDER BY num",
    )?;
    for row in st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
        let (key, id) = row?;
        shared.entry(key).or_default().push(id);
    }
    Ok(shared)
}

const PROJECTION_KEY: &str = "projection.version";
const PROJECTION_VERSION: &str = "4";

/// Applies one stored fact (`seq` is its arrival) to the outcome projection. Every write keeps the newest time per
/// key, ties broken by arrival, so a fact applies the same whatever order it arrives in and however often, at
/// ingestion, on a resend and at rebuild (F-74, F-75, round 3).
fn apply(tx: &rusqlite::Transaction, seq: i64, f: &Fact) -> Result<()> {
    apply_person(tx, seq, f)?;
    let Some(outcome) = f.outcome_id.as_deref() else { return Ok(()) };
    let s = |k: &str| f.data.get(k).and_then(Value::as_str).map(str::to_string);
    let at = f.at.to_string();
    match (f.kind.as_str(), f.work_id.as_deref()) {
        (ITEM_STAGE, Some(work)) => {
            let Some(stage) = s("stage") else { return Ok(()) };
            let since = s("since").unwrap_or(at);
            let prs = f.data.get("prs").cloned().unwrap_or_else(|| Value::Array(vec![])).to_string();
            tx.execute(
                "INSERT INTO outcome_item (outcome_id, person_id, work_id, repo, stage, since, stage_seq, prs) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT (outcome_id, person_id, work_id) DO UPDATE SET \
                 repo = excluded.repo, stage = excluded.stage, since = excluded.since, \
                 stage_seq = excluded.stage_seq, prs = excluded.prs \
                 WHERE outcome_item.since IS NULL OR excluded.since > outcome_item.since \
                 OR (excluded.since = outcome_item.since AND excluded.stage_seq > outcome_item.stage_seq)",
                params![outcome, f.person_id, work, f.repo, stage, since, seq, prs],
            )?;
        }
        (ITEM_LEFT, Some(work)) => {
            tx.execute(
                "INSERT INTO outcome_item (outcome_id, person_id, work_id, left_at) VALUES (?, ?, ?, ?) \
                 ON CONFLICT (outcome_id, person_id, work_id) DO UPDATE SET left_at = excluded.left_at \
                 WHERE outcome_item.left_at IS NULL OR excluded.left_at > outcome_item.left_at",
                params![outcome, f.person_id, work, at],
            )?;
        }
        // F-77: a question may be on the outcome itself, with no laptop item.
        (DECISION_ASKED, _) | (DECISION_ANSWERED, _) => {
            let Some(d) = s("decision") else { return Ok(()) };
            let col = if f.kind == DECISION_ASKED { "asked_at" } else { "answered_at" };
            tx.execute(
                &format!(
                    "INSERT INTO outcome_decision (outcome_id, person_id, decision, {col}) VALUES (?, ?, ?, ?) \
                     ON CONFLICT (outcome_id, person_id, decision) DO UPDATE SET {col} = excluded.{col} \
                     WHERE outcome_decision.{col} IS NULL OR excluded.{col} > outcome_decision.{col}"
                ),
                params![outcome, f.person_id, d, at],
            )?;
        }
        _ => {}
    }
    Ok(())
}

/// CER-638: the per-person projections, whatever card a fact is under: each item's newest stage (other work keeps
/// its title), each owner question's words and times, each snapshot's newest copy. Newest time wins, ties by
/// arrival, as in `apply`.
fn apply_person(tx: &rusqlite::Transaction, seq: i64, f: &Fact) -> Result<()> {
    let s = |k: &str| f.data.get(k).and_then(Value::as_str).map(str::to_string);
    let at = f.at.to_string();
    match (f.kind.as_str(), f.work_id.as_deref()) {
        (ITEM_STAGE, Some(work)) => {
            let Some(stage) = s("stage") else { return Ok(()) };
            let since = s("since").unwrap_or(at);
            let root = f.data.get("root").and_then(Value::as_bool).unwrap_or(false);
            tx.execute(
                "INSERT INTO person_item (person_id, work_id, outcome_id, repo, stage, since, stage_seq, title, root) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT (person_id, work_id) DO UPDATE SET \
                 outcome_id = excluded.outcome_id, repo = excluded.repo, stage = excluded.stage, \
                 since = excluded.since, stage_seq = excluded.stage_seq, title = excluded.title, root = excluded.root \
                 WHERE excluded.since > person_item.since \
                 OR (excluded.since = person_item.since AND excluded.stage_seq > person_item.stage_seq)",
                params![f.person_id, work, f.outcome_id, f.repo, stage, since, seq, s("title"), root],
            )?;
        }
        (DECISION_ASKED, _) => {
            let Some(d) = s("decision") else { return Ok(()) };
            tx.execute(
                "INSERT INTO person_decision (person_id, decision, outcome_id, text, product, asked_at) \
                 VALUES (?, ?, ?, ?, ?, ?) ON CONFLICT (person_id, decision) DO UPDATE SET \
                 outcome_id = excluded.outcome_id, text = excluded.text, product = excluded.product, \
                 asked_at = excluded.asked_at \
                 WHERE person_decision.asked_at IS NULL OR excluded.asked_at > person_decision.asked_at",
                params![f.person_id, d, f.outcome_id, s("text"), s("product").or_else(|| f.repo.clone()), at],
            )?;
        }
        (DECISION_ANSWERED, _) => {
            let Some(d) = s("decision") else { return Ok(()) };
            tx.execute(
                "INSERT INTO person_decision (person_id, decision, answered_at) VALUES (?, ?, ?) \
                 ON CONFLICT (person_id, decision) DO UPDATE SET answered_at = excluded.answered_at \
                 WHERE person_decision.answered_at IS NULL OR excluded.answered_at > person_decision.answered_at",
                params![f.person_id, d, at],
            )?;
        }
        (kind, _) if kind.starts_with(crate::hub::cards::SNAP_PREFIX) => {
            let Some(key) = s("key") else { return Ok(()) };
            tx.execute(
                "INSERT INTO snapshot (person_id, kind, key, at, seq, data) VALUES (?, ?, ?, ?, ?, ?) \
                 ON CONFLICT (person_id, kind, key) DO UPDATE SET at = excluded.at, seq = excluded.seq, \
                 data = excluded.data \
                 WHERE excluded.at > snapshot.at OR (excluded.at = snapshot.at AND excluded.seq > snapshot.seq)",
                params![f.person_id, kind, key, at, seq, f.data.to_string()],
            )?;
        }
        _ => {}
    }
    Ok(())
}

const PERSON: &str = "id, name, email, issuer, subject, created_at";
fn person_row(r: &Row) -> rusqlite::Result<Person> {
    Ok(Person {
        id: r.get(0)?,
        name: r.get(1)?,
        email: r.get(2)?,
        issuer: r.get(3)?,
        subject: r.get(4)?,
        created_at: r.get(5)?,
    })
}

const TOKEN: &str = "id, person_id, name, hash, created_at, last_used_at, revoked_at";
fn token_row(r: &Row) -> rusqlite::Result<LaptopToken> {
    Ok(LaptopToken {
        id: r.get(0)?,
        person_id: r.get(1)?,
        name: r.get(2)?,
        hash: r.get(3)?,
        created_at: r.get(4)?,
        last_used_at: r.get(5)?,
        revoked_at: r.get(6)?,
    })
}

const FACT: &str = "id, person_id, kind, outcome_id, work_id, repo, at, data";

/// `seq, {FACT}`.
fn seq_fact_row(r: &Row) -> rusqlite::Result<(i64, Fact)> {
    let data: String = r.get(8)?;
    Ok((
        r.get(0)?,
        Fact {
            id: r.get(1)?,
            person_id: r.get(2)?,
            kind: r.get(3)?,
            outcome_id: r.get(4)?,
            work_id: r.get(5)?,
            repo: r.get(6)?,
            at: r.get(7)?,
            data: serde_json::from_str(&data).unwrap_or(Value::Null),
        },
    ))
}

const OUTCOME: &str =
    "id, num, title, repo, assignee_id, created_by, created_at, assigned_at, jira_key, jira_status, closed_at, ended, \
     end_reason, ended_by";
fn outcome_row(r: &Row) -> rusqlite::Result<Outcome> {
    Ok(Outcome {
        id: r.get(0)?,
        num: r.get(1)?,
        title: r.get(2)?,
        repo: r.get(3)?,
        assignee_id: r.get(4)?,
        created_by: r.get(5)?,
        created_at: r.get(6)?,
        assigned_at: r.get(7)?,
        jira_key: r.get(8)?,
        jira_status: r.get(9)?,
        closed_at: r.get(10)?,
        ended: r.get(11)?,
        end_reason: r.get(12)?,
        ended_by: r.get(13)?,
        card: None,
    })
}

const RESERVATION: &str = "kind, repo, key, person_id, branch, at";
fn reservation_row(r: &Row) -> rusqlite::Result<Reservation> {
    let kind: String = r.get(0)?;
    Ok(Reservation {
        kind: if kind == "area" { ReservationKind::Area } else { ReservationKind::Migration },
        repo: r.get(1)?,
        key: r.get(2)?,
        person_id: r.get(3)?,
        branch: r.get(4)?,
        at: r.get(5)?,
    })
}

/// The items under these outcomes as their newest stage facts left them (the primary key (outcome_id, person_id,
/// work_id): one row per item, every one of them).
pub(super) fn outcome_item_rows(c: &rusqlite::Connection, outcomes: &[&str]) -> Result<Vec<ItemState>> {
    let mut st = c.prepare(
        "SELECT outcome_id, person_id, work_id, repo, stage, since, prs FROM outcome_item \
         WHERE outcome_id IN (SELECT value FROM json_each(?1)) \
         AND stage IS NOT NULL AND (left_at IS NULL OR since > left_at) ORDER BY outcome_id, person_id, work_id",
    )?;
    let rows = st.query_map([serde_json::to_string(outcomes)?], |r| {
        let prs: String = r.get(6)?;
        Ok(ItemState {
            outcome_id: r.get(0)?,
            person_id: r.get(1)?,
            work_id: r.get(2)?,
            repo: r.get(3)?,
            stage: r.get(4)?,
            since: r.get(5)?,
            prs: serde_json::from_str(&prs).unwrap_or_default(),
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

impl HubStore for SqliteHub {
    fn shared_items(&self) -> Result<Vec<SharedItem>> {
        desktop::items(&*self.c.lock()?)
    }

    fn shared_create(&self, person: &str, draft: SharedDraft, now: Ts) -> Result<SharedItem> {
        desktop::create(&mut *self.c.lock()?, person, draft, now)
    }

    fn shared_order(&self, person: &str, order: SharedOrder, now: Ts) -> Result<SharedItem> {
        desktop::order(&mut *self.c.lock()?, person, order, now)
    }

    fn shared_comment(&self, person: &str, id: SharedId, text: &str, now: Ts) -> Result<SharedItem> {
        desktop::comment(&mut *self.c.lock()?, person, id, text, now)
    }

    fn shared_edit(&self, person: &str, edit: SharedEdit, now: Ts) -> Result<SharedItem> {
        desktop::edit(&mut *self.c.lock()?, person, edit, now)
    }

    fn shared_archive(&self, person: &str, id: SharedId, archived: bool, now: Ts) -> Result<SharedItem> {
        desktop::archive(&mut *self.c.lock()?, person, id, archived, now)
    }

    fn shared_parts(&self, laptop: &LaptopToken, parts: Vec<AgentPart>, now: Ts) -> Result<()> {
        desktop::parts(&mut *self.c.lock()?, laptop, parts, now)
    }

    fn shared_stage(&self, outcome: &str) -> Result<Option<crate::domain::model::Stage>> {
        desktop::stage(&*self.c.lock()?, outcome)
    }

    fn shared_outcome(&self, id: SharedId) -> Result<Option<String>> {
        let db = self.c.lock()?;
        Ok(db.query_row("SELECT outcome_id FROM desktop_item WHERE id=?1", [id.to_string()], |r| r.get(0)).optional()?)
    }

    fn shared_item(&self, id: SharedId) -> Result<SharedItem> {
        desktop::item(&*self.c.lock()?, &id.to_string())
    }

    fn shared_ids(&self) -> Result<std::collections::BTreeMap<String, SharedId>> {
        desktop::ids(&*self.c.lock()?)
    }

    fn desktop_frames(&self, laptop: &LaptopToken, after: i64, now: Ts, sealed_wakes: bool) -> Result<(Vec<Frame>, i64)> {
        desktop::frames(&*self.c.lock()?, laptop, after, now, sealed_wakes)
    }

    fn desktop_presence(&self, laptop: &LaptopToken, sessions: &[PresenceRow], now: Ts) -> Result<()> {
        desktop::presence(&mut *self.c.lock()?, laptop, sessions, now)
    }

    fn desktop_presence_now(&self, now: Ts) -> Result<Vec<Frame>> {
        desktop::presence_now(&*self.c.lock()?, now)
    }

    fn desktop_compact(&self, keep: i64) -> Result<()> {
        desktop::compact(&mut *self.c.lock()?, keep)
    }

    fn upsert_person(&self, p: &Person) -> Result<()> {
        self.c.lock()?.execute(
            &format!(
                "INSERT INTO person ({PERSON}) VALUES (?, ?, ?, ?, ?, ?) ON CONFLICT (id) DO UPDATE SET \
                 name = excluded.name, email = excluded.email, issuer = coalesce(excluded.issuer, person.issuer), \
                 subject = coalesce(excluded.subject, person.subject)"
            ),
            params![p.id, p.name, p.email, p.issuer, p.subject, p.created_at],
        )?;
        Ok(())
    }

    fn person(&self, id: &str) -> Result<Option<Person>> {
        Ok(self.c.lock()?.query_row(&format!("SELECT {PERSON} FROM person WHERE id = ?"), [id], person_row).optional()?)
    }

    fn person_by_subject(&self, issuer: &str, subject: &str) -> Result<Option<Person>> {
        // The UNIQUE (issuer, subject) index.
        Ok(self
            .c
            .lock()?
            .query_row(&format!("SELECT {PERSON} FROM person WHERE issuer = ? AND subject = ?"), [issuer, subject], person_row)
            .optional()?)
    }

    fn people(&self) -> Result<Vec<Person>> {
        let c = self.c.lock()?;
        let mut st = c.prepare(&format!("SELECT {PERSON} FROM person ORDER BY id LIMIT {LIST_MAX}"))?;
        Ok(st.query_map([], person_row)?.collect::<rusqlite::Result<_>>()?)
    }

    fn insert_token(&self, t: &LaptopToken) -> Result<()> {
        self.c.lock()?.execute(
            &format!("INSERT INTO laptop_token ({TOKEN}) VALUES (?, ?, ?, ?, ?, ?, ?)"),
            params![t.id, t.person_id, t.name, t.hash, t.created_at, t.last_used_at, t.revoked_at],
        )?;
        Ok(())
    }

    fn use_token(&self, hash: &str, now: Ts) -> Result<Option<LaptopToken>> {
        let c = self.c.lock()?;
        // The UNIQUE (hash) index.
        let t = c
            .query_row(
                &format!("SELECT {TOKEN} FROM laptop_token WHERE hash = ? AND revoked_at IS NULL"),
                [hash],
                token_row,
            )
            .optional()?;
        if let Some(t) = &t
            && t.last_used_at.is_none_or(|u| now.secs_since(u) >= 60)
        {
            c.execute("UPDATE laptop_token SET last_used_at = ? WHERE id = ?", params![now, t.id])?;
        }
        Ok(t)
    }

    fn tokens_of(&self, person: &str) -> Result<Vec<LaptopToken>> {
        let c = self.c.lock()?;
        let mut st = c.prepare(&format!(
            "SELECT {TOKEN} FROM laptop_token WHERE person_id = ? ORDER BY created_at DESC LIMIT {LIST_MAX}"
        ))?;
        Ok(st.query_map([person], token_row)?.collect::<rusqlite::Result<_>>()?)
    }

    fn revoke_token(&self, person: &str, id: &str, now: Ts) -> Result<bool> {
        Ok(self.c.lock()?.execute(
            "UPDATE laptop_token SET revoked_at = ? WHERE id = ? AND person_id = ? AND revoked_at IS NULL",
            params![now, id, person],
        )? > 0)
    }

    fn insert_envelopes(&self, rows: &[(String, String, String, String)], now: Ts) -> Result<usize> {
        let mut c = self.c.lock()?;
        let tx = c.transaction()?;
        let mut n = 0;
        for (id, from, to, body) in rows {
            n += tx.execute(
                "INSERT OR IGNORE INTO envelope (id, from_person, to_person, body, at) VALUES (?, ?, ?, ?, ?)",
                params![id, from, to, body, now],
            )?;
        }
        tx.commit()?;
        Ok(n)
    }

    fn envelopes_for(&self, person: &str, after: i64, limit: usize) -> Result<(Vec<Value>, i64)> {
        let c = self.c.lock()?;
        // envelope_to (to_person, seq).
        let mut st = c.prepare("SELECT seq, body FROM envelope WHERE to_person = ? AND seq > ? ORDER BY seq LIMIT ?")?;
        let rows: Vec<(i64, String)> =
            st.query_map(params![person, after, limit.min(LIST_MAX) as i64], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
        let last = rows.last().map(|(s, _)| *s).unwrap_or(after);
        Ok((rows.into_iter().filter_map(|(_, b)| serde_json::from_str(&b).ok()).collect(), last))
    }

    fn insert_facts(&self, facts: &[Fact]) -> Result<usize> {
        let mut c = self.c.lock()?;
        let tx = c.transaction()?;
        let mut n = 0;
        for f in facts {
            let new = tx.execute(
                &format!("INSERT OR IGNORE INTO fact ({FACT}) VALUES (?, ?, ?, ?, ?, ?, ?, ?)"),
                params![f.id, f.person_id, f.kind, f.outcome_id, f.work_id, f.repo, f.at, f.data.to_string()],
            )?;
            n += new;
            // The stored fact under this id is the one projected, new or resent (F-74, round 3): a resend can't
            // carry other data or a later arrival than the original.
            let stored: Option<(i64, Fact)> = tx
                .query_row(&format!("SELECT seq, {FACT} FROM fact WHERE id = ?"), [&f.id], seq_fact_row)
                .optional()?;
            if let Some((seq, stored)) = stored {
                apply(&tx, seq, &stored)?;
            }
        }
        tx.commit()?;
        Ok(n)
    }

    fn rebuild_projection(&self) -> Result<usize> {
        let mut c = self.c.lock()?;
        let tx = c.transaction()?;
        // Older projections lack the tombstone columns: the tables come back from the schema, then every fact
        // replays by seq (a page at a time), independent of the ingestion's dedupe.
        tx.execute_batch(
            "DROP TABLE IF EXISTS outcome_item; DROP TABLE IF EXISTS outcome_decision; DROP TABLE IF EXISTS person_item; \
             DROP TABLE IF EXISTS person_decision; DROP TABLE IF EXISTS snapshot;",
        )?;
        tx.execute_batch(HUB_SCHEMA)?;
        let mut after: i64 = 0;
        let mut n = 0;
        loop {
            let page: Vec<(i64, Fact)> = {
                let mut st = tx.prepare(&format!("SELECT seq, {FACT} FROM fact WHERE seq > ? ORDER BY seq LIMIT {LIST_MAX}"))?;
                st.query_map([after], seq_fact_row)?.collect::<rusqlite::Result<_>>()?
            };
            for (seq, f) in &page {
                apply(&tx, *seq, f)?;
            }
            n += page.len();
            let full = page.len() == LIST_MAX;
            after = page.last().map(|(s, _)| *s).unwrap_or(after);
            if !full {
                break;
            }
        }
        tx.execute("INSERT OR REPLACE INTO hub_meta (key, value) VALUES (?, ?)", [PROJECTION_KEY, PROJECTION_VERSION])?;
        tx.commit()?;
        Ok(n)
    }

    fn outcome_items(&self, outcome: &str) -> Result<Vec<ItemState>> {
        let c = self.c.lock()?;
        outcome_item_rows(&c, &[outcome])
    }

    fn open_decisions(&self, outcome: &str) -> Result<Vec<String>> {
        let c = self.c.lock()?;
        let mut st = c.prepare(
            "SELECT decision FROM outcome_decision WHERE outcome_id = ? AND asked_at IS NOT NULL \
             AND (answered_at IS NULL OR asked_at > answered_at) ORDER BY decision",
        )?;
        Ok(st.query_map([outcome], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
    }

    fn facts_since(&self, kinds: &[&str], since: Ts) -> Result<Vec<Fact>> {
        let c = self.c.lock()?;
        let mut out = Vec::new();
        // fact_kind_at (kind, at), one kind at a time, a page at a time by seq: every row, never a silent cut.
        let mut st = c.prepare(&format!(
            "SELECT seq, {FACT} FROM fact WHERE kind = ? AND at >= ? AND seq > ? ORDER BY seq LIMIT {LIST_MAX}"
        ))?;
        for k in kinds {
            let mut after: i64 = 0;
            loop {
                let page: Vec<(i64, Fact)> = st
                    .query_map(params![k, since, after], seq_fact_row)?
                    .collect::<rusqlite::Result<_>>()?;
                let full = page.len() == LIST_MAX;
                after = page.last().map(|(s, _)| *s).unwrap_or(after);
                out.extend(page.into_iter().map(|(_, f)| f));
                if !full {
                    break;
                }
            }
        }
        out.sort_by_key(|f| f.at);
        Ok(out)
    }

    fn insert_outcomes(&self, outcomes: &[Outcome]) -> Result<()> {
        let mut c = self.c.lock()?;
        let tx = c.transaction()?;
        for o in outcomes {
            insert_outcome(&tx, o)?;
        }
        tx.commit()?;
        Ok(())
    }

    fn insert_cards(&self, cards: &[NewCardRows], events: &[CardEvent]) -> Result<()> {
        let mut c = self.c.lock()?;
        let tx = c.transaction()?;
        for card in cards {
            insert_outcome(&tx, &card.outcome)?;
            put_card(&tx, &card.row)?;
            set_labels(&tx, &card.outcome.id, &card.labels)?;
            for e in &card.events {
                add_event(&tx, e)?;
            }
        }
        for e in events {
            add_event(&tx, e)?;
        }
        tx.commit()?;
        Ok(())
    }

    fn set_jira(&self, id: &str, key: &str, status: &str) -> Result<bool> {
        let c = self.c.lock()?;
        let claimed = c.execute(
            "UPDATE outcome SET jira_key = ?1, jira_status = ?2 WHERE id = ?3 AND jira_key IS NULL \
             AND NOT EXISTS (SELECT 1 FROM outcome other WHERE other.jira_key = ?1 AND other.id <> ?3)",
            params![key, status, id],
        )?;
        if claimed > 0 {
            return Ok(true);
        }
        drop(c);
        self.set_jira_status(id, key, status)
    }

    fn set_jira_status(&self, id: &str, key: &str, status: &str) -> Result<bool> {
        let n = self.c.lock()?.execute(
            "UPDATE outcome SET jira_status = ? WHERE id = ? AND jira_key = ?",
            params![status, id, key],
        )?;
        Ok(n > 0)
    }

    fn retitle_from_jira(&self, id: &str, key: &str, expected: &str, title: &str) -> Result<bool> {
        let n = self.c.lock()?.execute(
            "UPDATE outcome SET title = ?1 WHERE id = ?2 AND jira_key = ?3 AND title = ?4",
            params![title, id, key, expected],
        )?;
        Ok(n > 0)
    }

    fn take_lease(&self, name: &str, holder: &str, until: Ts, now: Ts) -> Result<bool> {
        let mut c = self.c.lock()?;
        // IMMEDIATE: a `loom hub jira` run beside the server sees the same lease, check and set in one step.
        let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let key = format!("lease.{name}");
        let held: Option<String> = tx.query_row("SELECT value FROM hub_meta WHERE key = ?", [&key], |r| r.get(0)).optional()?;
        let free = held.as_deref().and_then(|v| v.split_once('|')).is_none_or(|(_, at)| {
            at.parse::<Ts>().is_ok_and(|at| at <= now)
        });
        if free {
            tx.execute(
                "INSERT OR REPLACE INTO hub_meta (key, value) VALUES (?, ?)",
                params![key, format!("{holder}|{until}")],
            )?;
        }
        tx.commit()?;
        Ok(free)
    }

    fn renew_lease(&self, name: &str, holder: &str, until: Ts) -> Result<bool> {
        Ok(self.c.lock()?.execute(
            "UPDATE hub_meta SET value = ? WHERE key = ? AND value LIKE ? || '|%'",
            params![format!("{holder}|{until}"), format!("lease.{name}"), holder],
        )? > 0)
    }

    fn drop_lease(&self, name: &str, holder: &str) -> Result<()> {
        self.c.lock()?.execute(
            "DELETE FROM hub_meta WHERE key = ? AND value LIKE ? || '|%'",
            params![format!("lease.{name}"), holder],
        )?;
        Ok(())
    }

    fn set_closed(&self, id: &str, at: Option<Ts>) -> Result<()> {
        self.c.lock()?.execute("UPDATE outcome SET closed_at = ? WHERE id = ?", params![at, id])?;
        Ok(())
    }

    fn end_outcome(&self, id: &str, ended: &str, reason: &str, by: &str, at: Ts) -> Result<()> {
        self.c.lock()?.execute(
            "UPDATE outcome SET ended = ?, end_reason = ?, ended_by = ?, closed_at = ? WHERE id = ?",
            params![ended, reason, by, at, id],
        )?;
        Ok(())
    }

    fn set_assignee(&self, id: &str, who: Option<&str>, at: Option<Ts>) -> Result<()> {
        self.c.lock()?.execute(
            "UPDATE outcome SET assignee_id = ?, assigned_at = ? WHERE id = ?",
            params![who, at, id],
        )?;
        Ok(())
    }

    fn edit_outcome(&self, id: &str, title: &str, repo: Option<&str>) -> Result<()> {
        self.c.lock()?.execute("UPDATE outcome SET title = ?, repo = ? WHERE id = ?", params![title, repo, id])?;
        Ok(())
    }

    fn outcome(&self, id: &str) -> Result<Option<Outcome>> {
        Ok(self.c.lock()?.query_row(&format!("SELECT {OUTCOME} FROM outcome WHERE id = ?"), [id], outcome_row).optional()?)
    }

    fn outcomes(&self, closed_since: Ts) -> Result<Vec<Outcome>> {
        let c = self.c.lock()?;
        let mut st = c.prepare(&format!(
            "SELECT {OUTCOME} FROM outcome WHERE closed_at IS NULL OR closed_at >= ? ORDER BY num DESC LIMIT {LIST_MAX}"
        ))?;
        Ok(st.query_map([closed_since], outcome_row)?.collect::<rusqlite::Result<_>>()?)
    }

    fn outcomes_of(&self, assignee: &str) -> Result<Vec<Outcome>> {
        let c = self.c.lock()?;
        // outcome_assignee (assignee_id, closed_at).
        let mut st = c.prepare(&format!(
            "SELECT {OUTCOME} FROM outcome WHERE assignee_id = ? ORDER BY num LIMIT {LIST_MAX}"
        ))?;
        Ok(st.query_map([assignee], outcome_row)?.collect::<rusqlite::Result<_>>()?)
    }

    fn max_outcome_num(&self) -> Result<i64> {
        Ok(self.c.lock()?.query_row("SELECT coalesce(max(num), 0) FROM outcome", [], |r| r.get(0))?)
    }

    fn reserve(&self, r: &Reservation) -> Result<Option<Reservation>> {
        let c = self.c.lock()?;
        let n = c.execute(
            &format!("INSERT OR IGNORE INTO reservation ({RESERVATION}) VALUES (?, ?, ?, ?, ?, ?)"),
            params![r.kind.as_str(), r.repo, r.key, r.person_id, r.branch, r.at],
        )?;
        if n > 0 {
            return Ok(None);
        }
        Ok(c.query_row(
            &format!("SELECT {RESERVATION} FROM reservation WHERE kind = ? AND repo = ? AND key = ?"),
            params![r.kind.as_str(), r.repo, r.key],
            reservation_row,
        )
        .optional()?)
    }

    fn release(&self, kind: ReservationKind, repo: &str, key: &str, person: &str) -> Result<bool> {
        Ok(self.c.lock()?.execute(
            "DELETE FROM reservation WHERE kind = ? AND repo = ? AND key = ? AND person_id = ?",
            params![kind.as_str(), repo, key, person],
        )? > 0)
    }

    fn reservations(&self, repo: Option<&str>) -> Result<Vec<Reservation>> {
        let c = self.c.lock()?;
        let mut st = c.prepare(&format!(
            "SELECT {RESERVATION} FROM reservation WHERE ?1 IS NULL OR repo = ?1 ORDER BY kind, repo, key LIMIT {LIST_MAX}"
        ))?;
        Ok(st.query_map([repo], reservation_row)?.collect::<rusqlite::Result<_>>()?)
    }

    fn max_migration(&self, repo: &str) -> Result<Option<u64>> {
        let c = self.c.lock()?;
        // The primary key (kind, repo, key); keys are numbers for migrations.
        let n: Option<i64> = c.query_row(
            "SELECT max(CAST(key AS INTEGER)) FROM reservation WHERE kind = 'migration' AND repo = ?",
            [repo],
            |r| r.get(0),
        )?;
        Ok(n.map(|n| n as u64))
    }

    fn meta(&self, key: &str) -> Result<Option<String>> {
        Ok(self.c.lock()?.query_row("SELECT value FROM hub_meta WHERE key = ?", [key], |r| r.get(0)).optional()?)
    }

    fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        self.c.lock()?.execute("INSERT OR REPLACE INTO hub_meta (key, value) VALUES (?, ?)", [key, value])?;
        Ok(())
    }

    fn envelope(&self, id: &str) -> Result<Option<Value>> {
        let body: Option<String> =
            self.c.lock()?.query_row("SELECT body FROM envelope WHERE id = ?", [id], |r| r.get(0)).optional()?;
        Ok(body.and_then(|b| serde_json::from_str(&b).ok()))
    }

    fn put_key(&self, k: &LaptopKey) -> Result<()> {
        self.c.lock()?.execute(
            &format!(
                "INSERT INTO laptop_key ({KEY}) VALUES (?, ?, ?, ?, ?, ?, ?) ON CONFLICT (token_id) DO UPDATE SET \
                 public_key = excluded.public_key, secrets = excluded.secrets, files = excluded.files, \
                 updated_at = excluded.updated_at, attachments = excluded.attachments"
            ),
            params![k.token_id, k.person_id, k.public_key, k.secrets, k.files, k.updated_at, k.attachments],
        )?;
        Ok(())
    }

    fn keys_of(&self, person: &str) -> Result<Vec<LaptopKey>> {
        let c = self.c.lock()?;
        // laptop_key_person (person_id).
        let mut st = c.prepare(&format!(
            "SELECT {KEY_K} FROM laptop_key k JOIN laptop_token t ON t.id = k.token_id \
             WHERE k.person_id = ? AND t.revoked_at IS NULL ORDER BY k.updated_at DESC LIMIT {LIST_MAX}"
        ))?;
        Ok(st.query_map([person], key_row)?.collect::<rusqlite::Result<_>>()?)
    }

    fn key_of_token(&self, token: &str) -> Result<Option<LaptopKey>> {
        Ok(self
            .c
            .lock()?
            .query_row(
                &format!(
                    "SELECT {KEY_K} FROM laptop_key k JOIN laptop_token t ON t.id = k.token_id \
                     WHERE k.token_id = ? AND t.revoked_at IS NULL"
                ),
                [token],
                key_row,
            )
            .optional()?)
    }

    fn insert_sealed(&self, s: &SealedCopy) -> Result<bool> {
        let mut c = self.c.lock()?;
        let tx = c.transaction()?;
        let n = tx.execute(
            &format!("INSERT OR IGNORE INTO sealed ({SEALED}) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"),
            params![
                s.send_id, s.to_token, s.to_person, s.from_person, s.from_key, s.kind, s.label, s.name, s.size,
                s.nonce, s.ciphertext, s.created_at, s.expires_at
            ],
        )?;
        tx.execute(
            "INSERT OR IGNORE INTO sealed_audit (send_id, kind, label, from_person, to_person, size, sent_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?)",
            params![s.send_id, s.kind, s.label, s.from_person, s.to_person, s.size, s.created_at],
        )?;
        tx.commit()?;
        Ok(n > 0)
    }

    fn sealed_for(&self, token: &str) -> Result<Vec<SealedWaiting>> {
        let c = self.c.lock()?;
        // sealed_to (to_token, created_at).
        let mut st = c.prepare(&format!(
            "SELECT send_id, from_person, kind, label, name, size, created_at, expires_at FROM sealed \
             WHERE to_token = ? ORDER BY created_at LIMIT {LIST_MAX}"
        ))?;
        Ok(st
            .query_map([token], |r| {
                Ok(SealedWaiting {
                    send_id: r.get(0)?,
                    from_person: r.get(1)?,
                    kind: r.get(2)?,
                    label: r.get(3)?,
                    name: r.get(4)?,
                    size: r.get(5)?,
                    created_at: r.get(6)?,
                    expires_at: r.get(7)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    fn take_sealed(&self, send_id: &str, token: &str, now: Ts) -> Result<Option<SealedCopy>> {
        let mut c = self.c.lock()?;
        let tx = c.transaction()?;
        let got = tx
            .query_row(
                &format!("SELECT {SEALED} FROM sealed WHERE send_id = ? AND to_token = ? AND expires_at > ?"),
                params![send_id, token, now],
                sealed_row,
            )
            .optional()?;
        if got.is_some() {
            tx.execute("DELETE FROM sealed WHERE send_id = ?", [send_id])?;
            tx.execute("UPDATE sealed_audit SET taken_at = ? WHERE send_id = ?", params![now, send_id])?;
        }
        tx.commit()?;
        Ok(got)
    }

    fn purge_sealed(&self, now: Ts) -> Result<usize> {
        let mut c = self.c.lock()?;
        let tx = c.transaction()?;
        // sealed_expiry (expires_at).
        let n = tx.execute(
            "UPDATE sealed_audit SET expired_at = ? WHERE taken_at IS NULL AND expired_at IS NULL AND send_id IN \
             (SELECT send_id FROM sealed WHERE expires_at <= ?)",
            params![now, now],
        )?;
        tx.execute("DELETE FROM sealed WHERE expires_at <= ?", [now])?;
        tx.commit()?;
        Ok(n)
    }

    fn sealed_audit(&self, person: Option<&str>) -> Result<Vec<SealedAudit>> {
        let c = self.c.lock()?;
        let mut st = c.prepare(&format!(
            "SELECT send_id, kind, label, from_person, to_person, size, sent_at, taken_at, expired_at, withdrawn_at \
             FROM sealed_audit \
             WHERE ?1 IS NULL OR from_person = ?1 OR to_person = ?1 ORDER BY sent_at DESC LIMIT {LIST_MAX}"
        ))?;
        Ok(st
            .query_map([person], |r| {
                Ok(SealedAudit {
                    send_id: r.get(0)?,
                    kind: r.get(1)?,
                    label: r.get(2)?,
                    from_person: r.get(3)?,
                    to_person: r.get(4)?,
                    size: r.get(5)?,
                    sent_at: r.get(6)?,
                    taken_at: r.get(7)?,
                    expired_at: r.get(8)?,
                    withdrawn_at: r.get(9)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    fn sealed_load(&self, token: &str, from_person: &str) -> Result<(i64, i64)> {
        // sealed_to (to_token, created_at).
        Ok(self.c.lock()?.query_row(
            "SELECT coalesce(sum(from_person = ?2), 0), coalesce(sum(length(ciphertext)), 0) FROM sealed \
             WHERE to_token = ?1",
            params![token, from_person],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?)
    }

    fn withdraw_sealed(&self, send_id: &str, from_person: &str, now: Ts) -> Result<usize> {
        let mut c = self.c.lock()?;
        let tx = c.transaction()?;
        let n = tx.execute("DELETE FROM sealed WHERE send_id = ? AND from_person = ?", params![send_id, from_person])?;
        if n > 0 {
            tx.execute(
                "UPDATE sealed_audit SET withdrawn_at = ? WHERE send_id = ? AND from_person = ? AND taken_at IS NULL",
                params![now, send_id, from_person],
            )?;
        }
        tx.commit()?;
        Ok(n)
    }

    fn put_team_claims(&self, token: &str, person: &str, claims: &[TeamClaim], now: Ts) -> Result<()> {
        let mut c = self.c.lock()?;
        let tx = c.transaction()?;
        // team_claim_token.
        tx.execute("DELETE FROM team_claim WHERE token_id = ?", [token])?;
        for t in claims.iter().take(MAX_CLAIMS) {
            tx.execute(
                "INSERT INTO team_claim (token_id, person_id, session, kind, key, repo, at, put_at) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
                params![token, person, t.session, t.kind, t.key, t.repo, t.at, now],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    fn team_claims(&self, except: &str, since: Ts) -> Result<Vec<TeamClaim>> {
        let c = self.c.lock()?;
        // team_claim_put; a revoked laptop's claims go with it.
        let mut st = c.prepare(&format!(
            "SELECT c.person_id, c.session, c.kind, c.key, c.repo, c.at FROM team_claim c \
             JOIN laptop_token t ON t.id = c.token_id AND t.revoked_at IS NULL \
             WHERE c.put_at >= ? AND c.person_id != ? ORDER BY c.at DESC LIMIT {LIST_MAX}"
        ))?;
        let rows = st.query_map(params![since, except], |r| {
            Ok(TeamClaim {
                person: r.get(0)?,
                session: r.get(1)?,
                kind: r.get(2)?,
                key: r.get(3)?,
                repo: r.get(4)?,
                at: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn team_owners(&self) -> Result<Vec<WorkOwner>> {
        let c = self.c.lock()?;
        let mut out = Vec::new();
        // outcome_assignee.
        let mut st = c.prepare(&format!(
            "SELECT id, assignee_id, repo FROM outcome WHERE closed_at IS NULL AND assignee_id IS NOT NULL \
             ORDER BY num DESC LIMIT {LIST_MAX}"
        ))?;
        for row in st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get(2)?)))? {
            let (work, person, repo) = row?;
            out.push(WorkOwner { person, work: Some(work), repo, prs: vec![] });
        }
        // The items under open outcomes, each as its newest stage fact left it.
        let mut st = c.prepare(&format!(
            "SELECT i.person_id, i.work_id, i.repo, i.prs FROM outcome_item i JOIN outcome o ON o.id = i.outcome_id \
             WHERE o.closed_at IS NULL AND i.stage IS NOT NULL AND (i.left_at IS NULL OR i.since > i.left_at) \
             ORDER BY i.since DESC LIMIT {LIST_MAX}"
        ))?;
        for row in st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get::<_, String>(3)?)))? {
            let (person, work, repo, prs) = row?;
            out.push(WorkOwner { person, work: Some(work), repo, prs: serde_json::from_str(&prs).unwrap_or_default() });
        }
        let mut st = c.prepare(&format!(
            "SELECT person_id, repo FROM reservation WHERE kind = 'area' ORDER BY at DESC LIMIT {LIST_MAX}"
        ))?;
        for row in st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))? {
            let (person, repo) = row?;
            out.push(WorkOwner { person, work: None, repo: Some(repo), prs: vec![] });
        }
        Ok(out)
    }

    fn put_receipts(&self, person: &str, receipts: &[Receipt]) -> Result<usize> {
        let mut c = self.c.lock()?;
        let tx = c.transaction()?;
        let mut n = 0;
        for r in receipts.iter().take(MAX_LIST) {
            // Only the recipient's laptop reports on an envelope.
            let from: Option<String> = tx
                .query_row("SELECT from_person FROM envelope WHERE id = ? AND to_person = ?", [&r.id, person], |x| {
                    x.get(0)
                })
                .optional()?;
            let Some(from) = from else { continue };
            let old: Option<String> =
                tx.query_row("SELECT state FROM envelope_receipt WHERE id = ?", [&r.id], |x| x.get(0)).optional()?;
            let old: Option<ReceiptState> = old.and_then(|o| serde_json::from_value(Value::String(o)).ok());
            if old.is_some_and(|o| o.is_final() || o >= r.state) {
                continue;
            }
            n += tx.execute(
                "INSERT OR REPLACE INTO envelope_receipt (id, from_person, state, session, at) VALUES (?, ?, ?, ?, ?)",
                params![r.id, from, r.state.as_str(), r.session, r.at],
            )?;
        }
        tx.commit()?;
        Ok(n)
    }

    fn receipts_for(&self, from: &str, ids: &[String]) -> Result<Vec<Receipt>> {
        let c = self.c.lock()?;
        let mut st = c.prepare("SELECT state, session, at FROM envelope_receipt WHERE id = ? AND from_person = ?")?;
        let mut out = Vec::new();
        for id in ids.iter().take(MAX_LIST) {
            let row: Option<(String, Option<String>, Ts)> =
                st.query_row([id, &from.to_string()], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional()?;
            if let Some((state, session, at)) = row
                && let Ok(state) = serde_json::from_value(Value::String(state))
            {
                out.push(Receipt { id: id.clone(), state, at, session });
            }
        }
        Ok(out)
    }

    fn dep_states(&self, deps: &[DepRef]) -> Result<Vec<DepState>> {
        let c = self.c.lock()?;
        let merged = "(kind = 'pr.merged' OR (kind = 'item.stage' AND json_extract(data, '$.stage') IN \
                      ('merged', 'on_qa', 'qa_verified', 'in_prod')))";
        let shipped = "(kind = 'item.stage' AND json_extract(data, '$.stage') = 'in_prod')";
        let mut out = Vec::new();
        for d in deps.iter().take(MAX_DEPS) {
            let first = |cond: &str| -> Result<Option<Ts>> {
                let (scope, args): (&str, Vec<&str>) = match &d.person {
                    Some(p) => ("person_id = ? AND work_id = ?", vec![p.as_str(), d.work.as_str()]),
                    None => ("outcome_id = ?", vec![d.work.as_str()]),
                };
                // fact_outcome / fact_person_work.
                let sql = format!("SELECT MIN(at) FROM fact WHERE {scope} AND {cond}");
                Ok(c.query_row(&sql, rusqlite::params_from_iter(args), |r| r.get::<_, Option<Ts>>(0))?)
            };
            let merged_at = first(merged)?;
            let shipped_at = match &d.person {
                Some(_) => first(shipped)?,
                None => c
                    .query_row("SELECT closed_at FROM outcome WHERE id = ?", [&d.work], |r| r.get::<_, Option<Ts>>(0))
                    .optional()?
                    .flatten(),
            };
            out.push(DepState { dep: d.clone(), merged_at, shipped_at });
        }
        Ok(out)
    }

    fn card(&self, id: &str) -> Result<Option<CardRow>> {
        Ok(self.card_list("WHERE id = ?", Some(id))?.into_iter().next())
    }

    fn cards(&self) -> Result<Vec<CardRow>> {
        self.card_list("", None)
    }

    fn put_card(&self, c: &CardRow) -> Result<()> {
        put_card(&*self.c.lock()?, c)
    }

    fn set_card_jira(&self, id: &str, want: bool, made: bool, note: Option<&str>) -> Result<()> {
        self.c.lock()?.execute(
            "INSERT INTO card (id, jira_want, jira_made, jira_note) VALUES (?, ?, ?, ?) ON CONFLICT (id) DO UPDATE SET \
             jira_want = excluded.jira_want, jira_made = excluded.jira_made, jira_note = excluded.jira_note, \
             jira_tries = 0, jira_retry_at = NULL",
            params![id, want, made, note],
        )?;
        Ok(())
    }

    fn jira_written(&self, id: &str, note: &str, made: bool) -> Result<()> {
        self.c.lock()?.execute(
            "INSERT INTO card (id, jira_made, jira_note) VALUES (?1, ?3, ?2) ON CONFLICT (id) DO UPDATE SET \
             jira_note = ?2, jira_made = jira_made OR ?3, jira_want = CASE WHEN ?3 THEN 0 ELSE jira_want END",
            params![id, note, made],
        )?;
        Ok(())
    }

    fn set_jira_retry(&self, id: &str, tries: i64, retry_at: Option<Ts>) -> Result<()> {
        self.c.lock()?.execute(
            "INSERT INTO card (id, jira_tries, jira_retry_at) VALUES (?1, ?2, ?3) ON CONFLICT (id) DO UPDATE SET \
             jira_tries = ?2, jira_retry_at = ?3",
            params![id, tries, retry_at],
        )?;
        Ok(())
    }

    fn jira_shared(&self) -> Result<std::collections::BTreeMap<String, Vec<String>>> {
        jira_shared(&*self.c.lock()?)
    }

    fn jira_holder(&self, key: &str) -> Result<Option<String>> {
        let c = self.c.lock()?;
        Ok(c.query_row("SELECT id FROM outcome WHERE jira_key = ? ORDER BY num LIMIT 1", [key], |r| r.get(0)).optional()?)
    }

    fn set_jira_key(&self, id: &str, key: Option<&str>) -> Result<()> {
        let c = self.c.lock()?;
        let set = c.execute(
            "UPDATE outcome SET jira_key = ?1, jira_status = NULL WHERE id = ?2 AND (?1 IS NULL OR (ended IS NOT 'cancelled' \
             AND NOT EXISTS (SELECT 1 FROM outcome other WHERE other.jira_key = ?1 AND other.id <> ?2)))",
            params![key, id],
        )?;
        let Some(key) = key.filter(|_| set == 0) else { return Ok(()) };
        let holder: Option<String> = c
            .query_row("SELECT id FROM outcome WHERE jira_key = ?1 AND id <> ?2 LIMIT 1", params![key, id], |r| r.get(0))
            .optional()?;
        Err(match holder {
            Some(holder) => {
                Error::refused(format!("Jira story {key} is linked to {holder}: unlink it from {holder} first (one card per story)"))
            }
            None => Error::refused(format!("{id} is cancelled or gone: it takes no Jira story")),
        })
    }

    fn card_labels(&self, card: &str) -> Result<Vec<String>> {
        let c = self.c.lock()?;
        // The primary key (card_id, label).
        let mut st = c.prepare("SELECT label FROM card_label WHERE card_id = ? ORDER BY label LIMIT 100")?;
        Ok(st.query_map([card], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
    }

    fn set_card_labels(&self, card: &str, labels: &[String]) -> Result<()> {
        let mut c = self.c.lock()?;
        let tx = c.transaction()?;
        set_labels(&tx, card, labels)?;
        tx.commit()?;
        Ok(())
    }

    fn card_comments(&self, card: &str) -> Result<Vec<CardComment>> {
        let c = self.c.lock()?;
        // card_comment_card (card_id, at).
        let mut st = c.prepare(&format!(
            "SELECT {COMMENT} FROM card_comment WHERE card_id = ? ORDER BY at, id LIMIT {LIST_MAX}"
        ))?;
        Ok(st.query_map([card], comment_row)?.collect::<rusqlite::Result<_>>()?)
    }

    fn card_comment_count(&self, card: &str) -> Result<usize> {
        // card_comment_card (card_id, at).
        let n: i64 = self.c.lock()?.query_row(
            "SELECT COUNT(*) FROM card_comment WHERE card_id = ? AND deleted_at IS NULL",
            [card],
            |r| r.get(0),
        )?;
        Ok(n as usize)
    }

    fn card_comment(&self, id: &str) -> Result<Option<CardComment>> {
        Ok(self
            .c
            .lock()?
            .query_row(&format!("SELECT {COMMENT} FROM card_comment WHERE id = ?"), [id], comment_row)
            .optional()?)
    }

    fn add_card_comment(&self, x: &CardComment) -> Result<()> {
        self.c.lock()?.execute(
            &format!("INSERT INTO card_comment ({COMMENT}) VALUES (?, ?, ?, ?, ?, ?, ?)"),
            params![x.id, x.card_id, x.by, x.at, x.body, x.edited_at, x.deleted_at],
        )?;
        Ok(())
    }

    fn edit_card_comment(&self, id: &str, body: &str, at: Ts) -> Result<()> {
        self.c.lock()?.execute(
            "UPDATE card_comment SET body = ?, edited_at = ? WHERE id = ? AND deleted_at IS NULL",
            params![body, at, id],
        )?;
        Ok(())
    }

    fn delete_card_comment(&self, id: &str, at: Ts) -> Result<()> {
        self.c.lock()?.execute(
            "UPDATE card_comment SET body = '', deleted_at = ? WHERE id = ? AND deleted_at IS NULL",
            params![at, id],
        )?;
        Ok(())
    }

    fn card_links(&self, card: &str) -> Result<Vec<CardLinkRow>> {
        let c = self.c.lock()?;
        // The primary key (from_id, to_id) and card_link_to.
        let mut st = c.prepare(&format!(
            "SELECT from_id, to_id, kind, by_person, at FROM card_link WHERE from_id = ?1 \
             UNION SELECT from_id, to_id, kind, by_person, at FROM card_link WHERE to_id = ?1 \
             ORDER BY at, from_id, to_id LIMIT {LIST_MAX}"
        ))?;
        let rows = st.query_map([card], |r| {
            Ok(CardLinkRow { from_id: r.get(0)?, to_id: r.get(1)?, kind: r.get(2)?, by: r.get(3)?, at: r.get(4)? })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn add_card_link(&self, l: &CardLinkRow) -> Result<()> {
        self.c.lock()?.execute(
            "INSERT INTO card_link (from_id, to_id, kind, by_person, at) VALUES (?, ?, ?, ?, ?)",
            params![l.from_id, l.to_id, l.kind, l.by, l.at],
        )?;
        Ok(())
    }

    fn drop_card_link(&self, a: &str, b: &str) -> Result<bool> {
        Ok(self.c.lock()?.execute(
            "DELETE FROM card_link WHERE (from_id = ?1 AND to_id = ?2) OR (from_id = ?2 AND to_id = ?1)",
            params![a, b],
        )? > 0)
    }

    fn add_card_event(&self, e: &CardEvent) -> Result<()> {
        add_event(&*self.c.lock()?, e)
    }

    fn card_events(&self, card: &str, limit: usize) -> Result<Vec<CardEvent>> {
        let c = self.c.lock()?;
        // card_event_card (card_id, seq).
        let mut st = c.prepare(
            "SELECT card_id, at, by_person, kind, text FROM card_event WHERE card_id = ? ORDER BY seq DESC LIMIT ?",
        )?;
        let rows = st.query_map(params![card, limit.min(LIST_MAX) as i64], |r| {
            Ok(CardEvent { card_id: r.get(0)?, at: r.get(1)?, by: r.get(2)?, kind: r.get(3)?, text: r.get(4)? })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn person_items(&self) -> Result<Vec<PersonItem>> {
        let c = self.c.lock()?;
        let mut st = c.prepare(&format!(
            "SELECT person_id, work_id, outcome_id, repo, stage, since, title, root FROM person_item \
             ORDER BY since DESC LIMIT {LIST_MAX}"
        ))?;
        let rows = st.query_map([], |r| {
            Ok(PersonItem {
                person_id: r.get(0)?,
                work_id: r.get(1)?,
                outcome_id: r.get(2)?,
                repo: r.get(3)?,
                stage: r.get(4)?,
                since: r.get(5)?,
                title: r.get(6)?,
                root: r.get(7)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn person_decisions(&self, since: Ts) -> Result<Vec<PersonDecision>> {
        let c = self.c.lock()?;
        let mut st = c.prepare(&format!(
            "SELECT person_id, decision, outcome_id, text, product, asked_at, answered_at FROM person_decision \
             WHERE asked_at IS NOT NULL AND (asked_at >= ?1 OR answered_at IS NULL OR asked_at > answered_at) \
             ORDER BY asked_at DESC LIMIT {LIST_MAX}"
        ))?;
        let rows = st.query_map([since], |r| {
            Ok(PersonDecision {
                person_id: r.get(0)?,
                decision: r.get(1)?,
                outcome_id: r.get(2)?,
                text: r.get(3)?,
                product: r.get(4)?,
                asked_at: r.get(5)?,
                answered_at: r.get(6)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn snapshots(&self, kind: &str) -> Result<Vec<Snapshot>> {
        let c = self.c.lock()?;
        // snapshot_kind (kind, person_id, key).
        let mut st = c.prepare(&format!(
            "SELECT person_id, kind, key, at, data FROM snapshot WHERE kind = ? ORDER BY person_id, key LIMIT {LIST_MAX}"
        ))?;
        let rows = st.query_map([kind], |r| {
            let data: String = r.get(4)?;
            Ok(Snapshot {
                person_id: r.get(0)?,
                kind: r.get(1)?,
                key: r.get(2)?,
                at: r.get(3)?,
                data: serde_json::from_str(&data).unwrap_or(Value::Null),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn facts_of(&self, outcomes: &[String], kinds: &[&str]) -> Result<Vec<Fact>> {
        if kinds.is_empty() {
            return Ok(vec![]);
        }
        let c = self.c.lock()?;
        // fact_outcome (outcome_id, seq), a page at a time, only the kinds asked for (never a card's snapshots).
        let marks = vec!["?"; kinds.len()].join(", ");
        let mut st = c.prepare(&format!(
            "SELECT seq, {FACT} FROM fact WHERE outcome_id = ? AND seq > ? AND kind IN ({marks}) ORDER BY seq \
             LIMIT {LIST_MAX}"
        ))?;
        let mut out = Vec::new();
        for o in outcomes {
            let mut after: i64 = 0;
            loop {
                let args = [rusqlite::types::Value::Text(o.clone()), rusqlite::types::Value::Integer(after)]
                    .into_iter()
                    .chain(kinds.iter().map(|k| rusqlite::types::Value::Text(k.to_string())));
                let page: Vec<(i64, Fact)> =
                    st.query_map(rusqlite::params_from_iter(args), seq_fact_row)?.collect::<rusqlite::Result<_>>()?;
                let full = page.len() == LIST_MAX;
                after = page.last().map(|(s, _)| *s).unwrap_or(after);
                out.extend(page.into_iter().map(|(_, f)| f));
                if !full {
                    break;
                }
            }
        }
        out.sort_by_key(|f| f.at);
        Ok(out)
    }

    fn last_seen(&self) -> Result<std::collections::BTreeMap<String, Ts>> {
        let c = self.c.lock()?;
        // fact_person_at (person_id, at): one max per person.
        let mut st = c.prepare("SELECT p.id, (SELECT max(at) FROM fact f WHERE f.person_id = p.id) FROM person p")?;
        let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<Ts>>(1)?)))?;
        let mut out = std::collections::BTreeMap::new();
        for row in rows {
            if let (p, Some(at)) = row? {
                out.insert(p, at);
            }
        }
        Ok(out)
    }
}

const COMMENT: &str = "id, card_id, by_person, at, body, edited_at, deleted_at";
fn comment_row(r: &Row) -> rusqlite::Result<CardComment> {
    Ok(CardComment {
        id: r.get(0)?,
        card_id: r.get(1)?,
        by: r.get(2)?,
        at: r.get(3)?,
        body: r.get(4)?,
        edited_at: r.get(5)?,
        deleted_at: r.get(6)?,
    })
}

impl SqliteHub {
    fn card_list(&self, cond: &str, arg: Option<&str>) -> Result<Vec<CardRow>> {
        let c = self.c.lock()?;
        let mut st = c.prepare(&format!(
            "SELECT id, parent_id, description, priority, target_date, release_notes, pause, estimate, jira_want, \
             jira_made, jira_note, jira_tries, jira_retry_at FROM card {cond} ORDER BY id LIMIT {LIST_MAX}"
        ))?;
        let rows = st.query_map(rusqlite::params_from_iter(arg), |r| {
            let pause: Option<String> = r.get(6)?;
            Ok(CardRow {
                id: r.get(0)?,
                parent_id: r.get(1)?,
                description: r.get(2)?,
                priority: r.get(3)?,
                target_date: r.get(4)?,
                release_notes: r.get(5)?,
                pause: pause.and_then(|p| serde_json::from_str(&p).ok()),
                estimate: r.get(7)?,
                jira_want: r.get(8)?,
                jira_made: r.get(9)?,
                jira_note: r.get(10)?,
                jira_tries: r.get(11)?,
                jira_retry_at: r.get(12)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

const KEY: &str = "token_id, person_id, public_key, secrets, files, updated_at, attachments";
const KEY_K: &str = "k.token_id, k.person_id, k.public_key, k.secrets, k.files, k.updated_at, k.attachments";
const SEALED: &str = "send_id, to_token, to_person, from_person, from_key, kind, label, name, size, nonce, ciphertext, \
                      created_at, expires_at";

fn key_row(r: &Row) -> rusqlite::Result<LaptopKey> {
    Ok(LaptopKey {
        token_id: r.get(0)?,
        person_id: r.get(1)?,
        public_key: r.get(2)?,
        secrets: r.get(3)?,
        files: r.get(4)?,
        updated_at: r.get(5)?,
        attachments: r.get(6)?,
    })
}

fn sealed_row(r: &Row) -> rusqlite::Result<SealedCopy> {
    Ok(SealedCopy {
        send_id: r.get(0)?,
        to_token: r.get(1)?,
        to_person: r.get(2)?,
        from_person: r.get(3)?,
        from_key: r.get(4)?,
        kind: r.get(5)?,
        label: r.get(6)?,
        name: r.get(7)?,
        size: r.get(8)?,
        nonce: r.get(9)?,
        ciphertext: r.get(10)?,
        created_at: r.get(11)?,
        expires_at: r.get(12)?,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn hub(name: &str) -> (SqliteHub, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("loom-hubstore-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("hub.db");
        (SqliteHub::open(&path).unwrap(), path)
    }

    /// Cards that shared a story before the hub kept one card per story (a cancelled one too) are left out of the Jira
    /// sync and named, so neither takes the other's title as a Jira edit; the next start after one is unlinked adds
    /// the index.
    #[test]
    fn cards_sharing_a_story_are_named_and_left_alone() {
        struct Jira {
            renamed: Vec<String>,
        }
        impl crate::hub::jira::Cards for Jira {
            fn create(&mut self, _: &crate::jira::acli::Create) -> std::result::Result<String, String> {
                Err("no new stories here".into())
            }
            fn transition(&mut self, _: &str, _: &str) -> std::result::Result<(), String> {
                Ok(())
            }
            fn summary(&mut self, _: &str) -> std::result::Result<Option<String>, String> {
                Ok(Some("someone else's title".into()))
            }
            fn rename(&mut self, key: &str, _: &str) -> std::result::Result<(), String> {
                self.renamed.push(key.into());
                Ok(())
            }
        }
        let draft = |title: &str| crate::contract::SharedDraft {
            title: title.into(),
            body: String::new(),
            assignee: None,
            parent: None,
            labels: vec![],
            horizon: None,
        };
        let now: Ts = "2026-01-01T12:00:00Z".parse().unwrap();
        let (db, path) = hub("shared-story");
        db.upsert_person(&Person { id: "alex".into(), name: None, email: None, issuer: None, subject: None, created_at: now })
            .unwrap();
        let first = db.shared_create("alex", draft("Release notes"), now).unwrap();
        let second = db.shared_create("alex", draft("Changelog"), now).unwrap();
        let (first, second) = (db.shared_outcome(first.id).unwrap().unwrap(), db.shared_outcome(second.id).unwrap().unwrap());
        {
            let c = db.c.lock().unwrap();
            c.execute_batch("DROP INDEX outcome_jira_key").unwrap();
            c.execute("UPDATE outcome SET jira_key = 'ENG-7' WHERE id IN (?1, ?2)", [&first, &second]).unwrap();
        }
        db.end_outcome(&first, "cancelled", "not needed", "alex", now).unwrap();
        drop(db);
        let db = SqliteHub::open(&path).unwrap();
        assert_eq!(db.jira_shared().unwrap()["ENG-7"], [first.clone(), second.clone()], "a cancelled card still holds it");
        let mut jira = Jira { renamed: vec![] };
        let out = crate::hub::jira::sync_with(&db, "ENG", "Story", now, &mut jira).unwrap();
        assert!(jira.renamed.is_empty(), "neither card writes its title to the shared story");
        let named = format!("{second}: ENG-7 is linked to {first} as well; unlink all but one");
        assert!(out.skipped.contains(&named), "the open card is named with the cancelled one: {:?}", out.skipped);
        let titles: Vec<String> = db.shared_items().unwrap().into_iter().map(|item| item.title).collect();
        assert_eq!(titles, ["Changelog"], "the open card keeps its title");
        db.set_jira_key(&second, None).unwrap();
        drop(db);
        let db = SqliteHub::open(&path).unwrap();
        let indexed: bool = db
            .c
            .lock()
            .unwrap()
            .query_row("SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE name = 'outcome_jira_key')", [], |r| r.get(0))
            .unwrap();
        assert!(indexed, "the index is back once the story has one card");
    }

    /// A split's modules, their fields, labels and history, and the split's own line go in one transaction: a
    /// failure in any of it leaves no module behind, so a retry makes no duplicates.
    #[test]
    fn a_split_that_fails_part_way_leaves_nothing() {
        let now: Ts = "2026-01-01T12:00:00Z".parse().unwrap();
        let (db, _) = hub("split-all-or-none");
        let input = |title: &str| crate::hub::cards::CardInput { title: title.into(), ..Default::default() };
        crate::hub::cards::create(&db, "TEAM", "lead", input("Renewals"), now).unwrap();
        db.c.lock()
            .unwrap()
            .execute_batch(
                "CREATE TRIGGER fail_split BEFORE INSERT ON card_event WHEN new.kind = 'split' \
                 BEGIN SELECT RAISE(ABORT, 'the disk filled up'); END",
            )
            .unwrap();
        let modules = vec![input("Send job"), input("Templates")];
        assert!(crate::hub::cards::split(&db, "TEAM", "lead", "TEAM-1", modules, false, now).is_err());
        assert!(db.outcome("TEAM-2").unwrap().is_none() && db.outcome("TEAM-3").unwrap().is_none(), "no module was left");
        assert!(db.card("TEAM-2").unwrap().is_none());
    }

    /// Outcomes made together, as a split's modules are, are written all or none: one whose story another outcome
    /// took after the split was checked refuses them all, so nothing is half made and a retry duplicates nothing.
    #[test]
    fn outcomes_made_together_are_written_all_or_none() {
        let now: Ts = "2026-01-01T12:00:00Z".parse().unwrap();
        let (db, _) = hub("taken-story");
        let new = |title: &str, key: &str| crate::hub::NewOutcome {
            title: title.into(),
            repo: None,
            assignee: None,
            jira_key: Some(key.into()),
        };
        crate::hub::new_outcomes(&db, "TEAM", "lead", vec![new("Elsewhere", "ENG-12")], now).unwrap();
        let refused = crate::hub::new_outcomes(&db, "TEAM", "lead", vec![new("A", "ENG-9"), new("B", "ENG-12")], now);
        assert!(refused.unwrap_err().message.contains("one card per story"));
        assert!(db.outcome("TEAM-2").unwrap().is_none() && db.outcome("TEAM-3").unwrap().is_none(), "no module was made");
        assert!(db.jira_holder("ENG-9").unwrap().is_none());
        assert_eq!(db.shared_items().unwrap().len(), 1);
    }

    fn fact(id: &str, kind: &str, outcome: &str, work: Option<&str>, at: &str, data: Value) -> Fact {
        Fact {
            id: id.into(),
            person_id: "acme-ana".into(),
            kind: kind.into(),
            outcome_id: Some(outcome.into()),
            work_id: work.map(str::to_string),
            repo: None,
            at: at.parse().unwrap(),
            data,
        }
    }

    const T1: &str = "2026-11-26T00:00:01.000Z";
    const T2: &str = "2026-11-26T00:00:02.000Z";

    /// F-74: a hub whose facts predate the projection (or whose projection is gone) fills it on open, and a resend
    /// of a stored fact still reaches the projection.
    #[test]
    fn an_existing_hub_backfills_its_projection_and_a_resend_reaches_it() {
        let (h, path) = hub("backfill");
        let stage = fact("e1", ITEM_STAGE, "TEAM-1", Some("ENG-1"), T1, json!({"stage": "on_qa", "since": T1}));
        let asked = fact("e2", DECISION_ASKED, "TEAM-1", Some("ENG-1"), T1, json!({"decision": "D-1"}));
        h.insert_facts(&[stage.clone(), asked.clone()]).unwrap();
        h.c.lock().unwrap().execute_batch("DELETE FROM outcome_item; DELETE FROM outcome_decision; DELETE FROM hub_meta;").unwrap();
        drop(h);
        let h = SqliteHub::open(&path).unwrap();
        assert_eq!(h.outcome_items("TEAM-1").unwrap().len(), 1, "backfilled on open");
        assert_eq!(h.open_decisions("TEAM-1").unwrap(), vec!["D-1".to_string()]);
        h.c.lock().unwrap().execute_batch("DELETE FROM outcome_item;").unwrap();
        h.insert_facts(&[stage]).unwrap();
        assert_eq!(h.outcome_items("TEAM-1").unwrap().len(), 1, "a resend reaches the projection");
        // The rebuild replays every stored fact, whatever the projection holds.
        h.c.lock().unwrap().execute_batch("DELETE FROM outcome_item; DELETE FROM outcome_decision;").unwrap();
        assert_eq!(h.rebuild_projection().unwrap(), 2);
        assert_eq!(h.outcome_items("TEAM-1").unwrap().len(), 1);
        assert_eq!(h.open_decisions("TEAM-1").unwrap(), vec!["D-1".to_string()]);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    /// F-75: late facts never undo newer ones: a child that left stays gone, an answered question stays answered.
    #[test]
    fn late_facts_never_restore_a_departed_child_or_reopen_an_answer() {
        let (h, path) = hub("tombstones");
        h.insert_facts(&[
            fact("s1", ITEM_STAGE, "TEAM-1", Some("ENG-1"), T1, json!({"stage": "on_qa", "since": T1})),
            fact("l2", ITEM_LEFT, "TEAM-1", Some("ENG-1"), T2, json!({})),
            fact("j2", ITEM_STAGE, "TEAM-2", Some("ENG-1"), T2, json!({"stage": "on_qa", "since": T2})),
            fact("a1", DECISION_ASKED, "TEAM-1", Some("ENG-1"), T1, json!({"decision": "D-1"})),
            fact("n2", DECISION_ANSWERED, "TEAM-1", Some("ENG-1"), T2, json!({"decision": "D-1"})),
        ])
        .unwrap();
        // Delivered late, older than what is already applied.
        h.insert_facts(&[
            fact("s1b", ITEM_STAGE, "TEAM-1", Some("ENG-1"), T1, json!({"stage": "in_pr", "since": T1})),
            fact("a1b", DECISION_ASKED, "TEAM-1", Some("ENG-1"), T1, json!({"decision": "D-1"})),
        ])
        .unwrap();
        assert!(h.outcome_items("TEAM-1").unwrap().is_empty(), "the child left TEAM-1");
        assert_eq!(h.outcome_items("TEAM-2").unwrap().len(), 1);
        assert!(h.open_decisions("TEAM-1").unwrap().is_empty(), "the answer stands");
        // A later return is a real one.
        let t3 = "2026-11-26T00:00:03.000Z";
        h.insert_facts(&[fact("s3", ITEM_STAGE, "TEAM-1", Some("ENG-1"), t3, json!({"stage": "building", "since": t3}))])
            .unwrap();
        assert_eq!(h.outcome_items("TEAM-1").unwrap().len(), 1);
        // The rebuild replays by arrival order and lands on the same state.
        let before = (h.outcome_items("TEAM-1").unwrap(), h.outcome_items("TEAM-2").unwrap(), h.open_decisions("TEAM-1").unwrap());
        h.rebuild_projection().unwrap();
        let after = (h.outcome_items("TEAM-1").unwrap(), h.outcome_items("TEAM-2").unwrap(), h.open_decisions("TEAM-1").unwrap());
        assert_eq!(before, after);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    /// Round 3: a resend of a stored fact never regresses the projection. Two stages at the same time are ordered by
    /// arrival, the same at ingestion, on a resend and at rebuild.
    #[test]
    fn a_resend_never_regresses_a_stage_with_the_same_time() {
        let (h, path) = hub("resend-tie");
        let a = fact("a", ITEM_STAGE, "TEAM-1", Some("ENG-1"), T1, json!({"stage": "planned", "since": T1}));
        let b = fact("b", ITEM_STAGE, "TEAM-1", Some("ENG-1"), T1, json!({"stage": "in_prod", "since": T1}));
        let stage = |h: &SqliteHub| h.outcome_items("TEAM-1").unwrap()[0].stage.clone();
        h.insert_facts(&[a.clone()]).unwrap();
        h.insert_facts(&[b]).unwrap();
        assert_eq!(stage(&h), "in_prod", "before the resend");
        h.insert_facts(&[a.clone()]).unwrap();
        assert_eq!(stage(&h), "in_prod", "after the resend");
        let changed = Fact { data: json!({"stage": "building", "since": T1}), ..a };
        h.insert_facts(&[changed]).unwrap();
        assert_eq!(stage(&h), "in_prod", "a resend under a stored id projects the stored fact");
        h.rebuild_projection().unwrap();
        assert_eq!(stage(&h), "in_prod", "after the rebuild");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    /// CER-646: a hub made before the card's size and Jira columns gets them on open, its cards kept.
    #[test]
    fn an_older_hub_gets_the_new_card_columns_on_open() {
        let dir = std::env::temp_dir().join(format!("loom-hubstore-cols-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("hub.db");
        Connection::open(&path)
            .unwrap()
            .execute_batch(
                "CREATE TABLE card (id TEXT PRIMARY KEY, parent_id TEXT, description TEXT NOT NULL DEFAULT '', \
                 priority TEXT NOT NULL DEFAULT 'none', target_date TEXT, release_notes TEXT NOT NULL DEFAULT '', \
                 pause TEXT); INSERT INTO card (id, description) VALUES ('TEAM-1', 'kept');",
            )
            .unwrap();
        let h = SqliteHub::open(&path).unwrap();
        let c = h.card("TEAM-1").unwrap().unwrap();
        assert_eq!((c.description.as_str(), c.estimate.clone(), c.jira_want), ("kept", None, false));
        assert_eq!(h.meta(META_JIRA_SEED).unwrap().as_deref(), Some("1"), "its first Jira pass writes nothing");
        let fresh = SqliteHub::open(&dir.join("fresh.db")).unwrap();
        assert_eq!(fresh.meta(META_JIRA_SEED).unwrap(), None, "a new hub has no stories to keep quiet about");
        h.put_card(&CardRow { estimate: Some("m".into()), ..c }).unwrap();
        h.set_card_jira("TEAM-1", true, false, None).unwrap();
        let c = h.card("TEAM-1").unwrap().unwrap();
        assert_eq!((c.estimate.as_deref(), c.jira_want), (Some("m"), true));
        drop(h);
        SqliteHub::open(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// CER-646: a hub that ran the unfenced note (the note column, not the tries) is seeded too, so its first
    /// pass with the fenced section records the new text instead of rewriting every story.
    #[test]
    fn a_hub_with_the_unfenced_note_is_seeded_on_open() {
        let dir = std::env::temp_dir().join(format!("loom-hubstore-note-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("hub.db");
        Connection::open(&path)
            .unwrap()
            .execute_batch(
                "CREATE TABLE card (id TEXT PRIMARY KEY, parent_id TEXT, description TEXT NOT NULL DEFAULT '', \
                 priority TEXT NOT NULL DEFAULT 'none', target_date TEXT, release_notes TEXT NOT NULL DEFAULT '', \
                 pause TEXT, estimate TEXT, jira_want INTEGER NOT NULL DEFAULT 0, \
                 jira_made INTEGER NOT NULL DEFAULT 0, jira_note TEXT); \
                 INSERT INTO card (id, jira_made, jira_note) VALUES ('TEAM-1', 1, 'TEAM-1 on the team board.');",
            )
            .unwrap();
        let h = SqliteHub::open(&path).unwrap();
        assert_eq!(h.meta(META_JIRA_SEED).unwrap().as_deref(), Some("1"));
        assert_eq!(h.card("TEAM-1").unwrap().unwrap().jira_note.as_deref(), Some("TEAM-1 on the team board."));
        drop(h);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// F-77: a question on the outcome itself (no laptop item) is in its owner queue.
    #[test]
    fn a_question_on_the_outcome_itself_counts() {
        let (h, path) = hub("outcome-question");
        h.insert_facts(&[fact("q", DECISION_ASKED, "TEAM-1", None, T1, json!({"decision": "D-2"}))]).unwrap();
        assert_eq!(h.open_decisions("TEAM-1").unwrap(), vec!["D-2".to_string()]);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
