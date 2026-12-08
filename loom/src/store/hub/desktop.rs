use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

use crate::clock::Ts;
use crate::contract::*;
use crate::domain::model::Stage;
use crate::domain::ops::today_board;
use crate::domain::team::{rules::PresenceRow, sealed::Boxed};
use crate::error::{Error, Result};
use crate::hub::model::LaptopToken;

pub(super) fn migrate(db: &Connection) -> Result<()> {
    let tx = db.unchecked_transaction()?;
    let missing = {
        let mut stmt = tx.prepare(
            "SELECT o.id, o.num FROM outcome o LEFT JOIN desktop_item d ON d.outcome_id = o.id WHERE d.id IS NULL",
        )?;
        stmt.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (outcome, rank) in missing {
        identity(&tx, &outcome, rank)?;
    }
    tx.commit()?;
    Ok(())
}

pub(super) fn identity(db: &Connection, outcome: &str, rank: i64) -> Result<()> {
    let id = outcome.parse::<SharedId>().unwrap_or_else(|_| SharedId::new()).to_string();
    db.execute("INSERT INTO desktop_item VALUES (?1, ?2, 'now', ?3)", params![id, outcome, rank])?;
    changed(db, &id)
}

fn changed(db: &Connection, id: &str) -> Result<()> {
    db.execute("INSERT INTO desktop_feed (kind, ref) VALUES ('change', ?1)", [id])?;
    Ok(())
}

fn item(db: &Connection, id: &str) -> Result<SharedItem> {
    let (outcome, title, assignee, horizon, rank, body, parent): (String, String, Option<String>, String, i64, String, Option<String>) =
        db.query_row(
            "SELECT o.id, o.title, o.assignee_id, d.horizon, d.rank, COALESCE(c.description,''), p.id
             FROM desktop_item d JOIN outcome o ON o.id=d.outcome_id
             LEFT JOIN card c ON c.id=o.id LEFT JOIN desktop_item p ON p.outcome_id=c.parent_id
             WHERE d.id=?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)),
        ).optional()?.ok_or_else(|| Error::not_found("shared item", id))?;
    let shared_id = id.parse()?;
    let labels = db.prepare("SELECT label FROM card_label WHERE card_id=?1 ORDER BY label")?
        .query_map([&outcome], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    let comments = db.prepare("SELECT id, by_person, body, at FROM card_comment WHERE card_id=?1 AND deleted_at IS NULL ORDER BY at,id")?
        .query_map([&outcome], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?)))?
        .map(|row| {
            let (id, author, body, at) = row?;
            Ok(SharedComment { id, author, body, at: at.parse()? })
        }).collect::<Result<_>>()?;
    let history = db.prepare("SELECT field, old, new, actor, at FROM desktop_history WHERE item_id=?1 ORDER BY seq DESC")?
        .query_map([id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?, r.get::<_, String>(4)?)))?
        .map(|row| {
            let (field, old, new, actor, at) = row?;
            Ok(HistoryEntry { field, old: serde_json::from_str(&old)?, new: serde_json::from_str(&new)?, actor, at: at.parse()? })
        }).collect::<Result<_>>()?;
    let parts = read_parts(db, shared_id, &outcome)?;
    Ok(SharedItem {
        id: shared_id, title, body, parent: parent.map(|p| p.parse()).transpose()?, assignee,
        horizon: horizon.parse()?, rank, stage: today_board::rollup(&parts).0,
        labels, comments, history, link: format!("loom://item/{id}"), parts,
    })
}

fn read_parts(db: &Connection, id: SharedId, outcome: &str) -> Result<Vec<AgentPart>> {
    let mut stmt = db.prepare(
        "SELECT token_id, local_id, stage FROM desktop_part WHERE item_id=?1
         UNION ALL
         SELECT 'legacy:' || person_id, work_id, stage FROM outcome_item
         WHERE outcome_id=?2 AND stage IS NOT NULL AND (left_at IS NULL OR since > left_at)
         ORDER BY 1, 2",
    )?;
    stmt.query_map(params![id.to_string(), outcome], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?))
    })?.map(|row| {
        let (laptop, local_id, stage) = row?;
        Ok(AgentPart { link: AgentItemLink { laptop, local_id, shared_id: id }, stage: stage.parse()? })
    }).collect()
}

pub(super) fn stage(db: &Connection, outcome: &str) -> Result<Option<Stage>> {
    let id: Option<String> = db.query_row(
        "SELECT id FROM desktop_item WHERE outcome_id=?1", [outcome], |r| r.get(0)
    ).optional()?;
    id.map(|id| Ok(today_board::rollup(&read_parts(db, id.parse()?, outcome)?).0)).transpose()
}

pub(super) fn items(db: &Connection) -> Result<Vec<SharedItem>> {
    let mut stmt = db.prepare("SELECT d.id FROM desktop_item d JOIN outcome o ON o.id=d.outcome_id
        WHERE o.ended IS NULL OR o.ended!='cancelled' ORDER BY d.horizon,d.rank,d.id")?;
    stmt.query_map([], |r| r.get::<_, String>(0))?.map(|row| item(db, &row?)).collect()
}

fn safe_text(text: &str, max: usize) -> Result<()> {
    if text.chars().count() > max || crate::domain::mask::credential_in(text).is_some() {
        return Err(Error::usage("shared text is too long or appears to contain a credential"));
    }
    Ok(())
}

pub(super) fn create(db: &mut Connection, person: &str, draft: SharedDraft, now: Ts) -> Result<SharedItem> {
    let title = draft.title.trim();
    if title.is_empty() {
        return Err(Error::usage("give the shared item a title"));
    }
    safe_text(title, 300)?;
    safe_text(&draft.body, 24_000)?;
    if draft.labels.len() > 40 {
        return Err(Error::usage("at most 40 labels per shared item"));
    }
    let tx = db.transaction()?;
    let id = SharedId::new().to_string();
    let parent = draft.parent.map(|id| {
        tx.query_row("SELECT outcome_id FROM desktop_item WHERE id=?1", [id.to_string()], |r| r.get::<_, String>(0))
            .optional()?.ok_or_else(|| Error::not_found("shared parent", &id.to_string()))
    }).transpose()?;
    if let Some(person) = &draft.assignee
        && !tx.query_row("SELECT EXISTS(SELECT 1 FROM person WHERE id=?1)", [person], |r| r.get::<_, bool>(0))?
    {
        return Err(Error::usage("the assignee must be a person on this hub"));
    }
    let at = now.to_string();
    tx.execute(
        "INSERT INTO outcome (id, num, title, assignee_id, created_by, created_at, assigned_at)
         VALUES (?1, (SELECT COALESCE(MAX(num),0)+1 FROM outcome), ?2, ?3, ?4, ?5, CASE WHEN ?3 IS NOT NULL THEN ?5 END)",
        params![id, title, draft.assignee, person, at],
    )?;
    tx.execute("INSERT INTO card (id, parent_id, description) VALUES (?1,?2,?3)", params![id, parent, draft.body])?;
    tx.execute(
        "INSERT INTO desktop_item VALUES (?1, ?1, 'now', (SELECT COALESCE(MAX(rank),0)+1 FROM desktop_item WHERE horizon='now'))",
        [&id],
    )?;
    for label in draft.labels {
        safe_text(&label, 100)?;
        tx.execute("INSERT OR IGNORE INTO card_label (card_id,label) VALUES (?1,?2)", params![id, label.trim().to_lowercase()])?;
    }
    for (field, value) in [("title", json!(title)), ("body", json!(draft.body)), ("assignee", json!(draft.assignee)), ("parent", json!(draft.parent))] {
        history(&tx, &id, field, &Value::Null, &value, person, now)?;
    }
    changed(&tx, &id)?;
    let result = item(&tx, &id)?;
    tx.commit()?;
    Ok(result)
}

fn history(db: &Connection, id: &str, field: &str, old: &Value, new: &Value, person: &str, now: Ts) -> Result<()> {
    if old != new {
        db.execute(
            "INSERT INTO desktop_history (item_id,field,old,new,actor,at) VALUES (?1,?2,?3,?4,?5,?6)",
            params![id, field, old.to_string(), new.to_string(), person, now.to_string()],
        )?;
    }
    Ok(())
}

pub(super) fn order(db: &mut Connection, person: &str, input: SharedOrder, now: Ts) -> Result<SharedItem> {
    let tx = db.transaction()?;
    let id = input.id.to_string();
    let old = item(&tx, &id)?;
    if input.before == Some(input.id) {
        return Ok(old);
    }
    let next = input.horizon.as_str();
    let mut ranked = {
        let mut stmt = tx.prepare("SELECT id FROM desktop_item WHERE horizon=?1 AND id!=?2 ORDER BY rank,id")?;
        stmt.query_map(params![next, id], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?
    };
    let index = match input.before {
        Some(before) => ranked.iter().position(|s| *s == before.to_string())
            .ok_or_else(|| Error::usage("drop next to an item in the requested planning column"))?,
        None => ranked.len(),
    };
    ranked.insert(index, id.clone());
    for (rank, card) in ranked.iter().enumerate() {
        let rank = rank as i64 + 1;
        if tx.execute("UPDATE desktop_item SET horizon=?2, rank=?3 WHERE id=?1 AND (horizon!=?2 OR rank!=?3)", params![card, next, rank])? > 0 {
            changed(&tx, card)?;
        }
    }
    history(&tx, &id, "horizon", &json!(old.horizon), &json!(input.horizon), person, now)?;
    history(&tx, &id, "rank", &json!(old.rank), &json!(index as i64 + 1), person, now)?;
    let result = item(&tx, &id)?;
    tx.commit()?;
    Ok(result)
}

pub(super) fn comment(db: &mut Connection, person: &str, id: SharedId, text: &str, now: Ts) -> Result<SharedItem> {
    let text = text.trim();
    if text.is_empty() {
        return Err(Error::usage("give the comment some text"));
    }
    safe_text(text, 12_000)?;
    let tx = db.transaction()?;
    let id = id.to_string();
    let comment = format!("CC-{}", crate::domain::ops::new_id(now));
    if tx.execute(
        "INSERT INTO card_comment (id,card_id,by_person,at,body)
         SELECT ?1,d.outcome_id,?3,?4,?5 FROM desktop_item d WHERE d.id=?2",
        params![comment, id, person, now.to_string(), text],
    )? == 0 {
        return Err(Error::not_found("shared item", &id));
    }
    changed(&tx, &id)?;
    let result = item(&tx, &id)?;
    tx.commit()?;
    Ok(result)
}

pub(super) fn parts(db: &mut Connection, laptop: &LaptopToken, incoming: Vec<AgentPart>, now: Ts) -> Result<()> {
    if incoming.len() > 5_000 {
        return Err(Error::usage("too many linked items"));
    }
    let tx = db.transaction()?;
    let old: BTreeMap<String, (String, String)> = {
        let mut stmt = tx.prepare("SELECT local_id, item_id, stage FROM desktop_part WHERE token_id=?1")?;
        stmt.query_map([&laptop.id], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?.collect::<rusqlite::Result<_>>()?
    };
    let mut current = BTreeMap::new();
    for part in incoming {
        let id = part.link.local_id;
        if !id.split_once('-').is_some_and(|(p, n)| {
            !p.is_empty() && p.len() <= 40 && p.bytes().all(|c| c.is_ascii_alphanumeric())
                && !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit())
        }) {
            return Err(Error::usage("linked facts need a local item id"));
        }
        let shared = part.link.shared_id.to_string();
        if !tx.query_row("SELECT EXISTS(SELECT 1 FROM desktop_item WHERE id=?1)", [&shared], |r| r.get::<_, bool>(0))? {
            return Err(Error::not_found("shared item", &shared));
        }
        current.insert(id, (shared, part.stage.as_str().to_string()));
    }
    let mut affected = BTreeSet::new();
    for (key, (id, _)) in &old {
        if current.get(key) != old.get(key) {
            affected.insert(id.clone());
            tx.execute("DELETE FROM desktop_part WHERE token_id=?1 AND local_id=?2", params![laptop.id, key])?;
        }
    }
    for (key, (id, stage)) in &current {
        if old.get(key) != Some(&(id.clone(), stage.clone())) {
            affected.insert(id.clone());
            tx.execute("INSERT INTO desktop_part VALUES (?1,?2,?3,?4)", params![laptop.id, key, id, stage])?;
        }
    }
    for id in affected {
        history(&tx, &id, "linked agent facts", &Value::Null, &json!(item(&tx, &id)?.stage), &laptop.person_id, now)?;
        changed(&tx, &id)?;
    }
    tx.commit()?;
    Ok(())
}

pub(super) fn presence(db: &mut Connection, laptop: &LaptopToken, sessions: &[PresenceRow], now: Ts) -> Result<()> {
    let tx = db.transaction()?;
    let body = serde_json::to_string(sessions)?;
    let before: Option<(String, Ts)> = tx.query_row(
        "SELECT sessions,at FROM desktop_presence WHERE token=?1", [&laptop.id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    ).optional()?;
    if before.as_ref().is_none_or(|(old, at)| *old != body || now.secs_since(*at) >= 60) {
        tx.execute(
            "INSERT INTO desktop_presence VALUES (?1,?2,?3)
             ON CONFLICT(token) DO UPDATE SET sessions=excluded.sessions,at=excluded.at",
            params![laptop.id, body, now.to_string()],
        )?;
        let threshold = now.minus(std::time::Duration::from_secs(180));
        let mut stmt = tx.prepare(
            "SELECT p.sessions FROM desktop_presence p JOIN laptop_token l ON l.id=p.token
             WHERE l.person_id=?1 AND l.revoked_at IS NULL AND p.at>=?2 ORDER BY p.at,l.id",
        )?;
        let mut sessions = BTreeMap::new();
        for body in stmt.query_map(params![laptop.person_id, threshold], |r| r.get::<_, String>(0))? {
            for row in serde_json::from_str::<Vec<PresenceRow>>(&body?)? {
                sessions.insert(row.session.clone(), row);
            }
        }
        let detail = json!({"at": now, "sessions": sessions.values().collect::<Vec<_>>()});
        tx.execute("INSERT INTO desktop_feed (kind,ref,detail) VALUES ('presence',?1,?2)", params![laptop.person_id, detail.to_string()])?;
    }
    tx.commit()?;
    Ok(())
}

pub(super) fn frames(db: &Connection, laptop: &LaptopToken, after: i64, now: Ts) -> Result<(Vec<Frame>, i64)> {
    if !db.query_row(
        "SELECT EXISTS (SELECT 1 FROM laptop_token WHERE id=?1 AND revoked_at IS NULL)",
        [&laptop.id], |r| r.get::<_, bool>(0),
    )? {
        return Err(Error::refused("this laptop token was revoked"));
    }
    let mut rows = db.prepare(
        "SELECT seq, kind, ref, detail FROM desktop_feed WHERE seq>?1
         AND (person IS NULL OR person=?2) AND (token IS NULL OR token=?3) ORDER BY seq LIMIT 64",
    )?;
    let mut cursor = after;
    let mut frames = Vec::new();
    let entries = rows.query_map(params![after, laptop.person_id, laptop.id], |r| {
        Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, Option<String>>(3)?))
    })?;
    for entry in entries {
        let (seq, kind, reference, detail) = entry?;
        cursor = seq;
        let frame = match kind.as_str() {
            "change" => Frame::Change { seq, item: item(db, &reference)? },
            "chat" => {
                let body: String = db.query_row("SELECT body FROM envelope WHERE id=?1", [&reference], |r| r.get(0))?;
                Frame::Chat { seq, envelope: serde_json::from_str(&body)? }
            }
            "receipt" => {
                #[derive(serde::Deserialize)]
                struct ReceiptData { person: String, status: ReceiptKind, at: Ts }
                let r: ReceiptData = serde_json::from_str(detail.as_deref().unwrap_or(""))?;
                Frame::Receipt { seq, message_id: reference, person: r.person, status: r.status, at: r.at }
            }
            "presence" => {
                #[derive(serde::Deserialize)]
                struct PresenceData { at: Ts, sessions: Vec<PresenceRow> }
                let p: PresenceData = serde_json::from_str(detail.as_deref().unwrap_or(""))?;
                Frame::Presence { seq, person: reference, at: p.at, sessions: p.sessions }
            }
            "sealed" => {
                let row = db.query_row(
                    "SELECT from_key, nonce, ciphertext FROM sealed WHERE to_token=?1 AND send_id=?2 AND expires_at>?3",
                    params![laptop.id, reference, now.to_string()],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                ).optional()?;
                let Some((sender_laptop, nonce, ciphertext)) = row else { continue };
                Frame::Sealed { seq, message_id: reference, sender_laptop, payload: Boxed { nonce, ciphertext } }
            }
            _ => continue,
        };
        let sealed = matches!(frame, Frame::Sealed { .. });
        frames.push(frame);
        if sealed { break; }
    }
    Ok((frames, cursor))
}
