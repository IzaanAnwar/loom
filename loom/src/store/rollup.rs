//! CER-574: the rollup tables' SQL (`schema.sql` v22). `apply` adds one event in the write that appends it; `rebuild`
//! recomputes every table from the log; `dump` lists their rows so the two can be compared. The rules of what an event
//! adds are `domain::rollup`'s.

use std::collections::BTreeMap;

use rusqlite::{Connection, params};

use crate::clock::Ts;
use crate::domain::model::Event;
use crate::domain::rollup::{self, Facts};
use crate::error::Result;

/// Every table `rebuild` writes, emptied first.
const TABLES: [&str; 6] =
    ["work_activity", "run_activity", "activity_day", "stage_fact", "stage_change", "inbox_count"];

/// Records a stage change's four columns (`stage_change`).
fn stage_change(c: &Connection, e: &Event, f: &Facts) -> Result<()> {
    if let (Some(to), Some(from), Some(w)) = (&f.stage, &f.from_stage, &e.work_id) {
        c.prepare_cached(
            "INSERT OR REPLACE INTO stage_change (seq, work_id, at, from_stage, to_stage) VALUES (?, ?, ?, ?, ?)",
        )?
        .execute(params![e.seq, w, e.ts, from, to])?;
    }
    Ok(())
}

fn day(ts: Ts) -> String {
    ts.to_string()[..10].to_string()
}

/// The counters an event adds to its days: events, tools, tool fails, tests, test fails, commits, messages.
fn counts(f: &Facts) -> [i64; 7] {
    [
        1,
        f.tool.is_some() as i64,
        (f.tool == Some(false)) as i64,
        f.test.is_some() as i64,
        (f.test == Some(false)) as i64,
        f.commit as i64,
        f.message as i64,
    ]
}

/// The (scope, key) rows of `activity_day` an event counts in.
fn scopes(e: &Event) -> Vec<(&'static str, String)> {
    let mut out = vec![("all", String::new())];
    if let Some(w) = &e.work_id {
        out.push(("item", w.clone()));
    }
    if let Some(s) = &e.session_id {
        out.push(("session", s.clone()));
    }
    out
}

/// Review PR #106 r1 D-S3: the newest event the rollups hold (`meta`), and a mark that some older event was appended
/// without them. A writer from before the rollups (v21) still running across the migration appends rows and keeps
/// neither, whatever `user_version` says; `behind` sees it and the next open rebuilds.
const WATERMARK: &str = "rollup.seq";
const STALE: &str = "rollup.stale";
/// Re-review PR #106 F-S3: the version of `domain::rollup::facts` the rows were computed with. Raise it whenever what
/// an event adds changes, so rows an earlier build wrote (a desk file's name as a run's "doing") are recomputed.
const RULES_KEY: &str = "rollup.rules";
const RULES: &str = "2";

fn watermark(c: &Connection) -> Result<Option<i64>> {
    use rusqlite::OptionalExtension;
    Ok(c.prepare_cached("SELECT CAST(value AS INTEGER) FROM meta WHERE key = ?")?
        .query_row([WATERMARK], |r| r.get(0))
        .optional()?)
}

/// Moves the watermark to `seq`, marking the rollups stale when an event between the old mark and `seq` was appended
/// without them.
fn advance(c: &Connection, seq: i64) -> Result<()> {
    if let Some(mark) = watermark(c)?
        && mark < seq - 1
    {
        let missed: i64 = c
            .prepare_cached("SELECT count(*) FROM event WHERE seq > ? AND seq < ?")?
            .query_row(params![mark, seq], |r| r.get(0))?;
        if missed > 0 {
            c.prepare_cached("INSERT OR REPLACE INTO meta (key, value) VALUES (?, '1')")?.execute([STALE])?;
        }
    }
    c.prepare_cached("INSERT OR REPLACE INTO meta (key, value) VALUES (?, ?)")?
        .execute(params![WATERMARK, seq.to_string()])?;
    Ok(())
}

/// Whether the rollups miss events of the log: marked stale, or the log goes past their watermark (also with no
/// watermark yet and events in the log).
pub fn behind(c: &Connection) -> Result<bool> {
    let stale: i64 = c.query_row("SELECT count(*) FROM meta WHERE key = ?", [STALE], |r| r.get(0))?;
    let newest: i64 = c.query_row("SELECT COALESCE(MAX(seq), 0) FROM event", [], |r| r.get(0))?;
    let rules: i64 =
        c.query_row("SELECT count(*) FROM meta WHERE key = ? AND value = ?", [RULES_KEY, RULES], |r| r.get(0))?;
    Ok(stale > 0 || rules == 0 || newest > watermark(c)?.unwrap_or(0))
}

/// Takes the earlier words of the comment `e` edits or deletes out of the index (`rollup::retires`).
fn retire(c: &Connection, e: &Event) -> Result<()> {
    let (Some(comment), Some(w)) = (rollup::retires(e), &e.work_id) else { return Ok(()) };
    let seqs: Vec<i64> = c
        .prepare_cached(
            "SELECT seq FROM event WHERE work_id = ?1 AND type IN ('work.commented', 'comment.edited') \
             AND json_extract(data, '$.comment_id') = ?2 AND seq < ?3",
        )?
        .query_map(params![w, comment, e.seq], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for s in seqs {
        c.prepare_cached("DELETE FROM event_fts WHERE rowid = ?")?.execute([s])?;
    }
    Ok(())
}

/// Review PR #106 r2 D-S3: whether cheap counts disagree with their sources, as an older binary that changed rows
/// without an event leaves them: waiting messages counted against the undelivered ones in the log, and the events
/// counted per day against the log's.
pub fn drifted(c: &Connection) -> Result<bool> {
    let n = |sql: &str| -> Result<i64> { Ok(c.query_row(sql, [], |r| r.get(0))?) };
    let inbox = n("SELECT COALESCE(SUM(n), 0) FROM inbox_count")?;
    let waiting = n("SELECT count(*) FROM event WHERE type = 'msg.received' AND notify = 1 \
                     AND delivered_at IS NULL AND to_session IS NOT NULL")?;
    if inbox != waiting {
        return Ok(true);
    }
    let days = n("SELECT COALESCE(SUM(events), 0) FROM activity_day WHERE scope = 'all'")?;
    Ok(days != n("SELECT count(*) FROM event")?)
}

/// Adds `e` to every rollup, in the caller's write.
pub fn apply(c: &Connection, e: &Event) -> Result<()> {
    advance(c, e.seq)?;
    retire(c, e)?;
    let f = rollup::facts(e);
    if let Some(w) = &e.work_id {
        c.prepare_cached(
            "INSERT INTO work_activity (work_id, touched_seq, touched_at, acted_seq, acted_at, fact_seq) VALUES (?1, ?2, \
             ?3, CASE WHEN ?4 THEN ?2 END, CASE WHEN ?4 THEN ?3 END, CASE WHEN ?5 THEN ?2 END) \
             ON CONFLICT (work_id) DO UPDATE SET \
             touched_seq = excluded.touched_seq, touched_at = excluded.touched_at, \
             acted_seq = CASE WHEN ?4 THEN excluded.touched_seq ELSE acted_seq END, \
             acted_at = CASE WHEN ?4 THEN excluded.touched_at ELSE acted_at END, \
             fact_seq = CASE WHEN ?5 THEN excluded.touched_seq ELSE fact_seq END",
        )?
        .execute(params![w, e.seq, e.ts, f.acted, f.fact])?;
    }
    if let Some(r) = &e.run_id {
        c.prepare_cached(
            "INSERT INTO run_activity (run_id, last_seq, last_at, action_at, doing_seq, doing_kind, doing_subject) \
             VALUES (?1, ?2, ?3, CASE WHEN ?4 THEN ?3 END, CASE WHEN ?5 THEN ?2 END, CASE WHEN ?5 THEN ?6 END, \
             CASE WHEN ?5 THEN ?7 END) ON CONFLICT (run_id) DO UPDATE SET last_seq = ?2, last_at = ?3, \
             action_at = CASE WHEN ?4 THEN ?3 ELSE action_at END, \
             doing_seq = CASE WHEN ?5 THEN ?2 ELSE doing_seq END, \
             doing_kind = CASE WHEN ?5 THEN ?6 ELSE doing_kind END, \
             doing_subject = CASE WHEN ?5 THEN ?7 ELSE doing_subject END",
        )?
        .execute(params![r, e.seq, e.ts, f.action, f.doing, e.kind, e.subject])?;
    }
    let n = counts(&f);
    let d = day(e.ts);
    for (scope, key) in scopes(e) {
        c.prepare_cached(
            "INSERT INTO activity_day (day, scope, key, events, tools, tool_fails, tests, test_fails, commits, messages) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT (scope, key, day) DO UPDATE SET \
             events = events + excluded.events, tools = tools + excluded.tools, \
             tool_fails = tool_fails + excluded.tool_fails, tests = tests + excluded.tests, \
             test_fails = test_fails + excluded.test_fails, commits = commits + excluded.commits, \
             messages = messages + excluded.messages",
        )?
        .execute(params![d, scope, key, n[0], n[1], n[2], n[3], n[4], n[5], n[6]])?;
    }
    if let (Some(stage), Some(w)) = (&f.stage, &e.work_id) {
        c.prepare_cached(
            "INSERT INTO stage_fact (work_id, stage, first_at, last_at, times) VALUES (?1, ?2, ?3, ?3, 1) \
             ON CONFLICT (work_id, stage) DO UPDATE SET last_at = ?3, times = times + 1",
        )?
        .execute(params![w, stage, e.ts])?;
    }
    stage_change(c, e, &f)?;
    if let Some(key) = rollup::inbox_key(e) {
        inbox(c, &key, 1)?;
    }
    if let Some(text) = &f.text {
        c.prepare_cached("INSERT INTO event_fts (rowid, text) VALUES (?, ?)")?.execute(params![e.seq, text])?;
    }
    Ok(())
}

/// Moves an inbox row's count by `by`; a row that reaches zero goes.
pub fn inbox(c: &Connection, key: &(String, String, bool), by: i64) -> Result<()> {
    c.prepare_cached(
        "INSERT INTO inbox_count (session_id, to_agent, from_self, n) VALUES (?1, ?2, ?3, ?4) \
         ON CONFLICT (session_id, to_agent, from_self) DO UPDATE SET n = n + ?4",
    )?
    .execute(params![key.0, key.1, key.2, by])?;
    c.prepare_cached("DELETE FROM inbox_count WHERE session_id = ? AND to_agent = ? AND from_self = ? AND n <= 0")?
        .execute(params![key.0, key.1, key.2])?;
    Ok(())
}

#[derive(Default)]
struct WorkRow {
    touched: (i64, Option<Ts>),
    acted: Option<(i64, Ts)>,
    fact: Option<i64>,
}

#[derive(Default)]
struct RunRow {
    last: (i64, Option<Ts>),
    action_at: Option<Ts>,
    doing: Option<(i64, String, Option<String>)>,
}

/// Recomputes every rollup from the log in one pass, in the caller's write: the same rows `apply` keeps, event by
/// event. `events` yields the log oldest first (archived commands put back), a page at a time.
pub fn rebuild(c: &Connection, mut events: impl FnMut(i64) -> Result<Vec<Event>>) -> Result<u64> {
    for t in TABLES {
        c.execute(&format!("DELETE FROM {t}"), [])?;
    }
    c.execute("INSERT INTO event_fts (event_fts) VALUES ('delete-all')", [])?;
    let mut work: BTreeMap<String, WorkRow> = BTreeMap::new();
    let mut runs: BTreeMap<String, RunRow> = BTreeMap::new();
    let mut days: BTreeMap<(&'static str, String, String), [i64; 7]> = BTreeMap::new();
    let mut stages: BTreeMap<(String, String), (Ts, Ts, i64)> = BTreeMap::new();
    let mut inboxes: BTreeMap<(String, String, bool), i64> = BTreeMap::new();
    let mut after = 0;
    let mut seen = 0;
    loop {
        let page = events(after)?;
        let Some(last) = page.last() else { break };
        after = last.seq;
        for e in &page {
            seen += 1;
            retire(c, e)?;
            let f = rollup::facts(e);
            if let Some(w) = &e.work_id {
                let row = work.entry(w.clone()).or_default();
                row.touched = (e.seq, Some(e.ts));
                if f.fact {
                    row.fact = Some(e.seq);
                }
                if f.acted {
                    row.acted = Some((e.seq, e.ts));
                }
            }
            if let Some(r) = &e.run_id {
                let row = runs.entry(r.clone()).or_default();
                row.last = (e.seq, Some(e.ts));
                if f.action {
                    row.action_at = Some(e.ts);
                }
                if f.doing {
                    row.doing = Some((e.seq, e.kind.clone(), e.subject.clone()));
                }
            }
            let n = counts(&f);
            for (scope, key) in scopes(e) {
                let sum = days.entry((scope, key, day(e.ts))).or_default();
                for (a, b) in sum.iter_mut().zip(n) {
                    *a += b;
                }
            }
            if let (Some(stage), Some(w)) = (&f.stage, &e.work_id) {
                stages
                    .entry((w.clone(), stage.clone()))
                    .and_modify(|s| {
                        s.1 = e.ts;
                        s.2 += 1;
                    })
                    .or_insert((e.ts, e.ts, 1));
            }
            stage_change(c, e, &f)?;
            if let Some(key) = rollup::inbox_key(e) {
                *inboxes.entry(key).or_default() += 1;
            }
            if let Some(text) = f.text.as_ref().filter(|_| !rollup::comment_text(e)) {
                c.prepare_cached("INSERT INTO event_fts (rowid, text) VALUES (?, ?)")?.execute(params![e.seq, text])?;
            }
        }
    }
    for (id, w) in work {
        let Some(at) = w.touched.1 else { continue };
        c.prepare_cached(
            "INSERT INTO work_activity (work_id, touched_seq, touched_at, acted_seq, acted_at, fact_seq) \
             VALUES (?, ?, ?, ?, ?, ?)",
        )?
        .execute(params![id, w.touched.0, at, w.acted.map(|a| a.0), w.acted.map(|a| a.1), w.fact])?;
    }
    for (id, r) in runs {
        let Some(at) = r.last.1 else { continue };
        let (dseq, dkind, dsubject) = match r.doing {
            Some((s, k, sub)) => (Some(s), Some(k), sub),
            None => (None, None, None),
        };
        c.prepare_cached(
            "INSERT INTO run_activity (run_id, last_seq, last_at, action_at, doing_seq, doing_kind, doing_subject) \
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )?
        .execute(params![id, r.last.0, at, r.action_at, dseq, dkind, dsubject])?;
    }
    for ((scope, key, d), n) in days {
        c.prepare_cached(
            "INSERT INTO activity_day (day, scope, key, events, tools, tool_fails, tests, test_fails, commits, messages) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )?
        .execute(params![d, scope, key, n[0], n[1], n[2], n[3], n[4], n[5], n[6]])?;
    }
    for ((w, stage), (first, last, times)) in stages {
        c.prepare_cached("INSERT INTO stage_fact (work_id, stage, first_at, last_at, times) VALUES (?, ?, ?, ?, ?)")?
            .execute(params![w, stage, first, last, times])?;
    }
    for ((s, a, from_self), n) in inboxes {
        c.prepare_cached("INSERT INTO inbox_count (session_id, to_agent, from_self, n) VALUES (?, ?, ?, ?)")?
            .execute(params![s, a, from_self, n])?;
    }
    // Review PR #106 r2 D-S5: each comment as it stands, under its newest event (the row incremental upkeep keeps).
    let comments: Vec<(Option<i64>, String)> = c
        .prepare(
            "SELECT (SELECT max(e.seq) FROM event e WHERE e.work_id = m.work_id \
             AND e.type IN ('work.commented', 'comment.edited') AND json_extract(e.data, '$.comment_id') = m.id), \
             m.body_md FROM comment m WHERE m.deleted_at IS NULL",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (seq, body) in comments {
        if let Some(seq) = seq.filter(|_| !body.trim().is_empty()) {
            c.prepare_cached("INSERT INTO event_fts (rowid, text) VALUES (?, ?)")?.execute(params![seq, body.trim()])?;
        }
    }
    c.execute("DELETE FROM meta WHERE key = ?", [STALE])?;
    c.execute("INSERT OR REPLACE INTO meta (key, value) VALUES (?, ?)", [RULES_KEY, RULES])?;
    c.execute(
        "INSERT OR REPLACE INTO meta (key, value) VALUES (?, (SELECT CAST(COALESCE(MAX(seq), 0) AS TEXT) FROM event))",
        [WATERMARK],
    )?;
    Ok(seen)
}

/// Every rollup row as one line, by table and key, and the search index's rows by seq: `check` compares two dumps.
pub fn dump(c: &Connection) -> Result<Vec<String>> {
    let queries = [
        "SELECT json_array('work_activity', work_id, touched_seq, touched_at, acted_seq, acted_at, fact_seq) \
         FROM work_activity ORDER BY work_id",
        "SELECT json_array('run_activity', run_id, last_seq, last_at, action_at, doing_seq, doing_kind, doing_subject) \
         FROM run_activity ORDER BY run_id",
        "SELECT json_array('activity_day', scope, key, day, events, tools, tool_fails, tests, test_fails, commits, \
         messages) FROM activity_day ORDER BY scope, key, day",
        "SELECT json_array('stage_fact', work_id, stage, first_at, last_at, times) FROM stage_fact \
         ORDER BY work_id, stage",
        "SELECT json_array('stage_change', seq, work_id, at, from_stage, to_stage) FROM stage_change ORDER BY seq",
        "SELECT json_array('inbox_count', session_id, to_agent, from_self, n) FROM inbox_count \
         ORDER BY session_id, to_agent, from_self",
        "SELECT json_array('event_fts', rowid) FROM event_fts ORDER BY rowid",
    ];
    let mut out = Vec::new();
    for q in queries {
        let mut stmt = c.prepare(q)?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        out.extend(rows.collect::<rusqlite::Result<Vec<_>>>()?);
    }
    Ok(out)
}
