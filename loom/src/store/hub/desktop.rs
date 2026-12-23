use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

use crate::clock::Ts;
use crate::contract::*;
use crate::domain::model::{Horizon, Stage};
use crate::domain::ops::today_board;
use crate::domain::team::rules::PresenceRow;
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

pub(super) fn item(db: &Connection, id: &str) -> Result<SharedItem> {
    load(db, &[id.to_string()])?.pop().ok_or_else(|| Error::not_found("shared item", id))
}

/// Shared items by id, in that order, with one query per table whatever their number.
fn load(db: &Connection, ids: &[String]) -> Result<Vec<SharedItem>> {
    let wanted = serde_json::to_string(ids)?;
    type Row = (String, String, String, Option<String>, String, i64, String, Option<String>, Option<String>, (Option<String>, Option<String>));
    let rows: Vec<Row> = db.prepare(
        "SELECT d.id, o.id, o.title, o.assignee_id, d.horizon, d.rank, COALESCE(c.description,''), p.id, o.ended, o.repo, a.at
         FROM json_each(?1) j JOIN desktop_item d ON d.id=j.value JOIN outcome o ON o.id=d.outcome_id
         LEFT JOIN card c ON c.id=o.id LEFT JOIN desktop_item p ON p.outcome_id=c.parent_id
         LEFT JOIN desktop_archive a ON a.item_id=d.id
         ORDER BY j.key",
    )?.query_map([&wanted], |r| {
        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?, (r.get(9)?, r.get(10)?)))
    })?.collect::<rusqlite::Result<_>>()?;
    let outcomes: Vec<&str> = rows.iter().map(|row| row.1.as_str()).collect();
    let cards = serde_json::to_string(&outcomes)?;
    let mut labels: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for row in db.prepare("SELECT card_id, label FROM card_label WHERE card_id IN (SELECT value FROM json_each(?1)) ORDER BY label")?
        .query_map([&cards], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
    {
        let (card, label) = row?;
        labels.entry(card).or_default().push(label);
    }
    let mut comments: BTreeMap<String, Vec<SharedComment>> = BTreeMap::new();
    for row in db.prepare(
        "SELECT card_id, id, by_person, body, at FROM card_comment
         WHERE card_id IN (SELECT value FROM json_each(?1)) AND deleted_at IS NULL ORDER BY at, id",
    )?.query_map([&cards], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?, r.get::<_, String>(4)?))
    })? {
        let (card, id, author, body, at) = row?;
        comments.entry(card).or_default().push(SharedComment { id, author, body, at: at.parse()? });
    }
    let mut history: BTreeMap<String, Vec<HistoryEntry>> = BTreeMap::new();
    for row in db.prepare(
        "SELECT item_id, field, old, new, actor, at FROM desktop_history
         WHERE item_id IN (SELECT value FROM json_each(?1)) ORDER BY seq DESC",
    )?.query_map([&wanted], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?,
            r.get::<_, String>(4)?, r.get::<_, String>(5)?))
    })? {
        let (item, field, old, new, actor, at) = row?;
        let entry = HistoryEntry { field, old: serde_json::from_str(&old)?, new: serde_json::from_str(&new)?, actor, at: at.parse()? };
        history.entry(item).or_default().push(entry);
    }
    let mut parts = read_parts(db, &wanted, &outcomes)?;
    rows.into_iter().map(|(id, outcome, title, assignee, horizon, rank, body, parent, ended, (repo, archived_at))| {
        let shared_id: SharedId = id.parse()?;
        let mut own = parts.remove(&outcome).unwrap_or_default();
        own.sort();
        let own: Vec<AgentPart> = own.into_iter().map(|(laptop, local_id, stage, label)| {
            AgentPart { link: AgentItemLink { laptop, local_id, label, shared_id }, stage }
        }).collect();
        Ok(SharedItem {
            id: shared_id, title, body, parent: parent.map(|p| p.parse()).transpose()?, assignee,
            horizon: horizon.parse()?, rank, stage: today_board::rollup(&own).0,
            labels: labels.remove(&outcome).unwrap_or_default(),
            comments: comments.remove(&outcome).unwrap_or_default(),
            history: history.remove(&id).unwrap_or_default(),
            link: format!("loom://item/{id}"), parts: own, ended,
            repo, archived_at: archived_at.map(|at| at.parse()).transpose()?,
        })
    }).collect()
}

/// A part as read: (laptop or `legacy:<person>`, its first id, its stage, its label).
type PartRow = (String, String, Stage, Option<String>);

/// Each outcome's parts: linked laptops whose token is live, and the legacy children its facts name (a fact whose
/// stage this binary can't read is skipped, as on the team board).
fn read_parts(db: &Connection, items: &str, outcomes: &[&str]) -> Result<BTreeMap<String, Vec<PartRow>>> {
    let mut parts: BTreeMap<String, Vec<PartRow>> = BTreeMap::new();
    let rows = db.prepare(
        "SELECT d.outcome_id, p.token_id, p.local_id, p.stage, p.label FROM desktop_part p
         JOIN desktop_item d ON d.id=p.item_id JOIN laptop_token l ON l.id=p.token_id AND l.revoked_at IS NULL
         WHERE p.item_id IN (SELECT value FROM json_each(?1))",
    )?.query_map([items], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?,
            r.get::<_, Option<String>>(4)?))
    })?.collect::<rusqlite::Result<Vec<_>>>()?;
    for (outcome, laptop, local_id, stage, label) in rows {
        let Ok(stage) = stage.parse() else { continue };
        parts.entry(outcome).or_default().push((laptop, local_id, stage, label));
    }
    let mut legacy: BTreeMap<String, Vec<crate::hub::model::ItemState>> = BTreeMap::new();
    for row in super::outcome_item_rows(db, outcomes)? {
        legacy.entry(row.outcome_id.clone()).or_default().push(row);
    }
    for (outcome, rows) in legacy {
        for child in crate::hub::board::child_rows(rows) {
            let row = (format!("legacy:{}", child.person_id), child.work_id, child.stage, child.label);
            parts.entry(outcome.clone()).or_default().push(row);
        }
    }
    Ok(parts)
}

pub(super) fn ids(db: &Connection) -> Result<BTreeMap<String, SharedId>> {
    let mut stmt = db.prepare("SELECT outcome_id, id FROM desktop_item")?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    rows.map(|row| {
        let (outcome, id) = row?;
        Ok((outcome, id.parse()?))
    }).collect()
}

pub(super) fn stage(db: &Connection, outcome: &str) -> Result<Option<Stage>> {
    let id: Option<String> = db.query_row(
        "SELECT id FROM desktop_item WHERE outcome_id=?1", [outcome], |r| r.get(0)
    ).optional()?;
    id.map(|id| Ok(item(db, &id)?.stage)).transpose()
}

fn listed(db: &Connection) -> Result<Vec<String>> {
    let mut stmt = db.prepare("SELECT d.id FROM desktop_item d JOIN outcome o ON o.id=d.outcome_id
        WHERE o.ended IS NULL OR o.ended!='cancelled' ORDER BY d.horizon,d.rank,d.id")?;
    Ok(stmt.query_map([], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<_>>()?)
}

pub(super) fn items(db: &Connection) -> Result<Vec<SharedItem>> {
    load(db, &listed(db)?)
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
        "INSERT INTO desktop_item VALUES (?1, ?1, ?2, (SELECT COALESCE(MAX(rank),0)+1 FROM desktop_item WHERE horizon=?2))",
        params![id, draft.horizon.unwrap_or(Horizon::Now).as_str()],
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

/// `shared.edit`: every field is checked before anything is written, then each change is recorded as old and new.
pub(super) fn edit(db: &mut Connection, person: &str, input: SharedEdit, now: Ts) -> Result<SharedItem> {
    let title = input.title.as_deref().map(str::trim);
    if title == Some("") {
        return Err(Error::usage("give the shared item a title"));
    }
    if let Some(title) = title {
        safe_text(title, 300)?;
    }
    if let Some(body) = &input.body {
        safe_text(body, 24_000)?;
    }
    let labels = input.labels.as_ref().map(|labels| {
        if labels.len() > 40 {
            return Err(Error::usage("at most 40 labels per shared item"));
        }
        let mut clean = BTreeSet::new();
        for label in labels {
            safe_text(label, 100)?;
            let label = label.trim().to_lowercase();
            if !label.is_empty() {
                clean.insert(label);
            }
        }
        Ok(clean.into_iter().collect::<Vec<_>>())
    }).transpose()?;
    let repo = input.repo.as_ref().map(|repo| {
        let repo = repo.as_deref().map(str::trim).filter(|repo| !repo.is_empty());
        let part = |p: &str| !p.is_empty() && !p.starts_with('.') && p.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
        match repo {
            Some(repo) if repo.len() > 100 || repo.split('/').count() > 2 || !repo.split('/').all(part) => {
                Err(Error::usage("name a repo such as app or acme/app"))
            }
            repo => Ok(repo.map(str::to_owned)),
        }
    }).transpose()?;
    let tx = db.transaction()?;
    let id = input.id.to_string();
    let old = item(&tx, &id)?;
    let outcome: String = tx.query_row("SELECT outcome_id FROM desktop_item WHERE id=?1", [&id], |r| r.get(0))?;
    if let Some(Some(person)) = &input.assignee
        && !tx.query_row("SELECT EXISTS(SELECT 1 FROM person WHERE id=?1)", [person], |r| r.get::<_, bool>(0))?
    {
        return Err(Error::usage("the assignee must be a person on this hub"));
    }
    let parent = match &input.parent {
        Some(Some(parent)) if *parent == input.id => return Err(Error::usage("an item can't be its own parent")),
        Some(Some(parent)) => {
            let parent_outcome: String = tx.query_row(
                "SELECT outcome_id FROM desktop_item WHERE id=?1", [parent.to_string()], |r| r.get(0),
            ).optional()?.ok_or_else(|| Error::not_found("shared parent", &parent.to_string()))?;
            // A parent below this item would make a loop.
            let mut above = Some(parent_outcome.clone());
            while let Some(card) = above {
                if card == outcome {
                    return Err(Error::usage("that parent sits under this item"));
                }
                above = tx.query_row("SELECT parent_id FROM card WHERE id=?1", [&card], |r| r.get::<_, Option<String>>(0))
                    .optional()?.flatten();
            }
            Some(Some(parent_outcome))
        }
        Some(None) => Some(None),
        None => None,
    };
    tx.execute("INSERT OR IGNORE INTO card (id) VALUES (?1)", [&outcome])?;
    if let Some(title) = title {
        tx.execute("UPDATE outcome SET title=?2 WHERE id=?1", params![outcome, title])?;
        history(&tx, &id, "title", &json!(old.title), &json!(title), person, now)?;
    }
    if let Some(body) = &input.body {
        tx.execute("UPDATE card SET description=?2 WHERE id=?1", params![outcome, body])?;
        history(&tx, &id, "body", &json!(old.body), &json!(body), person, now)?;
    }
    if let Some(assignee) = &input.assignee {
        tx.execute(
            "UPDATE outcome SET assignee_id=?2, assigned_at=CASE WHEN ?2 IS NULL THEN NULL ELSE ?3 END WHERE id=?1",
            params![outcome, assignee, now.to_string()],
        )?;
        history(&tx, &id, "assignee", &json!(old.assignee), &json!(assignee), person, now)?;
    }
    if let Some(parent) = &parent {
        tx.execute("UPDATE card SET parent_id=?2 WHERE id=?1", params![outcome, parent])?;
        history(&tx, &id, "parent", &json!(old.parent), &json!(input.parent.flatten()), person, now)?;
    }
    if let Some(repo) = &repo {
        tx.execute("UPDATE outcome SET repo=?2 WHERE id=?1", params![outcome, repo])?;
        history(&tx, &id, "repo", &json!(old.repo), &json!(repo), person, now)?;
    }
    if let Some(labels) = &labels {
        tx.execute("DELETE FROM card_label WHERE card_id=?1", [&outcome])?;
        for label in labels {
            tx.execute("INSERT INTO card_label (card_id,label) VALUES (?1,?2)", params![outcome, label])?;
        }
        history(&tx, &id, "labels", &json!(old.labels), &json!(labels), person, now)?;
    }
    changed(&tx, &id)?;
    let result = item(&tx, &id)?;
    tx.commit()?;
    Ok(result)
}

/// `shared.archive`: archives or restores an item. Its stage, plan and parts stay as they are.
pub(super) fn archive(db: &mut Connection, person: &str, id: SharedId, archived: bool, now: Ts) -> Result<SharedItem> {
    let tx = db.transaction()?;
    let id = id.to_string();
    let old = item(&tx, &id)?;
    if archived == old.archived_at.is_some() {
        return Ok(old);
    }
    if archived {
        tx.execute("INSERT INTO desktop_archive (item_id, at, actor) VALUES (?1,?2,?3)", params![id, now.to_string(), person])?;
    } else {
        tx.execute("DELETE FROM desktop_archive WHERE item_id=?1", [&id])?;
    }
    history(&tx, &id, "archived", &json!(!archived), &json!(archived), person, now)?;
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
    let old: BTreeMap<String, (String, String, Option<String>)> = {
        let mut stmt = tx.prepare("SELECT local_id, item_id, stage, label FROM desktop_part WHERE token_id=?1")?;
        stmt.query_map([&laptop.id], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?, r.get(3)?))))?
            .collect::<rusqlite::Result<_>>()?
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
        // An item this hub doesn't have (gone, or another hub's) is left out; the rest of the replacement stands.
        if !tx.query_row("SELECT EXISTS(SELECT 1 FROM desktop_item WHERE id=?1)", [&shared], |r| r.get::<_, bool>(0))? {
            continue;
        }
        // A label is for people to read: one that is not an item id's shape, or is the id itself, is left out.
        let label = part.link.label.filter(|l| crate::domain::item_key::id_shaped(l) && *l != id);
        current.insert(id, (shared, part.stage.as_str().to_string(), label));
    }
    let mut affected = BTreeSet::new();
    for (key, (id, _, _)) in &old {
        if current.get(key) != old.get(key) {
            affected.insert(id.clone());
            tx.execute("DELETE FROM desktop_part WHERE token_id=?1 AND local_id=?2", params![laptop.id, key])?;
        }
    }
    for (key, part) in &current {
        if old.get(key) != Some(part) {
            let (id, stage, label) = part;
            affected.insert(id.clone());
            tx.execute(
                "INSERT INTO desktop_part (token_id, local_id, item_id, stage, label) VALUES (?1,?2,?3,?4,?5)",
                params![laptop.id, key, id, stage, label],
            )?;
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
    let body = serde_json::to_string(sessions)?;
    let before: Option<(String, Ts)> = db.query_row(
        "SELECT sessions,at FROM desktop_presence WHERE token=?1", [&laptop.id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    ).optional()?;
    if before.as_ref().is_none_or(|(old, at)| *old != body || now.secs_since(*at) >= 60) {
        db.execute(
            "INSERT INTO desktop_presence VALUES (?1,?2,?3)
             ON CONFLICT(token) DO UPDATE SET sessions=excluded.sessions,at=excluded.at",
            params![laptop.id, body, now.to_string()],
        )?;
    }
    Ok(())
}

/// How long a laptop's presence counts without a fresh report.
const PRESENCE_FOR: std::time::Duration = std::time::Duration::from_secs(180);

/// Each person's live sessions now, across their laptops with a live token that reported recently.
pub(super) fn presence_now(db: &Connection, now: Ts) -> Result<Vec<Frame>> {
    let mut stmt = db.prepare(
        "SELECT l.person_id, p.sessions, p.at FROM desktop_presence p JOIN laptop_token l ON l.id=p.token
         WHERE l.revoked_at IS NULL AND p.at>=?1 ORDER BY l.person_id, p.at, l.id",
    )?;
    let mut people: BTreeMap<String, (Ts, BTreeMap<String, PresenceRow>)> = BTreeMap::new();
    for row in stmt.query_map([now.minus(PRESENCE_FOR).to_string()], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))
    })? {
        let (person, body, at) = row?;
        let entry = people.entry(person).or_insert_with(|| (now, BTreeMap::new()));
        entry.0 = at.parse()?;
        for row in serde_json::from_str::<Vec<PresenceRow>>(&body)? {
            entry.1.insert(row.session.clone(), row);
        }
    }
    Ok(people.into_iter().map(|(person, (at, sessions))| {
        Frame::Presence { person, at, sessions: sessions.into_values().collect() }
    }).collect())
}

const FLOOR: &str = "desktop.feed.floor";

fn floor(db: &Connection) -> Result<i64> {
    Ok(db.query_row("SELECT value FROM hub_meta WHERE key=?1", [FLOOR], |r| r.get::<_, String>(0))
        .optional()?.and_then(|value| value.parse().ok()).unwrap_or(0))
}

fn last_seq(db: &Connection) -> Result<i64> {
    Ok(db.query_row("SELECT seq FROM sqlite_sequence WHERE name='desktop_feed'", [], |r| r.get(0)).optional()?.unwrap_or(0))
}

/// Drops all but the newest `keep` feed rows. A cursor below the floor gets a snapshot of the board instead; room
/// messages, receipts and sealed sends keep their own stores and paths.
pub(super) fn compact(db: &mut Connection, keep: i64) -> Result<()> {
    let tx = db.transaction()?;
    let target = last_seq(&tx)? - keep.max(0);
    if target > floor(&tx)? {
        tx.execute("DELETE FROM desktop_feed WHERE seq<=?1", [target])?;
        tx.execute(
            "INSERT INTO hub_meta (key,value) VALUES (?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![FLOOR, target.to_string()],
        )?;
    }
    tx.commit()?;
    Ok(())
}

pub(super) fn frames(db: &Connection, laptop: &LaptopToken, after: i64, now: Ts, sealed_wakes: bool) -> Result<(Vec<Frame>, i64)> {
    if !db.query_row(
        "SELECT EXISTS (SELECT 1 FROM laptop_token WHERE id=?1 AND revoked_at IS NULL)",
        [&laptop.id], |r| r.get::<_, bool>(0),
    )? {
        return Err(Error::refused("this laptop token was revoked"));
    }
    if after < floor(db)? {
        let seq = last_seq(db)?;
        return Ok((vec![Frame::Snapshot { seq, items: items(db)? }], seq));
    }
    let entries = db.prepare(
        "SELECT seq, kind, ref, detail FROM desktop_feed WHERE seq>?1
         AND (person IS NULL OR person=?2) AND (token IS NULL OR token=?3) ORDER BY seq LIMIT 64",
    )?.query_map(params![after, laptop.person_id, laptop.id], |r| {
        Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, Option<String>>(3)?))
    })?.collect::<rusqlite::Result<Vec<_>>>()?;
    let changed: Vec<String> = entries.iter().filter(|e| e.1 == "change").map(|e| e.2.clone()).collect::<BTreeSet<_>>().into_iter().collect();
    let loaded: BTreeMap<String, SharedItem> = load(db, &changed)?.into_iter().map(|item| (item.id.to_string(), item)).collect();
    let mut cursor = after;
    let mut frames = Vec::new();
    for (seq, kind, reference, detail) in entries {
        cursor = seq;
        let frame = match kind.as_str() {
            "change" => {
                let Some(item) = loaded.get(&reference) else { continue };
                Frame::Change { seq, item: item.clone() }
            }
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
            "sealed" if !sealed_wakes => continue,
            "sealed" => {
                let waiting: bool = db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM sealed WHERE to_token=?1 AND send_id=?2 AND expires_at>?3)",
                    params![laptop.id, reference, now.to_string()],
                    |r| r.get(0),
                )?;
                if !waiting {
                    continue;
                }
                Frame::Sealed { seq, message_id: reference }
            }
            _ => continue,
        };
        frames.push(frame);
    }
    Ok((frames, cursor))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::{HubStore, SqliteHub};
    use crate::clock::Ts;
    use crate::contract::*;
    use crate::domain::model::{Horizon, Stage};
    use crate::domain::team::rules::PresenceRow;
    use crate::hub::model::{Fact, LaptopToken, Person};

    fn hub(name: &str) -> SqliteHub {
        let dir = std::env::temp_dir().join(format!("loom-desktop-store-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        SqliteHub::open(&dir.join("hub.db")).unwrap()
    }

    fn now() -> Ts {
        "2026-01-01T12:00:00Z".parse().unwrap()
    }

    fn laptop(h: &SqliteHub, person: &str) -> LaptopToken {
        h.upsert_person(&Person { id: person.into(), name: None, email: None, issuer: None, subject: None, created_at: now() })
            .unwrap();
        crate::hub::issue_token(h, person, "laptop", now()).unwrap().0
    }

    fn draft(title: &str) -> SharedDraft {
        SharedDraft { title: title.into(), body: String::new(), parent: None, assignee: None, labels: vec![], horizon: None }
    }

    fn stage_fact(id: &str, outcome: &str, work: &str, stage: &str) -> Fact {
        Fact {
            id: id.into(),
            person_id: "alex".into(),
            kind: crate::hub::board::ITEM_STAGE.into(),
            outcome_id: Some(outcome.into()),
            work_id: Some(work.into()),
            repo: None,
            at: now(),
            data: json!({"stage": stage, "since": now()}),
        }
    }

    fn changes(h: &SqliteHub, token: &LaptopToken, after: i64) -> (Vec<SharedItem>, i64) {
        let (frames, next) = h.desktop_frames(token, after, now(), true).unwrap();
        let items = frames.into_iter().filter_map(|f| match f { Frame::Change { item, .. } => Some(item), _ => None }).collect();
        (items, next)
    }

    /// An edit renames, labels, assigns, regroups and moves an item to a repo, records each change as old and
    /// new, reaches every laptop, and never touches the stage or plan.
    #[test]
    fn an_edit_records_each_change_and_never_the_stage() {
        let h = hub("edit");
        let token = laptop(&h, "alex");
        laptop(&h, "sam");
        let parent = h.shared_create("alex", draft("Release"), now()).unwrap();
        let item = h.shared_create("alex", draft("Notes"), now()).unwrap();
        let (_, cursor) = changes(&h, &token, 0);
        let edited = h.shared_edit("sam", SharedEdit {
            id: item.id,
            title: Some("  Release notes ".into()),
            labels: Some(vec!["Docs".into(), "docs".into(), "release".into()]),
            assignee: Some(Some("sam".into())),
            parent: Some(Some(parent.id)),
            repo: Some(Some("acme/app".into())),
            ..Default::default()
        }, now()).unwrap();
        assert_eq!(edited.title, "Release notes");
        assert_eq!(edited.labels, ["docs", "release"]);
        assert_eq!((edited.assignee.as_deref(), edited.parent, edited.repo.as_deref()), (Some("sam"), Some(parent.id), Some("acme/app")));
        assert_eq!((edited.stage, edited.horizon, edited.rank), (item.stage, item.horizon, item.rank));
        let fields: Vec<&str> = edited.history.iter().take(5).map(|entry| entry.field.as_str()).collect();
        assert_eq!(fields, ["labels", "repo", "parent", "assignee", "title"], "newest first");
        let title = edited.history.iter().find(|entry| entry.field == "title").unwrap();
        assert_eq!((title.old.clone(), title.new.clone(), title.actor.as_str()), (json!("Notes"), json!("Release notes"), "sam"));
        let (items, _) = changes(&h, &token, cursor);
        assert_eq!(items.last().map(|item| item.title.as_str()), Some("Release notes"));

        let cleared = h.shared_edit("alex", SharedEdit { id: item.id, assignee: Some(None), repo: Some(None), ..Default::default() }, now()).unwrap();
        assert_eq!((cleared.assignee, cleared.repo, cleared.title.as_str()), (None, None, "Release notes"), "left out leaves");
        let refused = |edit: SharedEdit| h.shared_edit("alex", edit, now()).unwrap_err().message;
        assert!(refused(SharedEdit { id: item.id, title: Some(" ".into()), ..Default::default() }).contains("title"));
        assert!(refused(SharedEdit { id: item.id, assignee: Some(Some("nobody".into())), ..Default::default() }).contains("person"));
        assert!(refused(SharedEdit { id: parent.id, parent: Some(Some(item.id)), ..Default::default() }).contains("under"));
        assert!(refused(SharedEdit { id: item.id, parent: Some(Some(item.id)), ..Default::default() }).contains("own parent"));
        assert!(refused(SharedEdit { id: item.id, repo: Some(Some("a/b/c".into())), ..Default::default() }).contains("repo"));
        assert_eq!(h.shared_items().unwrap().iter().find(|i| i.id == item.id).unwrap().title, "Release notes", "nothing written");
    }

    /// Archiving takes an item off the board until restored; the stage and plan stay, and both moves are in
    /// its history.
    #[test]
    fn an_archived_item_comes_back_on_restore() {
        let h = hub("archive");
        laptop(&h, "alex");
        let item = h.shared_create("alex", SharedDraft { horizon: Some(Horizon::Next), ..draft("Notes") }, now()).unwrap();
        let archived = h.shared_archive("alex", item.id, true, now()).unwrap();
        assert_eq!(archived.archived_at, Some(now()));
        assert_eq!((archived.horizon, archived.stage), (Horizon::Next, item.stage));
        assert_eq!(h.shared_archive("alex", item.id, true, now()).unwrap(), archived, "archiving twice changes nothing");
        assert!(h.shared_items().unwrap().iter().any(|i| i.id == item.id && i.archived_at.is_some()), "the Archive page lists it");
        let restored = h.shared_archive("alex", item.id, false, now()).unwrap();
        assert_eq!(restored.archived_at, None);
        let moves: Vec<_> = restored.history.iter().filter(|e| e.field == "archived").map(|e| e.new.clone()).collect();
        assert_eq!(moves, [json!(false), json!(true)]);
    }

    /// A new shared item lands on the plan its creator picked.
    #[test]
    fn a_new_item_lands_on_its_plan() {
        let h = hub("draft-plan");
        laptop(&h, "alex");
        let next = h.shared_create("alex", SharedDraft { horizon: Some(Horizon::Next), ..draft("Later work") }, now()).unwrap();
        let now_item = h.shared_create("alex", draft("Today work"), now()).unwrap();
        assert_eq!((next.horizon, now_item.horizon), (Horizon::Next, Horizon::Now));
    }

    /// A legacy fact whose stage this binary can't read is skipped, as on the team board; the board and every
    /// laptop's feed still read.
    #[test]
    fn an_unreadable_legacy_stage_is_skipped() {
        let h = hub("bad-stage");
        let token = laptop(&h, "alex");
        crate::hub::create_outcome(&h, "TEAM", "lead", "Legacy", None, None, now()).unwrap();
        h.insert_facts(&[stage_fact("f1", "TEAM-1", "ENG-1", "in_pr"), stage_fact("f2", "TEAM-1", "ENG-2", "someday")]).unwrap();
        let items = h.shared_items().unwrap();
        assert_eq!(items[0].parts.len(), 1, "{:?}", items[0].parts);
        assert_eq!(items[0].stage, Stage::InPr);
        assert!(h.desktop_frames(&token, 0, now(), true).is_ok());
    }

    /// A secret waiting for a laptop reaches its live feed as a wake naming the send, never its sealed payload: that
    /// comes only through the one-time take.
    #[test]
    fn the_live_feed_names_a_sealed_send_without_its_payload() {
        let h = hub("sealed-wake");
        let token = laptop(&h, "alex");
        let copy = crate::hub::model::SealedCopy {
            send_id: "01ARZ3NDEKTSV4RRFFQ69G5FAX".into(),
            to_token: token.id.clone(),
            to_person: "alex".into(),
            from_person: "sam".into(),
            from_key: "example-key".into(),
            kind: "secret".into(),
            label: "example".into(),
            name: None,
            size: 4,
            nonce: "bm9uY2U=".into(),
            ciphertext: "c2VjcmV0".into(),
            created_at: now(),
            expires_at: now().plus(std::time::Duration::from_secs(3600)),
        };
        assert!(h.insert_sealed(&copy).unwrap());
        let (legacy, _) = h.desktop_frames(&token, 0, now(), false).unwrap();
        assert!(!legacy.iter().any(|f| matches!(f, Frame::Sealed { .. })), "an older reader gets no frame it can't read");
        let (frames, _) = h.desktop_frames(&token, 0, now(), true).unwrap();
        let wake = frames.iter().find(|f| matches!(f, Frame::Sealed { .. })).expect("a wake for the send");
        assert_eq!(wake, &Frame::Sealed { seq: wake.seq().unwrap(), message_id: copy.send_id.clone() });
        let body = serde_json::to_string(&frames).unwrap();
        assert!(!body.contains(&copy.ciphertext) && !body.contains(&copy.nonce), "{body}");
        assert!(h.take_sealed(&copy.send_id, &token.id, now()).unwrap().is_some(), "the take still hands it over once");
    }

    /// A part naming an item this hub doesn't have is left out; the laptop's other parts still count.
    #[test]
    fn an_unknown_item_never_drops_the_other_parts() {
        let h = hub("unknown-part");
        let token = laptop(&h, "alex");
        let item = h.shared_create("alex", draft("Notes"), now()).unwrap();
        let part = |local: &str, shared_id| AgentPart {
            link: AgentItemLink { laptop: String::new(), local_id: local.into(), label: None, shared_id },
            stage: Stage::InPr,
        };
        let elsewhere: SharedId = "shared:01ARZ3NDEKTSV4RRFFQ69G5FAV".parse().unwrap();
        h.shared_parts(&token, vec![part("ENG-1", elsewhere), part("ENG-2", item.id)], now()).unwrap();
        assert_eq!(h.shared_items().unwrap()[0].stage, Stage::InPr);
    }

    /// S26: a part carries the label its laptop shows it with (`loom work rekey`), so another laptop's shared board
    /// names it as its owner does. A label changes the part (every laptop hears it); one that is not an item id, or
    /// that is its own id, is left out and the part stays.
    #[test]
    fn a_part_shows_the_label_its_laptop_gives_it() {
        let h = hub("part-label");
        let token = laptop(&h, "alex");
        let item = h.shared_create("alex", draft("Notes"), now()).unwrap();
        let part = |local: &str, label: Option<&str>| -> AgentPart {
            serde_json::from_value(json!({
                "link": {"laptop": "", "local_id": local, "label": label, "shared_id": item.id.to_string()},
                "stage": "in_pr",
            }))
            .unwrap()
        };
        let labels = |h: &SqliteHub| -> Vec<serde_json::Value> {
            let parts = serde_json::to_value(&h.shared_items().unwrap()[0].parts).unwrap();
            parts.as_array().unwrap().iter().map(|p| p["link"]["label"].clone()).collect()
        };
        h.shared_parts(&token, vec![part("ITEM-1", Some("OPS-1")), part("ITEM-2", None)], now()).unwrap();
        assert_eq!(labels(&h), vec![json!("OPS-1"), json!(null)]);
        let other = laptop(&h, "sam");
        let (_, cursor) = changes(&h, &other, 0);
        h.shared_parts(&token, vec![part("ITEM-1", Some("WEB-4")), part("ITEM-2", None)], now()).unwrap();
        let (changed, _) = changes(&h, &other, cursor);
        assert!(!changed.is_empty(), "a new label reaches every laptop");
        assert_eq!(labels(&h), vec![json!("WEB-4"), json!(null)]);
        let odd = vec![part("ITEM-1", Some("<b>-1")), part("ITEM-2", Some("ITEM-2"))];
        h.shared_parts(&token, odd, now()).unwrap();
        assert_eq!(labels(&h), vec![json!(null), json!(null)]);
    }

    /// S26: a hub from before part labels gets the column on open and keeps the parts it held.
    #[test]
    fn an_older_hub_gains_the_part_label_and_keeps_its_parts() {
        let dir = std::env::temp_dir().join(format!("loom-desktop-store-older-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("hub.db");
        let h = SqliteHub::open(&path).unwrap();
        let token = laptop(&h, "alex");
        let item = h.shared_create("alex", draft("Notes"), now()).unwrap();
        let link = AgentItemLink { laptop: String::new(), local_id: "ITEM-1".into(), label: None, shared_id: item.id };
        h.shared_parts(&token, vec![AgentPart { link, stage: Stage::InPr }], now()).unwrap();
        drop(h);
        let c = rusqlite::Connection::open(&path).unwrap();
        c.execute_batch("ALTER TABLE desktop_part DROP COLUMN label").unwrap();
        drop(c);
        let h = SqliteHub::open(&path).unwrap();
        let parts = &h.shared_items().unwrap()[0].parts;
        assert_eq!((parts.len(), parts[0].link.local_id.as_str(), parts[0].link.label.as_deref()), (1, "ITEM-1", None));
        let link = AgentItemLink { label: Some("OPS-1".into()), ..parts[0].link.clone() };
        h.shared_parts(&token, vec![AgentPart { link, stage: Stage::InPr }], now()).unwrap();
        assert_eq!(h.shared_items().unwrap()[0].parts[0].link.label.as_deref(), Some("OPS-1"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A revoked laptop's parts stop counting, and every laptop hears the item changed.
    #[test]
    fn a_revoked_laptops_parts_stop_counting() {
        let h = hub("revoked");
        let (left, right) = (laptop(&h, "alex"), laptop(&h, "sam"));
        let item = h.shared_create("alex", draft("Notes"), now()).unwrap();
        let part = AgentPart { link: AgentItemLink { laptop: String::new(), local_id: "ENG-1".into(), label: None, shared_id: item.id }, stage: Stage::InPr };
        h.shared_parts(&left, vec![part], now()).unwrap();
        assert_eq!(h.shared_items().unwrap()[0].stage, Stage::InPr);
        let (_, cursor) = changes(&h, &right, 0);
        assert!(h.revoke_token("alex", &left.id, now()).unwrap());
        assert!(h.shared_items().unwrap()[0].parts.is_empty());
        let (changed, _) = changes(&h, &right, cursor);
        assert!(!changed.is_empty() && changed.iter().all(|item| item.parts.is_empty()), "{changed:?}");
    }

    /// A fact that moves a legacy part, and an end, reach the feed; a cancelled item says so and leaves the list.
    #[test]
    fn facts_and_ends_reach_the_feed() {
        let h = hub("fact-feed");
        let token = laptop(&h, "alex");
        crate::hub::create_outcome(&h, "TEAM", "lead", "Legacy", None, None, now()).unwrap();
        let (_, cursor) = changes(&h, &token, 0);
        h.insert_facts(&[stage_fact("f1", "TEAM-1", "ENG-1", "on_qa")]).unwrap();
        let (changed, cursor) = changes(&h, &token, cursor);
        assert_eq!(changed.last().map(|item| item.stage), Some(Stage::OnQa), "{changed:?}");
        crate::hub::cards::end(&h, crate::hub::cards::HUB_ADMIN, "TEAM-1", crate::hub::cards::CANCELLED, "dropped", now()).unwrap();
        let (changed, _) = changes(&h, &token, cursor);
        assert!(changed.last().is_some_and(SharedItem::cancelled), "{changed:?}");
        assert!(h.shared_items().unwrap().is_empty());
    }

    /// Presence is a snapshot outside the feed, and a cursor older than the kept feed reads the board whole.
    #[test]
    fn presence_stays_out_of_the_feed_and_an_old_cursor_gets_a_snapshot() {
        let h = hub("compact");
        let token = laptop(&h, "alex");
        let row = PresenceRow { session: "Kaze".into(), status: "busy".into() };
        h.desktop_presence(&token, std::slice::from_ref(&row), now()).unwrap();
        assert_eq!(h.desktop_frames(&token, 0, now(), true).unwrap(), (vec![], 0));
        let presence = h.desktop_presence_now(now()).unwrap();
        assert_eq!(presence, vec![Frame::Presence { person: "alex".into(), at: now(), sessions: vec![row] }]);
        for title in ["One", "Two", "Three"] {
            h.shared_create("alex", draft(title), now()).unwrap();
        }
        let (_, last) = changes(&h, &token, 0);
        h.desktop_compact(1).unwrap();
        let (frames, next) = h.desktop_frames(&token, 0, now(), true).unwrap();
        assert_eq!(next, last);
        let [Frame::Snapshot { seq, items }] = frames.as_slice() else { panic!("{frames:?}") };
        assert_eq!((*seq, items.len()), (last, 3));
        assert_eq!(changes(&h, &token, last - 1).0.len(), 1, "a cursor at the floor reads the feed");
    }

    /// The feed is read by its sequence; no index sits unused beside it.
    #[test]
    fn the_feed_is_read_by_its_sequence() {
        let h = hub("feed-plan");
        let c = h.c.lock().unwrap();
        let unused: i64 = c.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE name IN ('desktop_feed_person','desktop_feed_token')", [], |r| r.get(0),
        ).unwrap();
        assert_eq!(unused, 0);
        let plan: Vec<String> = c.prepare(
            "EXPLAIN QUERY PLAN SELECT seq, kind, ref, detail FROM desktop_feed WHERE seq>?1
             AND (person IS NULL OR person=?2) AND (token IS NULL OR token=?3) ORDER BY seq LIMIT 64",
        ).unwrap().query_map(rusqlite::params![0, "alex", "LT-1"], |r| r.get(3)).unwrap().collect::<rusqlite::Result<_>>().unwrap();
        assert!(plan.iter().any(|step| step.contains("INTEGER PRIMARY KEY")), "{plan:?}");
    }
}
