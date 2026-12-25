//! Needs you: what the owner can act on now, computed from loom's state rather than kept by hand. One row per open
//! decision, plus one derived merge row per ready PR the owner merges. Each row says in plain words what to do, how
//! long it takes, what it unblocks and what happens if it waits, and carries the buttons that act on it. Rows are
//! sorted by what they block (prod and security first, then how much waits on them); a row that waits on another
//! row sits under it. A row on hold says so and is never ready. Rows whose PR merged or closed, or whose time passed,
//! close themselves (`stale`).
//!
//! Rows come in three sections: Decide (real questions, options on the row), Do (chores only the owner does: Done,
//! Remind me, Can't) and Approve (merges, gates and looks, with bulk buttons that one Touch ID covers). Asks about
//! the same tag, PR or item fold into one row; an ask its asker can't confirm is still needed waits in a quiet Stale
//! fold, out of the count. `count` is the one number every surface shows.

mod bulk;
mod button;
mod effect;
mod hold;
mod order;
mod rows;
mod run;
mod section;
mod stale;
mod still;
mod subject;
mod text;
mod typed;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::clock::Ts;
use crate::config::Config;
use crate::error::Result;
use crate::store::Reader;

pub use bulk::{BATCH_EVENT, BATCH_MAX, BATCH_OP, Batch, Bulk, BulkItem, BulkKind, CheckedGate, batch_words, batched};
pub use button::{MergeRun, merge_words};
pub use effect::{has_effect, no_effect_refusal};
pub use hold::{held, set_hold};
pub use run::{
    APPLY_OP, ApplyPlan, INTERRUPTED, RUN_ENDED, RUN_OP, RUN_PATH, RUN_STARTED, RUN_TIMEOUT, RunEnded, RunPlan, Shell,
    apply_act, apply_plan, check_kind, checked_text, ended, execute, interrupted, pinned_text, run_answer, run_path,
    run_plan, script, sha256, started, started_at, started_by,
};
pub use section::{REMIND_EVENT, REMIND_HOURS, REMIND_OP, Section, Sections, remind, reminded_until};
pub use stale::{stale_why, sweep};
pub use still::{STILL_ASKED, STILL_NEEDED, still};
pub use text::{BLOCK_CAP, block, fingerprint, stop_reason};
pub use typed::{clock_time, owner_types, typed_refusal, until_refusal};

/// The whole list as the app and the hooks read it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct NeedsYou {
    /// Top-level rows, most blocking first; rows that wait on one sit in its `under`.
    pub rows: Vec<Row>,
    /// Every row, nested and folded ones included, stale ones not: the one count every surface shows.
    pub count: usize,
    /// How many rows each section holds.
    #[serde(default)]
    pub sections: Sections,
    /// The bulk buttons: every ready PR to merge, each asker's gates to approve.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bulk: Vec<Bulk>,
    /// Asks their asker didn't confirm are still needed, oldest first: a quiet fold, out of the count.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stale: Vec<Row>,
    /// Chores the owner asked to be reminded of later: hidden until then.
    #[serde(default)]
    pub later: usize,
    /// Rows on hold, nested ones included.
    pub on_hold: usize,
    /// Open decisions a row stands for, so no list shows them again: loom's "Ready to merge" lines (the merge row is
    /// that PR's row), asks folded into a merge row, and chores put off until later.
    #[serde(default)]
    pub hidden: Vec<String>,
    /// Scripts run from Needs you that ended within the last day: the answer each gave and its last lines.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ran: Vec<RunEnded>,
}

/// One thing the owner can act on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Row {
    /// The decision's id (`D-12`), or the PR's label (`app#41`) for a merge row.
    pub id: String,
    pub kind: RowKind,
    #[serde(default)]
    pub section: Section,
    /// What to do, in one line.
    pub what: String,
    /// What it unblocks or does once acted on.
    pub unblocks: String,
    /// What happens while it waits.
    pub if_waits: String,
    /// About how long it takes the owner, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minutes: Option<u32>,
    pub state: RowState,
    /// Why it is on hold, when it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hold: Option<String>,
    /// What the PR it asks to merge still lacks, each with who clears it, when it isn't ready.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<String>,
    /// The answer the owner typed in chat that still waits for his confirmation (a gate's).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_answer: Option<String>,
    pub stakes: Stakes,
    pub waiting: Waiting,
    /// The row this one waits on, when it sits under another.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub under: Vec<Row>,
    /// Rows about the same subject (a tag, PR or item this row names), folded into it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub same: Vec<Row>,
    /// The tags, PRs and items it is about: rows sharing one fold together.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subjects: Vec<String>,
    /// Its asker didn't confirm it is still needed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stale: bool,
    /// Agents' asks about this same PR, folded into its Merge row ("D-4: Merge app#41?"): merging answers them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub folded: Vec<String>,
    /// A merge started from Needs you: where it stands ("merging…", or why it stopped).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<String>,
    /// The buttons, the recommended one first. Empty means the row takes a typed answer.
    pub actions: Vec<Action>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opened_at: Option<Ts>,
    /// The session that asked, when one did: the hooks show each session the rows it presents.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked_by_session: Option<String>,
    /// Who asked, by name ("Kai"), when an agent did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asker: Option<String>,
    /// The script a Run ask runs, as loom read it: `{path, sha256, cwd, text}`, or `changed` with no text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script: Option<Value>,
    /// The setting an Apply ask sets: `{key, value, current}`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub apply: Option<Value>,
    /// The kind of change a standing law could answer for good (`town.law.make`), when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub law_kind: Option<String>,
    /// A plan an agent proposed: approving it creates its items, which only Today's plan card does.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub plan: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RowKind {
    Decision,
    Gate,
    Task,
    Command,
    /// The owner's look at a PR its agent merges.
    Look,
    /// A ready PR the owner merges.
    Merge,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RowState {
    /// The owner can act on it now.
    Ready,
    /// Someone put it on hold, with a reason.
    OnHold,
    /// The owner answered a gate in chat; it waits for his confirmation.
    Confirm,
    /// The PR it is about isn't ready, or must go after another: `missing` says what and who clears it.
    NotReady,
}

/// What is at stake: prod and security sort first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stakes {
    Prod,
    Security,
    Normal,
}

/// What waits on a row: items, PRs and sessions.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Waiting {
    pub items: Vec<String>,
    pub prs: Vec<String>,
    pub sessions: Vec<String>,
    /// An urgent item waits on it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub urgent: bool,
}

impl Waiting {
    /// How much waits, for sorting: items weigh most, then PRs, then sessions.
    pub fn weight(&self) -> usize {
        self.items.len() * 3 + self.prs.len() * 2 + self.sessions.len() + if self.urgent { 5 } else { 0 }
    }

    fn absorb(&mut self, other: &Waiting) {
        for (mine, theirs) in [(&mut self.items, &other.items), (&mut self.prs, &other.prs)] {
            for x in theirs {
                if !mine.contains(x) {
                    mine.push(x.clone());
                }
            }
        }
        for s in &other.sessions {
            if !self.sessions.contains(s) {
                self.sessions.push(s.clone());
            }
        }
        self.urgent |= other.urgent;
    }
}

/// Whether a surface other than Today (the town's door) may answer row `id` with `answer`: only a plain ask that is
/// ready, whose answer is one of its own buttons and none of them needs Touch ID. A plan, a gate, a look, a merge, a
/// task or a held row is refused and opens on Today, where its own card does what it needs.
pub fn answerable_in_place(list: &NeedsYou, id: &str, answer: &str) -> Result<()> {
    fn find<'a>(rows: &'a [Row], id: &str) -> Option<&'a Row> {
        rows.iter().find_map(|r| if r.id == id { Some(r) } else { find(&r.under, id) })
    }
    let refuse = |why: &str| Err(crate::error::Error::refused(format!("{id} {why}: open it on Today")));
    let Some(row) = find(&list.rows, id) else { return refuse("is not waiting on you") };
    if row.plan {
        return refuse("is a plan");
    }
    if !matches!(row.kind, RowKind::Decision | RowKind::Command) {
        return refuse("is not a plain ask");
    }
    if row.state != RowState::Ready || row.hold.is_some() {
        return refuse("is not ready to answer");
    }
    if row.actions.is_empty() || row.actions.iter().any(|a| a.op != ANSWER_OP || a.touch_id) {
        return refuse("needs more than a plain answer");
    }
    if !row.actions.iter().any(|a| a.args.get("answer").and_then(|v| v.as_str()) == Some(answer)) {
        return refuse("has no such answer");
    }
    Ok(())
}

/// One button: the core operation it calls with its arguments.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Action {
    pub label: String,
    /// `decision.answer` or `needs_you.merge`.
    pub op: String,
    pub args: Value,
    /// The owner's system check (Touch ID) confirms it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub touch_id: bool,
}

/// A row put on hold or taken off it (subject the decision id or the PR url; `{on, reason}`).
pub const HOLD_EVENT: &str = "needs_you.hold";
/// The owner answered a gate by typing in chat (`{answer}`); it waits for his confirmation on Needs you.
pub const CHAT_ANSWER_EVENT: &str = "decision.chat_answer";
/// A row loom closed because it went stale (`{reason}`); the decision is dropped with it.
pub const STALE_REASON: &str = "stale";

/// The operation a decision row's buttons call.
pub const ANSWER_OP: &str = "decision.answer";
/// The operation a merge row's button calls.
pub const MERGE_OP: &str = "needs_you.merge";
/// The operation a held row's "Off hold" button calls.
pub const HOLD_OP: &str = "needs_you.hold";

/// Every row the owner can act on now, sorted, nested and folded by subject. Reads only; `sweep` closes stale rows
/// and asks askers whether their old asks are still needed first.
pub fn list(r: &dyn Reader, cfg: &Config, now: Ts) -> Result<NeedsYou> {
    let facts = rows::Facts::read(r, cfg, now)?;
    let merges = rows::merge_rows(r, cfg, &facts)?;
    let (all, hidden, later) = rows::decision_rows(r, cfg, &facts, merges)?;
    let (mut stale, fresh): (Vec<Row>, Vec<Row>) = all.into_iter().partition(|row| row.stale);
    stale.sort_by_key(|row| row.opened_at);
    let arranged = order::arrange(r, cfg, &facts, fresh)?;
    let mut list = NeedsYou::from_rows(subject::fold(arranged.rows));
    list.hidden = hidden;
    list.hidden.extend(stale.iter().map(|row| row.id.clone()));
    list.stale = stale;
    list.later = later;
    list.bulk = bulk::groups(r, &list.rows)?;
    list.ran = run::recent(r, now)?;
    Ok(list)
}

/// Agent-written text as an owner's dialog shows it: invisible and direction-changing characters spelled out.
fn proven_words(text: &str) -> String {
    crate::domain::ops::proven::shown(text)
}

/// How many things wait on the owner: the count Needs you, `loom now`, the decide list, Today, the sidebar and the
/// Dock badge all show.
pub fn count(r: &dyn Reader, cfg: &Config, now: Ts) -> Result<usize> {
    Ok(list(r, cfg, now)?.count)
}

impl NeedsYou {
    pub(crate) fn from_rows(rows: Vec<Row>) -> NeedsYou {
        let mut list = NeedsYou { rows, ..Default::default() };
        list.count = list.flat().count();
        list.on_hold = list.flat().filter(|r| r.state == RowState::OnHold).count();
        list.sections = section::count(&list.rows);
        list
    }

    /// Every row in display order: each top-level row, then the rows under it and the rows folded into it.
    pub fn flat(&self) -> impl Iterator<Item = &Row> {
        fn walk<'a>(rows: &'a [Row], out: &mut Vec<&'a Row>) {
            for row in rows {
                out.push(row);
                walk(&row.under, out);
                walk(&row.same, out);
            }
        }
        let mut out = Vec::new();
        walk(&self.rows, &mut out);
        out.into_iter()
    }

    /// Only the rows `keep` keeps, nesting and order unchanged; a kept row inside a dropped one moves up. Bulk
    /// buttons keep only the rows kept.
    pub fn only(self, keep: impl Fn(&Row) -> bool) -> NeedsYou {
        fn kept(rows: Vec<Row>, keep: &dyn Fn(&Row) -> bool) -> Vec<Row> {
            let mut out = Vec::new();
            for mut row in rows {
                row.under = kept(std::mem::take(&mut row.under), keep);
                row.same = kept(std::mem::take(&mut row.same), keep);
                if keep(&row) {
                    out.push(row);
                } else {
                    let inner = row.under.into_iter().chain(row.same);
                    out.extend(inner.map(|mut r| {
                        r.after = None;
                        r
                    }));
                }
            }
            out
        }
        let NeedsYou { rows, hidden, bulk, stale, later, ran, .. } = self;
        let mut list = NeedsYou::from_rows(kept(rows, &keep));
        let ids: Vec<String> = list.flat().map(|row| row.id.clone()).collect();
        let urls: Vec<String> = list.flat().filter_map(|row| row.pr_url.clone()).collect();
        list.bulk =
            bulk.into_iter().filter(|b| b.items.iter().all(|i| ids.contains(&i.id) || urls.contains(&i.id))).collect();
        list.stale = stale.into_iter().filter(|row| keep(row)).collect();
        list.hidden = hidden;
        list.later = later;
        list.ran = ran;
        list
    }
}

/// The rows session `sid` presents: its own decisions (`cockpit::own_items`), and the merge rows of PRs it holds, or
/// of PRs nobody live holds when it is the session that stands in (the orchestrator, else the oldest live one).
pub fn for_session(r: &dyn Reader, now: Ts, sid: &str, list: NeedsYou) -> Result<NeedsYou> {
    use crate::domain::model::{ClaimKind, DecisionState};
    use crate::domain::ops::{claim, cockpit};
    let ids: Vec<String> = list.flat().filter(|row| row.kind != RowKind::Merge).map(|row| row.id.clone()).collect();
    let mut open = Vec::new();
    for id in &ids {
        if let Some(d) = r.decision(id)?.filter(|d| d.state == DecisionState::Open) {
            open.push(d);
        }
    }
    let own: Vec<String> = cockpit::own_items(r, now, sid, open)?.0.into_iter().map(|d| d.id).collect();
    let mut live = Vec::new();
    for s in r.live_sessions()?.into_iter().filter(|s| !s.is_guest()) {
        if claim::session_live(r, &s.id, now)?.is_some() {
            live.push(s);
        }
    }
    let standby = live
        .iter()
        .find(|s| s.is_orchestrator)
        .or_else(|| live.iter().min_by(|a, b| a.started_at.cmp(&b.started_at).then(a.id.cmp(&b.id))))
        .map(|s| s.id.clone());
    let mut merges = Vec::new();
    for row in list.flat().filter(|row| row.kind == RowKind::Merge) {
        let url = row.pr_url.clone().unwrap_or_default();
        let mut holder = claim::owner(r, now, ClaimKind::Pr, &url)?.map(|o| o.claim.session_id);
        if holder.is_none()
            && let Some(w) = &row.work_id
        {
            holder = claim::owner(r, now, ClaimKind::Work, w)?.map(|o| o.claim.session_id);
        }
        let presenter = holder.filter(|h| live.iter().any(|s| &s.id == h)).or_else(|| standby.clone());
        if presenter.as_deref() == Some(sid) {
            merges.push(row.id.clone());
        }
    }
    Ok(list.only(|row| own.contains(&row.id) || merges.contains(&row.id)))
}
