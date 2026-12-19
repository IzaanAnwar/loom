//! Which items go to Jira and which issue each one is, read from events (no table of its own): `jira.marked` and
//! `jira.unmarked` for single items, `jira.linked` and `jira.unlinked` for the stable loom id ↔ Jira key map.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::ops::{Ctx, emit, need_work};
use crate::error::{Error, Result};
use crate::store::{EventQuery, Reader, Tx};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Link {
    pub work_id: String,
    pub key: String,
    /// `created` (loom made the issue), `adopted` (an issue loom made but hadn't recorded), or `linked` (an issue
    /// someone else made, linked by the owner): loom then leaves its summary and assignee alone.
    pub how: String,
}

impl Link {
    pub fn owns_summary(&self) -> bool {
        self.how != "linked"
    }
}

/// Each item's issue, as the latest link or unlink left it.
pub fn links(r: &dyn Reader) -> Result<BTreeMap<String, Link>> {
    let q = EventQuery { kinds: vec![ty::JIRA_LINKED.into(), ty::JIRA_UNLINKED.into()], ..Default::default() };
    let mut out = BTreeMap::new();
    for e in r.events(&q)? {
        let (Some(work_id), Some(key)) = (e.work_id, e.subject) else { continue };
        if e.kind == ty::JIRA_LINKED {
            let how = e.data.get("how").and_then(|h| h.as_str()).unwrap_or("created").to_string();
            out.insert(work_id.clone(), Link { work_id, key, how });
        } else if out.get(&work_id).is_some_and(|l: &Link| l.key == key) {
            out.remove(&work_id);
        }
    }
    Ok(out)
}

/// The labels loom itself put on each issue (by key) and hasn't taken off since: on the card it created, and added
/// by its edits. Only these may loom remove; a label someone else put on is theirs, even one loom also uses.
pub fn loom_labels(r: &dyn Reader) -> Result<BTreeMap<String, BTreeSet<String>>> {
    let q = EventQuery { kinds: vec![ty::JIRA_LINKED.into(), ty::JIRA_WRITTEN.into()], ..Default::default() };
    let mut out: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let names = |v: Option<&serde_json::Value>| -> Vec<String> {
        v.and_then(|l| l.as_array())
            .map(|l| l.iter().filter_map(|x| x.as_str()).map(str::to_ascii_lowercase).collect())
            .unwrap_or_default()
    };
    for e in r.events(&q)? {
        let Some(key) = e.subject else { continue };
        let ours = out.entry(key).or_default();
        ours.extend(names(e.data.get("labels")).into_iter().chain(names(e.data.get("labels_added"))));
        for l in names(e.data.get("labels_removed")) {
            ours.remove(&l);
        }
    }
    Ok(out)
}

/// The hash of the human section loom last wrote on each issue (by key), from the create and the edits that wrote
/// one (`adf::about_hash`): a section still matching it is loom's to keep current; any other is a person's.
pub fn abouts(r: &dyn Reader) -> Result<BTreeMap<String, String>> {
    let q = EventQuery { kinds: vec![ty::JIRA_LINKED.into(), ty::JIRA_WRITTEN.into()], ..Default::default() };
    let mut out = BTreeMap::new();
    for e in r.events(&q)? {
        if let (Some(key), Some(h)) = (e.subject, e.data.get("about").and_then(|h| h.as_str())) {
            out.insert(key, h.to_string());
        }
    }
    Ok(out)
}

/// A loom-owned field the sync compares three ways: what loom last settled for both sides, the card now and
/// the issue now.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Field {
    Status,
    Summary,
}

impl Field {
    pub const ALL: [Field; 2] = [Field::Status, Field::Summary];

    pub fn as_str(self) -> &'static str {
        match self {
            Field::Status => "status",
            Field::Summary => "summary",
        }
    }

    pub fn parse(s: &str) -> Option<Field> {
        Field::ALL.into_iter().find(|f| f.as_str() == s)
    }

    /// Jira matches status names without case; a summary is compared as written.
    pub fn same(self, a: &str, b: &str) -> bool {
        match self {
            Field::Status => a.trim().eq_ignore_ascii_case(b.trim()),
            Field::Summary => a.trim() == b.trim(),
        }
    }
}

/// Both sides of a field as loom last settled them. A `None` loom side is one loom still has to write; a `None` Jira
/// side is one nobody is known to have changed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Seen {
    pub loom: Option<String>,
    pub jira: Option<String>,
}

/// A difference the sync leaves as it is: a change made in Jira that loom respects, or one both sides made (a
/// conflict, asked once).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Drift {
    pub work_id: String,
    pub key: String,
    pub field: Field,
    pub jira: String,
    pub loom: String,
    pub conflict: bool,
    pub at: Ts,
    /// Who changed it in Jira, when known.
    pub by: Option<String>,
    /// The owner's decision that asks about a conflict nobody holds.
    pub decision: Option<String>,
    /// Who a conflict was asked of: a session id, a teammate, or `owner`.
    pub asked: Option<String>,
}

impl Drift {
    pub fn line(&self) -> String {
        let (key, field, jira, loom) = (&self.key, self.field.as_str(), &self.jira, &self.loom);
        if self.conflict {
            return format!(
                "Jira {key} {field}: Jira says \"{jira}\", loom says \"{loom}\", both changed: nothing is written until \
                 `loom work jira keep {} --jira|--loom`",
                self.work_id
            );
        }
        let by = self.by.as_deref().map(|b| format!(" by {b}")).unwrap_or_default();
        format!("Jira {key}: {field} \"{jira}\", set in Jira{by} (seen {}); loom says \"{loom}\"", self.at)
    }
}

/// What the sync settled per issue and field, and the differences it leaves alone.
#[derive(Clone, Debug, Default)]
pub struct Sides {
    pub seen: BTreeMap<(String, Field), Seen>,
    pub drift: BTreeMap<(String, Field), Drift>,
}

impl Sides {
    pub fn of_work(&self, work_id: &str) -> Vec<&Drift> {
        self.drift.values().filter(|d| d.work_id == work_id).collect()
    }
}

/// Folds the writes (`jira.linked` of a created card, `jira.written`), the settled views (`jira.seen`) and the
/// conflicts (`jira.conflict`) into each issue's last settled sides and open differences.
pub fn sides(r: &dyn Reader) -> Result<Sides> {
    let kinds = [ty::JIRA_LINKED, ty::JIRA_WRITTEN, ty::JIRA_SEEN, ty::JIRA_CONFLICT];
    let q = EventQuery { kinds: kinds.iter().map(|k| k.to_string()).collect(), ..Default::default() };
    let mut out = Sides::default();
    let text = |v: Option<&serde_json::Value>| v.and_then(|x| x.as_str()).map(str::to_string);
    for e in r.events(&q)? {
        let (Some(key), Some(work_id)) = (e.subject.clone(), e.work_id.clone()) else { continue };
        if e.kind == ty::JIRA_LINKED || e.kind == ty::JIRA_WRITTEN {
            for f in Field::ALL {
                if let Some(v) = e.data.get(f.as_str()) {
                    let v = text(Some(v));
                    out.seen.insert((key.clone(), f), Seen { loom: v.clone(), jira: v });
                    out.drift.remove(&(key.clone(), f));
                }
            }
            continue;
        }
        let Some(field) = e.data.get("field").and_then(|f| f.as_str()).and_then(Field::parse) else { continue };
        let (loom, jira) = (text(e.data.get("loom")), text(e.data.get("jira")));
        let drift = |conflict| Drift {
            work_id: work_id.clone(),
            key: key.clone(),
            field,
            jira: jira.clone().unwrap_or_default(),
            loom: loom.clone().unwrap_or_default(),
            conflict,
            at: e.ts,
            by: text(e.data.get("by")),
            decision: text(e.data.get("decision")),
            asked: text(e.data.get("asked")),
        };
        if e.kind == ty::JIRA_CONFLICT {
            out.drift.insert((key.clone(), field), drift(true));
            continue;
        }
        let how = e.data.get("how").and_then(|h| h.as_str()).unwrap_or_default();
        // `agreed`, `baseline`, `adopted` (a summary that became the title) and `kept_loom` leave no difference.
        let kept = matches!(how, "respected" | "kept_jira");
        out.seen.insert((key.clone(), field), Seen { loom: loom.clone(), jira: jira.clone() });
        if kept {
            out.drift.insert((key.clone(), field), drift(false));
        } else {
            out.drift.remove(&(key.clone(), field));
        }
    }
    Ok(out)
}

/// Items whose issue the owner unlinked (and not linked again): loom writes to no issue for them, never makes a new
/// one and never adopts one.
pub fn unlinked(r: &dyn Reader) -> Result<BTreeSet<String>> {
    let q = EventQuery { kinds: vec![ty::JIRA_LINKED.into(), ty::JIRA_UNLINKED.into()], ..Default::default() };
    let mut out = BTreeSet::new();
    for e in r.events(&q)? {
        let Some(work_id) = e.work_id else { continue };
        if e.kind == ty::JIRA_UNLINKED {
            out.insert(work_id);
        } else {
            out.remove(&work_id);
        }
    }
    Ok(out)
}

/// Keys loom must never take over by its labels: every issue ever unlinked, and every issue someone else made that
/// the owner linked (it carries loom's labels, but stays theirs).
pub fn never_adopt(r: &dyn Reader) -> Result<BTreeSet<String>> {
    let q = EventQuery { kinds: vec![ty::JIRA_LINKED.into(), ty::JIRA_UNLINKED.into()], ..Default::default() };
    Ok(r.events(&q)?
        .into_iter()
        .filter(|e| e.kind == ty::JIRA_UNLINKED || e.data.get("how").and_then(|h| h.as_str()) == Some("linked"))
        .filter_map(|e| e.subject)
        .collect())
}

/// Items marked for Jira (and not unmarked since), with the epic each should sit under.
pub fn marked(r: &dyn Reader) -> Result<BTreeMap<String, Option<String>>> {
    let q = EventQuery { kinds: vec![ty::JIRA_MARKED.into(), ty::JIRA_UNMARKED.into()], ..Default::default() };
    let mut out = BTreeMap::new();
    for e in r.events(&q)? {
        let Some(w) = e.work_id else { continue };
        if e.kind == ty::JIRA_MARKED {
            out.insert(w, e.data.get("parent").and_then(|p| p.as_str()).map(str::to_string));
        } else {
            out.remove(&w);
        }
    }
    Ok(out)
}

/// Items taken out of Jira by `unmark` that are parents: they stay out.
pub fn excluded(r: &dyn Reader) -> Result<BTreeSet<String>> {
    let q = EventQuery { kinds: vec![ty::JIRA_MARKED.into(), ty::JIRA_UNMARKED.into()], ..Default::default() };
    let mut out = BTreeSet::new();
    for e in r.events(&q)? {
        let Some(w) = e.work_id else { continue };
        if e.kind == ty::JIRA_UNMARKED {
            out.insert(w);
        } else {
            out.remove(&w);
        }
    }
    Ok(out)
}

fn need_key(key: &str) -> Result<String> {
    let key = key.trim().to_ascii_uppercase();
    if super::is_key(&key) { Ok(key) } else { Err(Error::usage(format!("not a Jira issue key (ABC-12): {key}"))) }
}

/// `work jira mark`: the item goes to Jira although it has no children, under `parent` (an epic) when given.
pub fn mark(tx: &mut dyn Tx, ctx: &Ctx, work_id: &str, parent: Option<&str>) -> Result<()> {
    let w = need_work(tx, work_id)?;
    if w.kind == crate::domain::model::WorkType::Bug {
        return Err(Error::usage(format!("{work_id} is a bug: Jira carries the team's high-level work, not fixes")));
    }
    let parent = parent.map(need_key).transpose()?;
    emit(tx, ctx, ctx.event(ty::JIRA_MARKED).work(Some(work_id)).data(json!({"parent": parent})))?;
    Ok(())
}

/// `work jira unmark`: no new card for it, a parent included; a card already made keeps its link.
pub fn unmark(tx: &mut dyn Tx, ctx: &Ctx, work_id: &str) -> Result<()> {
    need_work(tx, work_id)?;
    emit(tx, ctx, ctx.event(ty::JIRA_UNMARKED).work(Some(work_id)).data(json!({})))?;
    Ok(())
}

/// `work jira link`: the item is an issue someone already made. Owner-only: loom writes to that issue from now on.
pub fn link(tx: &mut dyn Tx, ctx: &Ctx, work_id: &str, key: &str) -> Result<Link> {
    let ctx = &ctx.as_owner(
        "only the owner links a Jira issue to work (loom writes its status and loom block from then on); ask with \
         `loom decide ask`",
    )?;
    let work = need_work(tx, work_id)?;
    let work_id = work.id.as_str();
    let key = need_key(key)?;
    if let Some((other, _)) = links(&*tx)?.into_iter().find(|(w, l)| l.key == key && w != work_id) {
        return Err(Error::usage(format!("{key} is already {other}'s issue: `loom work jira unlink {other}` first")));
    }
    let board = ctx.cfg.jira.board(ctx.cfg);
    let ev = ctx
        .event(ty::JIRA_LINKED)
        .work(Some(work_id))
        .subject(key.clone())
        .data(json!({"board": board, "how": "linked"}));
    emit(tx, ctx, ev)?;
    Ok(Link { work_id: work_id.to_string(), key, how: "linked".into() })
}

/// `work jira unlink`: loom stops writing to the item's issue (the issue stays in Jira).
pub fn unlink(tx: &mut dyn Tx, ctx: &Ctx, work_id: &str) -> Result<Option<String>> {
    let ctx = &ctx.as_owner("only the owner unlinks a Jira issue")?;
    let work = need_work(tx, work_id)?;
    let work_id = work.id.as_str();
    let Some(l) = links(&*tx)?.remove(work_id) else { return Ok(None) };
    emit(tx, ctx, ctx.event(ty::JIRA_UNLINKED).work(Some(work_id)).subject(l.key.clone()))?;
    Ok(Some(l.key))
}
