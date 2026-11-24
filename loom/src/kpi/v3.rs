//! The v3 targets re-measured (CER-490): each target's number over the last days, with the SQL that produced it, read
//! on a read-only connection so anyone can re-run the query. Owner prompts are read from the search index (masked
//! text), never from transcripts directly. A target loom has no source for says so instead of guessing.

use std::path::Path;

use rusqlite::{Connection, OpenFlags, params};
use serde::{Deserialize, Serialize};

use crate::clock::Ts;
use crate::error::{Error, Result};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Target {
    pub id: String,
    pub target: String,
    pub goal: String,
    pub value: Option<f64>,
    pub unit: String,
    pub query: String,
    /// Why there is no value, when there isn't.
    pub note: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct V3 {
    pub at: Ts,
    pub since: Ts,
    pub days: u32,
    pub targets: Vec<Target>,
    /// Board page views over the same days, most viewed first (CER-490).
    pub page_views: Vec<(String, u64)>,
}

const PROMPTS: &str = "SELECT COUNT(*) FROM search_doc d JOIN search_chunk c ON c.doc_id = d.id AND c.n = 0 \
     WHERE d.kind = 'prompt' AND d.at >= ?1 AND ?2 IS NOT NULL AND (";

fn prompt_query(likes: &[&str]) -> String {
    let ors: Vec<String> = likes.iter().map(|l| format!("lower(c.text) LIKE '%{l}%'")).collect();
    format!("{PROMPTS}{})", ors.join(" OR "))
}

pub fn measure(db: &Path, owner: &str, now: Ts, days: u32) -> Result<V3> {
    let conn = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)
        .map_err(|e| Error::internal(e.to_string()))?;
    let since = now.minus(std::time::Duration::from_secs(u64::from(days) * 86_400));
    let per_day = |n: f64| n / f64::from(days.max(1));
    let one = |sql: &str| -> Result<Option<f64>> {
        conn.query_row(sql, params![since.to_string(), owner], |r| r.get::<_, Option<f64>>(0))
            .map_err(|e| Error::internal(format!("{e}: {sql}")))
    };
    let mut targets = Vec::new();
    let mut add = |id: &str, target: &str, goal: &str, unit: &str, sql: String, value: Option<f64>| {
        targets.push(Target {
            id: id.into(),
            target: target.into(),
            goal: goal.into(),
            value,
            unit: unit.into(),
            query: sql,
            note: None,
        });
    };

    let popups = "SELECT 100.0 * SUM(source = 'hook') / NULLIF(COUNT(*), 0) FROM event \
        WHERE type = 'decision.answered' AND ts >= ?1 AND actor_id = ?2"
        .to_string();
    add(
        "owner_popups",
        "Owner answers through terminal pop-ups",
        "< 10%",
        "% of owner answers",
        popups.clone(),
        one(&popups)?,
    );

    let status = prompt_query(&[
        "what is the status",
        "what is the update",
        "whats the update",
        "progress table",
        "what are you doing",
        "what are you working on",
        "status?",
    ]);
    add(
        "status_prompts",
        "Owner prompts asking for status",
        "~0",
        "per day",
        status.clone(),
        one(&status)?.map(per_day),
    );

    let lost = "SELECT COUNT(*) FROM event s WHERE s.type = 'msg.sent' AND s.ts >= ?1 \
        AND json_extract(s.data, '$.to_owner') IS NULL AND ?2 IS NOT NULL \
        AND NOT EXISTS (SELECT 1 FROM event r WHERE r.type = 'msg.received' AND r.subject = 'M-' || s.seq) \
        AND NOT EXISTS (SELECT 1 FROM mailbox m WHERE m.seq = s.seq)"
        .to_string();
    add("lost_messages", "Messages that reached nobody", "0", "messages", lost.clone(), one(&lost)?);

    let heavy = "SELECT COALESCE(SUM(json_extract(data, '$.waited_ms')), 0) / 3600000.0 FROM event \
        WHERE type = 'lock.waited' AND subject = 'heavy' AND ts >= ?1 AND ?2 IS NOT NULL"
        .to_string();
    add(
        "heavy_wait",
        "Agent time waiting for the heavy lock",
        "< 1 h/day",
        "hours per day",
        heavy.clone(),
        one(&heavy)?.map(per_day),
    );

    let resume = prompt_query(&["please continue", "usage is back", "continue where you", "carry on where"]);
    add("please_continue", "Owner prompts restarting stopped sessions", "0", "prompts", resume.clone(), one(&resume)?);

    let restated = prompt_query(&[
        "i already said",
        "i told you",
        "as i said",
        "again i said",
        "i said before",
        "you do not need to ask",
    ]);
    add("restated_rules", "Owner prompts restating a rule", "0", "prompts", restated.clone(), one(&restated)?);

    targets.push(Target {
        id: "crashes".into(),
        target: "Laptop crashes".into(),
        goal: "0".into(),
        value: None,
        unit: "crashes".into(),
        query: String::new(),
        note: Some(
            "loom records no crash; count the owner's reports (the machine guard's waits are in heavy_wait)".into(),
        ),
    });

    let mut views: Vec<(String, u64)> = Vec::new();
    let mut stmt = conn
        .prepare("SELECT key, value FROM meta WHERE key LIKE 'pageview.%' AND substr(key, 10, 10) >= substr(?1, 1, 10)")
        .map_err(|e| Error::internal(e.to_string()))?;
    let rows = stmt
        .query_map(params![since.to_string()], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .map_err(|e| Error::internal(e.to_string()))?;
    for row in rows.flatten() {
        let page = row.0.splitn(3, '.').nth(2).unwrap_or_default().to_string();
        let n: u64 = row.1.parse().unwrap_or(0);
        match views.iter_mut().find(|(p, _)| *p == page) {
            Some(v) => v.1 += n,
            None => views.push((page, n)),
        }
    }
    views.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    Ok(V3 { at: now, since, days, targets, page_views: views })
}

/// The meta key of one page's views on one day: `pageview.YYYY-MM-DD.<page>`.
pub fn view_key(now: Ts, page: &str) -> Option<String> {
    let page: String = page.trim_matches('/').split('/').next().unwrap_or_default().to_string();
    let page = if page.is_empty() { "home".to_string() } else { page };
    let plain = page.len() <= 32 && page.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    plain.then(|| format!("pageview.{}.{page}", &now.to_string()[..10]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_view_counts_its_top_level_page_only() {
        let t: Ts = "2026-11-24T10:00:00Z".parse().unwrap();
        assert_eq!(view_key(t, "/work/CER-12").as_deref(), Some("pageview.2026-11-24.work"));
        assert_eq!(view_key(t, "/").as_deref(), Some("pageview.2026-11-24.home"));
        assert_eq!(view_key(t, "/x'; drop"), None);
    }
}
