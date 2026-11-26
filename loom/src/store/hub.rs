//! The hub's database (CER-561): SQLite on a volume for a first version, behind `HubStore` so another backend can
//! take its place. Every query names the index it uses; every list is bounded.

use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, Row, params};
use serde_json::Value;

use crate::clock::Ts;
use crate::error::{Error, Result};
use crate::hub::board::{DECISION_ANSWERED, DECISION_ASKED, ITEM_LEFT, ITEM_STAGE};
use crate::hub::model::*;

pub const HUB_SCHEMA: &str = include_str!("../../hub_schema.sql");
/// The most rows one list returns.
pub const LIST_MAX: usize = 5_000;

/// What the hub needs from its database.
pub trait HubStore: Send + Sync {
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

    fn put_web_session(&self, hash: &str, person: &str, expires: Ts) -> Result<()>;
    fn web_session(&self, hash: &str, now: Ts) -> Result<Option<String>>;
    fn drop_web_session(&self, hash: &str) -> Result<()>;
    fn put_login_state(&self, state: &str, nonce: &str, verifier: &str, expires: Ts) -> Result<()>;
    /// Takes the sign-in state once: (nonce, verifier) while it hasn't expired.
    fn take_login_state(&self, state: &str, now: Ts) -> Result<Option<(String, String)>>;

    /// Stores envelopes once per id; returns how many were new.
    fn insert_envelopes(&self, rows: &[(String, String, String, String)], now: Ts) -> Result<usize>;
    /// Envelopes for `person` after `after`, oldest first, at most `limit`, and the highest seq looked at.
    fn envelopes_for(&self, person: &str, after: i64, limit: usize) -> Result<(Vec<Value>, i64)>;

    /// Stores facts once per id and keeps each outcome's current state (`outcome_item`, `outcome_decision`) with
    /// them in one transaction; returns how many were new.
    fn insert_facts(&self, facts: &[Fact]) -> Result<usize>;
    /// The items under an outcome as their newest stage facts left them.
    fn outcome_items(&self, outcome: &str) -> Result<Vec<ItemState>>;
    /// The owner questions asked under an outcome that no answer closed.
    fn open_decisions(&self, outcome: &str) -> Result<Vec<String>>;
    /// Every fact of these kinds at or after `since`, oldest first (read in pages, never cut short).
    fn facts_since(&self, kinds: &[&str], since: Ts) -> Result<Vec<Fact>>;

    fn insert_outcome(&self, o: &Outcome) -> Result<()>;
    fn update_outcome(&self, o: &Outcome) -> Result<()>;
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
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
        }
        let _ = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path);
        let c = Connection::open(path)?;
        c.busy_timeout(Duration::from_secs(5))?;
        c.pragma_update(None, "journal_mode", "WAL")?;
        c.pragma_update(None, "synchronous", "NORMAL")?;
        c.pragma_update(None, "foreign_keys", "ON")?;
        c.execute_batch(HUB_SCHEMA)?;
        Ok(SqliteHub { c: Mutex::new(c) })
    }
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

const OUTCOME: &str =
    "id, num, title, repo, assignee_id, created_by, created_at, assigned_at, jira_key, jira_status, closed_at";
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

impl HubStore for SqliteHub {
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

    fn put_web_session(&self, hash: &str, person: &str, expires: Ts) -> Result<()> {
        let c = self.c.lock()?;
        c.execute("DELETE FROM web_session WHERE expires_at < ?", params![expires.minus(Duration::from_secs(30 * 86_400))])?;
        c.execute("INSERT INTO web_session (hash, person_id, expires_at) VALUES (?, ?, ?)", params![hash, person, expires])?;
        Ok(())
    }

    fn web_session(&self, hash: &str, now: Ts) -> Result<Option<String>> {
        Ok(self
            .c
            .lock()?
            .query_row("SELECT person_id FROM web_session WHERE hash = ? AND expires_at > ?", params![hash, now], |r| r.get(0))
            .optional()?)
    }

    fn drop_web_session(&self, hash: &str) -> Result<()> {
        self.c.lock()?.execute("DELETE FROM web_session WHERE hash = ?", [hash])?;
        Ok(())
    }

    fn put_login_state(&self, state: &str, nonce: &str, verifier: &str, expires: Ts) -> Result<()> {
        let c = self.c.lock()?;
        c.execute("DELETE FROM login_state WHERE expires_at < ?", params![expires.minus(Duration::from_secs(3600))])?;
        c.execute(
            "INSERT INTO login_state (state, nonce, verifier, expires_at) VALUES (?, ?, ?, ?)",
            params![state, nonce, verifier, expires],
        )?;
        Ok(())
    }

    fn take_login_state(&self, state: &str, now: Ts) -> Result<Option<(String, String)>> {
        let c = self.c.lock()?;
        let got: Option<(String, String, Ts)> = c
            .query_row("SELECT nonce, verifier, expires_at FROM login_state WHERE state = ?", [state], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .optional()?;
        c.execute("DELETE FROM login_state WHERE state = ?", [state])?;
        Ok(got.filter(|(_, _, exp)| *exp > now).map(|(n, v, _)| (n, v)))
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
            if new == 0 {
                continue;
            }
            let (Some(outcome), Some(work)) = (f.outcome_id.as_deref(), f.work_id.as_deref()) else { continue };
            let s = |k: &str| f.data.get(k).and_then(Value::as_str).map(str::to_string);
            match f.kind.as_str() {
                ITEM_STAGE => {
                    let Some(stage) = s("stage") else { continue };
                    let since = s("since").unwrap_or_else(|| f.at.to_string());
                    let prs = f.data.get("prs").cloned().unwrap_or_else(|| Value::Array(vec![])).to_string();
                    // The newest stage wins, whatever order facts arrive in (a resend, a slow laptop).
                    tx.execute(
                        "INSERT INTO outcome_item (outcome_id, person_id, work_id, repo, stage, since, prs) \
                         VALUES (?, ?, ?, ?, ?, ?, ?) ON CONFLICT (outcome_id, person_id, work_id) DO UPDATE SET \
                         repo = excluded.repo, stage = excluded.stage, since = excluded.since, prs = excluded.prs \
                         WHERE excluded.since >= outcome_item.since",
                        params![outcome, f.person_id, work, f.repo, stage, since, prs],
                    )?;
                }
                ITEM_LEFT => {
                    tx.execute(
                        "DELETE FROM outcome_item WHERE outcome_id = ? AND person_id = ? AND work_id = ? AND since <= ?",
                        params![outcome, f.person_id, work, f.at],
                    )?;
                }
                DECISION_ASKED => {
                    if let Some(d) = s("decision") {
                        tx.execute(
                            "INSERT OR IGNORE INTO outcome_decision (outcome_id, person_id, decision, asked_at) \
                             VALUES (?, ?, ?, ?)",
                            params![outcome, f.person_id, d, f.at],
                        )?;
                    }
                }
                DECISION_ANSWERED => {
                    if let Some(d) = s("decision") {
                        tx.execute(
                            "DELETE FROM outcome_decision WHERE outcome_id = ? AND person_id = ? AND decision = ?",
                            params![outcome, f.person_id, d],
                        )?;
                    }
                }
                _ => {}
            }
        }
        tx.commit()?;
        Ok(n)
    }

    fn outcome_items(&self, outcome: &str) -> Result<Vec<ItemState>> {
        let c = self.c.lock()?;
        // The primary key (outcome_id, person_id, work_id): one row per item, every one of them.
        let mut st = c.prepare(
            "SELECT outcome_id, person_id, work_id, repo, stage, since, prs FROM outcome_item WHERE outcome_id = ? \
             ORDER BY person_id, work_id",
        )?;
        let rows = st.query_map([outcome], |r| {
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

    fn open_decisions(&self, outcome: &str) -> Result<Vec<String>> {
        let c = self.c.lock()?;
        let mut st = c.prepare("SELECT decision FROM outcome_decision WHERE outcome_id = ? ORDER BY decision")?;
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
                    .query_map(params![k, since, after], |r| {
                        let seq: i64 = r.get(0)?;
                        let data: String = r.get(8)?;
                        Ok((
                            seq,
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
                    })?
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

    fn insert_outcome(&self, o: &Outcome) -> Result<()> {
        self.c.lock()?.execute(
            &format!("INSERT INTO outcome ({OUTCOME}) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"),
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
                o.closed_at
            ],
        )?;
        Ok(())
    }

    fn update_outcome(&self, o: &Outcome) -> Result<()> {
        self.c.lock()?.execute(
            "UPDATE outcome SET title = ?, repo = ?, assignee_id = ?, assigned_at = ?, jira_key = ?, jira_status = ?, \
             closed_at = ? WHERE id = ?",
            params![o.title, o.repo, o.assignee_id, o.assigned_at, o.jira_key, o.jira_status, o.closed_at, o.id],
        )?;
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
}
